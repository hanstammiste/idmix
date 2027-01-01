//! A twelve-second view of the existing 25 Hz meter stream; no device reads or animation timer.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;

const SAMPLES: usize = 300;
const FLOOR: f64 = -60.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Source {
    #[default]
    MainOut,
    MainMix,
    MixA,
    MixB,
    Phones,
}

impl Source {
    pub const ALL: [(Self, &'static str, &'static str); 5] = [
        (Self::MainOut, "main-out", "Main out"),
        (Self::MainMix, "main-mix", "Main mix"),
        (Self::MixA, "mix-a", "Mix A"),
        (Self::MixB, "mix-b", "Mix B"),
        (Self::Phones, "phones", "Phones"),
    ];

    fn indices(self) -> (crate::MeterGroup, usize) {
        match self {
            Self::MainOut => (crate::MeterGroup::Outputs, 0),
            Self::MainMix => (crate::MeterGroup::Mixes, 0),
            Self::MixA => (crate::MeterGroup::Mixes, 2),
            Self::MixB => (crate::MeterGroup::Mixes, 4),
            Self::Phones => (crate::MeterGroup::Outputs, 4),
        }
    }

    fn level(self, mixes: &[f64], outputs: &[f64]) -> Option<f64> {
        let (group, first) = self.indices();
        let levels = match group {
            crate::MeterGroup::Mixes => mixes,
            crate::MeterGroup::Outputs => outputs,
            crate::MeterGroup::Inputs | crate::MeterGroup::Monitor => unreachable!(),
        };
        levels.get(first..first + 2).map(|p| p[0].max(p[1]))
    }
}

#[derive(Clone, Copy, Default)]
struct Sample {
    peak: f64,
    smooth: f64,
}

struct History {
    samples: [Sample; SAMPLES],
    next: usize,
    len: usize,
    power: f64,
}

impl Default for History {
    fn default() -> Self {
        Self { samples: [Sample::default(); SAMPLES], next: 0, len: 0, power: 0.0 }
    }
}

impl History {
    fn push(&mut self, db: f64) {
        let peak = if db.is_nan() { FLOOR } else { db.clamp(FLOOR, 0.0) };
        let power = 10f64.powf(peak / 10.0);
        self.power = if self.len == 0 { power } else { self.power + 0.18 * (power - self.power) };
        self.samples[self.next] = Sample { peak, smooth: 10.0 * self.power.log10() };
        self.next = (self.next + 1) % SAMPLES;
        self.len = (self.len + 1).min(SAMPLES);
    }

    fn get(&self, index: usize) -> Sample {
        self.samples[(self.next + SAMPLES - self.len + index) % SAMPLES]
    }
}

fn db_y(db: f64, top: f64, height: f64) -> f64 {
    top + (-db.clamp(FLOOR, 0.0) / -FLOOR) * height
}

pub struct LevelHistory {
    pub card: adw::Clamp,
    area: gtk::DrawingArea,
    history: Rc<RefCell<History>>,
    source: Rc<Cell<Source>>,
}

impl LevelHistory {
    pub fn new() -> Self {
        let source = Rc::new(Cell::new(crate::prefs::history_source()));
        let history = Rc::new(RefCell::new(History::default()));
        let area = gtk::DrawingArea::builder().content_width(200).content_height(66)
            .hexpand(true).vexpand(true).build();
        area.set_tooltip_text(Some("Last 12 seconds · peak envelope and smoothed level · dBFS"));
        area.update_property(&[gtk::accessible::Property::Label("Level history in dBFS")]);
        let data = history.clone();
        area.set_draw_func(move |_, cr, w, h| draw(cr, f64::from(w), f64::from(h), &data.borrow()));
        // A hidden Console has no samples to catch up on when it becomes visible again.
        let data = history.clone();
        area.connect_unmap(move |_| *data.borrow_mut() = History::default());

        let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical)
            .spacing(4).css_classes(["level-history"]).build();
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        header.append(&gtk::Label::builder().label("Level history").xalign(0.0)
            .hexpand(true).css_classes(["small-label"]).build());
        let button = gtk::MenuButton::builder().css_classes(["flat", "history-source"]).build();
        let choices = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let popover = gtk::Popover::builder().child(&choices).build();
        for (value, _, label) in Source::ALL {
            if value == source.get() { button.set_label(label); }
            let choice = gtk::Button::builder().label(label).halign(gtk::Align::Fill).css_classes(["flat"]).build();
            let (source, data, area, button, popover) =
                (source.clone(), history.clone(), area.clone(), button.downgrade(), popover.downgrade());
            choice.connect_clicked(move |_| {
                if source.replace(value) != value {
                    *data.borrow_mut() = History::default();
                    crate::prefs::set_history_source(value);
                    area.queue_draw();
                }
                if let Some(button) = button.upgrade() { button.set_label(label); }
                if let Some(popover) = popover.upgrade() { popover.popdown(); }
            });
            choices.append(&choice);
        }
        button.set_popover(Some(&popover));
        header.append(&button);
        content.append(&header);
        content.append(&area);
        let card = adw::Clamp::builder().maximum_size(320).tightening_threshold(220)
            .hexpand(true).vexpand(true).child(&content).build();
        Self { card, area, history, source }
    }

    pub fn sample(&self, mixes: &[f64], outputs: &[f64]) {
        if !self.area.is_mapped() { return; }
        if let Some(surface) = self.area.native().and_then(|n| n.surface())
            .and_then(|s| s.downcast::<gtk::gdk::Toplevel>().ok())
            && surface.state().contains(gtk::gdk::ToplevelState::MINIMIZED)
        {
            return;
        }
        if let Some(db) = self.source.get().level(mixes, outputs) {
            self.history.borrow_mut().push(db);
            self.area.queue_draw();
        }
    }

    pub fn clear(&self) {
        *self.history.borrow_mut() = History::default();
        if self.area.is_mapped() { self.area.queue_draw(); }
    }
}

