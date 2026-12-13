//! Four-band input EQ, polarity and variable phase. Device records join the connect-time
//! sync choice; enable flags and polarity remain host-side.

use std::cell::{Cell, RefCell};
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
mod editor;
mod gestures;
mod graph;
mod phase;
mod state;

const GAIN_DB: f64 = 12.0;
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

    fn reset(&self, input: usize, band: usize) {
        self.bands.borrow_mut()[input][band] = USER_BAND_DEFAULTS[band];
        self.enabled[input][band].set(true);
        self.changed(input, band);
    }

    pub fn set_writable(&self, writable: bool) {
        self.writable.set(writable);
        for panel in self.panels.borrow().iter() { panel.set_sensitive(writable); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eq() -> Rc<Eq> { Eq::new(std::sync::mpsc::channel().0) }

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
}
