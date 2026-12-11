//! Input EQ (four bands), polarity and variable phase per mic input. The iD2 can't report
//! these, so idmix keeps them (saved in `~/.config/idmix/<serial>.eq`, on/off states included)
//! and sends them all to the iD2 on connect, so the device always matches what idmix shows.

use std::cell::{Cell, RefCell};
use std::fmt::Write as _;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::Sender;

use adw::prelude::*;
use idmix_core::controls::{input_name, MIC_INPUTS};
use idmix_core::dsp::{Band, FilterType, USER_BAND_DEFAULTS};
use idmix_core::session::Cmd;

const INPUTS: usize = idmix_core::controls::INPUTS as usize;
/// Only the mic inputs have polarity and variable phase.
const MIC: usize = MIC_INPUTS as usize;
/// DSP slots of the four user bands.
const FIRST_SLOT: u8 = 4;
const TYPES: [(&str, FilterType); 5] = [
    ("Low shelf", FilterType::LowShelf2),
    ("Bell", FilterType::Parametric),
    ("High shelf", FilterType::HighShelf2),
    ("Low-pass", FilterType::LowPass2),
    ("High-pass", FilterType::HighPass2),
];
/// Gain range from the iD2 documentation.
const GAIN_DB: f64 = 6.0;

/// Polarity and variable-phase switches of a mic input.
type PhaseSwitches = (adw::SwitchRow, adw::SwitchRow);

pub struct Eq {
    tx: Sender<Cmd>,
    bands: RefCell<[[Band; 4]; INPUTS]>,
    on: [Cell<bool>; INPUTS],
    file: RefCell<Option<PathBuf>>,
    /// Widgets per input and band, to show loaded settings.
    widgets: RefCell<Vec<(adw::ComboRow, gtk::Scale, gtk::Scale, gtk::Scale)>>,
    /// Response graph per input.
    graphs: RefCell<Vec<gtk::DrawingArea>>,
    /// Variable phase per input: (knob 0..=180, second order); on/off and polarity start off.
    phase: [Cell<(f64, bool)>; INPUTS],
    phase_on: [Cell<bool>; INPUTS],
    polarity: [Cell<bool>; INPUTS],
    phase_widgets: RefCell<Vec<(gtk::Scale, adw::ComboRow)>>,
    /// Per input: its EQ switch and, for mic inputs, the polarity and variable-phase switches.
    switches: RefCell<Vec<(usize, adw::SwitchRow, Option<PhaseSwitches>)>>,
    loading: Cell<bool>,
}

/// Graph axes: 20 Hz – 20 kHz on a log scale, ±12 dB.
const F_LO: f64 = 20.0;
const DECADES: f64 = 3.0;
const DB_SPAN: f64 = 12.0;
/// The curve is drawn for 48 kHz; the shape barely differs at the other rates below 20 kHz.
const GRAPH_FS: f64 = 48000.0;
const BAND_COLOURS: [(f64, f64, f64); 4] = [(0.95, 0.55, 0.2), (0.3, 0.8, 0.4), (0.35, 0.6, 1.0), (0.8, 0.45, 0.95)];

fn x_of(freq: f64, w: f64) -> f64 {
    (freq / F_LO).log10() / DECADES * w
}
fn freq_of(x: f64, w: f64) -> f64 {
    F_LO * 10f64.powf(x / w * DECADES)
}
fn y_of(db: f64, h: f64) -> f64 {
    h / 2.0 * (1.0 - db / DB_SPAN)
}
/// The band being dragged and where the current drag phase started (it restarts when Shift
/// is pressed or released).
#[derive(Clone, Copy)]
struct DragStart {
    band: usize,
    /// Point position and Q at the start.
    x: f64,
    y: f64,
    q: f64,
    /// Drag offset at the start.
    offset: (f64, f64),
    shift: bool,
}

/// Q within the slider's range, on its 0.05 steps.
fn round_q(q: f64) -> f64 {
    (q.clamp(0.5, 12.0) * 20.0).round() / 20.0
}
fn has_gain(kind: FilterType) -> bool {
    matches!(kind, FilterType::LowShelf2 | FilterType::HighShelf2 | FilterType::Parametric)
}

