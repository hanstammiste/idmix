//! Four-band input EQ, polarity and variable phase. Device records join the connect-time
//! sync choice; enable flags and polarity remain host-side.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::fmt::Write as _;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use crate::controls::MIC_INPUTS;
use crate::dsp::{self, Band, FilterType, USER_BAND_DEFAULTS};
use crate::session::{Cmd, SyncChoice};

const INPUTS: usize = crate::controls::INPUTS as usize;
const MIC: usize = MIC_INPUTS as usize;
const FIRST_SLOT: u8 = 4;
const GAIN_DB: f64 = 12.0;

const SAVE_DELAY: Duration = Duration::from_millis(300);

#[derive(Default)]
struct PendingSave {
    deadline: Option<Instant>,
}

impl PendingSave {
    fn mark(&mut self, now: Instant) {
        // Keep the first deadline so a continuous drag still reaches disk regularly.
        self.deadline.get_or_insert(now + SAVE_DELAY);
    }

    fn due(&self, now: Instant) -> bool {
        self.deadline.is_some_and(|deadline| now >= deadline)
    }
}

pub struct EqState {
    tx: Sender<Cmd>,
    pub bands: RefCell<[[Band; 4]; INPUTS]>,
    pub enabled: [[Cell<bool>; 4]; INPUTS],
    pub on: [Cell<bool>; INPUTS],
    file: RefCell<Option<PathBuf>>,
    pending_save: RefCell<PendingSave>,
    pub phase: [Cell<(f64, bool)>; INPUTS],
    pub phase_on: [Cell<bool>; INPUTS],
    pub polarity: [Cell<bool>; INPUTS],
    linked: [Cell<bool>; INPUTS / 2],
    device_bands: RefCell<[[Option<Band>; 4]; INPUTS]>,
    device_phase: [Cell<Option<Band>>; MIC],
    has_saved: Cell<bool>,
    resolved: Cell<bool>,
    pub writable: Cell<bool>,
}

pub fn round_q(q: f64) -> f64 { (q.clamp(0.5, 12.0) * 20.0).round() / 20.0 }
pub fn has_gain(kind: FilterType) -> bool {
    matches!(kind, FilterType::LowShelf2 | FilterType::HighShelf2 | FilterType::Parametric)
}

pub fn parse_value(text: &str) -> Option<f64> {
    let text = text.trim();
    let (number, scale) = match text.strip_suffix('k').or_else(|| text.strip_suffix('K')) {
        Some(v) => (v.trim(), 1000.0),
        None => (text, 1.0),
    };
    let value = number.parse::<f64>().ok()? * scale;
    value.is_finite().then_some(value)
}

impl EqState {
    pub fn new(tx: Sender<Cmd>) -> Self {
        Self {
            tx, bands: RefCell::new([USER_BAND_DEFAULTS; INPUTS]),
            enabled: std::array::from_fn(|_| std::array::from_fn(|_| Cell::new(true))),
            on: Default::default(), file: RefCell::default(), pending_save: RefCell::default(),
            phase: std::array::from_fn(|_| Cell::new((90.0, true))),
            phase_on: Default::default(), polarity: Default::default(), linked: Default::default(),
            device_bands: RefCell::new([[None; 4]; INPUTS]),
            device_phase: Default::default(), has_saved: Cell::new(false), resolved: Cell::new(false),
            writable: Cell::new(true),
        }
    }

    pub fn set_on(&self, input: usize, on: bool) {
        self.on[input].set(on);
        if let Some(other) = self.mirror(input) {
            self.copy_processing(input, other);
            for n in 0..4 { self.upload(other, n); }
        }
        for n in 0..4 { self.upload(input, n); }
        self.save();
    }

    pub fn phase_changed(&self, input: usize) {
        self.upload_phase(input);
        self.save();
    }

    pub fn set_writable(&self, writable: bool) { self.writable.set(writable); }

