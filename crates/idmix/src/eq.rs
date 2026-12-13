//! Four-band input EQ, polarity and variable phase. Device records join the connect-time
//! sync choice; enable flags and polarity remain host-side.

use std::cell::{Cell, RefCell};
use std::fmt::Write as _;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use adw::prelude::*;
use idmix_core::controls::MIC_INPUTS;
use idmix_core::dsp::{self, Band, FilterType, USER_BAND_DEFAULTS};
use idmix_core::session::Cmd;

const INPUTS: usize = idmix_core::controls::INPUTS as usize;
const MIC: usize = MIC_INPUTS as usize;
const FIRST_SLOT: u8 = 4;
const TYPES: [(&str, FilterType); 5] = [
    ("Low shelf", FilterType::LowShelf2),
    ("Bell", FilterType::Parametric),
    ("High shelf", FilterType::HighShelf2),
    ("High cut", FilterType::LowPass2),
    ("Low cut", FilterType::HighPass2),
];
const GAIN_DB: f64 = 12.0;
const F_LO: f64 = 20.0;
const DECADES: f64 = 3.0;
const GRAPH_FS: f64 = 48000.0;
const BAND_COLOURS: [(f64, f64, f64); 4] = [(1.0, 0.66, 0.24), (0.36, 0.86, 0.55), (0.34, 0.68, 1.0), (0.85, 0.52, 0.96)];
const FREQ_LABELS: [(f64, &str); 10] = [
    (20.0, "20"), (50.0, "50"), (100.0, "100"), (200.0, "200"), (500.0, "500"),
    (1000.0, "1k"), (2000.0, "2k"), (5000.0, "5k"), (10000.0, "10k"), (20000.0, "20k"),
];

struct Editor {
    input: usize,
    graph: gtk::DrawingArea,
    title: gtk::Label,
    types: Vec<gtk::ToggleButton>,
    fields: [crate::knob::Knob; 3],
    bands: [(gtk::ToggleButton, gtk::Label); 4],
    enabled: gtk::ToggleButton,
    on: gtk::Switch,
    state: gtk::Label,
    phase: Option<PhaseEditor>,
}
struct PhaseEditor {
    polarity: gtk::ToggleButton,
    on: gtk::Switch,
    knob: crate::knob::Knob,
    order: gtk::DropDown,
    graph: gtk::DrawingArea,
}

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

pub struct Eq {
    tx: Sender<Cmd>,
    bands: RefCell<[[Band; 4]; INPUTS]>,
    enabled: [[Cell<bool>; 4]; INPUTS],
    on: [Cell<bool>; INPUTS],
    selected: [Cell<usize>; INPUTS],
    ranges: [Cell<f64>; INPUTS],
    file: RefCell<Option<PathBuf>>,
    pending_save: RefCell<PendingSave>,
    editors: RefCell<Vec<Editor>>,
    phase: [Cell<(f64, bool)>; INPUTS],
    phase_on: [Cell<bool>; INPUTS],
    polarity: [Cell<bool>; INPUTS],
    loading: Cell<bool>,
    linked: [Cell<bool>; INPUTS / 2],
    device_bands: RefCell<[[Option<Band>; 4]; INPUTS]>,
    device_phase: [Cell<Option<Band>>; MIC],
    has_saved: Cell<bool>,
    resolved: Cell<bool>,
    writable: Cell<bool>,
    panels: RefCell<Vec<gtk::Box>>,
}

#[derive(Clone, Copy)]
struct Plot { x: f64, y: f64, w: f64, h: f64, range: f64 }
impl Plot {
    fn new(w: f64, h: f64, range: f64) -> Self {
        Self { x: 25.0, y: 30.0, w: (w - 76.0).max(1.0), h: (h - 54.0).max(1.0), range }
    }
    fn x(self, freq: f64) -> f64 { self.x + x_of(freq, self.w) }
    fn freq(self, x: f64) -> f64 { freq_of((x - self.x).clamp(0.0, self.w), self.w) }
    fn y(self, db: f64) -> f64 { self.y + self.h * 0.5 * (1.0 - db / self.range) }
    fn db(self, y: f64) -> f64 { (1.0 - (y - self.y) * 2.0 / self.h) * self.range }
    fn node(self, b: Band) -> (f64, f64) {
        (self.x(b.freq), self.y(if has_gain(b.kind) { b.gain_db } else { 0.0 }).clamp(self.y + 10.0, self.y + self.h - 10.0))
    }
    fn contains(self, x: f64, y: f64) -> bool {
        x >= self.x && x <= self.x + self.w && y >= self.y && y <= self.y + self.h
    }
}
fn x_of(freq: f64, w: f64) -> f64 { (freq / F_LO).log10() / DECADES * w }
fn freq_of(x: f64, w: f64) -> f64 { F_LO * 10f64.powf(x / w * DECADES) }
fn round_q(q: f64) -> f64 { (q.clamp(0.5, 12.0) * 20.0).round() / 20.0 }
fn has_gain(kind: FilterType) -> bool {
    matches!(kind, FilterType::LowShelf2 | FilterType::HighShelf2 | FilterType::Parametric)
}
fn parse_value(text: &str) -> Option<f64> {
    let text = text.trim();
    let (number, scale) = match text.strip_suffix('k').or_else(|| text.strip_suffix('K')) {
        Some(v) => (v.trim(), 1000.0),
        None => (text, 1.0),
    };
    let value = number.parse::<f64>().ok()? * scale;
    value.is_finite().then_some(value)
}
fn note_name(freq: f64) -> String {
    let note = 69.0 + 12.0 * (freq / 440.0).log2();
    let nearest = note.round() as i32;
    let name = ["C", "C♯", "D", "D♯", "E", "F", "F♯", "G", "G♯", "A", "A♯", "B"][nearest.rem_euclid(12) as usize];
    let cents = ((note - f64::from(nearest)) * 100.0).round() as i32;
    format!("{name}{} {cents:+} ct", nearest.div_euclid(12) - 1)
}
fn hit_test(bands: &[Band; 4], plot: Plot, x: f64, y: f64) -> Option<usize> {
    bands.iter().enumerate().map(|(n, b)| {
        let (bx, by) = plot.node(*b);
        (n, (bx - x).hypot(by - y))
    }).min_by(|a, b| a.1.total_cmp(&b.1)).filter(|p| p.1 <= 18.0).map(|p| p.0)
}
fn db_at(coeffs: &[[f64; 6]; 4], freq: f64) -> f64 {
    coeffs.iter().map(|c| 20.0 * dsp::magnitude(*c, freq, GRAPH_FS).max(1e-8).log10()).sum()
}
fn text(cr: &gtk::cairo::Context, x: f64, y: f64, size: f64, value: &str) {
    cr.select_font_face("Onest", gtk::cairo::FontSlant::Normal, gtk::cairo::FontWeight::Normal);
    cr.set_font_size(size);
    cr.move_to(x, y);
    let _ = cr.show_text(value);
}
#[derive(Clone, Copy)]
struct DragStart { band: usize, start: Band, offset: (f64, f64), fine: bool, q_mode: bool }

