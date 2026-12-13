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
use std::rc::Rc;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::glib;
use idmix_core::controls::{self, Ctl, FLOOR_DB, MIXER_INPUTS, MIXER_PAIRS, MIX_NAMES, Value};
use idmix_core::session::Cmd;

/// Monitor mixes with faders: Main, Mix A, Mix B.
const MIXES: usize = 3;
/// The reverb send bus. Its sends follow the Main mix pan (the docs: "the send is post-pan").
const REVERB: usize = 3;
/// Inputs that can feed the reverb (everything except the reverb return itself).
const REVERB_INPUTS: usize = 16;
const INPUTS: usize = MIXER_INPUTS as usize;
const PAIRS: usize = INPUTS / 2;
/// Solo exists in the Main mix only.
const MAIN: usize = 0;
/// Fader range from the iD2 documentation.
const FADER_MAX: f64 = 6.0;
/// How long a written value counts as ours when it comes back from the device.
const ECHO_WINDOW: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, PartialEq)]
struct Strip {
    level: f64,
    pan: f64,
    muted: bool,
}

const OFF: Strip = Strip { level: FLOOR_DB, pan: 0.0, muted: false };

/// One channel strip: name, optional link/pan/mute/solo, a tapered fader with its meter, the value.
struct StripW {
    root: gtk::Box,
    name: gtk::Label,
    sub: gtk::Label,
    badge: gtk::Label,
    link: Option<gtk::ToggleButton>,
    pan: Option<gtk::Scale>,
    mute: Option<gtk::ToggleButton>,
    solo: Option<gtk::ToggleButton>,
    fader: gtk::Scale,
    value: gtk::Label,
    reverb: Option<(gtk::Adjustment, gtk::Box)>,
    input: usize,
}

/// A pair in one mix: one stereo strip, or two mono strips when unlinked.
struct PairW {
    stereo: StripW,
    members: [StripW; 2],
}

#[derive(Clone)]
struct State {
    /// Main, Mix A, Mix B and the reverb send bus.
    strips: [[Strip; INPUTS]; MIXES + 1],
    /// Main-mix solo per input.
    solo: [bool; INPUTS],
    linked: [bool; PAIRS],
    /// Custom pair names; empty = default.
    names: [String; PAIRS],
    mono_names: idmix_core::state::ChannelNames,
    loopback_virtual: i32,
}

type LinkChanged = Box<dyn Fn(usize, bool)>;

pub struct Mixer {
    tx: Sender<Cmd>,
    state: RefCell<State>,
    /// Last coefficient read from the device, per send / master channel.
    coeffs: RefCell<HashMap<Ctl, f64>>,
    /// Values written in the last couple of seconds; their late echoes are not outside changes.
    recent: RefCell<HashMap<Ctl, Vec<(Instant, f64)>>>,
    /// Strips per fader mix, and the reverb-send strips.
    pairs: RefCell<Vec<Vec<PairW>>>,
    reverb_rows: RefCell<Vec<PairW>>,
    masters: RefCell<Vec<(usize, gtk::Scale)>>,
    /// Set while widgets are updated from state, so their signals don't write.
    updating: Cell<bool>,
    /// Active optical channels; Dig pairs beyond them carry nothing and are hidden.
    optical: Cell<u8>,
    dsp_available: Cell<bool>,
    talkback: Cell<Option<usize>>,
    loopback: Cell<Option<usize>>,
    /// Where the state is saved; None until a device is connected and its state adopted.
    file: RefCell<Option<PathBuf>>,
    dirty: Cell<bool>,
    link_changed: RefCell<Option<LinkChanged>>,
    mix_buttons: RefCell<Vec<gtk::ToggleButton>>,
}

/// A vertical console fader over `taper` positions.
fn fader(max: f64) -> gtk::Scale {
    let s = crate::slider(0.0, 100.0, 0.5);
    s.set_orientation(gtk::Orientation::Vertical);
    s.set_inverted(true);
    s.add_css_class("fader");
    s.add_css_class("small");
    s.set_size_request(-1, 96);
    s.set_vexpand(true);
    crate::taper::marks(&s, max);
    crate::widgets::fader_reset(&s, crate::taper::pos(0.0, max));
    s.set_tooltip_text(Some("Alt+double-click: reset to 0 dB on release · Alt-drag never changes the level"));
    crate::wheel::attach(&s, crate::wheel::Kind::Mix, FLOOR_DB, max,
        move |p| crate::taper::db(p, max), move |db| crate::taper::pos(db, max));
    s
}