    pub fn upload(&self, input: usize, band: usize) {
        let b = self.bands.borrow()[input][band];
        let _ = self.tx.send(Cmd::EqBand {
            input: input as u8, slot: FIRST_SLOT + band as u8, band: b,
            bypass: !self.on[input].get() || !self.enabled[input][band].get(),
        });
    }

    pub fn set_link(&self, pair: usize, on: bool) {
        if pair == 0 { return; }
        self.linked[pair].set(on);
        if on && self.writable.get() {
            self.copy_processing(2 * pair, 2 * pair + 1);
            for band in 0..4 { self.upload(2 * pair + 1, band); }
            self.save();
        }
    }

    pub fn copy_processing(&self, from: usize, to: usize) {
        let bands = self.bands.borrow()[from];
        self.bands.borrow_mut()[to] = bands;
        for band in 0..4 {
            self.enabled[to][band].set(self.enabled[from][band].get());
        }
        self.on[to].set(self.on[from].get());
    }

    pub fn mirror(&self, input: usize) -> Option<usize> {
        (input >= MIC && self.linked[input / 2].get()).then_some(input ^ 1)
    }

    pub fn changed(&self, input: usize, band: usize) {
        if let Some(other) = self.mirror(input) {
            self.copy_processing(input, other);
            self.upload(other, band);
        }
        self.upload(input, band);
        self.save();
    }

    pub fn set_value(&self, input: usize, band: usize, field: usize, value: f64) {
        {
            let mut bands = self.bands.borrow_mut();
            let b = &mut bands[input][band];
            match field {
                0 => b.freq = value.clamp(20.0, 20000.0).round(),
                1 if has_gain(b.kind) => b.gain_db = (value.clamp(-GAIN_DB, GAIN_DB) * 10.0).round() / 10.0,
                2 => b.q = round_q(value),
                _ => return,
            }
        }
        self.changed(input, band);
    }

    pub fn reset(&self, input: usize, band: usize) {
        self.bands.borrow_mut()[input][band] = USER_BAND_DEFAULTS[band];
        self.enabled[input][band].set(true);
        self.changed(input, band);
    }

    pub fn phase_kind(&self, input: usize) -> FilterType {
        match (self.phase_on[input].get(), self.phase[input].get().1) {
            (false, _) => FilterType::Bypass,
            (true, false) => FilterType::AllPass1,
            (true, true) => FilterType::AllPass2,
        }
    }

    pub fn upload_phase(&self, input: usize) {
        let _ = self.tx.send(Cmd::Apf {
            input: input as u8, kind: self.phase_kind(input), phase: self.phase[input].get().0,
            polarity: self.polarity[input].get(),
        });
    }

    pub fn coeffs(&self, input: usize, sample_rate: f64) -> [[f64; 6]; 4] {
        let bands = self.bands.borrow()[input];
        std::array::from_fn(|n| {
            let mut b = bands[n];
            if !self.enabled[input][n].get() { b.kind = FilterType::Bypass; }
            dsp::svf(&b, sample_rate)
        })
    }

    pub fn detach(&self) {
        self.flush();
        self.file.borrow_mut().take();
        self.pending_save.borrow_mut().deadline = None;
    }

    pub fn load_demo(&self) {
        self.detach();
        self.load_text("");
        self.has_saved.set(false);
        self.resolved.set(false);
        *self.device_bands.borrow_mut() = [[None; 4]; INPUTS];
        for phase in &self.device_phase { phase.set(None); }
    }

    /// Loads the saved comparison copy without uploading anything.
    pub fn attach(&self, serial: &str) {
        self.detach();
        self.load_text("");
        self.has_saved.set(false);
        self.resolved.set(false);
        *self.device_bands.borrow_mut() = [[None; 4]; INPUTS];
        for phase in &self.device_phase { phase.set(None); }
        let Some(dir) = crate::state::config_dir() else { return };
        let name: String = serial.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
        let path = dir.join(format!("{name}.eq"));
        if let Ok(saved) = std::fs::read_to_string(&path) {
            self.load_text(&saved);
            self.has_saved.set(true);
        }
        *self.file.borrow_mut() = Some(path);
    }