fn dragged_band(start: Band, dx: f64, dy: f64, plot: Plot, fine: bool, q_mode: bool) -> Band {
    let scale = if fine { 0.15 } else { 1.0 };
    let (dx, dy) = (dx * scale, dy * scale);
    let mut band = start;
    if q_mode {
        if dy != 0.0 { band.q = round_q(start.q * 2f64.powf(-dy / 60.0)); }
    } else {
        band.freq = plot.freq(plot.x(start.freq) + dx).round();
        if has_gain(start.kind) {
            let steps = if fine { 10.0 } else { 2.0 };
            let delta = ((plot.db(plot.y(start.gain_db) + dy) - start.gain_db) * steps).round() / steps;
            band.gain_db = (start.gain_db + delta).clamp(-GAIN_DB, GAIN_DB);
        }
    }
    band
}

impl Eq {
    pub fn new(tx: Sender<Cmd>) -> Rc<Self> {
        Rc::new(Self {
            tx, bands: RefCell::new([USER_BAND_DEFAULTS; INPUTS]),
            enabled: std::array::from_fn(|_| std::array::from_fn(|_| Cell::new(true))),
            on: Default::default(), selected: Default::default(),
            ranges: std::array::from_fn(|_| Cell::new(12.0)),
            file: RefCell::default(), pending_save: RefCell::default(), editors: RefCell::default(),
            phase: std::array::from_fn(|_| Cell::new((90.0, true))),
            phase_on: Default::default(), polarity: Default::default(), loading: Cell::new(false),
            linked: Default::default(),
            device_bands: RefCell::new([[None; 4]; INPUTS]),
            device_phase: Default::default(), has_saved: Cell::new(false), resolved: Cell::new(false),
            writable: Cell::new(true), panels: RefCell::default(),
        })
    }
    fn upload(&self, input: usize, band: usize) {
        let b = self.bands.borrow()[input][band];
        let _ = self.tx.send(Cmd::EqBand {
            input: input as u8, slot: FIRST_SLOT + band as u8, band: b,
            bypass: !self.on[input].get() || !self.enabled[input][band].get(),
        });
    }
    fn phase_kind(&self, input: usize) -> FilterType {
        match (self.phase_on[input].get(), self.phase[input].get().1) {
            (false, _) => FilterType::Bypass,
            (true, false) => FilterType::AllPass1,
            (true, true) => FilterType::AllPass2,
        }
    }
    fn upload_phase(&self, input: usize) {
        let _ = self.tx.send(Cmd::Apf {
            input: input as u8, kind: self.phase_kind(input), phase: self.phase[input].get().0,
            polarity: self.polarity[input].get(),
        });
    }
    pub fn set_link(&self, pair: usize, on: bool) {
        if pair == 0 { return; }
        self.linked[pair].set(on);
        if on && self.writable.get() {
            self.copy_processing(2 * pair, 2 * pair + 1);
            for band in 0..4 { self.upload(2 * pair + 1, band); }
            self.refresh();
            self.save();
        }
    }

    fn copy_processing(&self, from: usize, to: usize) {
        let bands = self.bands.borrow()[from];
        self.bands.borrow_mut()[to] = bands;
        for band in 0..4 {
            self.enabled[to][band].set(self.enabled[from][band].get());
        }
        self.on[to].set(self.on[from].get());
    }

    fn mirror(&self, input: usize) -> Option<usize> {
        (input >= MIC && self.linked[input / 2].get()).then_some(input ^ 1)
    }

    fn changed(&self, input: usize, band: usize) {
        if self.loading.get() { return; }
        if let Some(other) = self.mirror(input) {
            self.copy_processing(input, other);
            self.upload(other, band);
        }
        self.refresh();
        self.upload(input, band);
        self.save();
    }
    fn phase_changed(&self, input: usize) {
        self.refresh();
        self.upload_phase(input);
        self.save();
    }
    fn reset(&self, input: usize, band: usize) {
        self.bands.borrow_mut()[input][band] = USER_BAND_DEFAULTS[band];
        self.enabled[input][band].set(true);
        self.changed(input, band);
    }
    fn coeffs(&self, input: usize) -> [[f64; 6]; 4] {
        let bands = self.bands.borrow()[input];
        std::array::from_fn(|n| {
            let mut b = bands[n];
            if !self.enabled[input][n].get() { b.kind = FilterType::Bypass; }
            dsp::svf(&b, GRAPH_FS)
        })
    }

    pub fn set_writable(&self, writable: bool) {
        self.writable.set(writable);
        for panel in self.panels.borrow().iter() { panel.set_sensitive(writable); }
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
        self.refresh();
    }

    /// Loads the saved comparison copy without uploading anything.
    pub fn attach(&self, serial: &str) {
        self.detach();
        self.load_text("");
        self.has_saved.set(false);
        self.resolved.set(false);
        *self.device_bands.borrow_mut() = [[None; 4]; INPUTS];
        for phase in &self.device_phase { phase.set(None); }
        let Some(dir) = idmix_core::state::config_dir() else { return };
        let name: String = serial.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
        let path = dir.join(format!("{name}.eq"));
        if let Ok(saved) = std::fs::read_to_string(&path) {
            self.load_text(&saved);
            self.has_saved.set(true);
        }
        *self.file.borrow_mut() = Some(path);
        self.refresh();
    }

