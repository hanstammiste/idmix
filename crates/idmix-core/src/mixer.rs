//! Editable monitor mixer (Main, Mix A, Mix B).
//!
//! The device stores only two send coefficients per input and mix (left/right gain, dB).
//! idmix keeps the user-facing state (level, pan, mute, solo, stereo link, names) and
//! compiles it into those coefficients. Coefficients changed outside idmix are decoded back
//! into strips; echoes of our own writes are recognised and ignored. The user-facing state is
//! saved per device in `~/.config/idmix/<serial>.mixer` and adopted on connect wherever it
//! still matches the device.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use crate::controls::{self, Ctl, FLOOR_DB, MIXER_INPUTS, MIXER_PAIRS, Value};
use crate::session::Cmd;

/// Monitor mixes with faders: Main, Mix A, Mix B.
pub const MIXES: usize = 3;
/// The reverb send bus. Its sends follow the Main mix pan (the docs: "the send is post-pan").
pub const REVERB: usize = 3;
/// Inputs that can feed the reverb (everything except the reverb return itself).
pub const REVERB_INPUTS: usize = 16;
pub const INPUTS: usize = MIXER_INPUTS as usize;
pub const PAIRS: usize = INPUTS / 2;
/// Solo exists in the Main mix only.
pub const MAIN: usize = 0;
/// Fader range from the iD2 documentation.
pub const FADER_MAX: f64 = 6.0;
/// How long a written value counts as ours when it comes back from the device.
const ECHO_WINDOW: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, PartialEq)]
pub struct Strip {
    pub level: f64,
    pub pan: f64,
    pub muted: bool,
}

const OFF: Strip = Strip { level: FLOOR_DB, pan: 0.0, muted: false };

#[derive(Clone)]
pub struct State {
    /// Main, Mix A, Mix B and the reverb send bus.
    pub strips: [[Strip; INPUTS]; MIXES + 1],
    /// Main-mix solo per input.
    pub solo: [bool; INPUTS],
    pub linked: [bool; PAIRS],
    /// Custom pair names; empty = default.
    pub names: [String; PAIRS],
    mono_names: crate::state::ChannelNames,
    loopback_virtual: i32,
}

pub struct MixerState {
    tx: Sender<Cmd>,
    state: RefCell<State>,
    /// Last coefficient read from the device, per send / master channel.
    coeffs: RefCell<HashMap<Ctl, f64>>,
    /// Values written in the last couple of seconds; their late echoes are not outside changes.
    recent: RefCell<HashMap<Ctl, Vec<(Instant, f64)>>>,
    /// Where the state is saved; None until a device is connected and its state adopted.
    file: RefCell<Option<PathBuf>>,
    dirty: Cell<bool>,
}

pub fn pair_present(q: usize, optical: u8) -> bool {
    !(1..=4).contains(&q) || 2 * (q - 1) < usize::from(optical)
}

pub fn quantise(db: f64) -> f64 {
    (db.max(FLOOR_DB) * 256.0).round() / 256.0
}

impl State {
    /// The two coefficients (dB, quantised like the device) a strip compiles to.
    fn compile(&self, mix: usize, input: usize) -> (f64, f64) {
        let mut s = self.strips[mix][input];
        if mix == REVERB {
            if input >= REVERB_INPUTS || s.muted {
                return (FLOOR_DB, FLOOR_DB);
            }
            s.pan = self.strips[MAIN][input].pan;
        }
        let soloed_out = mix == MAIN && self.solo.iter().any(|&x| x) && !self.solo[input];
        if s.muted || soloed_out {
            return (FLOOR_DB, FLOOR_DB);
        }
        let (l, r) = controls::send_coeffs(s.level, s.pan);
        (quantise(l), quantise(r))
    }

    pub fn custom_name(&self, pair: usize, mono: Option<usize>) -> &str {
        mono.map_or(&self.names[pair], |i| &self.mono_names.0[i])
    }

    pub fn pair_name(&self, q: usize) -> String {
        if self.names[q].is_empty() { MIXER_PAIRS[q].to_owned() } else { self.names[q].clone() }
    }