    pub fn restore_link(&self, pair: usize, on: bool) {
        self.linked[pair].set(on);
    }

    /// Updates the adopted model after the initial sync; before then only stages the record.
    pub fn receive(&self, input: u8, slot: u8, band: Band) -> bool {
        let i = usize::from(input);
        match slot {
            4..=7 => self.device_bands.borrow_mut()[i][usize::from(slot - 4)] = Some(band),
            1 if i < MIC => self.device_phase[i].set(Some(band)),
            _ => return false,
        }
        if self.resolved.get() {
            self.adopt_device();
            self.save();
            return true;
        }
        false
    }

    fn device_band(&self, input: usize, n: usize) -> Option<Band> {
        let mut band = self.device_bands.borrow()[input][n]?;
        // Older idmix versions recorded disabled bands as type 11, losing only their shape.
        if band.kind == FilterType::Bypass {
            if band.freq <= 0.0 || band.freq >= 22050.0 || band.q <= 0.0 { return None; }
            band.kind = self.bands.borrow()[input][n].kind;
        }
        Some(band)
    }

    pub fn differences(&self) -> Vec<String> {
        if !self.has_saved.get() { return Vec::new(); }
        let mut out = Vec::new();
        let show = |b: Band| format!("{:?}, {:.0} Hz {:+.2} dB, Q {:.3}", b.kind, b.freq, b.gain_db, b.q);
        for i in 0..INPUTS {
            for n in 0..4 {
                let saved = self.bands.borrow()[i][n];
                if let Some(device) = self.device_band(i, n)
                    && (device.kind.id() != saved.kind.id()
                        || device.freq as u16 != saved.freq as u16
                        || (device.gain_db - saved.gain_db).abs() > 1.0 / 128.0
                        || (device.q - saved.q).abs() > 1.0 / 128.0)
                {
                    out.push(format!("{} EQ band {}: {} vs saved {}", crate::controls::input_name(i as u8), n + 1, show(device), show(saved)));
                }
            }
            if i < MIC && let Some(device) = self.device_phase[i].get() {
                let saved_kind = self.phase_kind(i);
                let saved = dsp::apf_record(saved_kind, self.phase[i].get().0);
                if matches!(device.kind, FilterType::Bypass | FilterType::AllPass1 | FilterType::AllPass2)
                    && (device.kind != saved_kind || (device.kind != FilterType::Bypass && dsp::record(&device) != saved))
                {
                    let describe = |kind, phase: f64| match kind {
                        FilterType::Bypass => "off".to_owned(),
                        FilterType::AllPass1 => format!("on, first order, {phase:.0}°"),
                        _ => format!("on, second order, {phase:.0}°"),
                    };
                    out.push(format!("Input {} phase: {} vs saved {}", i + 1,
                        describe(device.kind, dsp::apf_phase(&device).unwrap_or(self.phase[i].get().0)),
                        describe(saved_kind, self.phase[i].get().0)));
                }
            }
        }
        out
    }

    fn adopt_device(&self) {
        for i in 0..INPUTS {
            for n in 0..4 {
                if let Some(band) = self.device_band(i, n) {
                    self.bands.borrow_mut()[i][n] = band;
                }
            }
            if i < MIC && let Some(band) = self.device_phase[i].get() {
                match band.kind {
                    FilterType::Bypass => self.phase_on[i].set(false),
                    FilterType::AllPass1 | FilterType::AllPass2 => {
                        let knob = self.phase[i].get().0;
                        let phase = if dsp::record(&band) == dsp::apf_record(band.kind, knob) {
                            knob
                        } else {
                            dsp::apf_phase(&band).unwrap_or(knob)
                        };
                        self.phase_on[i].set(true);
                        self.phase[i].set((phase, band.kind == FilterType::AllPass2));
                    }
                    _ => {}
                }
            }
        }
        *self.device_bands.borrow_mut() = [[None; 4]; INPUTS];
        for phase in &self.device_phase { phase.set(None); }
    }

