use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;

use gtk::cairo::{Context, Extend, Filter, Format, ImageSurface, Matrix, Operator};
use gtk::prelude::*;
use idmix_core::analysis::{BANDS, FLOOR, Levels};

use super::{Frame, Palette, Settings, Tab};

const GAP: i32 = 8;
const PHASE_HEIGHT: i32 = 34;
const MIN_ROW: i32 = 238;
const HISTORY: usize = 2048;
const PHOSPHOR: i32 = 512;
const GROUND: f64 = 17.0 / 255.0;
const INK: f64 = 0.83;
const TRACE: (f64, f64, f64) = (0.22, 0.92, 0.98);
const SPECTRO_LEFT: i32 = 46;
const SPECTRO_TOP: i32 = 12;
const SPECTRO_H_MARGIN: i32 = SPECTRO_LEFT + 75;
const SPECTRO_V_MARGIN: i32 = SPECTRO_TOP + 22;
const CURSOR_HELP: &str = "Use the arrow keys to move the note cursor. Press Escape to clear it.";
const BANDS_HZ: [f64; BANDS] = [
    20., 25., 31.5, 40., 50., 63., 80., 100., 125., 160., 200., 250., 315., 400., 500., 630., 800.,
    1000., 1250., 1600., 2000., 2500., 3150., 4000., 5000., 6300., 8000., 10000., 12500., 16000.,
    20000., 25400., 32000., 40000., 51000., 64000.,
];

pub(super) struct Plot {
    pub widget: gtk::Box,
    stack: gtk::Stack,
    overview: gtk::Overlay,
    overview_plots: [gtk::DrawingArea; 3],
    vector: gtk::DrawingArea,
    spectrum: gtk::DrawingArea,
    cursor: Rc<Cell<Option<(f64, f64)>>>,
    numbers: Rc<Numbers>,
    state: Rc<RefCell<State>>,
}

#[derive(Default)]
struct State {
    session: Option<(u64, bool)>,
    levels: Option<Levels>,
    rate: f64,
    scope: Scope,
    xy: bool,
    phase: bool,
    vector_value: Option<i32>,
    history: History,
    spectro: Spectro,
}

impl Plot {
    pub fn new(reset: impl Fn() + 'static) -> Self {
        let state = Rc::new(RefCell::new(State::default()));
        let numbers = Rc::new(Numbers::new(reset));
        let (overview, overview_plots) = overview(&state, &numbers);
        let vector = area("Mid and side vector scope");
        let state_ = state.clone();
        vector.set_draw_func(move |_, cr, w, h| {
            let state = state_.borrow();
            draw_scope(cr, w, h, &state, state.phase);
        });

        let spectrum = area("Spectroscope");
        let cursor = Rc::new(Cell::new(None));
        let state_ = state.clone();
        let cursor_ = cursor.clone();
        spectrum.set_draw_func(move |widget, cr, w, h| {
            let State {
                history, spectro, ..
            } = &mut *state_.borrow_mut();
            draw_spectrum(
                cr,
                w,
                h,
                widget.scale_factor(),
                history,
                spectro,
                cursor_.get(),
            );
            if widget.has_visible_focus() {
                cr.set_line_width(2.0);
                cr.set_source_rgb(0.89, 0.137, 0.102);
                cr.rectangle(1.0, 1.0, f64::from(w - 2), f64::from(h - 2));
                let _ = cr.stroke();
            }
        });
        let motion = gtk::EventControllerMotion::new();
        let cursor_ = cursor.clone();
        let state_ = state.clone();
        motion.connect_motion(move |motion, x, y| {
            if state_.borrow().spectro.note_cursor
                && let Some(widget) = motion.widget()
            {
                let w = f64::from((widget.width() - SPECTRO_H_MARGIN).max(1));
                let h = f64::from((widget.height() - SPECTRO_V_MARGIN).max(1));
                let (x, y) = (
                    (x - f64::from(SPECTRO_LEFT)) / w,
                    (y - f64::from(SPECTRO_TOP)) / h,
                );
                cursor_
                    .set(((0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y)).then_some((x, y)));
                widget.queue_draw();
            }
        });
        let cursor_ = cursor.clone();
        motion.connect_leave(move |motion| {
            if cursor_.take().is_some()
                && let Some(widget) = motion.widget()
            {
                widget.queue_draw();
            }
        });
        spectrum.add_controller(motion);
        let keys = gtk::EventControllerKey::new();
        let cursor_ = cursor.clone();
        let state_ = state.clone();
        keys.connect_key_pressed(move |keys, key, _, _| {
            use gtk::{gdk::Key, glib::Propagation};
            let Some(widget) = keys.widget() else {
                return Propagation::Proceed;
            };
            let s = state_.borrow().spectro;
            if !s.note_cursor {
                return Propagation::Proceed;
            }
            let (x, y) = cursor_.get().unwrap_or((0.5, 0.5));
            let next = match key {
                Key::Left => Some((x - 0.025, y)),
                Key::Right => Some((x + 0.025, y)),
                Key::Up => Some((x, y - 0.025)),
                Key::Down => Some((x, y + 0.025)),
                Key::Escape => None,
                _ => return Propagation::Proceed,
            }
            .map(|(x, y)| (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0)));
            cursor_.set(next);
            let description = next.map(|(_, y)| note(s.frequency_at(y)));
            widget.update_property(&[gtk::accessible::Property::Description(
                description.as_deref().unwrap_or(CURSOR_HELP),
            )]);
            widget.queue_draw();
            Propagation::Stop
        });
        spectrum.add_controller(keys);
        let focus = gtk::EventControllerFocus::new();
        let cursor_ = cursor.clone();
        focus.connect_leave(move |focus| {
            cursor_.set(None);
            if let Some(widget) = focus.widget() {
                widget.queue_draw();
            }
        });
        focus.connect_enter(|focus| {
            if let Some(widget) = focus.widget() {
                widget.queue_draw();
            }
        });
        spectrum.add_controller(focus);