fn pan_text(v: f64) -> String {
    match v.round() as i32 {
        0 => "C".into(),
        p if p < 0 => format!("L{}", -p),
        p => format!("R{p}"),
    }
}


fn toggle(label: &str, tooltip: &str, class: &str) -> gtk::ToggleButton {
    let b = gtk::ToggleButton::with_label(label);
    b.set_tooltip_text(Some(tooltip));
    b.add_css_class(class);
    b
}

fn quantise(db: f64) -> f64 {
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

    fn pair_name(&self, q: usize) -> String {
        if self.names[q].is_empty() { MIXER_PAIRS[q].to_owned() } else { self.names[q].clone() }
    }

    fn channel_name(&self, input: usize) -> String {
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
                    if let Some((m, i, s)) = parsed.filter(|(m, i, _)| *m <= REVERB && *i < INPUTS) {
                        self.strips[m][i] = s;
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

impl Mixer {
    pub fn new(tx: Sender<Cmd>) -> Rc<Self> {
        let me = Rc::new(Self {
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
            pairs: RefCell::default(),
            reverb_rows: RefCell::default(),
            masters: RefCell::default(),
            updating: Cell::new(false),
            optical: Cell::new(8),
            dsp_available: Cell::new(true),
            talkback: Cell::new(None),
            loopback: Cell::new(None),
            file: RefCell::default(),
            dirty: Cell::new(false),
            link_changed: RefCell::default(),
            mix_buttons: RefCell::default(),
        });
        // Save at most once a second; fader drags change the state many times per second.
        let weak = Rc::downgrade(&me);
        glib::timeout_add_seconds_local(1, move || match weak.upgrade() {
            Some(m) => {
                m.save_if_dirty();
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
        me
    }

    fn coeff(&self, ctl: Ctl) -> f64 {
        self.coeffs.borrow().get(&ctl).copied().unwrap_or(FLOOR_DB)
    }

    fn send(&self, ctl: Ctl, db: f64) {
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

    /// A coefficient read from the device (initial read, front panel, other software, or our echo).
    /// For the signal map: each pair's name and what it sends into Main, Mix A, Mix B and the
    /// reverb (the loudest of its two channels after pan, mute and solo; `None` when silent).
    pub fn routing(&self) -> Vec<(String, [Option<f64>; MIXES + 1])> {
        let st = self.state.borrow();
        (0..PAIRS)
            .filter(|&q| self.pair_present(q))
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

    pub fn on_value(&self, ctl: Ctl, db: f64) {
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
                    return;
                }
                self.adopt_device(m, i);
                self.refresh_pair(i / 2);
                self.dirty.set(true);
            }
            Ctl::MixMaster(_) => self.refresh_masters(),
            _ => {}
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
        let changed = st.linked[q] != linked;
        st.linked[q] = linked;
        if linked {
            // Off channels decode as centre: give linked pairs their stereo pans.
            for mix in st.strips[..MIXES].iter_mut() {
                mix[2 * q].pan = -64.0;
                mix[2 * q + 1].pan = 64.0;
            }
        }
        drop(st);
        if changed && let Some(changed) = self.link_changed.borrow().as_ref() {
            changed(q, linked);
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
        let Some(dir) = idmix_core::state::config_dir() else { return };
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
        for q in 0..PAIRS {
            self.refresh_pair(q);
        }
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

    fn refresh_pair(&self, q: usize) {
        let pairs = self.pairs.borrow();
        if pairs.is_empty() {
            return;
        }
        self.updating.set(true);
        let st = self.state.borrow();
        let linked = st.linked[q];
        // Pairs 1..=4 are Dig 1–2 … Dig 7–8.
        let present = self.pair_present(q);
        let renamed = !st.names[q].is_empty();
        let show = |w: &StripW, s: Strip, name: String, sub: String, solo: bool| {
            w.name.set_label(&name);
            w.sub.set_label(&sub);
            let contains = |input: usize| if linked { input / 2 == q } else { input == w.input };
            let talkback = self.talkback.get().is_some_and(contains);
            let loopback = self.loopback.get().is_some_and(|pair| w.input / 2 == pair);
            w.badge.set_label(match (talkback, loopback) {
                (true, true) => "Talkback · Loopback",
                (true, false) => "Talkback",
                (false, true) => "Loopback",
                _ => "",
            });
            w.fader.set_value(crate::taper::pos(s.level, FADER_MAX));
            w.value.set_label(&crate::taper::text(s.level, 1));
            if let Some((a, control)) = &w.reverb {
                control.set_sensitive(self.dsp_available.get());
                control.set_tooltip_text(Some("Comfort Reverb is unavailable above 96 kHz"));
                a.set_value(crate::taper::pos(st.strips[REVERB][w.input].level, FADER_MAX));
            }
            if let Some(l) = &w.link {
                l.set_active(linked);
            }
            if let Some(p) = &w.pan {
                p.set_value(s.pan);
            }
            if let Some(m) = &w.mute {
                m.set_active(s.muted);
            }
            if let Some(b) = &w.solo {
                b.set_active(solo);
            }
        };
        let reverb = self.reverb_rows.borrow();
        let boards = pairs.iter().map(|p| &p[q]).enumerate().chain(reverb.get(q).map(|p| (REVERB, p)));
        for (mix, w) in boards {
            let (a, b) = (st.strips[mix][2 * q], st.strips[mix][2 * q + 1]);
            let gated = (mix == REVERB || q == PAIRS - 1) && !self.dsp_available.get();
            for strip in std::iter::once(&w.stereo).chain(&w.members) {
                strip.root.set_sensitive(!gated);
                strip.root.set_tooltip_text(gated.then_some("Comfort Reverb is unavailable above 96 kHz"));
            }
            w.stereo.root.set_visible(linked && present);
            let sub = if renamed { MIXER_PAIRS[q].to_owned() } else { "stereo".to_owned() };
            show(&w.stereo, a, st.pair_name(q), sub, st.solo[2 * q]);
            for (side, (m, s)) in w.members.iter().zip([a, b]).enumerate() {
                let input = 2 * q + side;
                m.root.set_visible(!linked && present);
                show(m, s, st.channel_name(input), pan_text(s.pan), st.solo[input]);
            }
        }
        drop(st);
        self.updating.set(false);
    }

    fn pair_present(&self, q: usize) -> bool {
        !(1..=4).contains(&q) || 2 * (q - 1) < usize::from(self.optical.get())
    }

    pub fn map_target(&self, mix: usize, source: Option<usize>) -> gtk::Widget {
        let buttons = self.mix_buttons.borrow();
        buttons[mix].set_active(true);
        let Some(row) = source else { return buttons[mix].clone().upcast() };
        let q = (0..PAIRS).filter(|&q| self.pair_present(q)).nth(row).unwrap();
        let pairs = self.pairs.borrow();
        let reverb = self.reverb_rows.borrow();
        let pair = if mix == REVERB { &reverb[q] } else { &pairs[mix][q] };
        let strip = if self.linked(q) { &pair.stereo } else { &pair.members[0] };
        strip.root.clone().upcast()
    }

    pub fn set_optical(&self, n: u8) {
        if self.optical.replace(n) != n {
            self.refresh_all();
        }
    }

    fn refresh_all(&self) {
        for q in 0..PAIRS {
            self.refresh_pair(q);
        }
    }

    fn refresh_masters(&self) {
        self.updating.set(true);
        for (mix, s) in self.masters.borrow().iter() {
            s.set_value(crate::taper::pos(self.coeff(Ctl::MixMaster(2 * (*mix as u8))), 0.0));
        }
        self.updating.set(false);
    }

    pub fn linked(&self, q: usize) -> bool {
        self.state.borrow().linked[q]
    }

    pub fn on_link_changed(&self, changed: impl Fn(usize, bool) + 'static) {
        *self.link_changed.borrow_mut() = Some(Box::new(changed));
    }

    fn set_link(&self, q: usize, on: bool) {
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
        self.refresh_pair(q);
        if let Some(changed) = self.link_changed.borrow().as_ref() {
            changed(q, on);
        }
    }

    fn edit(&self, mix: usize, input: usize, f: impl Fn(&mut Strip)) {
        if self.updating.get() {
            return;
        }
        f(&mut self.state.borrow_mut().strips[mix][input]);
        self.write_input(mix, input);
        if mix == MAIN && input < REVERB_INPUTS {
            // Post-pan reverb send: it follows the Main pan.
            self.write_input(REVERB, input);
        }
        self.dirty.set(true);
    }

    /// Solo changes which Main inputs are audible, so every Main input is rewritten.
    fn set_solo(&self, inputs: &[usize], on: bool) {
        if self.updating.get() {
            return;
        }
        for &i in inputs {
            self.state.borrow_mut().solo[i] = on;
        }
        for i in 0..INPUTS {
            self.write_input(MAIN, i);
        }
        self.dirty.set(true);
        self.refresh_all();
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

    pub fn set_dsp_available(&self, available: bool) {
        self.dsp_available.set(available);
        self.refresh_all();
    }

    pub fn set_marker(&self, ctl: Ctl, value: i32) {
        match ctl {
            Ctl::TalkbackSource => self.talkback.set(usize::try_from(value).ok().filter(|&i| i < 10)),
            Ctl::Route(6) => {
                self.loopback.set(match value { 12 => Some(5), 14 => Some(6), 16 => Some(7), _ => None });
                if matches!(value, 12 | 14 | 16) { self.remember_loopback_virtual(value); }
            }
            _ => return,
        }
        self.refresh_all();
    }

    pub fn channel_name(&self, input: usize) -> String {
        self.state.borrow().channel_name(input)
    }

    fn rename(&self, q: usize, mono: Option<usize>, name: &str) {
        let name = name.trim().replace(['\n', '\r'], " ");
        let mut state = self.state.borrow_mut();
        if let Some(input) = mono {
            state.mono_names.0[input] = name;
        } else {
            state.names[q] = name;
        }
        drop(state);
        self.dirty.set(true);
        self.refresh_pair(q);
    }

    /// Names are shared across mixes; mono labels remain independent of the stereo name.
    fn renamable(self: &Rc<Self>, q: usize, mono: Option<usize>, name: &gtk::Label) {
        let entry = gtk::Entry::builder().placeholder_text(MIXER_PAIRS[q]).build();
        let pop = gtk::Popover::builder().child(&entry).build();
        pop.set_parent(name);
        let (me, p) = (self.clone(), pop.clone());
        entry.connect_activate(move |e| {
            me.rename(q, mono, &e.text());
            p.popdown();
        });
        let click = gtk::GestureClick::new();
        let (me, e) = (self.clone(), entry.clone());
        click.connect_pressed(move |_, n, _, _| {
            if n == 2 {
                let state = me.state.borrow();
                e.set_text(if let Some(input) = mono { &state.mono_names.0[input] } else { &state.names[q] });
                pop.popup();
            }
        });
        name.add_controller(click);
        name.set_tooltip_text(Some("Double-click to rename"));
    }

    /// One strip. `inputs` are the channels it drives (both for a stereo strip); `pan` only for
    /// mono strips; mute/solo only in fader mixes (solo only in Main); `link` on the stereo
    /// strip and the left member.
    #[allow(clippy::too_many_arguments)]
    fn strip(
        self: &Rc<Self>,
        mix: usize,
        q: usize,
        inputs: &'static [usize],
        meter: gtk::DrawingArea,
        extras: &dyn Fn(&'static [usize], &gtk::Box) -> gtk::Box,
        with_pan: bool,
        with_link: bool,
    ) -> StripW {
        let container = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        container.set_hexpand(false);
        let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2).width_request(92).hexpand(true).css_classes(["strip"]).build();
        // Only the strip is capped; inline Pre/FX panels keep their own widths.
        container.append(&adw::Clamp::builder().maximum_size(150).tightening_threshold(150).width_request(92).hexpand(false).child(&root).build());
        let name = gtk::Label::builder().css_classes(["name"]).ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(12).build();
        let sub = gtk::Label::builder().css_classes(["sub"]).ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(13).build();
        self.renamable(q, (inputs.len() == 1).then_some(inputs[0]), &name);
        root.append(&name);
        root.append(&sub);
        let badge = gtk::Label::builder().css_classes(["sub"]).height_request(16).build();
        badge.set_tooltip_text(Some("Assigned Talkback input or active Virtual Thru loopback source"));
        root.append(&badge);
        root.append(&extras(inputs, &container));
        let link = with_link.then(|| toggle("Stereo", "Stereo pair (applies to every mix)", "chip"));
        if let Some(l) = &link {
            l.set_halign(gtk::Align::Center);
            root.append(l);
            let me = self.clone();
            l.connect_toggled(move |b| {
                if !me.updating.get() {
                    me.set_link(q, b.is_active());
                }
            });
        }
        // Every strip has a pan row so all strips line up; stereo strips keep it as an empty slot.
        let slot = crate::strip_controls::pan();
        slot.set_halign(gtk::Align::Center);
        let pan_view = crate::strip_controls::pan_view(&slot);
        root.append(&pan_view);
        if !with_pan {
            pan_view.set_opacity(0.0);
            slot.set_can_target(false);
            slot.set_can_focus(false);
        }
        let pan = with_pan.then_some(slot);
        if let Some(p) = &pan {
            let (me, input, s) = (self.clone(), inputs[0], sub.clone());
            p.connect_value_changed(move |p| {
                let v = p.value().round();
                s.set_label(&pan_text(v));
                me.edit(mix, input, |st| st.pan = v);
            });
        }
        let ms = gtk::Box::builder().spacing(6).halign(gtk::Align::Center).css_classes(["ms"]).build();
        let mute = (mix != REVERB).then(|| toggle("M", "Mute", "mute"));
        let solo = (mix == MAIN).then(|| toggle("S", "Solo in the Main mix", "solo"));
        if let Some(m) = &mute {
            ms.append(m);
            let me = self.clone();
            m.connect_toggled(move |b| {
                let on = b.is_active();
                for &i in inputs {
                    me.edit(mix, i, |st| st.muted = on);
                }
            });
        }
        if let Some(b) = &solo {
            ms.append(b);
            let me = self.clone();
            b.connect_toggled(move |b| me.set_solo(inputs, b.is_active()));
        }
        ms.set_height_request(24);
        root.append(&ms);
        // Every strip's fader sits at the same baseline (the master has no link or M/S rows).
        let row = gtk::Box::builder().spacing(4).halign(gtk::Align::Center).vexpand(true).build();
        let f = fader(FADER_MAX);
        meter.set_content_height(96);
        meter.set_valign(gtk::Align::Fill);
        row.append(&f);
        row.append(&meter);
        root.append(&row);
        let value = gtk::Label::builder().css_classes(["value"]).build();
        root.append(&value);
        let (me, v) = (self.clone(), value.clone());
        f.connect_value_changed(move |f| {
            if me.updating.get() {
                return;
            }
            let db = quantise(crate::taper::db(f.value(), FADER_MAX));
            v.set_label(&crate::taper::text(db, 1));
            // A stereo strip is hard left / hard right at one level.
            match inputs {
                [l, r] if mix != REVERB => {
                    me.edit(mix, *l, |st| (st.level, st.pan) = (db, -64.0));
                    me.edit(mix, *r, |st| (st.level, st.pan) = (db, 64.0));
                }
                _ => {
                    for &i in inputs {
                        me.edit(mix, i, |st| st.level = db);
                    }
                }
            }
            me.refresh_pair(q);
        });
        let reverb = (mix != REVERB && inputs[0] < REVERB_INPUTS).then(|| {
            let adj = gtk::Adjustment::new(0.0, 0.0, 100.0, 0.5, 5.0, 0.0);
            let control = crate::strip_controls::reverb(&adj);
            control.set_sensitive(self.dsp_available.get());
            root.append(&control);
            let me = self.clone();
            adj.connect_value_changed(move |a| {
                if me.updating.get() {
                    return;
                }
                let db = quantise(crate::taper::db(a.value(), FADER_MAX));
                for &i in inputs {
                    me.edit(REVERB, i, |st| st.level = db);
                }
                me.refresh_pair(q);
            });
            (adj, control)
        });
        if mix != REVERB && reverb.is_none() {
            root.append(&gtk::Box::builder().height_request(28).build());
        }
        StripW { root: container, name, sub, badge, link, pan, mute, solo, fader: f, value, reverb, input: inputs[0] }
    }

    /// A pair's strips in one mix, appended to `board`.
    fn pair(self: &Rc<Self>, mix: usize, q: usize, board: &gtk::Box, meter: &dyn Fn(usize, usize) -> gtk::DrawingArea, extras: &dyn Fn(&'static [usize], &gtk::Box) -> gtk::Box) -> PairW {
        // `inputs` slices must live as long as the closures; pairs are fixed, so leak-free statics.
        static BOTH: [[usize; 2]; PAIRS] = {
            let mut a = [[0; 2]; PAIRS];
            let mut q = 0;
            while q < PAIRS {
                a[q] = [2 * q, 2 * q + 1];
                q += 1;
            }
            a
        };
        static ONE: [usize; INPUTS] = {
            let mut a = [0; INPUTS];
            let mut i = 0;
            while i < INPUTS {
                a[i] = i;
                i += 1;
            }
            a
        };
        let fader_mix = mix != REVERB;
        let stereo = self.strip(mix, q, &BOTH[q], meter(2 * q, 2 * q + 1), extras, false, fader_mix);
        board.append(&stereo.root);
        let members = [0, 1].map(|side| {
            let i = 2 * q + side;
            let w = self.strip(mix, q, std::slice::from_ref(&ONE[i]), meter(i, i), extras, fader_mix, fader_mix);
            board.append(&w.root);
            w
        });
        PairW { stereo, members }
    }

    /// The master strip of Mix A or B. Main has none: its level isn't adjustable on the iD2, and
    /// the Monitor row already meters the Main outputs.
    fn master(self: &Rc<Self>, mix: usize, board: &gtk::Box, mix_meter: &dyn Fn(usize, usize) -> gtk::DrawingArea) {
        let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2).hexpand(true).css_classes(["strip", "master"]).build();
        root.append(&gtk::Label::builder().label(["Main", "Mix A", "Mix B"][mix]).css_classes(["name"]).build());
        root.append(&gtk::Label::builder().label("master").css_classes(["sub"]).build());
        // Match the input strips' tool, link, pan and M/S rows.
        root.append(&gtk::Box::builder().height_request(96).build());
        let row = gtk::Box::builder().spacing(4).halign(gtk::Align::Center).vexpand(true).build();
        let f = fader(0.0);
        row.append(&f);
        for side in 0..2 {
            let m = mix_meter(2 * mix + side, 2 * mix + side);
            m.set_content_height(96);
            row.append(&m);
        }
        root.append(&row);
        let value = gtk::Label::builder().css_classes(["value"]).build();
        root.append(&value);
        let me = self.clone();
        f.connect_value_changed(move |f| {
            let db = quantise(crate::taper::db(f.value(), 0.0));
            value.set_label(&crate::taper::text(db, 1));
            if !me.updating.get() {
                me.send(Ctl::MixMaster(2 * mix as u8), db);
                me.send(Ctl::MixMaster(2 * mix as u8 + 1), db);
            }
        });
        self.masters.borrow_mut().push((mix, f));
        root.append(&gtk::Box::builder().height_request(28).build());
        board.append(&adw::Clamp::builder().maximum_size(150).tightening_threshold(150).width_request(92).hexpand(false).child(&root).build());
    }

    /// Only the selected mix occupies the Console's inputs row.
    pub fn page(
        self: &Rc<Self>,
        wheel_host: &gtk::Box,
        meter: &dyn Fn(usize, usize) -> gtk::DrawingArea,
        mix_meter: &dyn Fn(usize, usize) -> gtk::DrawingArea,
        extras: &dyn Fn(&'static [usize], &gtk::Box) -> gtk::Box,
    ) -> (gtk::Box, gtk::Box, gtk::Box) {
        let stack = gtk::Stack::builder().hhomogeneous(false).vhomogeneous(false).hexpand(true).build();
        let selector = gtk::Box::builder().css_classes(["linked", "mix-selector"]).build();
        let reverb_settings = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).build();
        let mut all_pairs = Vec::new();
        let mut group: Option<gtk::ToggleButton> = None;
        for m in 0..=REVERB {
            let name = if m == REVERB { "Reverb sends" } else { MIX_NAMES[m] };
            let section = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).build();
            let board = gtk::Box::builder().hexpand(true).css_classes(["board", ["board-main", "board-a", "board-b", "board-reverb"][m]]).build();
            let n = if m == REVERB { REVERB_INPUTS / 2 } else { PAIRS };
            let pairs: Vec<PairW> = (0..n).map(|q| self.pair(m, q, &board, meter, extras)).collect();
            if m == REVERB {
                *self.reverb_rows.borrow_mut() = pairs;
            } else {
                if m != MAIN {
                    self.master(m, &board, mix_meter);
                }
                all_pairs.push(pairs);
            }
            // Keep the overflow scrollbar exposed, with its own space below the strips.
            let scroll = gtk::ScrolledWindow::builder().child(&board).overlay_scrolling(false).vscrollbar_policy(gtk::PolicyType::Never).hexpand(true).vexpand(true).height_request(288).propagate_natural_height(false).build();
            // Size strips from the viewport, never from space left over after an inline panel.
            let weak_board = board.downgrade();
            scroll.add_tick_callback(move |scroll, _| {
                let Some(board) = weak_board.upgrade() else { return gtk::glib::ControlFlow::Break };
                let mut count = 0;
                let mut child = board.first_child();
                while let Some(container) = child {
                    child = container.next_sibling();
                    if container.is_visible() { count += 1; }
                }
                let width = (scroll.width() / count.max(1)).clamp(92, 150);
                let mut child = board.first_child();
                while let Some(container) = child {
                    child = container.next_sibling();
                    if !container.is_visible() { continue; }
                    let strip = if container.is::<adw::Clamp>() { Some(container) } else { container.first_child() };
                    if let Some(strip) = strip
                        && strip.width_request() != width
                    {
                        strip.set_width_request(width);
                    }
                }
                gtk::glib::ControlFlow::Continue
            });
            crate::strip_controls::horizontal_scroll(&board, &scroll);
            crate::strip_controls::horizontal_scroll(wheel_host, &scroll);
            section.append(&scroll);
            if m == REVERB {
                section.append(&reverb_settings);
            }
            stack.add_named(&section, Some(&m.to_string()));
            let label = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            label.append(&gtk::Box::builder().css_classes([["line-main", "line-a", "line-b", "line-reverb"][m], "swatch"]).valign(gtk::Align::Center).build());
            label.append(&gtk::Label::new(Some(name)));
            let b = gtk::ToggleButton::builder().child(&label).tooltip_text(name).build();
            b.set_group(group.as_ref());
            group.get_or_insert_with(|| b.clone());
            let st = stack.clone();
            b.connect_toggled(move |b| {
                if b.is_active() {
                    st.set_visible_child_name(&m.to_string());
                }
            });
            selector.append(&b);
            self.mix_buttons.borrow_mut().push(b);
        }
        if let Some(b) = &group { b.set_active(true); }
        let body = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        body.set_vexpand(true);
        body.append(&stack);
        *self.pairs.borrow_mut() = all_pairs;
        self.refresh_all();
        self.refresh_masters();
        (body, reverb_settings, selector)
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
    fn unsynced_or_demo_connection_discards_the_save_destination() {
        let mixer = Mixer {
            tx: std::sync::mpsc::channel().0,
            state: RefCell::new(state()), coeffs: RefCell::default(), recent: RefCell::default(),
            pairs: RefCell::default(), reverb_rows: RefCell::default(), masters: RefCell::default(),
            updating: Cell::new(false), optical: Cell::new(8),
            dsp_available: Cell::new(true), talkback: Cell::new(None), loopback: Cell::new(None),
            file: RefCell::new(Some(PathBuf::from("unused.mixer"))),
            dirty: Cell::new(true), link_changed: RefCell::default(), mix_buttons: RefCell::default(),
        };
        mixer.state.borrow_mut().names[0] = "Session only".into();
        mixer.attach(None);
        assert!(mixer.file.borrow().is_none());
        assert_eq!(mixer.state.borrow().names[0], "Session only");
    }

    #[test]
    fn linking_away_the_last_solo_restores_other_main_inputs() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mixer = Mixer {
            tx, state: RefCell::new(state()), coeffs: RefCell::default(), recent: RefCell::default(),
            pairs: RefCell::default(), reverb_rows: RefCell::default(), masters: RefCell::default(),
            updating: Cell::new(false), optical: Cell::new(8), file: RefCell::default(),
            dsp_available: Cell::new(true), talkback: Cell::new(None), loopback: Cell::new(None),
            dirty: Cell::new(false), link_changed: RefCell::default(), mix_buttons: RefCell::default(),
        };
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
