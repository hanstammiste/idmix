//! Four-band input EQ, polarity and variable phase. Device records join the connect-time
//! sync choice; enable flags and polarity remain host-side.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc::Sender;

use adw::prelude::*;
use idmix_core::controls::MIC_INPUTS;
use idmix_core::dsp::{self, Band, FilterType};
use idmix_core::eq::{EqState, has_gain, parse_value, round_q};
#[cfg(test)]
use idmix_core::dsp::USER_BAND_DEFAULTS;
use idmix_core::session::{Cmd, SyncChoice};

const INPUTS: usize = idmix_core::controls::INPUTS as usize;
const MIC: usize = MIC_INPUTS as usize;
mod editor;
mod gestures;
mod graph;
mod phase;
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

pub struct Eq {
    host: EqState,
    selected: [Cell<usize>; INPUTS],
    ranges: [Cell<f64>; INPUTS],
    editors: RefCell<Vec<Editor>>,
    loading: Cell<bool>,
    panels: RefCell<Vec<gtk::Box>>,
}

impl std::ops::Deref for Eq {
    type Target = EqState;

    fn deref(&self) -> &EqState { &self.host }
}

impl Eq {
    pub fn new(tx: Sender<Cmd>) -> Rc<Self> {
        Rc::new(Self {
            host: EqState::new(tx),
            selected: Default::default(),
            ranges: std::array::from_fn(|_| Cell::new(12.0)),
            editors: RefCell::default(), loading: Cell::new(false), panels: RefCell::default(),
        })
    }

    pub fn preset_text(&self) -> String { self.host.to_text() }

    pub fn load_demo(&self) { self.host.load_demo(); self.refresh(); }
    pub fn attach(&self, serial: &str) { self.host.attach(serial); self.refresh(); }
    pub fn sync(&self, choice: SyncChoice) { self.host.sync(choice); self.refresh(); }

    pub fn receive(&self, input: u8, slot: u8, band: Band) {
        if self.host.receive(input, slot, band) { self.refresh(); }
    }

    pub fn set_link(&self, pair: usize, on: bool) {
        self.host.set_link(pair, on);
        if on && pair != 0 && self.writable.get() { self.refresh(); }
    }

    fn changed(&self, input: usize, band: usize) {
        if self.loading.get() { return; }
        self.host.changed(input, band);
        self.refresh();
    }

    fn reset(&self, input: usize, band: usize) {
        self.host.reset(input, band);
        self.refresh();
    }

    pub fn set_writable(&self, writable: bool) {
        self.host.set_writable(writable);
        for panel in self.panels.borrow().iter() { panel.set_sensitive(writable); }
    }
}