        let stack = gtk::Stack::new();
        stack.set_hexpand(true);
        stack.set_vexpand(true);
        stack.set_hhomogeneous(false);
        stack.set_vhomogeneous(false);
        stack.add_child(&overview);
        stack.add_child(&vector);
        stack.add_child(&spectrum);
        let widget = gtk::Box::new(gtk::Orientation::Vertical, 0);
        widget.append(&stack);
        Self {
            widget,
            stack,
            overview,
            overview_plots,
            vector,
            spectrum,
            cursor,
            numbers,
            state,
        }
    }

    pub fn update(&self, tab: Tab, settings: &Settings, frame: &mut Frame) {
        let mut state = self.state.borrow_mut();
        let session = (frame.generation, frame.live);
        if state.session != Some(session) {
            state.session = Some(session);
            state.scope = Scope::default();
            state.history = History::default();
            self.cursor.set(None);
        }
        state.levels = frame.live.then_some(frame.levels);
        state.rate = if frame.rate > 0.0 {
            frame.rate
        } else {
            48_000.0
        };
        let is_vector = matches!(&tab, Tab::Vector);
        match tab {
            Tab::Meters => (),
            Tab::Idlyser | Tab::Vector => {
                let xy = is_vector && settings.xy_mode;
                if state.xy != xy {
                    state.xy = xy;
                    self.vector
                        .update_property(&[gtk::accessible::Property::Label(if xy {
                            "Left and right vector scope"
                        } else {
                            "Mid and side vector scope"
                        })]);
                }
                let phase_changed = state.phase != settings.phase_meter;
                state.phase = settings.phase_meter;
                let release = if is_vector { settings.release } else { 1.0 };
                state.scope.update(&frame.trace, release);
                frame.trace.clear();
                if is_vector {
                    self.stack.set_visible_child(&self.vector);
                    let correlation = state
                        .levels
                        .map(|l| (l.correlation * 1000.0).round() as i32);
                    if phase_changed || correlation != state.vector_value {
                        if settings.phase_meter {
                            let value = correlation.map_or_else(
                                || "unavailable".into(),
                                |v| format!("{:.3}", f64::from(v) / 1000.0),
                            );
                            self.vector
                                .update_property(&[gtk::accessible::Property::Description(
                                    &format!("Stereo correlation: {value}"),
                                )]);
                        } else if phase_changed {
                            self.vector
                                .reset_property(gtk::AccessibleProperty::Description);
                        }
                        state.vector_value = correlation;
                    }
                    self.vector.queue_draw();
                } else {
                    self.stack.set_visible_child(&self.overview);
                    self.numbers.update(state.levels.as_ref());
                    for plot in &self.overview_plots {
                        plot.queue_draw();
                    }
                }
            }
            Tab::Spectroscope => {
                self.stack.set_visible_child(&self.spectrum);
                let (low, high) = settings.frequencies(state.rate);
                let spectro = Spectro {
                    low,
                    high,
                    grid: settings.grid,
                    note_cursor: settings.note_cursor,
                    seconds: (HISTORY as f64 / settings.speed as f64).round() as u32,
                    style: SpectrumStyle {
                        reference: settings.reference,
                        range: settings.range,
                        curve: settings.curve,
                        palette: match settings.palette {
                            Palette::Heat => 0,
                            Palette::Ice => 1,
                            Palette::Grayscale => 2,
                        },
                    },
                };
                if (state.spectro.low, state.spectro.high) != (low, high) {
                    self.spectrum
                        .update_property(&[gtk::accessible::Property::Label(&format!(
                            "Spectroscope, {low:.0} to {high:.0} hertz"
                        ))]);
                }
                let overlay_changed = state.spectro != spectro;
                if state.spectro.note_cursor != spectro.note_cursor {
                    self.spectrum.set_focusable(spectro.note_cursor);
                    if spectro.note_cursor {
                        self.spectrum
                            .update_property(&[gtk::accessible::Property::Description(
                                CURSOR_HELP,
                            )]);
                    } else {
                        self.spectrum
                            .reset_property(gtk::AccessibleProperty::Description);
                        self.cursor.set(None);
                    }
                }
                state.spectro = spectro;
                if state.history.update(&mut frame.columns, spectro.style) || overlay_changed {
                    self.spectrum.queue_draw();
                }
            }
        }
    }
}