    pub fn restore_link(&self, pair: usize, on: bool) {
        self.linked[pair].set(on);
    }

    pub fn receive(&self, input: u8, slot: u8, band: Band) {
        let i = usize::from(input);
        match slot {
            4..=7 => self.device_bands.borrow_mut()[i][usize::from(slot - 4)] = Some(band),
            1 if i < MIC => self.device_phase[i].set(Some(band)),
            _ => return,
        }
        if self.resolved.get() {
            self.adopt_device();
            self.save();
        }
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
                    out.push(format!("{} EQ band {}: {} vs saved {}", idmix_core::controls::input_name(i as u8), n + 1, show(device), show(saved)));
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
        self.refresh();
    }

    pub fn sync(&self, choice: idmix_core::session::SyncChoice) {
        use idmix_core::session::SyncChoice;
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

    fn load_text(&self, saved: &str) {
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
    fn save(&self) {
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
    fn refresh(&self) {
        self.loading.set(true);
        for e in self.editors.borrow().iter() {
            let i = e.input;
            let n = self.selected[i].get();
            let b = self.bands.borrow()[i][n];
            e.title.set_label(&format!("Band {} · shape", n + 1));
            for (button, t) in e.types.iter().zip(TYPES) { button.set_active(t.1 == b.kind); }
            e.fields[0].set_value(b.freq);
            e.fields[1].set_value(b.gain_db);
            e.fields[1].root.set_sensitive(has_gain(b.kind));
            e.fields[1].root.set_tooltip_text(Some(if has_gain(b.kind) { "Gain in dB" } else { "No gain for cut filters" }));
            e.fields[2].set_value(b.q);
            for (band, (chip, label)) in e.bands.iter().enumerate() {
                chip.set_active(band == n);
                label.set_label(&format!("{}  {}", band + 1, if self.enabled[i][band].get() { "On" } else { "Off" }));
                if self.enabled[i][band].get() { chip.remove_css_class("eq-band-off"); }
                else { chip.add_css_class("eq-band-off"); }
            }
            e.enabled.set_active(self.enabled[i][n].get());
            e.enabled.set_label(if self.enabled[i][n].get() { "Enabled" } else { "Disabled" });
            e.on.set_active(self.on[i].get());
            e.state.set_label(if self.on[i].get() { "ON" } else { "OFF" });
            if let Some(p) = &e.phase {
                p.polarity.set_active(self.polarity[i].get());
                p.on.set_active(self.phase_on[i].get());
                p.knob.set_value(self.phase[i].get().0);
                p.order.set_selected(u32::from(self.phase[i].get().1));
                p.graph.queue_draw();
            }
            e.graph.queue_draw();
        }
        self.loading.set(false);
    }

    /// One expanding, self-contained input EQ and (for mic inputs) phase editor.
    pub fn panel(self: &Rc<Self>, input: usize) -> gtk::Box {
        let panel = gtk::Box::new(gtk::Orientation::Vertical, 6);
        panel.set_sensitive(self.writable.get());
        self.panels.borrow_mut().push(panel.clone());
        panel.add_css_class("eq-panel");
        panel.set_hexpand(true);
        panel.set_vexpand(true);
        panel.set_size_request(640, -1);
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        header.add_css_class("eq-header");
        let title = gtk::Label::new(Some("Equalizer"));
        title.add_css_class("heading-l");
        title.set_hexpand(true);
        title.set_xalign(0.0);
        header.append(&title);
        let state = gtk::Label::builder().label("OFF").css_classes(["comp-state"]).build();
        header.append(&state);
        let on = gtk::Switch::builder().valign(gtk::Align::Center).tooltip_text("Enable equalizer").build();
        let me = self.clone();
        on.connect_active_notify(move |s| {
            if me.loading.get() { return; }
            me.on[input].set(s.is_active());
            if let Some(other) = me.mirror(input) {
                me.copy_processing(input, other);
                for n in 0..4 { me.upload(other, n); }
            }
            for n in 0..4 { me.upload(input, n); }
            me.refresh();
            me.save();
        });
        header.append(&on);
        let phase = (input < MIC).then(|| {
            let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
            let phase = self.phase_editor(input, &body);
            let popover = gtk::Popover::builder().child(&body).build();
            header.append(&gtk::MenuButton::builder().label("Phase / polarity").css_classes(["key", "key-s"]).popover(&popover).build());
            phase
        });
        panel.append(&header);

        let graph = self.graph(input);
        let range = gtk::DropDown::from_strings(&["±3 dB", "±6 dB", "±12 dB"]);
        range.set_selected(2);
        range.add_css_class("eq-range");
        range.set_valign(gtk::Align::Center);
        range.set_tooltip_text(Some("Graph display range · gain always reaches ±12 dB"));
        let (me, g) = (self.clone(), graph.clone());
        range.connect_selected_notify(move |r| {
            me.ranges[input].set([3.0, 6.0, 12.0][r.selected().min(2) as usize]);
            g.queue_draw();
        });
        header.append(&range);
        panel.append(&graph);

        let editor = gtk::Box::new(gtk::Orientation::Vertical, 4);
        let shape_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let title = gtk::Label::new(Some("Band 1"));
        title.add_css_class("small-label");
        title.set_width_chars(7);
        title.set_xalign(0.0);
        let shapes = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        shapes.add_css_class("linked");
        shapes.add_css_class("segment");
        let mut types = Vec::new();
        for (label, kind) in TYPES {
            let button = gtk::ToggleButton::with_label(label);
            let me = self.clone();
            button.connect_clicked(move |_| {
                if me.loading.get() { return; }
                let n = me.selected[input].get();
                me.bands.borrow_mut()[input][n].kind = kind;
                me.changed(input, n);
            });
            shapes.append(&button);
            types.push(button);
        }
        shapes.set_hexpand(true);
        shape_row.append(&shapes);
        let enabled = gtk::ToggleButton::with_label("Enabled");
        enabled.add_css_class("key");
        enabled.add_css_class("key-s");
        enabled.set_tooltip_text(Some("Enable or bypass the selected band"));
        let me = self.clone();
        enabled.connect_toggled(move |b| {
            if me.loading.get() { return; }
            let n = me.selected[input].get();
            me.enabled[input][n].set(b.is_active());
            me.changed(input, n);
        });
        shape_row.append(&enabled);
        let shapes_popover = gtk::Popover::builder().child(&shape_row).build();
        let shape_button = gtk::MenuButton::builder().child(&title).popover(&shapes_popover).css_classes(["key", "key-s"])
            .tooltip_text("Band shape and enable").valign(gtk::Align::Center).build();
        let numbers = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        numbers.append(&shape_button);
        let knobs = gtk::Box::builder().spacing(4).homogeneous(true).hexpand(true).css_classes(["comp-knobs"]).build();
        let fields = [
            crate::knob::Knob::new("Frequency", 20.0, 20000.0, 1000.0, true, |v| if v >= 1000.0 { format!("{:.2} kHz", v / 1000.0) } else { format!("{v:.0} Hz") }),
            crate::knob::Knob::new("Gain", -12.0, 12.0, 0.0, false, |v| format!("{v:+.1} dB")),
            crate::knob::Knob::new("Q", 0.5, 12.0, 2.0, true, |v| format!("{v:.2}")),
        ].map(|knob| knob.small().editable(parse_value));
        for (field, knob) in fields.iter().enumerate() {
            let me = self.clone();
            knob.connect_changed(move |v| me.set_value(input, field, v));
            knobs.append(&knob.root);
        }
        numbers.append(&knobs);
        let reset = gtk::Button::with_label("Reset");
        reset.add_css_class("key");
        reset.add_css_class("key-s");
        let me = self.clone();
        reset.connect_clicked(move |_| me.reset(input, me.selected[input].get()));
        reset.set_valign(gtk::Align::Center);
        numbers.append(&reset);
        editor.append(&numbers);
        let editor_scroll = gtk::ScrolledWindow::builder().child(&editor)
            .hscrollbar_policy(gtk::PolicyType::Never).vscrollbar_policy(gtk::PolicyType::Automatic)
            .min_content_height(76).max_content_height(96).propagate_natural_height(true).build();
        let band_bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        band_bar.set_halign(gtk::Align::Center);
        let bands = std::array::from_fn(|n| {
            let chip = gtk::ToggleButton::new();
            chip.add_css_class("chip");
            chip.add_css_class("eq-band-chip");
            let contents = gtk::Box::builder().spacing(6).build();
            let swatch = gtk::Box::builder().valign(gtk::Align::Center).css_classes(["eq-band-swatch", &format!("eq-band-{}", n + 1)]).build();
            let label = gtk::Label::new(None);
            contents.append(&swatch);
            contents.append(&label);
            chip.set_child(Some(&contents));
            chip.set_tooltip_text(Some(&format!("Select band {}", n + 1)));
            let me = self.clone();
            chip.connect_clicked(move |_| {
                if me.loading.get() { return; }
                me.selected[input].set(n);
                me.refresh();
            });
            band_bar.append(&chip);
            (chip, label)
        });
        panel.append(&band_bar);
        panel.append(&editor_scroll);
        self.editors.borrow_mut().push(Editor { input, graph, title, types, fields, bands, enabled, on, state, phase });
        self.refresh();
        panel
    }
    fn set_value(&self, input: usize, field: usize, value: f64) {
        let n = self.selected[input].get();
        {
            let mut bands = self.bands.borrow_mut();
            let b = &mut bands[input][n];
            match field {
                0 => b.freq = value.clamp(20.0, 20000.0).round(),
                1 if has_gain(b.kind) => b.gain_db = (value.clamp(-GAIN_DB, GAIN_DB) * 10.0).round() / 10.0,
                2 => b.q = round_q(value),
                _ => return,
            }
        }
        self.changed(input, n);
    }
    fn step_value(&self, input: usize, field: usize, direction: f64, fine: bool) {
        let b = self.bands.borrow()[input][self.selected[input].get()];
        let value = match field {
            0 => b.freq * 2f64.powf(direction / if fine { 120.0 } else { 12.0 }),
            1 => b.gain_db + direction * if fine { 0.1 } else { 0.5 },
            _ => b.q + direction * if fine { 0.05 } else { 0.1 },
        };
        self.set_value(input, field, value);
    }

    fn graph(self: &Rc<Self>, input: usize) -> gtk::DrawingArea {
        let area = gtk::DrawingArea::builder().content_height(72).hexpand(true).vexpand(true).focusable(true).build();
        area.set_tooltip_text(Some("Drag a node: frequency + gain · Shift: fine drag · Ctrl/Alt + vertical drag: Q\nWheel over node: Q (follows knob wheel scope and hold-key settings)\nDouble-click node: reset · Double-click empty graph: enable a disabled bell\nRight-click node: band menu · Arrow keys: nudge selected band · Tab/Shift+Tab: cycle bands · Escape: leave graph"));
        let pointer = Rc::new(Cell::new(None::<(f64, f64)>));
        let (me, p) = (self.clone(), pointer.clone());
        area.set_draw_func(move |area, cr, w, h| {
            me.draw_graph(input, area, cr, f64::from(w), f64::from(h), p.get());
        });
        let motion = gtk::EventControllerMotion::new();
        let (p, a) = (pointer.clone(), area.clone());
        motion.connect_motion(move |_, x, y| { p.set(Some((x, y))); a.queue_draw(); });
        let (p, a) = (pointer.clone(), area.clone());
        motion.connect_leave(move |_| { p.set(None); a.queue_draw(); });
        area.add_controller(motion);

        let click = gtk::GestureClick::new();
        click.set_button(0);
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let me = self.clone();
        click.connect_pressed(move |g, count, x, y| {
            let Some(widget) = g.widget() else { return };
            widget.grab_focus();
            let plot = Plot::new(f64::from(widget.width()), f64::from(widget.height()), me.ranges[input].get());
            let hit = hit_test(&me.bands.borrow()[input], plot, x, y);
            if let Some(n) = hit {
                me.selected[input].set(n);
                if g.current_button() == 3 { me.band_menu(input, n, &widget, x, y); }
                else if count == 2 { me.reset(input, n); }
                me.refresh();
            } else if count == 2 && g.current_button() == 1 && plot.contains(x, y)
                && let Some(n) = me.enabled[input].iter().position(|v| !v.get())
            {
                me.bands.borrow_mut()[input][n] = Band { kind: FilterType::Parametric, freq: plot.freq(x).round(), gain_db: 0.0, q: 2.0 };
                me.enabled[input][n].set(true);
                me.selected[input].set(n);
                me.changed(input, n);
            }
        });
        area.add_controller(click.clone());
        let drag = gtk::GestureDrag::new();
        drag.set_propagation_phase(gtk::PropagationPhase::Capture);
        let active = Rc::new(Cell::new(None::<DragStart>));
        let (me, state) = (self.clone(), active.clone());
        drag.connect_drag_begin(move |g, x, y| {
            let Some(widget) = g.widget() else { return };
            let plot = Plot::new(f64::from(widget.width()), f64::from(widget.height()), me.ranges[input].get());
            state.set(None);
            let Some(n) = hit_test(&me.bands.borrow()[input], plot, x, y) else { return };
            g.set_state(gtk::EventSequenceState::Claimed);
            widget.grab_focus();
            me.selected[input].set(n);
            let b = me.bands.borrow()[input][n];
            let modifiers = g.current_event_state();
            state.set(Some(DragStart { band: n, start: b, offset: (0.0, 0.0), fine: modifiers.contains(gtk::gdk::ModifierType::SHIFT_MASK), q_mode: modifiers.intersects(gtk::gdk::ModifierType::CONTROL_MASK | gtk::gdk::ModifierType::ALT_MASK) }));
            me.refresh();
        });
        let (me, state) = (self.clone(), active.clone());
        drag.connect_drag_update(move |g, dx, dy| {
            let (Some(mut st), Some(widget)) = (state.get(), g.widget()) else { return };
            let plot = Plot::new(f64::from(widget.width()), f64::from(widget.height()), me.ranges[input].get());
            let modifiers = g.current_event_state();
            let fine = modifiers.contains(gtk::gdk::ModifierType::SHIFT_MASK);
            let q_mode = modifiers.intersects(gtk::gdk::ModifierType::CONTROL_MASK | gtk::gdk::ModifierType::ALT_MASK);
            if fine != st.fine || q_mode != st.q_mode {
                let start = me.bands.borrow()[input][st.band];
                st = DragStart { start, offset: (dx, dy), fine, q_mode, ..st };
                state.set(Some(st));
            }
            me.bands.borrow_mut()[input][st.band] = dragged_band(st.start, dx - st.offset.0, dy - st.offset.1, plot, fine, q_mode);
            me.changed(input, st.band);
        });
        drag.connect_drag_end(move |_, _, _| active.set(None));
        area.add_controller(drag.clone());
        click.group_with(&drag);
        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        scroll.set_propagation_phase(gtk::PropagationPhase::Capture);
        let (me, p) = (self.clone(), pointer);
        scroll.connect_scroll(move |c, _, dy| {
            if dy == 0.0 || !crate::wheel::knob_allowed(c.current_event_state()) {
                return gtk::glib::Propagation::Proceed;
            }
            let (Some(widget), Some((x, y))) = (c.widget(), p.get()) else { return gtk::glib::Propagation::Proceed };
            let plot = Plot::new(f64::from(widget.width()), f64::from(widget.height()), me.ranges[input].get());
            let Some(n) = hit_test(&me.bands.borrow()[input], plot, x, y) else { return gtk::glib::Propagation::Proceed };
            me.selected[input].set(n);
            {
                let mut bands = me.bands.borrow_mut();
                bands[input][n].q = round_q(bands[input][n].q * 2f64.powf(-dy / 6.0));
            }
            me.changed(input, n);
            gtk::glib::Propagation::Stop
        });
        area.add_controller(scroll);
        let key = gtk::EventControllerKey::new();
        let me = self.clone();
        key.connect_key_pressed(move |c, key, _, modifiers| {
            let fine = modifiers.contains(gtk::gdk::ModifierType::SHIFT_MASK);
            match key {
                gtk::gdk::Key::Left => me.step_value(input, 0, -1.0, fine),
                gtk::gdk::Key::Right => me.step_value(input, 0, 1.0, fine),
                gtk::gdk::Key::Up => me.step_value(input, 1, 1.0, fine),
                gtk::gdk::Key::Down => me.step_value(input, 1, -1.0, fine),
                gtk::gdk::Key::Tab | gtk::gdk::Key::ISO_Left_Tab => {
                    me.selected[input].set((me.selected[input].get() + if fine { 3 } else { 1 }) % 4);
                    me.refresh();
                }
                gtk::gdk::Key::Escape => {
                    if let Some(root) = c.widget().and_then(|w| w.root()).and_downcast::<gtk::Window>() { gtk::prelude::GtkWindowExt::set_focus(&root, None::<&gtk::Widget>); }
                }
                _ => return gtk::glib::Propagation::Proceed,
            }
            gtk::glib::Propagation::Stop
        });
        area.add_controller(key);
        area
    }

    fn draw_graph(&self, input: usize, area: &gtk::DrawingArea, cr: &gtk::cairo::Context, w: f64, h: f64, pointer: Option<(f64, f64)>) {
        let plot = Plot::new(w, h, self.ranges[input].get());
        cr.set_source_rgb(0.065, 0.065, 0.065);
        let _ = cr.paint();
        cr.set_line_width(1.0);
        for decade in [10.0, 100.0, 1000.0, 10000.0] {
            for multiple in 1..10 {
                let f = decade * f64::from(multiple);
                if !(20.0..=20000.0).contains(&f) { continue; }
                cr.set_source_rgba(1.0, 1.0, 1.0, if multiple == 1 { 0.18 } else { 0.07 });
                cr.move_to(plot.x(f).round() + 0.5, plot.y);
                cr.line_to(plot.x(f).round() + 0.5, plot.y + plot.h);
                let _ = cr.stroke();
            }
        }
        for n in -4..=4 {
            let db = f64::from(n) * plot.range / 4.0;
            let y = plot.y(db).round() + 0.5;
            cr.set_source_rgba(1.0, 1.0, 1.0, if n == 0 { 0.32 } else { 0.12 });
            cr.move_to(plot.x, y);
            cr.line_to(plot.x + plot.w, y);
            let _ = cr.stroke();
            cr.set_source_rgb(0.72, 0.72, 0.72);
            if n % 2 == 0 { text(cr, plot.x + plot.w + 10.0, y + 4.0, 10.0, &format!("{db:+.0}")); }
        }
        cr.set_source_rgb(0.72, 0.72, 0.72);
        for (f, label) in FREQ_LABELS {
            text(cr, plot.x(f) - if f == 20.0 { 0.0 } else { 9.0 }, h - 12.0, 10.0, label);
        }
        let on = self.on[input].get();
        let bands = self.bands.borrow()[input];
        let coeffs = self.coeffs(input);
        let hover = pointer.and_then(|(x, y)| hit_test(&bands, plot, x, y));
        let selected = self.selected[input].get();
        let _ = cr.save();
        cr.rectangle(plot.x, plot.y, plot.w, plot.h);
        cr.clip();
        // Cache one sample per two logical pixels for both the fills and sum curve.
        let count = (plot.w / 2.0).ceil() as usize;
        let samples: Vec<[f64; 4]> = (0..=count).map(|n| {
            let f = freq_of(n as f64 / count as f64 * plot.w, plot.w);
            coeffs.map(|c| 20.0 * dsp::magnitude(c, f, GRAPH_FS).max(1e-8).log10())
        }).collect();
        for n in 0..4 {
            if !self.enabled[input][n].get() { continue; }
            let (r, g, b) = if on { BAND_COLOURS[n] } else { (0.5, 0.53, 0.56) };
            cr.move_to(plot.x, plot.y(0.0));
            for (k, sample) in samples.iter().enumerate() { cr.line_to(plot.x + k as f64 / count as f64 * plot.w, plot.y(sample[n])); }
            cr.line_to(plot.x + plot.w, plot.y(0.0));
            cr.close_path();
            cr.set_source_rgba(r, g, b, if selected == n || hover == Some(n) { 0.23 } else { 0.10 });
            let _ = cr.fill();
        }
        cr.move_to(plot.x, plot.y(0.0));
        for (k, sample) in samples.iter().enumerate() { cr.line_to(plot.x + k as f64 / count as f64 * plot.w, plot.y(sample.iter().sum())); }
        cr.line_to(plot.x + plot.w, plot.y(0.0));
        cr.close_path();
        cr.set_source_rgba(0.886, 0.137, 0.102, if on { 0.09 } else { 0.025 });
        let _ = cr.fill();
        for (k, sample) in samples.iter().enumerate() {
            let (x, y) = (plot.x + k as f64 / count as f64 * plot.w, plot.y(sample.iter().sum()));
            if k == 0 { cr.move_to(x, y); } else { cr.line_to(x, y); }
        }
        if on { cr.set_source_rgb(0.95, 0.95, 0.95); } else { cr.set_source_rgb(0.55, 0.55, 0.55); }
        cr.set_line_width(2.5);
        let _ = cr.stroke();
        if let Some((x, y)) = pointer.filter(|(x, y)| plot.contains(*x, *y)) {
            cr.set_source_rgba(0.8, 0.85, 0.9, 0.13);
            cr.set_line_width(1.0);
            cr.set_dash(&[3.0, 4.0], 0.0);
            cr.move_to(x, plot.y); cr.line_to(x, plot.y + plot.h);
            cr.move_to(plot.x, y); cr.line_to(plot.x + plot.w, y);
            let _ = cr.stroke();
            cr.set_dash(&[], 0.0);
        }
        let _ = cr.restore();
        for (n, band) in bands.iter().enumerate() {
            cr.new_path();
            let (x, y) = plot.node(*band);
            let enabled = self.enabled[input][n].get();
            let (r, g, b) = if on && enabled { BAND_COLOURS[n] } else { (0.52, 0.56, 0.6) };
            if hover == Some(n) {
                cr.set_source_rgba(r, g, b, 0.16);
                cr.arc(x, y, 22.0, 0.0, std::f64::consts::TAU);
                let _ = cr.fill();
            }
            if selected == n {
                cr.set_source_rgba(r, g, b, 0.9);
                cr.set_line_width(1.3);
                cr.arc(x, y, 15.0, 0.0, std::f64::consts::TAU);
                let _ = cr.stroke();
            }
            cr.arc(x, y, if selected == n { 10.5 } else { 8.5 }, 0.0, std::f64::consts::TAU);
            if enabled { cr.set_source_rgb(r, g, b); let _ = cr.fill(); }
            else {
                cr.set_source_rgb(0.065, 0.075, 0.085); let _ = cr.fill_preserve();
                cr.set_source_rgb(r, g, b); cr.set_line_width(1.5); let _ = cr.stroke();
            }
            if enabled { cr.set_source_rgb(0.04, 0.05, 0.055); } else { cr.set_source_rgb(r, g, b); }
            text(cr, x - 3.5, y + 4.0, 11.0, &(n + 1).to_string());
        }
        cr.set_source_rgb(0.76, 0.76, 0.76);
        let readout = if let Some((x, _)) = pointer.filter(|(x, y)| plot.contains(*x, *y)) {
            let freq = plot.freq(x);
            format!("{freq:.0} Hz   ·   {}   ·   {:+.1} dB", note_name(freq), if on { db_at(&coeffs, freq) } else { 0.0 })
        } else if on { "Drag a band to shape your sound".to_owned() } else { "EQ bypassed · edit to prepare your curve".to_owned() };
        text(cr, 24.0, 25.0, 11.0, &readout);
        if area.has_focus() { cr.set_source_rgb(0.886, 0.137, 0.102); }
        else { cr.set_source_rgb(0.3, 0.3, 0.3); }
        cr.set_line_width(1.0);
        cr.rectangle(0.5, 0.5, w - 1.0, h - 1.0);
        let _ = cr.stroke();
    }
    fn band_menu(self: &Rc<Self>, input: usize, band: usize, widget: &gtk::Widget, x: f64, y: f64) {
        let menu = gtk::Popover::new();
        menu.set_parent(widget);
        menu.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        let items = gtk::Box::new(gtk::Orientation::Vertical, 3);
        for (label, kind) in TYPES {
            let button = gtk::Button::with_label(label);
            button.add_css_class("flat");
            let (me, popover) = (self.clone(), menu.downgrade());
            button.connect_clicked(move |_| {
                me.bands.borrow_mut()[input][band].kind = kind;
                me.changed(input, band);
                if let Some(popover) = popover.upgrade() { popover.popdown(); }
            });
            items.append(&button);
        }
        items.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        let enable = gtk::Button::with_label(if self.enabled[input][band].get() { "Disable band" } else { "Enable band" });
        let (me, popover) = (self.clone(), menu.downgrade());
        enable.connect_clicked(move |_| {
            me.enabled[input][band].set(!me.enabled[input][band].get());
            me.changed(input, band);
            if let Some(popover) = popover.upgrade() { popover.popdown(); }
        });
        items.append(&enable);
        let reset = gtk::Button::with_label("Reset band");
        let (me, popover) = (self.clone(), menu.downgrade());
        reset.connect_clicked(move |_| {
            me.reset(input, band);
            if let Some(popover) = popover.upgrade() { popover.popdown(); }
        });
        items.append(&reset);
        menu.set_child(Some(&items));
        menu.connect_closed(|p| p.unparent());
        menu.popup();
    }
    fn phase_editor(self: &Rc<Self>, input: usize, panel: &gtk::Box) -> PhaseEditor {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 16);
        row.add_css_class("eq-phase");
        let controls = gtk::Box::new(gtk::Orientation::Vertical, 10);
        let switches = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let polarity = gtk::ToggleButton::with_label("Polarity 180°");
        polarity.add_css_class("key");
        polarity.add_css_class("key-s");
        polarity.set_tooltip_text(Some("Invert microphone polarity"));
        let me = self.clone();
        polarity.connect_toggled(move |b| {
            if me.loading.get() { return; }
            me.polarity[input].set(b.is_active());
            me.phase_changed(input);
        });
        switches.append(&polarity);
        switches.append(&gtk::Label::new(Some("Phase")));
        let on = gtk::Switch::builder().valign(gtk::Align::Center).tooltip_text("Enable variable phase").build();
        let me = self.clone();
        on.connect_active_notify(move |s| {
            if me.loading.get() { return; }
            me.phase_on[input].set(s.is_active());
            me.phase_changed(input);
        });
        switches.append(&on);
        let order = gtk::DropDown::from_strings(&["First order", "Second order"]);
        let me = self.clone();
        order.connect_selected_notify(move |d| {
            if me.loading.get() { return; }
            me.phase[input].set((me.phase[input].get().0, d.selected() == 1));
            me.phase_changed(input);
        });
        switches.append(&order);
        controls.append(&switches);
        let knob = crate::knob::Knob::new("Phase", 0.0, 180.0, 90.0, false, |v| format!("{v:.0}°")).editable(parse_value);
        let me = self.clone();
        knob.connect_changed(move |v| {
            if me.loading.get() { return; }
            me.phase[input].set((v.round(), me.phase[input].get().1));
            me.phase_changed(input);
        });
        controls.append(&knob.root);
        row.append(&controls);
        let graph = gtk::DrawingArea::builder().content_width(220).content_height(90).hexpand(true).build();
        let me = self.clone();
        graph.set_draw_func(move |_, cr, w, h| {
            let (w, h) = (f64::from(w), f64::from(h));
            let (left, top, width, height) = (8.0, 14.0, w - 44.0, h - 32.0);
            cr.set_source_rgb(0.065, 0.065, 0.065); let _ = cr.paint();
            cr.set_line_width(1.0);
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.15);
            for f in [100.0, 1000.0, 10000.0] {
                let x = left + x_of(f, width);
                cr.move_to(x, top); cr.line_to(x, top + height);
            }
            let span = if me.polarity[input].get() { 540.0 } else { 360.0 };
            for degree in [0.0, -span / 2.0, -span] {
                let y = top - degree / span * height;
                cr.move_to(left, y); cr.line_to(left + width, y);
            }
            let _ = cr.stroke();
            cr.set_source_rgb(0.72, 0.72, 0.72);
            text(cr, left, h - 4.0, 9.0, "20 Hz");
            text(cr, left + width - 25.0, h - 4.0, 9.0, "20k");
            text(cr, left + width + 5.0, top + 3.0, 9.0, "0°");
            text(cr, left + width + 5.0, top + height / 2.0 + 3.0, 9.0, &format!("−{:.0}", span / 2.0));
            text(cr, left + width + 5.0, top + height + 3.0, 9.0, &format!("−{span:.0}"));
            let coeffs = dsp::apf_coeffs(me.phase_kind(input), me.phase[input].get().0, me.polarity[input].get(), GRAPH_FS);
            let mut previous = 0.0;
            let mut offset = 0.0;
            for n in 0..=200 {
                let fraction = f64::from(n) / 200.0;
                let phase = dsp::response(coeffs, freq_of(fraction * width, width), GRAPH_FS).1.to_degrees();
                if n > 0 {
                    if phase - previous > 180.0 { offset -= 360.0; }
                    else if phase - previous < -180.0 { offset += 360.0; }
                } else if phase > 0.0 { offset = -360.0; }
                previous = phase;
                let (x, y) = (left + fraction * width, top - (phase + offset) / span * height);
                if n == 0 { cr.move_to(x, y); } else { cr.line_to(x, y); }
            }
            if me.phase_on[input].get() || me.polarity[input].get() { cr.set_source_rgb(0.886, 0.137, 0.102); }
            else { cr.set_source_rgb(0.38, 0.43, 0.47); }
            cr.set_line_width(1.6); let _ = cr.stroke();
        });
        graph.set_tooltip_text(Some("Phase response · log frequency 20 Hz–20 kHz · includes polarity inversion"));
        row.append(&graph);
        panel.append(&row);
        PhaseEditor { polarity, on, knob, order, graph }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eq() -> Rc<Eq> { Eq::new(std::sync::mpsc::channel().0) }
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
    fn read_only_link_does_not_change_eq_or_send_rejected_edits() {
        let (tx, rx) = std::sync::mpsc::channel();
        let eq = Eq::new(tx);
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
    #[test]
    fn parses_numeric_fields_without_nonfinite_values() {
        assert_eq!(parse_value("1.2k"), Some(1200.0));
        assert_eq!(parse_value(" 250 "), Some(250.0));
        assert_eq!(parse_value("3.5"), Some(3.5));
        assert_eq!(parse_value("-6"), Some(-6.0));
        for invalid in ["NaN", "inf", "-inf", "1e999", "", "1.2kk"] { assert_eq!(parse_value(invalid), None); }
    }
    #[test]
    fn q_fine_wheel_survives_editor_quantisation() {
        let eq = eq();
        eq.selected[0].set(1);
        let step = crate::wheel::knob_steps(0.5, 12.0, true)[2];
        let value = crate::wheel::knob_value(2.0, 1.0, step, 0.5, 12.0);
        eq.set_value(0, 2, value);
        assert_eq!(eq.bands.borrow()[0][1].q, 2.05);
    }

    #[test]
    fn gain_editor_keeps_fine_drag_and_typed_tenths() {
        let eq = eq();
        eq.selected[0].set(1);
        eq.set_value(0, 1, 0.1);
        assert_eq!(eq.bands.borrow()[0][1].gain_db, 0.1);
        eq.set_value(0, 1, -6.3);
        assert_eq!(eq.bands.borrow()[0][1].gain_db, -6.3);
        eq.step_value(0, 1, 1.0, true);
        assert_eq!(eq.bands.borrow()[0][1].gain_db, -6.2);
        eq.step_value(0, 1, -1.0, false);
        assert_eq!(eq.bands.borrow()[0][1].gain_db, -6.7);
    }

    #[test]
    fn graph_coordinates_round_trip_and_hit_nearest_node() {
        for range in [3.0, 6.0, 12.0] {
            let plot = Plot::new(1000.0, 400.0, range);
            for freq in [20.0, 50.0, 440.0, 1000.0, 20000.0] { assert!((plot.freq(plot.x(freq)) - freq).abs() < 1e-7); }
            for db in [-range, 0.0, range] { assert!((plot.db(plot.y(db)) - db).abs() < 1e-8); }
            let (x, y) = plot.node(USER_BAND_DEFAULTS[2]);
            assert_eq!(hit_test(&USER_BAND_DEFAULTS, plot, x + 5.0, y + 5.0), Some(2));
            assert_eq!(hit_test(&USER_BAND_DEFAULTS, plot, x, y + 30.0), None);
        }
    }
    #[test]
    fn musical_note_names_include_octave_and_cents() {
        assert_eq!(note_name(440.0), "A4 +0 ct");
        assert_eq!(note_name(261.625565), "C4 +0 ct");
        assert_eq!(note_name(440.0 * 2f64.powf(0.25 / 12.0)), "A4 +25 ct");
    }
    #[test]
    fn fine_drag_and_mode_changes_keep_current_position() {
        let plot = Plot::new(1000.0, 400.0, 3.0);
        let start = Band { gain_db: 8.3, ..USER_BAND_DEFAULTS[1] };
        // Changing modifiers rebases the drag at its current band, even off the visible scale.
        for fine in [true, false] {
            for q_mode in [true, false] {
                assert_eq!(dragged_band(start, 0.0, 0.0, plot, fine, q_mode), start);
            }
        }
        let normal = dragged_band(start, 50.0, -50.0, plot, false, false);
        let fine = dragged_band(start, 50.0, -50.0, plot, true, false);
        assert!(normal.freq > fine.freq && fine.freq > start.freq);
        assert!(normal.gain_db > fine.gain_db && fine.gain_db > start.gain_db);
        let q = dragged_band(start, 50.0, -60.0, plot, false, true);
        assert_eq!(q.q, 4.0);
        assert_eq!(q.freq, start.freq);
        assert_eq!(q.gain_db, start.gain_db);
        let cut = Band { kind: FilterType::LowPass2, ..start };
        assert_eq!(dragged_band(cut, 0.0, -50.0, plot, false, false).gain_db, cut.gain_db);
    }
    #[test]
    fn old_files_enable_all_bands_and_new_files_bypass_individual_slots() {
        let (tx, rx) = std::sync::mpsc::channel();
        let eq = Eq::new(tx);
        eq.enabled[0][1].set(false);
        eq.load_text("band 0 1 8 500 12 2\nphase 0 2 90\non 0 1 0 1\n");
        assert!(eq.enabled.iter().flatten().all(Cell::get));
        assert_eq!(eq.bands.borrow()[0][1].gain_db, 12.0);
        eq.load_text("band 0 1 8 500 12 2\nbandon 0 1 0\non 0 1 0 0\n");
        assert!(!eq.enabled[0][1].get());
        assert!((db_at(&eq.coeffs(0), 500.0)).abs() < 1e-8);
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
        let eq = Eq::new(tx);
        eq.load_text("band 0 1 8 500 0 2\nbandon 0 1 0\nphase 0 2 90\non 0 1 1 1\n");
        eq.has_saved.set(true);
        let band = Band { freq: 480.0, gain_db: 0.5, q: 294.0 / 256.0, ..USER_BAND_DEFAULTS[1] };
        eq.receive(0, 5, band);
        eq.receive(0, 4, dsp::parse_record(&[11, 0, 0, 0, 0, 0, 0, 0]).unwrap());
        eq.receive(0, 1, dsp::parse_record(&dsp::apf_record(FilterType::Bypass, 90.0)).unwrap());
        let diff = eq.differences();
        assert!(diff.iter().any(|d| d.contains("EQ band 2") && d.contains("480") && d.contains("500")));
        assert!(diff.iter().any(|d| d.contains("phase: off vs saved on")));
        eq.sync(idmix_core::session::SyncChoice::FromDevice);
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
        let eq = Eq::new(tx);
        eq.receive(0, 5, Band { freq: 480.0, ..USER_BAND_DEFAULTS[1] });
        eq.sync(idmix_core::session::SyncChoice::ToDevice);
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
        eq.set_value(0, 1, 12.0);
        assert_eq!(eq.bands.borrow()[0][0].gain_db, 12.0);
        assert!((db_at(&eq.coeffs(0), 20.0) - 12.0).abs() < 5.0);
    }
}