    pub fn channel_name(&self, input: usize) -> String {
        if !self.mono_names.0[input].is_empty() {
            return self.mono_names.0[input].clone();
        }
        let q = input / 2;
        if !self.names[q].is_empty() {
            return format!("{} {}", self.names[q], if input.is_multiple_of(2) { "L" } else { "R" });
        }
        match input {
            0 | 1 => format!("Mic {}", input + 1),
            2..=9 => format!("Dig {}", input - 1),
            10..=15 => format!("Computer {}", input - 9),
            16 => "Reverb L".into(),
            _ => "Reverb R".into(),
        }
    }

    /// Text format, one item per line:
    /// `strip <mix> <input> <level> <pan> <muted>`, `solo <input>`, `link <pair> <0|1>`, `name <pair> <text>`.
    fn to_text(&self) -> String {
        let mut out = String::new();
        for (m, mix) in self.strips.iter().enumerate() {
            for (i, s) in mix.iter().enumerate() {
                let _ = writeln!(out, "strip {m} {i} {} {} {}", s.level, s.pan, u8::from(s.muted));
            }
        }
        for (i, _) in self.solo.iter().enumerate().filter(|(_, on)| **on) {
            let _ = writeln!(out, "solo {i}");
        }
        for (q, &l) in self.linked.iter().enumerate() {
            let _ = writeln!(out, "link {q} {}", u8::from(l));
        }
        for (q, n) in self.names.iter().enumerate().filter(|(_, n)| !n.is_empty()) {
            let _ = writeln!(out, "name {q} {n}");
        }
        out.push_str(&self.mono_names.to_text());
        let _ = writeln!(out, "loopback-virtual {}", self.loopback_virtual);
        out
    }

    /// Applies a saved file on top of `self`; unknown or malformed lines are skipped.
    fn read_text(&mut self, text: &str) {
        self.mono_names.read_text(text);
        self.solo = [false; INPUTS];
        for line in text.lines() {
            let mut f = line.splitn(3, ' ');
            match (f.next(), f.next(), f.next()) {
                (Some("strip"), Some(m), Some(rest)) => {
                    let mut r = rest.split(' ');
                    let parsed = (|| {
                        let (m, i): (usize, usize) = (m.parse().ok()?, r.next()?.parse().ok()?);
                        let s = Strip {
                            level: r.next()?.parse().ok()?,
                            pan: r.next()?.parse().ok()?,
                            muted: r.next()? == "1",
                        };
                        Some((m, i, s))
                    })();
                    if let Some((m, i, s)) = parsed.filter(|(m, i, s)|
                        *m <= REVERB && *i < INPUTS && s.level.is_finite() && s.pan.is_finite())
                    {
                        self.strips[m][i] = Strip {
                            level: s.level.clamp(FLOOR_DB, FADER_MAX),
                            pan: s.pan.clamp(-64.0, 64.0),
                            ..s
                        };
                    }
                }
                (Some("loopback-virtual"), Some(value), None) => {
                    if let Ok(value @ (12 | 14 | 16)) = value.parse::<i32>() {
                        self.loopback_virtual = value;
                    }
                }
                (Some("solo"), Some(i), None) => {
                    if let Some(i) = i.parse::<usize>().ok().filter(|&i| i < INPUTS) {
                        self.solo[i] = true;
                    }
                }
                (Some("link"), Some(q), Some(v)) => {
                    if let Some(q) = q.parse::<usize>().ok().filter(|&q| q < PAIRS) {
                        self.linked[q] = v == "1";
                    }
                }
                (Some("name"), Some(q), Some(n)) => {
                    if let Some(q) = q.parse::<usize>().ok().filter(|&q| q < PAIRS) {
                        self.names[q] = n.trim().to_owned();
                    }
                }
                _ => {}
            }
        }
    }
}