fn area(label: &str) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::new();
    area.set_hexpand(true);
    area.set_vexpand(true);
    area.set_accessible_role(gtk::AccessibleRole::Img);
    area.update_property(&[gtk::accessible::Property::Label(label)]);
    area
}

fn overview(
    state: &Rc<RefCell<State>>,
    numbers: &Rc<Numbers>,
) -> (gtk::Overlay, [gtk::DrawingArea; 3]) {
    let spectrum = area("One-third-octave spectrum, 0 to minus 50 decibels");
    spectrum.set_content_height(100);
    let state_ = state.clone();
    spectrum.set_draw_func(move |_, cr, w, h| draw_bars(cr, w, h, &state_.borrow(), true));
    let scope = area("Mid and side vector scope");
    scope.set_hexpand(false);
    let state_ = state.clone();
    scope.set_draw_func(move |_, cr, w, h| draw_scope(cr, w, h, &state_.borrow(), true));
    let bars = area("Stereo peak and RMS, 0 to minus 60 decibels");
    bars.set_content_width(130);
    let state_ = state.clone();
    bars.set_draw_func(move |_, cr, w, h| draw_bars(cr, w, h, &state_.borrow(), false));
    let bottom = gtk::Box::new(gtk::Orientation::Horizontal, GAP);
    bottom.set_vexpand(false);
    bottom.append(&scope);
    bottom.append(&bars);
    numbers.widget.set_hexpand(false);
    bottom.append(&numbers.widget);
    scope.set_size_request(MIN_ROW - PHASE_HEIGHT - GAP, MIN_ROW);
    numbers.widget.set_size_request(220, -1);
    let content = gtk::Box::new(gtk::Orientation::Vertical, GAP);
    content.append(&spectrum);
    content.append(&bottom);

    // Read the available area without routing the plots' content requests back into the sizing formula.
    let sizing = gtk::DrawingArea::new();
    sizing.set_can_target(false);
    let numbers = numbers.clone();
    let scope_ = scope.clone();
    sizing.connect_resize(move |_, w, h| {
        let row = ((f64::from(h) * 0.53).min(f64::from(w - 144) / 1.9) as i32).max(MIN_ROW);
        let width = (f64::from(row) * 0.92) as i32;
        let scope = scope_.clone();
        let numbers = numbers.clone();
        gtk::glib::idle_add_local_once(move || {
            scope.set_size_request(row - PHASE_HEIGHT - GAP, row);
            numbers.widget.set_size_request(width, -1);
            numbers.resize(row);
        });
    });
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&sizing));
    overlay.add_overlay(&content);
    (overlay, [spectrum, scope, bars])
}

struct Number {
    title: gtk::Label,
    value: gtk::Label,
    shown: Cell<Option<i32>>,
}

struct Numbers {
    widget: gtk::Box,
    cells: Vec<Number>,
    loudness: gtk::Label,
    reset: gtk::Button,
    scale_row: Cell<i32>,
}