impl Eq {
    pub fn new(tx: Sender<Cmd>) -> Rc<Self> {
        Rc::new(Self {
            tx,
            bands: RefCell::new([USER_BAND_DEFAULTS; INPUTS]),
            on: Default::default(),
            file: RefCell::default(),
            widgets: RefCell::default(),
            graphs: RefCell::default(),
            phase: std::array::from_fn(|_| Cell::new((90.0, true))),
            phase_on: Default::default(),
            polarity: Default::default(),
            phase_widgets: RefCell::default(),
            switches: RefCell::default(),
            loading: Cell::new(false),
        })
    }

    fn upload(&self, input: usize, band: usize) {
        let b = self.bands.borrow()[input][band];
        let bypass = !self.on[input].get();
        let _ = self.tx.send(Cmd::EqBand { input: input as u8, slot: FIRST_SLOT + band as u8, band: b, bypass });
    }

    fn upload_phase(&self, input: usize) {
        let (phase, second) = self.phase[input].get();
        let kind = match (self.phase_on[input].get(), second) {
            (false, _) => FilterType::Bypass,
            (true, false) => FilterType::AllPass1,
            (true, true) => FilterType::AllPass2,
        };
        let _ = self.tx.send(Cmd::Apf { input: input as u8, kind, phase, polarity: self.polarity[input].get() });
    }

    fn changed(&self, input: usize, band: usize) {
        if let Some(g) = self.graphs.borrow().get(input) {
            g.queue_draw();
        }
        if self.loading.get() {
            return;
        }
        if self.on[input].get() {
            self.upload(input, band);
        }
        self.save();
    }

    fn set_on(&self, input: usize, on: bool) {
        self.on[input].set(on);
        if let Some(g) = self.graphs.borrow().get(input) {
            g.queue_draw();
        }
        for band in 0..4 {
            self.upload(input, band);
        }
        self.save();
    }

    /// Loads the saved settings for `serial` and sends them all to the device.
    pub fn attach(&self, serial: &str) {
        let Some(dir) = idmix_core::state::config_dir() else { return };
        let name: String = serial.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
        let path = dir.join(format!("{name}.eq"));
        if let Ok(text) = std::fs::read_to_string(&path) {
            let mut bands = self.bands.borrow_mut();
            // `band <input> <band> <type id> <freq> <gain> <q>`
            for line in text.lines() {
                let f: Vec<&str> = line.split(' ').collect();
                let parsed = (|| {
                    let (i, n): (usize, usize) = (f.get(1)?.parse().ok()?, f.get(2)?.parse().ok()?);
                    let id: u8 = f.get(3)?.parse().ok()?;
                    let kind = TYPES.iter().find(|t| t.1.id() == id)?.1;
                    let b = Band { kind, freq: f.get(4)?.parse().ok()?, gain_db: f.get(5)?.parse().ok()?, q: f.get(6)?.parse().ok()? };
                    (i < INPUTS && n < 4).then_some((i, n, b))
                })();
                if let (Some("band"), Some((i, n, b))) = (f.first().copied(), parsed) {
                    bands[i][n] = b;
                }
                // `phase <input> <order 1|2> <knob>`
                let phase = (|| {
                    let i: usize = f.get(1)?.parse().ok()?;
                    let order: u8 = f.get(2)?.parse().ok()?;
                    let knob: f64 = f.get(3)?.parse().ok()?;
                    (i < INPUTS && knob.is_finite()).then_some((i, (knob.clamp(0.0, 180.0), order == 2)))
                })();
                if let (Some("phase"), Some((i, p))) = (f.first().copied(), phase) {
                    self.phase[i].set(p);
                }
                // `on <input> <eq> <polarity> <phase>` (0/1 each)
                let on = (|| {
                    let i: usize = f.get(1)?.parse().ok()?;
                    let flag = |k: usize| f.get(k).map(|v| *v == "1");
                    (i < INPUTS).then_some((i, flag(2)?, flag(3)?, flag(4)?))
                })();
                if let (Some("on"), Some((i, eq, pol, ph))) = (f.first().copied(), on) {
                    self.on[i].set(eq);
                    self.polarity[i].set(pol);
                    self.phase_on[i].set(ph);
                }
            }
        }
        *self.file.borrow_mut() = Some(path);
        self.refresh();
        for input in 0..INPUTS {
            for band in 0..4 {
                self.upload(input, band);
            }
            if input < MIC {
                self.upload_phase(input);
            }
        }
    }