    pub fn sync(&self, choice: SyncChoice) {
        match choice {
            SyncChoice::ToDevice => {
                *self.device_bands.borrow_mut() = [[None; 4]; INPUTS];
                for phase in &self.device_phase { phase.set(None); }
                for input in 0..INPUTS {
                    for band in 0..4 { self.upload(input, band); }
                    if input < MIC { self.upload_phase(input); }
                }
            }
            SyncChoice::FromDevice | SyncChoice::Skip => self.adopt_device(),
        }
        if choice == SyncChoice::Skip { self.file.borrow_mut().take(); }
        self.resolved.set(true);
        self.save();
    }

    pub fn load_text(&self, saved: &str) {
        // Missing bandon lines in old files mean enabled, including when switching devices.
        *self.bands.borrow_mut() = [USER_BAND_DEFAULTS; INPUTS];
        for i in 0..INPUTS {
            for enabled in &self.enabled[i] { enabled.set(true); }
            self.on[i].set(false);
            self.phase[i].set((90.0, true));
            self.polarity[i].set(false);
            self.phase_on[i].set(false);
        }
        for line in saved.lines() {
            let f: Vec<_> = line.split_whitespace().collect();
            let Some(i) = f.get(1).and_then(|v| v.parse::<usize>().ok()).filter(|i| *i < INPUTS) else { continue };
            match f.first().copied() {
                Some("band") if f.len() == 7 => {
                    let parsed = (|| {
                        let n = f[2].parse::<usize>().ok().filter(|n| *n < 4)?;
                        let id = f[3].parse::<u8>().ok()?;
                        let kind = dsp::parse_record(&[id, 0, 100, 0, 0, 0, 128, 0])?.kind;
                        let (freq, gain, q) = (parse_value(f[4])?, parse_value(f[5])?, parse_value(f[6])?);
                        Some((n, Band { kind, freq: freq.clamp(20.0, 20000.0), gain_db: gain.clamp(-GAIN_DB, GAIN_DB), q: q.clamp(0.5, 12.0) }))
                    })();
                    if let Some((n, band)) = parsed { self.bands.borrow_mut()[i][n] = band; }
                }
                Some("bandon") if f.len() == 4 => {
                    if let Ok(n @ 0..=3) = f[2].parse::<usize>() { self.enabled[i][n].set(f[3] != "0"); }
                }
                Some("phase") if f.len() == 4 => {
                    if let Some(knob) = parse_value(f[3]) { self.phase[i].set((knob.clamp(0.0, 180.0), f[2] == "2")); }
                }
                Some("on") if f.len() == 5 => {
                    self.on[i].set(f[2] == "1");
                    self.polarity[i].set(f[3] == "1");
                    self.phase_on[i].set(f[4] == "1");
                }
                _ => {}
            }
        }
    }

    pub fn save(&self) {
        if self.writable.get() && self.file.borrow().is_some() {
            self.pending_save.borrow_mut().mark(Instant::now());
        }
    }

    pub fn save_if_due(&self) {
        let due = self.pending_save.borrow().due(Instant::now());
        if due { self.flush(); }
    }

    pub fn flush(&self) {
        if !self.writable.get() || self.pending_save.borrow().deadline.is_none() { return; }
        let file = self.file.borrow();
        let Some(path) = file.as_ref() else { return };
        let out = self.to_text();
        let tmp = path.with_extension("eq.tmp");
        let result = std::fs::create_dir_all(path.parent().expect("EQ file has a parent"))
            .and_then(|()| std::fs::write(&tmp, out))
            .and_then(|()| std::fs::rename(&tmp, path));
        match result {
            Ok(()) => self.pending_save.borrow_mut().deadline = None,
            Err(e) => {
                eprintln!("idmix: saving the EQ failed: {e}");
                self.pending_save.borrow_mut().deadline = Some(Instant::now() + SAVE_DELAY);
            }
        }
    }