impl Numbers {
    fn new(reset: impl Fn() + 'static) -> Self {
        let widget = gtk::Box::new(gtk::Orientation::Vertical, 4);
        let mut cells = Vec::new();
        for names in [
            &["Peak L", "Peak R"][..],
            &["True peak L", "True peak R"],
            &["RMS L", "RMS R"],
            &["Stereo correlation"],
        ] {
            widget.append(&Self::row(names, &mut cells));
        }
        widget.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        let header = gtk::Box::new(gtk::Orientation::Horizontal, GAP);
        let loudness = readout_label("Loudness (LUFS)", "small-label");
        loudness.set_hexpand(true);
        let button = gtk::Button::with_label("Reset");
        button.add_css_class("chip");
        button.set_sensitive(false);
        button.set_tooltip_text(Some("Reset integrated loudness and true peak"));
        button.update_property(&[gtk::accessible::Property::Label(
            "Reset integrated loudness and true peak",
        )]);
        button.connect_clicked(move |_| reset());
        header.append(&loudness);
        header.append(&button);
        widget.append(&header);
        widget.append(&Self::row(
            &["Momentary", "Short-term", "Integrated"],
            &mut cells,
        ));
        Self {
            widget,
            cells,
            loudness,
            reset: button,
            scale_row: Cell::new(MIN_ROW),
        }
    }

    fn row(names: &[&str], cells: &mut Vec<Number>) -> gtk::Box {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, GAP);
        row.set_homogeneous(true);
        row.set_vexpand(true);
        for name in names {
            let cell = gtk::Box::new(gtk::Orientation::Vertical, 0);
            cell.set_valign(gtk::Align::Center);
            let title = readout_label(name, "dim-label-s");
            let value = readout_label("—", "heading-l");
            cell.append(&title);
            cell.append(&value);
            row.append(&cell);
            cells.push(Number {
                title,
                value,
                shown: Cell::new(None),
            });
        }
        row
    }

    fn resize(&self, row: i32) {
        if self.scale_row.replace(row) == row {
            return;
        }
        let attrs = gtk::pango::AttrList::new();
        attrs.insert(gtk::pango::AttrFloat::new_scale(
            (f64::from(row) / f64::from(MIN_ROW)).min(1.8),
        ));
        self.loudness.set_attributes(Some(&attrs));
        for number in &self.cells {
            number.title.set_attributes(Some(&attrs));
            number.value.set_attributes(Some(&attrs));
        }
    }

    fn update(&self, levels: Option<&Levels>) {
        self.reset.set_sensitive(levels.is_some());
        let readings = levels.map(|l| {
            [
                l.peak_hold[0],
                l.peak_hold[1],
                l.true_peak[0],
                l.true_peak[1],
                l.rms[0],
                l.rms[1],
                l.correlation,
                l.lufs_momentary,
                l.lufs_short_term,
                l.lufs_integrated,
            ]
        });
        for (i, cell) in self.cells.iter().enumerate() {
            let (digits, scale, unit) = match i {
                2 | 3 => (2, 100.0, " dBTP"),
                6 => (3, 1000.0, ""),
                7.. => (1, 10.0, ""),
                _ => (2, 100.0, " dB"),
            };
            let next = readings
                .map(|r| r[i])
                .filter(|&v| v > FLOOR && v.is_finite())
                .map(|v| (v * scale).round() as i32);
            if cell.shown.replace(next) != next {
                if let Some(value) = next {
                    cell.value.set_label(&format!(
                        "{:.*}{unit}",
                        digits,
                        f64::from(value) / f64::from(scale)
                    ));
                } else {
                    cell.value.set_label("—");
                }
                if matches!(i, 2 | 3) {
                    if next.is_some_and(|v| v > -100) {
                        cell.value.add_css_class("warning");
                    } else {
                        cell.value.remove_css_class("warning");
                    }
                }
            }
        }
    }
}

fn readout_label(text: &str, class: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class(class);
    label.set_xalign(0.0);
    label
}

#[derive(Default)]
struct Scope {
    mask: Option<ImageSurface>,
    last: Option<(Instant, [f32; 2])>,
    release: f64,
}

impl Scope {
    fn update(&mut self, points: &[[f32; 2]], release: f64) {
        self.release = release;
        let Some(&first) = points.first() else {
            return;
        };
        let now = Instant::now();
        if self.mask.is_none() {
            self.mask = ImageSurface::create(Format::A8, PHOSPHOR, PHOSPHOR).ok();
        }
        let Some(mask) = &self.mask else {
            return;
        };
        let Ok(cr) = Context::new(mask) else {
            return;
        };
        let decay = self.decay(now);
        if decay < 1.0 {
            cr.set_operator(Operator::DestOut);
            cr.set_source_rgba(0.0, 0.0, 0.0, 1.0 - decay);
            let _ = cr.paint();
        }
        cr.set_operator(Operator::Over);
        cr.set_source_rgb(1.0, 1.0, 1.0);
        cr.set_line_width(1.4);
        cr.set_line_cap(gtk::cairo::LineCap::Round);
        let mid = f64::from(PHOSPHOR) / 2.0;
        let position = |[x, y]: [f32; 2]| (mid + mid * f64::from(x), mid - mid * f64::from(y));
        let previous = self.last.filter(|_| decay > 0.0).map(|(_, p)| p);
        let (x, y) = position(previous.unwrap_or(first));
        cr.move_to(x, y);
        for &p in points {
            let (x, y) = position(p);
            cr.line_to(x, y);
        }
        let _ = cr.stroke();
        self.last = points.last().copied().map(|p| (now, p));
    }