    fn save(&self) {
        let Some(path) = self.file.borrow().clone() else { return };
        let mut out = String::new();
        for (i, bands) in self.bands.borrow().iter().enumerate() {
            for (n, b) in bands.iter().enumerate() {
                let _ = writeln!(out, "band {i} {n} {} {} {} {}", b.kind.id(), b.freq, b.gain_db, b.q);
            }
        }
        for (i, p) in self.phase.iter().enumerate() {
            let (knob, second) = p.get();
            let _ = writeln!(out, "phase {i} {} {knob}", if second { 2 } else { 1 });
            let b = |c: &Cell<bool>| u8::from(c.get());
            let _ = writeln!(out, "on {i} {} {} {}", b(&self.on[i]), b(&self.polarity[i]), b(&self.phase_on[i]));
        }
        if let Err(e) = std::fs::write(&path, out) {
            eprintln!("idmix: saving the EQ failed: {e}");
        }
    }

    fn refresh(&self) {
        self.loading.set(true);
        let bands = self.bands.borrow();
        for (k, (kind, freq, gain, q)) in self.widgets.borrow().iter().enumerate() {
            let b = bands[k / 4][k % 4];
            kind.set_selected(TYPES.iter().position(|t| t.1 == b.kind).unwrap_or(1) as u32);
            freq.set_value(b.freq.log10());
            gain.set_value(b.gain_db);
            q.set_value(b.q);
        }
        drop(bands);
        for (i, eq, phase) in self.switches.borrow().iter() {
            eq.set_active(self.on[*i].get());
            if let Some((pol, ph)) = phase {
                pol.set_active(self.polarity[*i].get());
                ph.set_active(self.phase_on[*i].get());
            }
        }
        for (i, (knob, order)) in self.phase_widgets.borrow().iter().enumerate() {
            let (k, second) = self.phase[i].get();
            knob.set_value(k);
            order.set_selected(u32::from(second));
        }
        self.loading.set(false);
        for g in self.graphs.borrow().iter() {
            g.queue_draw();
        }
    }

    /// The band point within reach of (x, y): (band, point x, point y).
    fn point_at(&self, input: usize, x: f64, y: f64, w: f64, h: f64) -> Option<(usize, f64, f64)> {
        let bands = self.bands.borrow()[input];
        (0..4)
            .map(|n| {
                let b = bands[n];
                let (bx, by) = (x_of(b.freq, w), y_of(if has_gain(b.kind) { b.gain_db } else { 0.0 }, h));
                (n, (bx - x).hypot(by - y), bx, by)
            })
            .min_by(|p, q| p.1.total_cmp(&q.1))
            .filter(|p| p.1 <= 16.0)
            .map(|(n, _, bx, by)| (n, bx, by))
    }