    pub fn to_text(&self) -> String {
        let mut out = String::new();
        for (i, bands) in self.bands.borrow().iter().enumerate() {
            for (n, b) in bands.iter().enumerate() {
                let _ = writeln!(out, "band {i} {n} {} {} {} {}", b.kind.id(), b.freq, b.gain_db, b.q);
                let _ = writeln!(out, "bandon {i} {n} {}", u8::from(self.enabled[i][n].get()));
            }
            let (knob, second) = self.phase[i].get();
            let _ = writeln!(out, "phase {i} {} {knob}", if second { 2 } else { 1 });
            let _ = writeln!(out, "on {i} {} {} {}", u8::from(self.on[i].get()), u8::from(self.polarity[i].get()), u8::from(self.phase_on[i].get()));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GRAPH_FS: f64 = 48_000.0;

    fn db_at(coeffs: &[[f64; 6]; 4], freq: f64) -> f64 {
        coeffs.iter().map(|c| 20.0 * dsp::magnitude(*c, freq, GRAPH_FS).max(1e-8).log10()).sum()
    }

    fn eq() -> EqState { EqState::new(std::sync::mpsc::channel().0) }

    #[test]
    fn saves_coalesce_without_starving_during_a_continuous_drag() {
        let start = Instant::now();
        let mut pending = PendingSave::default();
        assert!(!pending.due(start));
        pending.mark(start);
        pending.mark(start + Duration::from_millis(200));
        pending.mark(start + Duration::from_millis(299));
        assert!(!pending.due(start + Duration::from_millis(299)));
        assert!(pending.due(start + SAVE_DELAY));
        pending.deadline = None;
        assert!(!pending.due(start + Duration::from_secs(1)));
        pending.mark(start + Duration::from_secs(1));
        assert!(!pending.due(start + Duration::from_millis(1299)));
        assert!(pending.due(start + Duration::from_millis(1300)));
    }

    #[test]
    fn sync_ignores_record_quantisation_but_keeps_real_band_changes() {
        let eq = eq();
        eq.has_saved.set(true);
        for input in 0..INPUTS {
            for (n, band) in USER_BAND_DEFAULTS.iter().enumerate() {
                let mut device = *band;
                if matches!(n, 0 | 3) { device.q = 182.0 / 256.0; }
                eq.receive(input as u8, FIRST_SLOT + n as u8, device);
            }
        }
        assert!(eq.differences().is_empty());

        let saved = USER_BAND_DEFAULTS[0];
        let mut device = Band { gain_db: 1.0 / 128.0, q: saved.q + 1.0 / 128.0, ..saved };
        eq.receive(0, FIRST_SLOT, device);
        assert!(eq.differences().is_empty());
        device.gain_db = 3.0 / 256.0;
        eq.receive(0, FIRST_SLOT, device);
        assert_eq!(eq.differences().len(), 1);
        device = Band { freq: 26.0, ..saved };
        eq.receive(0, FIRST_SLOT, device);
        assert_eq!(eq.differences().len(), 1);
        device = Band { kind: FilterType::HighPass2, ..saved };
        eq.receive(0, FIRST_SLOT, device);
        assert_eq!(eq.differences().len(), 1);
        device = Band { q: saved.q + 3.0 / 256.0, ..saved };
        eq.receive(0, FIRST_SLOT, device);
        assert_eq!(eq.differences().len(), 1);

        eq.bands.borrow_mut()[0] = [
            Band { kind: FilterType::HighPass2, freq: 70.0, gain_db: -1.5, q: 0.551 },
            Band { freq: 480.0, gain_db: 0.5, q: 1.148, ..USER_BAND_DEFAULTS[1] },
            Band { freq: 2743.0, q: 1.5, ..USER_BAND_DEFAULTS[2] },
            Band { freq: 10693.0, ..USER_BAND_DEFAULTS[3] },
        ];
        for (n, band) in [
            Band { freq: 114.0, gain_db: 2253.0 / 256.0, q: 182.0 / 256.0, ..USER_BAND_DEFAULTS[0] },
            Band { freq: 423.0, gain_db: 614.0 / 256.0, ..USER_BAND_DEFAULTS[1] },
            USER_BAND_DEFAULTS[2],
            Band { q: 182.0 / 256.0, ..USER_BAND_DEFAULTS[3] },
        ].into_iter().enumerate() {
            eq.receive(0, FIRST_SLOT + n as u8, band);
        }
        let differences = eq.differences();
        assert_eq!(differences.len(), 4);
        assert!(differences.iter().all(|line| line.starts_with("Input 1 EQ band ")));
    }

    #[test]
    fn demo_discards_the_previous_devices_save_destination_and_host_flags() {
        let eq = eq();
        *eq.file.borrow_mut() = Some(PathBuf::from("unused.eq"));
        eq.load_text("on 0 1 1 1\nbandon 0 1 0\n");
        eq.has_saved.set(true);
        eq.load_demo();
        assert!(eq.file.borrow().is_none());
        assert!(!eq.has_saved.get());
        assert!(!eq.on[0].get() && !eq.polarity[0].get() && !eq.phase_on[0].get());
        assert!(eq.enabled[0][1].get());
    }

    #[test]
    fn parses_numeric_fields_without_nonfinite_values() {
        assert_eq!(parse_value("1.2k"), Some(1200.0));
        assert_eq!(parse_value(" 250 "), Some(250.0));
        assert_eq!(parse_value("3.5"), Some(3.5));
        assert_eq!(parse_value("-6"), Some(-6.0));
        for invalid in ["NaN", "inf", "-inf", "1e999", "", "1.2kk"] { assert_eq!(parse_value(invalid), None); }
    }

    #[test]
    fn old_files_enable_all_bands_and_new_files_bypass_individual_slots() {
        let (tx, rx) = std::sync::mpsc::channel();
        let eq = EqState::new(tx);
        eq.enabled[0][1].set(false);
        eq.load_text("band 0 1 8 500 12 2\nphase 0 2 90\non 0 1 0 1\n");
        assert!(eq.enabled.iter().flatten().all(Cell::get));
        assert_eq!(eq.bands.borrow()[0][1].gain_db, 12.0);
        eq.load_text("band 0 1 8 500 12 2\nbandon 0 1 0\non 0 1 0 0\n");
        assert!(!eq.enabled[0][1].get());
        assert!((db_at(&eq.coeffs(0, GRAPH_FS), 500.0)).abs() < 1e-8);
        eq.upload(0, 1);
        let Cmd::EqBand { band, slot, bypass, .. } = rx.recv().unwrap() else { panic!("expected EQ upload") };
        assert_eq!(band.kind, FilterType::Parametric);
        assert_eq!(slot, 5);
        assert!(bypass);
        eq.on[0].set(false);
        eq.upload(0, 0);
        assert!(matches!(rx.recv().unwrap(), Cmd::EqBand { bypass: true, .. }));
    }

    #[test]
    fn device_adoption_and_differences_preserve_host_flags() {
        let (tx, rx) = std::sync::mpsc::channel();
        let eq = EqState::new(tx);
        eq.load_text("band 0 1 8 500 0 2\nbandon 0 1 0\nphase 0 2 90\non 0 1 1 1\n");
        eq.has_saved.set(true);
        let band = Band { freq: 480.0, gain_db: 0.5, q: 294.0 / 256.0, ..USER_BAND_DEFAULTS[1] };
        eq.receive(0, 5, band);
        eq.receive(0, 4, dsp::parse_record(&[11, 0, 0, 0, 0, 0, 0, 0]).unwrap());
        eq.receive(0, 1, dsp::parse_record(&dsp::apf_record(FilterType::Bypass, 90.0)).unwrap());
        let diff = eq.differences();
        assert!(diff.iter().any(|d| d.contains("EQ band 2") && d.contains("480") && d.contains("500")));
        assert!(diff.iter().any(|d| d.contains("phase: off vs saved on")));
        eq.sync(SyncChoice::FromDevice);
        assert_eq!(eq.bands.borrow()[0][1], band);
        assert!(!eq.enabled[0][1].get());
        assert!(eq.on[0].get() && eq.polarity[0].get());
        assert!(!eq.phase_on[0].get());
        assert!(eq.differences().is_empty());
        assert!(rx.try_recv().is_err());
        assert_eq!(eq.bands.borrow()[0][0], USER_BAND_DEFAULTS[0]);
        // A later device echo must not undo an unrelated edit made while EQ is off.
        eq.bands.borrow_mut()[0][2].freq = 3000.0;
        eq.receive(0, 5, band);
        assert_eq!(eq.bands.borrow()[0][2].freq, 3000.0);
        eq.receive(0, 1, dsp::parse_record(&dsp::apf_record(FilterType::AllPass1, 135.0)).unwrap());
        assert!(eq.phase_on[0].get());
        let (phase, second) = eq.phase[0].get();
        assert!((phase - 135.0).abs() < 1.0 && !second);
        let wire = dsp::apf_record(FilterType::AllPass1, 135.0);
        assert_eq!(dsp::apf_record(FilterType::AllPass1, phase), wire);
        eq.receive(0, 1, dsp::parse_record(&wire).unwrap());
        assert_eq!(eq.phase[0].get(), (phase, false));
    }

    #[test]
    fn restoring_saved_eq_sends_saved_values_not_device_values() {
        let (tx, rx) = std::sync::mpsc::channel();
        let eq = EqState::new(tx);
        eq.receive(0, 5, Band { freq: 480.0, ..USER_BAND_DEFAULTS[1] });
        eq.sync(SyncChoice::ToDevice);
        let restored = rx.try_iter().find_map(|c| match c {
            Cmd::EqBand { input: 0, slot: 5, band, .. } => Some(band),
            _ => None,
        }).unwrap();
        assert_eq!(restored, USER_BAND_DEFAULTS[1]);
    }

    #[test]
    fn loaded_values_are_safe_and_gain_reaches_twelve_db() {
        let eq = eq();
        eq.load_text("band 0 1 8 NaN 12 2\nband 0 2 8 999999 -50 -2\n");
        assert_eq!(eq.bands.borrow()[0][1], USER_BAND_DEFAULTS[1]);
        assert_eq!(eq.bands.borrow()[0][2], Band { kind: FilterType::Parametric, freq: 20000.0, gain_db: -12.0, q: 0.5 });
        eq.set_value(0, 0, 1, 12.0);
        assert_eq!(eq.bands.borrow()[0][0].gain_db, 12.0);
        assert!((db_at(&eq.coeffs(0, GRAPH_FS), 20.0) - 12.0).abs() < 5.0);
    }
    #[test]
    fn read_only_link_does_not_change_eq_or_send_rejected_edits() {
        let (tx, rx) = std::sync::mpsc::channel();
        let eq = EqState::new(tx);
        eq.bands.borrow_mut()[2][0].gain_db = 7.5;
        eq.set_writable(false);
        eq.set_link(1, true);
        assert_eq!(eq.bands.borrow()[3][0], USER_BAND_DEFAULTS[0]);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn digital_link_copies_left_and_mirrors_edits_without_touching_mics() {
        let eq = eq();
        eq.bands.borrow_mut()[2][0].gain_db = 7.5;
        eq.enabled[2][1].set(false);
        eq.on[2].set(true);
        eq.set_link(1, true);
        assert_eq!(eq.bands.borrow()[3][0].gain_db, 7.5);
        assert!(!eq.enabled[3][1].get());
        assert!(eq.on[3].get());
        eq.bands.borrow_mut()[2][0].freq = 1234.0;
        eq.changed(2, 0);
        assert_eq!(eq.bands.borrow()[3][0].freq, 1234.0);
        eq.set_link(1, false);
        eq.bands.borrow_mut()[2][0].gain_db = -4.0;
        eq.changed(2, 0);
        assert_eq!(eq.bands.borrow()[3][0].gain_db, 7.5);
        eq.bands.borrow_mut()[0][0].gain_db = 9.0;
        eq.set_link(0, true);
        eq.changed(0, 0);
        assert_eq!(eq.bands.borrow()[1][0].gain_db, USER_BAND_DEFAULTS[0].gain_db);
    }
}