    fn decay(&self, now: Instant) -> f64 {
        self.last.map_or(0.0, |(time, _)| {
            let age = now.duration_since(time).as_secs_f64();
            if age >= 2.0 * self.release {
                0.0
            } else {
                (-4.0 * age / self.release).exp()
            }
        })
    }
}

fn draw_scope(cr: &Context, w: i32, h: i32, state: &State, phase: bool) {
    let (w, h) = (f64::from(w), f64::from(h));
    let extra = if phase {
        f64::from(PHASE_HEIGHT + GAP)
    } else {
        0.0
    };
    let size = w.min(h - extra);
    if size < 12.0 {
        return;
    }
    let left = (w - size) / 2.0;
    let top = (h - size - extra) / 2.0;
    let mid = size / 2.0;
    let (cx, cy) = (left + mid, top + mid);
    let r = mid - 2.0;
    rect(cr, left, top, size, size, (GROUND, GROUND, GROUND));
    if let Some(mask) = &state.scope.mask {
        let opacity = state.scope.decay(Instant::now());
        if opacity > 0.0 {
            let _ = cr.save();
            cr.translate(cx - r, cy - r);
            let scale = 2.0 * r / f64::from(PHOSPHOR);
            cr.scale(scale, scale);
            cr.set_source_rgba(TRACE.0, TRACE.1, TRACE.2, opacity);
            let _ = cr.mask_surface(mask, 0.0, 0.0);
            let _ = cr.restore();
        }
    }
    let point = |x: f64, y: f64| (cx + x * r, cy - y * r);
    line(cr, point(-1., 0.), point(1., 0.), 0.26);
    line(cr, point(0., -1.), point(0., 1.), 0.26);
    let edges = if state.xy {
        [(-1., 1.), (1., 1.), (1., -1.), (-1., -1.)]
    } else {
        [(0., 1.), (1., 0.), (0., -1.), (-1., 0.)]
    };
    cr.move_to(cx + edges[0].0 * r, cy - edges[0].1 * r);
    for (x, y) in &edges[1..] {
        cr.line_to(cx + x * r, cy - y * r);
    }
    cr.close_path();
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.32);
    let _ = cr.stroke();
    line(cr, point(-0.65, -0.65), point(0.65, 0.65), 0.15);
    line(cr, point(-0.65, 0.65), point(0.65, -0.65), 0.15);
    axis_font(cr);
    axis(
        cr,
        if state.xy { "L" } else { "M" },
        cx + 9.0,
        top + 12.0,
        0.0,
    );
    axis(
        cr,
        if state.xy { "R" } else { "S" },
        left + size - 12.0,
        cy - 10.0,
        0.5,
    );
    if phase {
        let y = top + size + f64::from(GAP);
        let x = left + 14.0;
        let span = size - 28.0;
        rect(
            cr,
            left,
            y,
            size,
            f64::from(PHASE_HEIGHT),
            (GROUND, GROUND, GROUND),
        );
        rect(cr, x, y + 6.0, span, 8.0, (0.23, 0.23, 0.23));
        if let Some(levels) = state.levels {
            let offset = f64::from(levels.correlation).clamp(-1.0, 1.0) * span / 2.0;
            let color = if offset < 0.0 {
                (0.96, 0.77, 0.0)
            } else {
                TRACE
            };
            rect(
                cr,
                x + span / 2.0 + offset.min(0.0),
                y + 6.0,
                offset.abs(),
                8.0,
                color,
            );
        }
        for (i, label) in ["−1", "0", "+1"].iter().enumerate() {
            let x = x + i as f64 * span / 2.0;
            line(cr, (x, y + 5.0), (x, y + 16.0), 0.66);
            axis(cr, label, x, y + 25.0, 0.5);
        }
    }
}