    /// Frequency-response curve with one draggable point per band: left/right sets the
    /// frequency, up/down the gain (shelves and bells). Shift + drag or the wheel over a point
    /// changes Q.
    fn graph(self: &Rc<Self>, input: usize) -> gtk::DrawingArea {
        let area = gtk::DrawingArea::builder().content_height(180).hexpand(true).margin_top(6).margin_bottom(6).build();
        let me = self.clone();
        area.set_draw_func(move |_, cr, w, h| {
            let (w, h) = (f64::from(w), f64::from(h));
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.25);
            cr.rectangle(0.0, 0.0, w, h);
            let _ = cr.fill();
            // Grid: 100 Hz, 1 kHz, 10 kHz; 0 and ±6 dB.
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.12);
            cr.set_line_width(1.0);
            for f in [100.0, 1000.0, 10000.0] {
                cr.move_to(x_of(f, w).round() + 0.5, 0.0);
                cr.line_to(x_of(f, w).round() + 0.5, h);
            }
            for db in [-6.0, 0.0, 6.0] {
                cr.move_to(0.0, y_of(db, h).round() + 0.5);
                cr.line_to(w, y_of(db, h).round() + 0.5);
            }
            let _ = cr.stroke();
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.45);
            cr.set_font_size(10.0);
            for (f, t) in [(100.0, "100"), (1000.0, "1k"), (10000.0, "10k")] {
                cr.move_to(x_of(f, w) + 3.0, h - 4.0);
                let _ = cr.show_text(t);
            }
            for (db, t) in [(6.0, "+6"), (-6.0, "−6")] {
                cr.move_to(3.0, y_of(db, h) - 3.0);
                let _ = cr.show_text(t);
            }
            let bands = me.bands.borrow()[input];
            let coeffs = bands.map(|b| idmix_core::dsp::svf(&b, GRAPH_FS));
            let on = me.on[input].get();
            if on {
                cr.set_source_rgb(0.35, 0.65, 1.0);
            } else {
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.35);
            }
            cr.set_line_width(2.0);
            let mut px = 0.0;
            while px <= w {
                let f = freq_of(px, w);
                let db: f64 = coeffs.iter().map(|c| 20.0 * idmix_core::dsp::magnitude(*c, f, GRAPH_FS).max(1e-6).log10()).sum();
                let y = y_of(db.clamp(-DB_SPAN * 1.5, DB_SPAN * 1.5), h);
                if px == 0.0 {
                    cr.move_to(px, y);
                } else {
                    cr.line_to(px, y);
                }
                px += 2.0;
            }
            let _ = cr.stroke();
            for (n, b) in bands.iter().enumerate() {
                let (x, y) = (x_of(b.freq, w), y_of(if has_gain(b.kind) { b.gain_db } else { 0.0 }, h));
                let (r, g, bl) = BAND_COLOURS[n];
                cr.set_source_rgba(r, g, bl, if on { 1.0 } else { 0.5 });
                cr.arc(x, y, 8.0, 0.0, std::f64::consts::TAU);
                let _ = cr.fill();
                cr.set_source_rgb(0.0, 0.0, 0.0);
                cr.set_font_size(11.0);
                cr.move_to(x - 3.5, y + 4.0);
                let _ = cr.show_text(&(n + 1).to_string());
            }
        });

        let drag = gtk::GestureDrag::new();
        let active: Rc<Cell<Option<DragStart>>> = Rc::default();
        let (me, a) = (self.clone(), active.clone());
        drag.connect_drag_begin(move |g, x, y| {
            let Some(widget) = g.widget() else { return };
            let (w, h) = (f64::from(widget.width()), f64::from(widget.height()));
            let shift = g.current_event_state().contains(gtk::gdk::ModifierType::SHIFT_MASK);
            a.set(me.point_at(input, x, y, w, h).map(|(band, x, y)| DragStart {
                band,
                x,
                y,
                q: me.bands.borrow()[input][band].q,
                offset: (0.0, 0.0),
                shift,
            }));
        });
        let (me, a) = (self.clone(), active.clone());
        drag.connect_drag_update(move |g, dx, dy| {
            let (Some(mut st), Some(widget)) = (a.get(), g.widget()) else { return };
            let (w, h) = (f64::from(widget.width()), f64::from(widget.height()));
            let shift = g.current_event_state().contains(gtk::gdk::ModifierType::SHIFT_MASK);
            if shift != st.shift {
                // Pressing or releasing Shift restarts the drag here, so the point doesn't jump.
                let b = me.bands.borrow()[input][st.band];
                st = DragStart {
                    x: x_of(b.freq, w),
                    y: y_of(if has_gain(b.kind) { b.gain_db } else { 0.0 }, h),
                    q: b.q,
                    offset: (dx, dy),
                    shift,
                    ..st
                };
                a.set(Some(st));
            }
            let (dx, dy) = (dx - st.offset.0, dy - st.offset.1);
            {
                let mut bands = me.bands.borrow_mut();
                let b = &mut bands[input][st.band];
                if shift {
                    // Shift + drag: up narrows (higher Q), down widens; one octave of Q per 60 px.
                    b.q = round_q(st.q * 2f64.powf(-dy / 60.0));
                } else {
                    b.freq = freq_of(st.x + dx, w).clamp(20.0, 20000.0).round();
                    if has_gain(b.kind) {
                        let db = (1.0 - (st.y + dy) / (h / 2.0)) * DB_SPAN;
                        b.gain_db = (db.clamp(-GAIN_DB, GAIN_DB) * 2.0).round() / 2.0;
                    }
                }
            }
            me.refresh();
            me.changed(input, st.band);
        });
        drag.connect_drag_end(move |_, _, _| active.set(None));
        area.add_controller(drag);

        // Mouse wheel over a point changes its Q; elsewhere the page scrolls as usual.
        let pointer: Rc<Cell<(f64, f64)>> = Rc::new(Cell::new((-100.0, -100.0)));
        let motion = gtk::EventControllerMotion::new();
        let p = pointer.clone();
        motion.connect_motion(move |_, x, y| p.set((x, y)));
        area.add_controller(motion);
        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        let me = self.clone();
        scroll.connect_scroll(move |c, _, dy| {
            let Some(widget) = c.widget() else { return gtk::glib::Propagation::Proceed };
            let (x, y) = pointer.get();
            let (w, h) = (f64::from(widget.width()), f64::from(widget.height()));
            let Some((n, _, _)) = me.point_at(input, x, y, w, h) else { return gtk::glib::Propagation::Proceed };
            {
                let mut bands = me.bands.borrow_mut();
                let b = &mut bands[input][n];
                // Wheel up = narrower (higher Q), a sixth of an octave of Q per notch.
                b.q = round_q(b.q * 2f64.powf(-dy / 6.0));
            }
            me.refresh();
            me.changed(input, n);
            gtk::glib::Propagation::Stop
        });
        area.add_controller(scroll);
        self.graphs.borrow_mut().push(area.clone());
        area
    }

    /// Polarity and variable phase for a mic input (one DSP slot on the iD2).
    /// Returns the polarity and variable-phase switches and the group.
    fn phase_group(
        self: &Rc<Self>,
        page: &adw::PreferencesPage,
        input: usize,
    ) -> (adw::SwitchRow, adw::SwitchRow, adw::PreferencesGroup) {
        let g = adw::PreferencesGroup::builder()
            .title(format!("{} phase", input_name(input as u8)))
            .description("Saved by idmix and sent to the iD2 when it connects (the iD2 can't report them).")
            .build();
        page.add(&g);
        let pol = adw::SwitchRow::builder().use_markup(false).title("Polarity inversion (180°)").build();
        let me = self.clone();
        pol.connect_active_notify(move |r| {
            if me.loading.get() {
                return;
            }
            me.polarity[input].set(r.is_active());
            me.upload_phase(input);
            me.save();
        });
        g.add(&pol);
        let on = adw::SwitchRow::builder()
            .use_markup(false)
            .title("Variable phase")
            .subtitle("Shifts the phase over a frequency band set by the knob; the level stays the same")
            .build();
        let me = self.clone();
        on.connect_active_notify(move |r| {
            if me.loading.get() {
                return;
            }
            me.phase_on[input].set(r.is_active());
            me.upload_phase(input);
            me.save();
        });
        g.add(&on);
        let knob = crate::slider(0.0, 180.0, 1.0);
        knob.set_hexpand(true);
        knob.set_draw_value(true);
        knob.set_value_pos(gtk::PositionType::Right);
        knob.set_format_value_func(|_, v| format!("{v:.0}°"));
        let me = self.clone();
        knob.connect_value_changed(move |s| {
            if me.loading.get() {
                return;
            }
            me.phase[input].set((s.value().round(), me.phase[input].get().1));
            if me.phase_on[input].get() {
                me.upload_phase(input);
            }
            me.save();
        });
        let row = adw::ActionRow::builder().use_markup(false).title("Phase").build();
        row.add_suffix(&knob);
        g.add(&row);
        let order = adw::ComboRow::builder()
            .use_markup(false)
            .title("Filter")
            .model(&gtk::StringList::new(&["First order", "Second order"]))
            .build();
        let me = self.clone();
        order.connect_selected_notify(move |r| {
            if me.loading.get() {
                return;
            }
            me.phase[input].set((me.phase[input].get().0, r.selected() == 1));
            if me.phase_on[input].get() {
                me.upload_phase(input);
            }
            me.save();
        });
        g.add(&order);
        self.phase_widgets.borrow_mut().push((knob, order));
        (pol, on, g)
    }

    /// Adds the "<input> phase" (mic inputs only) and "<input> EQ" groups to `page`; returns them.
    pub fn group(self: &Rc<Self>, page: &adw::PreferencesPage, input: usize) -> Vec<adw::PreferencesGroup> {
        let phase = (input < MIC).then(|| self.phase_group(page, input));
        let g = adw::PreferencesGroup::builder()
            .title(format!("{} EQ", input_name(input as u8)))
            .description("Saved by idmix and sent to the iD2 when it connects (the iD2 can't report its EQ).")
            .build();
        page.add(&g);
        let on = adw::SwitchRow::builder().use_markup(false).title("EQ").build();
        let me = self.clone();
        on.connect_active_notify(move |r| {
            if !me.loading.get() {
                me.set_on(input, r.is_active());
            }
        });
        self.switches.borrow_mut().push((input, on.clone(), phase.as_ref().map(|p| (p.0.clone(), p.1.clone()))));
        g.add(&on);
        g.add(&self.graph(input));
        for band in 0..4 {
            let expander = adw::ExpanderRow::builder().use_markup(false).title(format!("Band {}", band + 1)).build();
            let kind = adw::ComboRow::builder()
                .use_markup(false)
                .title("Type")
                .model(&gtk::StringList::new(&TYPES.map(|t| t.0)))
                .build();
            let me = self.clone();
            kind.connect_selected_notify(move |r| {
                if me.loading.get() {
                    return;
                }
                if let Some(t) = TYPES.get(r.selected() as usize) {
                    me.bands.borrow_mut()[input][band].kind = t.1;
                    me.changed(input, band);
                }
            });
            expander.add_row(&kind);
            // Frequency on a log scale: the slider holds log10(Hz).
            let freq = self.slider_row(&expander, "Frequency", (20f64.log10(), 20000f64.log10(), 0.005), |v| {
                let hz = 10f64.powf(v);
                if hz >= 1000.0 { format!("{:.2} kHz", hz / 1000.0) } else { format!("{hz:.0} Hz") }
            });
            let me = self.clone();
            freq.connect_value_changed(move |s| {
                if me.loading.get() {
                    return;
                }
                me.bands.borrow_mut()[input][band].freq = 10f64.powf(s.value()).round();
                me.changed(input, band);
            });
            let gain = self.slider_row(&expander, "Gain", (-GAIN_DB, GAIN_DB, 0.5), |v| format!("{v:+.1} dB"));
            let me = self.clone();
            gain.connect_value_changed(move |s| {
                if me.loading.get() {
                    return;
                }
                me.bands.borrow_mut()[input][band].gain_db = s.value();
                me.changed(input, band);
            });
            let q = self.slider_row(&expander, "Q", (0.5, 12.0, 0.05), |v| format!("{v:.2}"));
            let me = self.clone();
            q.connect_value_changed(move |s| {
                if me.loading.get() {
                    return;
                }
                me.bands.borrow_mut()[input][band].q = s.value();
                me.changed(input, band);
            });
            g.add(&expander);
            self.widgets.borrow_mut().push((kind, freq, gain, q));
        }
        self.refresh();
        phase.map(|p| p.2).into_iter().chain([g]).collect()
    }

    fn slider_row(&self, parent: &adw::ExpanderRow, title: &str, range: (f64, f64, f64), fmt: fn(f64) -> String) -> gtk::Scale {
        let s = crate::slider(range.0, range.1, range.2);
        s.set_hexpand(true);
        s.set_draw_value(true);
        s.set_value_pos(gtk::PositionType::Right);
        s.set_format_value_func(move |_, v| fmt(v));
        let row = adw::ActionRow::builder().use_markup(false).title(title).build();
        row.add_suffix(&s);
        parent.add_row(&row);
        s
    }
}