fn colour(cr: &gtk::cairo::Context, colour: gtk::gdk::RGBA, alpha: f64) {
    cr.set_source_rgba(colour.red().into(), colour.green().into(), colour.blue().into(), f64::from(colour.alpha()) * alpha);
}

fn draw(cr: &gtk::cairo::Context, w: f64, h: f64, history: &History) {
    cr.set_source_rgb(0.045, 0.055, 0.06);
    let _ = cr.paint();
    let (left, top, width, height) = (25.0, 7.0, (w - 30.0).max(1.0), (h - 13.0).max(1.0));
    let zones = crate::meter::zones();
    let x = |i: usize| left + (SAMPLES - history.len + i) as f64 / (SAMPLES - 1) as f64 * width;
    if history.len > 0 {
        for (lo, hi, c) in [(FLOOR, zones.yellow, zones.colours[0]),
            (zones.yellow, zones.red, zones.colours[1]), (zones.red, 0.0, zones.colours[2])]
        {
            let _ = cr.save();
            cr.rectangle(left, db_y(hi, top, height), width, (hi - lo) / -FLOOR * height);
            cr.clip();
            cr.move_to(x(0), top + height);
            for i in 0..history.len { cr.line_to(x(i), db_y(history.get(i).peak, top, height)); }
            cr.line_to(x(history.len - 1), top + height);
            cr.close_path();
            colour(cr, c, 0.4);
            let _ = cr.fill();
            colour(cr, c, 1.0);
            cr.set_line_width(1.2);
            for i in 0..history.len {
                let y = db_y(history.get(i).smooth, top, height);
                if i == 0 { cr.move_to(x(i), y); } else { cr.line_to(x(i), y); }
            }
            let _ = cr.stroke();
            let _ = cr.restore();
        }
        colour(cr, zones.colours[2], 1.0);
        cr.set_line_width(2.0);
        for i in 0..history.len {
            if history.get(i).peak >= 0.0 {
                cr.move_to(x(i) - width / (SAMPLES - 1) as f64, top);
                cr.line_to(x(i), top);
            }
        }
        let _ = cr.stroke();
    }
    cr.select_font_face("monospace", gtk::cairo::FontSlant::Normal, gtk::cairo::FontWeight::Normal);
    cr.set_font_size(9.0);
    for (db, label) in [(-40.0, "−40"), (-20.0, "−20"), (-6.0, " −6")] {
        let y = db_y(db, top, height);
        cr.set_source_rgba(0.82, 0.87, 0.88, 0.13);
        cr.set_line_width(1.0);
        cr.move_to(left, y + 0.5);
        cr.line_to(left + width, y + 0.5);
        let _ = cr.stroke();
        cr.set_source_rgb(0.65, 0.7, 0.72);
        cr.move_to(3.0, y + 3.0);
        let _ = cr.show_text(label);
    }
    cr.set_source_rgb(0.28, 0.32, 0.34);
    cr.rectangle(0.5, 0.5, w - 1.0, h - 1.0);
    cr.set_line_width(1.0);
    let _ = cr.stroke();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_reads_oldest_first_after_wrapping() {
        let mut history = History::default();
        for i in 0..SAMPLES + 7 { history.push(-60.0 + i as f64 / 10.0); }
        assert_eq!(history.len, SAMPLES);
        assert_eq!(history.get(0).peak, -59.3);
        assert!((history.get(SAMPLES - 1).peak + 29.4).abs() < 1e-10);
        history = History::default();
        history.push(-12.0);
        assert_eq!(history.len, 1);
        assert_eq!(history.get(0).peak, -12.0);
    }

    #[test]
    fn mapping_clamps_to_plot_bounds() {
        assert_eq!(db_y(-80.0, 7.0, 60.0), 67.0);
        assert_eq!(db_y(-60.0, 7.0, 60.0), 67.0);
        assert_eq!(db_y(-20.0, 7.0, 60.0), 27.0);
        assert_eq!(db_y(0.0, 7.0, 60.0), 7.0);
        assert_eq!(db_y(12.0, 7.0, 60.0), 7.0);
    }

    #[test]
    fn sources_select_loudest_channel_in_the_correct_pair() {
        let mixes = [-30.0, -31.0, -22.0, -21.0, -12.0, -11.0];
        let outputs = [-40.0, -39.0, -34.0, -33.0, -8.0, -9.0];
        for (source, expected) in [(Source::MainOut, -39.0), (Source::MainMix, -30.0),
            (Source::MixA, -21.0), (Source::MixB, -11.0), (Source::Phones, -8.0)]
        {
            assert_eq!(source.level(&mixes, &outputs), Some(expected));
        }
        assert_eq!(Source::Phones.level(&mixes, &outputs[..5]), None);
    }

    #[test]
    fn smoothing_is_power_based_and_silence_stays_finite() {
        let mut history = History::default();
        history.push(f64::NEG_INFINITY);
        assert_eq!(history.get(0).peak, FLOOR);
        history.push(0.0);
        let sample = history.get(1);
        assert!(sample.smooth > FLOOR && sample.smooth < sample.peak);
        history.push(f64::NAN);
        assert!(history.get(2).smooth.is_finite());
    }
}