fn draw_bars(cr: &Context, w: i32, h: i32, state: &State, bands: bool) {
    let (w, h) = (f64::from(w), f64::from(h));
    background(cr);
    let (x, y, width, height) = (33.0, 12.0, w - 42.0, h - 34.0);
    if width <= 0.0 || height <= 0.0 {
        return;
    }
    axis_font(cr);
    let (range, step) = if bands { (50, 10) } else { (60, 15) };
    let count = if bands {
        BANDS_HZ.partition_point(|&hz| hz <= state.rate / 2.0)
    } else {
        4
    };
    let lane = width / count.max(1) as f64;
    for db in (0..=range).step_by(step) {
        let py = y + f64::from(db) / f64::from(range) * height;
        line(
            cr,
            (x, py),
            (x + width, py),
            if db == 0 { 0.4 } else { 0.22 },
        );
        axis(cr, &(-db).to_string(), x - 5.0, py, 1.0);
    }
    for i in 0..count {
        let px = x + (i as f64 + 0.5) * lane;
        if bands {
            if i % 7 == 0 {
                line(cr, (px, y), (px, y + height), 0.16);
                axis(cr, &frequency(BANDS_HZ[i]), px, y + height + 12.0, 0.5);
            }
        } else {
            axis(cr, ["RMS", "L", "R", "RMS"][i], px, y + height + 12.0, 0.5);
        }
    }
    let Some(levels) = state.levels else {
        return;
    };
    let zones = crate::meter::zones();
    let range = f64::from(range);
    let n = (height / 5.0).floor().max(1.0) as usize;
    let pitch = height / n as f64;
    for i in 0..count {
        let rms = !bands && (i == 0 || i == 3);
        let (value, hold) = if bands {
            (levels.bands[i], levels.band_peaks[i])
        } else if rms {
            (levels.rms[usize::from(i != 0)], FLOOR)
        } else {
            (levels.peak[i - 1], levels.peak_hold[i - 1])
        };
        let lit = ((1.0 + f64::from(value) / range).clamp(0.0, 1.0) * n as f64) as usize;
        let gap = if bands { 2.0 } else { 4.0 };
        let bx = x + i as f64 * lane + gap / 2.0;
        let bw = (lane - gap).max(0.0);
        let zone_at = |db| {
            if db >= zones.red {
                2
            } else {
                usize::from(db >= zones.yellow)
            }
        };
        let mut zone = None;
        for j in 0..lit {
            let current = zone_at(range * ((j + 1) as f64 / n as f64 - 1.0));
            if zone != Some(current) {
                let _ = cr.fill();
                let color = zones.colours[current];
                cr.set_source_rgba(
                    color.red().into(),
                    color.green().into(),
                    color.blue().into(),
                    if rms { 0.67 } else { 1.0 },
                );
                zone = Some(current);
            }
            cr.rectangle(bx, y + height - (j + 1) as f64 * pitch, bw, pitch - 1.0);
        }
        let _ = cr.fill();
        if f64::from(hold) >= -range {
            let py = y + (-f64::from(hold) / range).clamp(0.0, 1.0) * (height - 2.0);
            let c = zones.colours[1];
            rect(
                cr,
                bx,
                py,
                bw,
                2.0,
                (c.red().into(), c.green().into(), c.blue().into()),
            );
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
struct SpectrumStyle {
    reference: f64,
    range: f64,
    curve: f64,
    palette: usize,
}

impl SpectrumStyle {
    fn color(self, t: f64) -> (f64, f64, f64) {
        let v = t.powf(self.curve);
        let ramp = |lo: f64, hi: f64| ((v - lo) / (hi - lo)).clamp(0.0, 1.0);
        match self.palette {
            0 => (
                ramp(0.27, 0.58),
                ramp(0.57, 0.84),
                ramp(0.0, 0.27) * (1.0 - ramp(0.27, 0.57)) + ramp(0.84, 1.0),
            ),
            1 => (ramp(0.62, 1.0), ramp(0.14, 0.85), ramp(0.0, 0.58)),
            _ => (v, v, v),
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
struct Spectro {
    low: f64,
    high: f64,
    grid: bool,
    note_cursor: bool,
    seconds: u32,
    style: SpectrumStyle,
}

impl Spectro {
    fn frequency_at(self, y: f64) -> f64 {
        self.low * ((1.0 - y) * (self.high / self.low).ln()).exp()
    }
}

#[derive(Default)]
struct History {
    // Transposed: a whole frequency column is one contiguous Cairo image scanline.
    columns: Vec<Vec<f32>>,
    next: usize,
    ring: Option<ImageSurface>,
    preview: Option<ImageSurface>,
    style: Option<SpectrumStyle>,
    lut: Vec<[u8; 4]>,
}

impl History {
    fn update(&mut self, columns: &mut Vec<Vec<f32>>, style: SpectrumStyle) -> bool {
        let changed = self.style != Some(style);
        if columns.is_empty() && !changed {
            return false;
        }
        if changed {
            // Color lookup keeps the per-bin hot loop free of exponentiation.
            self.lut.clear();
            self.lut.extend((0..=8192).map(|i| {
                let (r, g, b) = style.color(f64::from(i) / 8192.0);
                u32::from_be_bytes([
                    0,
                    (r * 255.0).round() as u8,
                    (g * 255.0).round() as u8,
                    (b * 255.0).round() as u8,
                ])
                .to_ne_bytes()
            }));
            self.style = Some(style);
        }
        let start = self.next;
        let skip = columns.len().saturating_sub(HISTORY);
        let mut count = 0;
        for column in columns.drain(..).skip(skip) {
            if self.ring.is_none() {
                self.ring =
                    ImageSurface::create(Format::Rgb24, column.len() as i32, HISTORY as i32).ok();
            }
            if self.next == self.columns.len() {
                self.columns.push(column);
            } else {
                self.columns[self.next] = column;
            }
            self.next = (self.next + 1) % HISTORY;
            count += 1;
        }
        if let Some(ring) = &mut self.ring {
            let stride = ring.stride() as usize;
            let rows = ring.width() as usize;
            if let Ok(mut pixels) = ring.data() {
                let (first, count) = if changed {
                    (0, self.columns.len())
                } else {
                    (start, count)
                };
                for i in 0..count {
                    let slot = (first + i) % HISTORY;
                    debug_assert_eq!(self.columns[slot].len(), rows);
                    let (out, _) = pixels[slot * stride..slot * stride + rows * 4].as_chunks_mut::<4>();
                    for (dst, db) in out.iter_mut().zip(&self.columns[slot]) {
                        let t = (1.0 + (f64::from(*db) - style.reference) / style.range)
                            .clamp(0.0, 1.0);
                        dst.copy_from_slice(&self.lut[(t * 8192.0).round() as usize]);
                    }
                }
            }
        }
        self.preview = None;
        true
    }

    fn preview(&mut self, w: i32, h: i32, scale: i32) -> Option<&ImageSurface> {
        let ring = self.ring.as_ref()?;
        let (pw, ph) = (w * scale, h * scale);
        if !self.preview.as_ref().is_some_and(|p| {
            p.width() == pw && p.height() == ph && p.device_scale().0 == f64::from(scale)
        }) {
            // Rasterize now so the GTK render node never retains the mutable ring as a source.
            let image = ImageSurface::create(Format::Rgb24, pw, ph).ok()?;
            image.set_device_scale(f64::from(scale), f64::from(scale));
            let cr = Context::new(&image).ok()?;
            background(&cr);
            let (w, h) = (f64::from(w), f64::from(h));
            let step = w / HISTORY as f64;
            let used = self.columns.len() as f64 * step;
            cr.rectangle(w - used, 0.0, used, h);
            cr.clip();
            cr.translate(0.0, h);
            cr.scale(step, h / f64::from(ring.width()));
            cr.transform(Matrix::new(0.0, -1.0, 1.0, 0.0, 0.0, 0.0));
            cr.set_source_surface(ring, 0.0, (HISTORY - self.next) as f64)
                .ok()?;
            cr.source().set_extend(Extend::Repeat);
            cr.source().set_filter(Filter::Nearest);
            cr.paint().ok()?;
            self.preview = Some(image);
        }
        self.preview.as_ref()
    }
}

fn draw_spectrum(
    cr: &Context,
    w: i32,
    h: i32,
    scale: i32,
    history: &mut History,
    s: &Spectro,
    cursor: Option<(f64, f64)>,
) {
    background(cr);
    let (width, height) = (w - SPECTRO_H_MARGIN, h - SPECTRO_V_MARGIN);
    if width < 1 || height < 1 || s.high <= s.low || s.low <= 0.0 {
        return;
    }
    let (x, y, width_f, height_f) = (
        f64::from(SPECTRO_LEFT),
        f64::from(SPECTRO_TOP),
        f64::from(width),
        f64::from(height),
    );
    let (right, bottom) = (x + width_f, y + height_f);
    if let Some(image) = history.preview(width, height, scale) {
        let _ = cr.set_source_surface(image, x, y);
        let _ = cr.paint();
    }
    axis_font(cr);
    let span = (s.high / s.low).ln();
    if s.grid {
        for i in 1..4 {
            let px = x + width_f * f64::from(i) / 4.0;
            line(cr, (px, y), (px, bottom), 0.19);
        }
    }
    let mut previous = bottom + 16.0;
    for hz in [
        20., 50., 100., 200., 500., 1000., 2000., 5000., 10000., 20000., 40000., 80000.,
    ] {
        if !(s.low..=s.high).contains(&hz) {
            continue;
        }
        let py = bottom - (hz / s.low).ln() / span * height_f;
        if s.grid {
            line(cr, (x, py), (right, py), 0.22);
        }
        if previous - py >= 13.0 {
            axis(cr, &frequency(hz), x - 6.0, py, 1.0);
            previous = py;
        }
    }
    axis(cr, "Hz", x - 6.0, bottom + 12.0, 1.0);
    axis(cr, &format!("−{} s", s.seconds), x, bottom + 12.0, 0.0);
    axis(cr, "Now", right, bottom + 12.0, 1.0);
    let key = right + 9.0;
    for i in 0..64 {
        let tone = s.style.color(1.0 - f64::from(i) / 63.0);
        rect(
            cr,
            key,
            y + f64::from(i) / 64.0 * height_f,
            10.0,
            height_f / 64.0 + 0.5,
            tone,
        );
    }
    for fraction in [0.0, 0.5, 1.0] {
        let db = s.style.reference - fraction * s.style.range;
        axis(
            cr,
            &format!("{db:.0} dB"),
            key + 14.0,
            y + fraction * height_f,
            0.0,
        );
    }
    if s.note_cursor
        && let Some((dx, dy)) = cursor
    {
        let (px, py) = (x + dx * width_f, y + dy * height_f);
        line(cr, (x, py), (right, py), INK);
        let note = note(s.frequency_at(dy));
        let size = cr.text_extents(&note).map_or(102.0, |e| e.width() + 16.0);
        let label_x = (px + 6.0).min(right - size).max(x);
        let label_y = if py < y + 22.0 { py + 4.0 } else { py - 22.0 };
        rect(cr, label_x, label_y, size, 18.0, (GROUND, GROUND, GROUND));
        axis(cr, &note, label_x + 8.0, label_y + 9.0, 0.0);
    }
}

fn note(hz: f64) -> String {
    let midi = (69.0 + 12.0 * (hz / 440.0).log2()).round() as i32;
    let name = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ][midi.rem_euclid(12) as usize];
    format!("{name}{} · {hz:.1} Hz", midi.div_euclid(12) - 1)
}

fn frequency(hz: f64) -> String {
    if hz >= 1000.0 {
        format!("{}k", hz / 1000.0)
    } else {
        hz.to_string()
    }
}

fn axis_font(cr: &Context) {
    cr.select_font_face(
        "Onest",
        gtk::cairo::FontSlant::Normal,
        gtk::cairo::FontWeight::Normal,
    );
    cr.set_font_size(11.0);
}

fn axis(cr: &Context, text: &str, x: f64, y: f64, align: f64) {
    let Ok(extents) = cr.text_extents(text) else {
        return;
    };
    cr.set_source_rgb(INK, INK, INK);
    cr.move_to(x - align * extents.x_advance(), y + 3.8);
    let _ = cr.show_text(text);
}

fn line(cr: &Context, (x1, y1): (f64, f64), (x2, y2): (f64, f64), opacity: f64) {
    cr.set_source_rgba(1.0, 1.0, 1.0, opacity);
    cr.set_line_width(1.0);
    cr.move_to(x1, y1);
    cr.line_to(x2, y2);
    let _ = cr.stroke();
}

fn rect(cr: &Context, x: f64, y: f64, w: f64, h: f64, (r, g, b): (f64, f64, f64)) {
    cr.set_source_rgb(r, g, b);
    cr.rectangle(x, y, w, h);
    let _ = cr.fill();
}

fn background(cr: &Context) {
    cr.set_source_rgb(GROUND, GROUND, GROUND);
    let _ = cr.paint();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spectroscope_wrap_keeps_newest_at_right_and_low_frequencies_at_bottom() {
        let mut history = History::default();
        let style = SpectrumStyle {
            reference: 0.0,
            range: 80.0,
            curve: 1.0,
            palette: 2,
        };
        let mut batch = vec![vec![-80.0, -80.0]; HISTORY];
        batch[2] = vec![-20.0, -40.0];
        history.update(&mut batch, style);
        history.update(&mut vec![vec![-80.0, -80.0], vec![0.0, -60.0]], style);
        history.preview(HISTORY as i32, 2, 1).unwrap();
        let data = history.preview.as_mut().unwrap().data().unwrap();
        let stride = HISTORY * 4;
        let gray = |x: usize, y: usize| {
            (u32::from_ne_bytes(data[y * stride + x * 4..][..4].try_into().unwrap()) & 255) as u8
        };
        assert_eq!((gray(0, 0), gray(0, 1)), (128, 191));
        assert_eq!((gray(HISTORY - 1, 0), gray(HISTORY - 1, 1)), (64, 255));
    }
}