impl MixerState {
    pub fn new(tx: Sender<Cmd>) -> Self {
        Self {
            tx,
            state: RefCell::new(State {
                strips: [[OFF; INPUTS]; MIXES + 1],
                solo: [false; INPUTS],
                linked: [true; PAIRS],
                names: Default::default(),
                mono_names: Default::default(),
                loopback_virtual: 12,
            }),
            coeffs: RefCell::default(),
            recent: RefCell::default(),
            file: RefCell::default(),
            dirty: Cell::new(false),
        }
    }

    pub fn state(&self) -> std::cell::Ref<'_, State> {
        self.state.borrow()
    }

    pub fn to_text(&self) -> String {
        self.state.borrow().to_text()
    }

    /// A preset has already restored its coefficients. Restore the corresponding strip metadata.
    pub fn adopt_preset(&self, text: &str) {
        let mut state = self.state.borrow_mut();
        state.names = Default::default();
        state.mono_names = Default::default();
        state.read_text(text);
        self.dirty.set(true);
    }

    pub fn linked(&self, q: usize) -> bool {
        self.state.borrow().linked[q]
    }

    pub fn coeff(&self, ctl: Ctl) -> f64 {
        self.coeffs.borrow().get(&ctl).copied().unwrap_or(FLOOR_DB)
    }

    pub fn send(&self, ctl: Ctl, db: f64) {
        self.recent.borrow_mut().entry(ctl).or_default().push((Instant::now(), quantise(db)));
        let _ = self.tx.send(Cmd::Set(ctl, Value::Real(db)));
    }

    /// Whether `db` is an echo of something idmix wrote recently.
    fn is_recent_write(&self, ctl: Ctl, db: f64) -> bool {
        let mut recent = self.recent.borrow_mut();
        let Some(v) = recent.get_mut(&ctl) else { return false };
        v.retain(|(t, _)| t.elapsed() < ECHO_WINDOW);
        v.iter().any(|(_, w)| (w - db).abs() < 0.01)
    }

    /// Writes one input's two coefficients for `mix`.
    fn write_input(&self, mix: usize, input: usize) {
        let (l, r) = self.state.borrow().compile(mix, input);
        let (mix, input) = (mix as u8, input as u8);
        self.send(Ctl::Send { mix, input, right: false }, l);
        self.send(Ctl::Send { mix, input, right: true }, r);
    }

    fn device_matches(&self, st: &State, mix: usize, input: usize) -> bool {
        let (l, r) = st.compile(mix, input);
        let side = |right| self.coeff(Ctl::Send { mix: mix as u8, input: input as u8, right });
        (side(false) - l).abs() < 0.01 && (side(true) - r).abs() < 0.01
    }

    /// For the signal map: each pair's name and what it sends into Main, Mix A, Mix B and the
    /// reverb (the loudest of its two channels after pan, mute and solo; `None` when silent).
    pub fn routing(&self, optical: u8) -> Vec<(String, [Option<f64>; MIXES + 1])> {
        let st = self.state.borrow();
        (0..PAIRS)
            .filter(|&q| pair_present(q, optical))
            .map(|q| {
                let level = std::array::from_fn(|m| {
                    let (a, b) = (st.compile(m, 2 * q), st.compile(m, 2 * q + 1));
                    let top = a.0.max(a.1).max(b.0).max(b.1);
                    (top > FLOOR_DB).then_some(top)
                });
                (st.pair_name(q), level)
            })
            .collect()
    }

    pub fn on_value(&self, ctl: Ctl, db: f64) -> bool {
        self.coeffs.borrow_mut().insert(ctl, db);
        match ctl {
            Ctl::Send { mix, input, right }
                if (mix as usize) < MIXES || (mix as usize == REVERB && (input as usize) < REVERB_INPUTS) =>
            {
                let (m, i) = (mix as usize, input as usize);
                // Our own writes come back (read-back and change queue): if the value is what
                // the current state compiles to, nothing changed and mute/solo/level are kept.
                let (l, r) = self.state.borrow().compile(m, i);
                if ((if right { r } else { l }) - db).abs() < 0.01 || self.is_recent_write(ctl, db) {
                    return false;
                }
                self.adopt_device(m, i);
                self.dirty.set(true);
                true
            }
            _ => false,
        }
    }

    /// Replaces a strip with what the device's coefficients decode to (an outside change).
    fn adopt_device(&self, m: usize, i: usize) {
        let side = |right| self.coeff(Ctl::Send { mix: m as u8, input: i as u8, right });
        let (level, pan) = controls::send_from_coeffs(side(false), side(true));
        let mut st = self.state.borrow_mut();
        st.strips[m][i] = Strip { level: level.unwrap_or(FLOOR_DB), pan, muted: false };
        if m == MAIN && st.solo.iter().any(|&x| x) {
            // The device no longer reflects our solo; drop it rather than guess.
            st.solo = [false; INPUTS];
        }
        let q = i / 2;
        let linked = Self::looks_linked(&st, q);
        st.linked[q] = linked;
        if linked {
            // Off channels decode as centre: give linked pairs their stereo pans.
            for mix in st.strips[..MIXES].iter_mut() {
                mix[2 * q].pan = -64.0;
                mix[2 * q + 1].pan = 64.0;
            }
        }
    }

    /// A pair reads as stereo when every mix holds it hard left/right at one level (or off).
    fn looks_linked(st: &State, q: usize) -> bool {
        st.strips[..MIXES].iter().all(|m| {
            let (a, b) = (m[2 * q], m[2 * q + 1]);
            let off = |s: Strip| s.level <= FLOOR_DB;
            (off(a) && off(b)) || (a.pan == -64.0 && b.pan == 64.0 && (a.level - b.level).abs() < 0.01)
        })
    }

    /// Called once the device's values are all read: adopts the saved state for `serial`
    /// wherever it agrees with the device, and starts saving to that file. `None` disables saving.
    pub fn attach(&self, serial: Option<&str>) {
        self.file.borrow_mut().take();
        let Some(serial) = serial else { return };
        let Some(dir) = crate::state::config_dir() else { return };
        let name: String = serial.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
        let path = dir.join(format!("{name}.mixer"));
        if let Ok(text) = std::fs::read_to_string(&path) {
            let mut saved = self.state.borrow().clone();
            saved.read_text(&text);
            let main_ok = (0..INPUTS).all(|i| self.device_matches(&saved, MAIN, i));
            if !main_ok {
                // The device doesn't show the saved solo (changed elsewhere): drop the solo,
                // then compare the strips as unsoloed.
                saved.solo = [false; INPUTS];
            }
            let mut st = self.state.borrow().clone();
            for m in 0..=REVERB {
                for i in 0..INPUTS {
                    if (m == REVERB && i >= REVERB_INPUTS) || !self.device_matches(&saved, m, i) {
                        continue;
                    }
                    st.strips[m][i] = saved.strips[m][i];
                }
            }
            st.solo = saved.solo;
            st.names = saved.names;
            st.mono_names = saved.mono_names;
            st.loopback_virtual = saved.loopback_virtual;
            for q in 0..PAIRS {
                // Unlinked is only a view; linked must match the device's hard left/right.
                st.linked[q] = saved.linked[q] && Self::looks_linked(&st, q);
            }
            *self.state.borrow_mut() = st;
        }
        *self.file.borrow_mut() = Some(path);
    }

    pub fn save_if_dirty(&self) {
        if !self.dirty.get() {
            return;
        }
        let Some(path) = self.file.borrow().clone() else { return };
        let text = self.state.borrow().to_text();
        let tmp = path.with_extension("mixer.tmp");
        let r = std::fs::create_dir_all(path.parent().expect("file has a parent"))
            .and_then(|()| std::fs::write(&tmp, text))
            .and_then(|()| std::fs::rename(&tmp, &path));
        match r {
            Ok(()) => self.dirty.set(false),
            Err(e) => eprintln!("idmix: saving the mixer failed: {e}"),
        }
    }

    /// The device went away: save and stop saving until the next `attach`.
    pub fn detach(&self) {
        self.save_if_dirty();
        *self.file.borrow_mut() = None;
    }

    /// Before quitting: un-solo (so the device isn't left with the Main mix soloed) and save.
    pub fn prepare_quit(&self) {
        if self.state.borrow().solo.iter().any(|&x| x) {
            self.state.borrow_mut().solo = [false; INPUTS];
            for i in 0..INPUTS {
                self.write_input(MAIN, i);
            }
            self.dirty.set(true);
        }
        self.save_if_dirty();
    }

    pub fn set_link(&self, q: usize, on: bool) {
        self.state.borrow_mut().linked[q] = on;
        if on {
            let had_solo = self.state.borrow().solo.iter().any(|&v| v);
            // Stereo: left member hard left, right member hard right, sharing level and mute.
            for mix in 0..MIXES {
                {
                    let mut st = self.state.borrow_mut();
                    let a = st.strips[mix][2 * q];
                    st.strips[mix][2 * q] = Strip { pan: -64.0, ..a };
                    st.strips[mix][2 * q + 1] = Strip { pan: 64.0, ..a };
                    let solo = st.solo[2 * q];
                    st.solo[2 * q + 1] = solo;
                }
                self.write_input(mix, 2 * q);
                self.write_input(mix, 2 * q + 1);
            }
            if had_solo != self.state.borrow().solo.iter().any(|&v| v) {
                for input in 0..INPUTS {
                    if input / 2 != q { self.write_input(MAIN, input); }
                }
            }
            if 2 * q < REVERB_INPUTS {
                // The reverb sends follow the new pans; a linked pair shares one send level.
                {
                    let mut st = self.state.borrow_mut();
                    let a = st.strips[REVERB][2 * q];
                    st.strips[REVERB][2 * q + 1] = a;
                }
                self.write_input(REVERB, 2 * q);
                self.write_input(REVERB, 2 * q + 1);
            }
        }
        self.dirty.set(true);
    }

    pub fn set_level(&self, mix: usize, inputs: &[usize], db: f64) {
        let level = quantise(db);
        match inputs {
            [l, r] if mix != REVERB => {
                self.edit(mix, *l, |s| (s.level, s.pan) = (level, -64.0));
                self.edit(mix, *r, |s| (s.level, s.pan) = (level, 64.0));
            }
            _ => {
                for &i in inputs { self.edit(mix, i, |s| s.level = level); }
            }
        }
    }

    pub fn edit(&self, mix: usize, input: usize, f: impl Fn(&mut Strip)) {
        f(&mut self.state.borrow_mut().strips[mix][input]);
        self.write_input(mix, input);
        if mix == MAIN && input < REVERB_INPUTS {
            // Post-pan reverb send: it follows the Main pan.
            self.write_input(REVERB, input);
        }
        self.dirty.set(true);
    }

    /// Solo changes which Main inputs are audible, so every Main input is rewritten.
    pub fn set_solo(&self, inputs: &[usize], on: bool) {
        for &i in inputs {
            self.state.borrow_mut().solo[i] = on;
        }
        for i in 0..INPUTS {
            self.write_input(MAIN, i);
        }
        self.dirty.set(true);
    }

    pub fn loopback_virtual(&self) -> i32 {
        self.state.borrow().loopback_virtual
    }

    pub fn remember_loopback_virtual(&self, source: i32) {
        let mut state = self.state.borrow_mut();
        if state.loopback_virtual != source {
            state.loopback_virtual = source;
            self.dirty.set(true);
        }
    }

    pub fn channel_name(&self, input: usize) -> String {
        self.state.borrow().channel_name(input)
    }

    pub fn rename(&self, q: usize, mono: Option<usize>, name: &str) {
        let name = name.trim().replace(['\n', '\r'], " ");
        let mut state = self.state.borrow_mut();
        if let Some(input) = mono {
            state.mono_names.0[input] = name;
        } else {
            state.names[q] = name;
        }
        self.dirty.set(true);
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> State {
        State { strips: [[OFF; INPUTS]; MIXES + 1], solo: [false; INPUTS], linked: [true; PAIRS], names: Default::default(), mono_names: Default::default(), loopback_virtual: 12 }
    }

    #[test]
    fn saved_text_round_trips() {
        let mut s = state();
        s.strips[1][3] = Strip { level: -12.5, pan: 17.0, muted: true };
        s.solo[10] = true;
        s.linked[2] = false;
        s.names[5] = "Spotify & Discord".into();
        s.mono_names.0[10] = "Music".into();
        s.mono_names.0[11] = "Chat".into();
        s.loopback_virtual = 16;
        let mut back = state();
        back.read_text(&s.to_text());
        assert!(back.strips == s.strips && back.solo == s.solo && back.linked == s.linked && back.names == s.names && back.mono_names == s.mono_names);
        assert_eq!(back.channel_name(10), "Music");
        assert_eq!(back.channel_name(11), "Chat");
        assert_eq!(back.loopback_virtual, 16);
    }

    #[test]
    fn saved_strip_levels_and_pans_are_clamped() {
        let mut s = state();
        s.read_text("strip 0 10 127 -100 1\nstrip 1 11 -200 100 0");
        let low_pan = s.strips[0][10];
        let high_pan = s.strips[1][11];
        assert_eq!((low_pan.level, low_pan.pan, low_pan.muted), (FADER_MAX, -64.0, true));
        assert_eq!((high_pan.level, high_pan.pan, high_pan.muted), (FLOOR_DB, 64.0, false));
    }

    #[test]
    fn unsynced_or_demo_connection_discards_the_save_destination() {
        let mixer = MixerState::new(std::sync::mpsc::channel().0);
        *mixer.file.borrow_mut() = Some(PathBuf::from("unused.mixer"));
        mixer.dirty.set(true);
        mixer.state.borrow_mut().names[0] = "Session only".into();
        mixer.attach(None);
        assert!(mixer.file.borrow().is_none());
        assert_eq!(mixer.state.borrow().names[0], "Session only");
    }

    #[test]
    fn linking_away_the_last_solo_restores_other_main_inputs() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mixer = MixerState::new(tx);
        mixer.state.borrow_mut().solo[3] = true;
        mixer.state.borrow_mut().strips[MAIN][0] = Strip { level: -6.0, pan: -64.0, muted: false };
        mixer.set_link(1, true);
        assert!(rx.try_iter().any(|cmd| matches!(cmd,
            Cmd::Set(Ctl::Send { mix: 0, input: 0, right: false }, Value::Real(db)) if db == -6.0)));
        assert!(!mixer.state.borrow().solo.iter().any(|&v| v));
    }

    #[test]
    fn reverb_send_follows_main_pan() {
        let mut s = state();
        s.strips[MAIN][10] = Strip { level: 0.0, pan: -64.0, muted: false };
        s.strips[REVERB][10] = Strip { level: -10.0, pan: 0.0, muted: false };
        // Hard left in Main means the reverb send is hard left too.
        assert_eq!(s.compile(REVERB, 10), (-10.0, FLOOR_DB));
        // Main mute or solo don't touch the reverb send; the reverb return has no send.
        s.strips[MAIN][10].muted = true;
        assert_eq!(s.compile(REVERB, 10), (-10.0, FLOOR_DB));
        assert_eq!(s.compile(REVERB, 16), (FLOOR_DB, FLOOR_DB));
    }

    #[test]
    fn mute_and_solo_silence_without_losing_level() {
        let mut s = state();
        s.strips[MAIN][10] = Strip { level: 0.0, pan: -64.0, muted: false };
        s.strips[MAIN][2] = Strip { level: 0.0, pan: -64.0, muted: false };
        assert_eq!(s.compile(MAIN, 10).0, 0.0);
        // Soloing input 2 silences input 10 in Main only.
        s.solo[2] = true;
        assert_eq!(s.compile(MAIN, 10), (FLOOR_DB, FLOOR_DB));
        assert_eq!(s.compile(MAIN, 2).0, 0.0);
        s.strips[1][10] = Strip { level: -6.0, pan: -64.0, muted: false };
        assert_eq!(s.compile(1, 10).0, -6.0);
        // Mute silences but keeps the level for unmute.
        s.strips[1][10].muted = true;
        assert_eq!(s.compile(1, 10), (FLOOR_DB, FLOOR_DB));
        assert_eq!(s.strips[1][10].level, -6.0);
    }
}
