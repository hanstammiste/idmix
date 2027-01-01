//! The signal map: every source, mix, level and destination as stations on a transit diagram,
//! drawn from the device's real state. Sources cross one vertical line per mix; a filled dot
//! in the mix's colour marks a live send, a faint ring a possible one. Live paths continue to
//! the monitor, the headphone level and the outputs. Stations and send cells open the Console.

use std::cell::{Cell, RefCell};
use std::f64::consts::TAU;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use idmix_core::controls::{self, Ctl, MIX_NAMES};

use crate::Ui;

/// Line colours: Main Mix, Mix A, Mix B, reverb; direct (virtual thru) paths use the text colour.
const MIX_RGB: [(f64, f64, f64); 4] = [(0.886, 0.137, 0.102), (0.039, 0.435, 0.839), (0.086, 0.639, 0.290), (0.961, 0.620, 0.043)];

const ROW: f64 = 40.0;
const TOP: f64 = 40.0;
const X_SRC: f64 = 200.0;
const X_TRUNK: f64 = 270.0;
const TRUNK_GAP: f64 = 44.0;
const X_MIX: f64 = 500.0;
const X_LEVEL: f64 = 690.0;
const X_DEST: f64 = 840.0;
const WIDTH: f64 = 1040.0;

/// Each orientation has a fixed design canvas; only the final fit changes with the window.
struct Layout {
    vertical: bool,
    width: f64,
    scale: f64,
    dx: f64,
    dy: f64,
}

impl Layout {
    fn new(width: f64, height: f64, rows: usize) -> Self {
        let landscape_height = TOP + rows as f64 * ROW + 30.0;
        let portrait_width = rows as f64 * 56.0 + 180.0;
        let fit = |w: f64, h: f64| ((width - 24.0).max(1.0) / w).min((height - 24.0).max(1.0) / h);
        let landscape = fit(WIDTH, landscape_height);
        let portrait = fit(portrait_width, 850.0);
        let vertical = portrait > landscape;
        let (w, h, scale) = if vertical { (portrait_width, 850.0, portrait) } else { (WIDTH, landscape_height, landscape) };
        Self { vertical, width: w, scale, dx: (width - w * scale) / 2.0, dy: (height - h * scale) / 2.0 }
    }

    fn point(&self, x: f64, y: f64) -> (f64, f64) {
        if !self.vertical { return (x, y); }
        // Fixed portrait stations: sources, send buses, mixes, level, destinations.
        let stages = [(0.0, 0.0), (X_SRC, 140.0), (X_TRUNK, 210.0),
            (X_TRUNK + 3.0 * TRUNK_GAP, 342.0), (X_MIX, 440.0),
            (X_LEVEL, 580.0), (X_DEST, 720.0), (WIDTH, 850.0)];
        let pair = stages.windows(2).find(|p| x <= p[1].0).unwrap_or(&stages[stages.len() - 2..]);
        let flow = pair[0].1 + (x - pair[0].0) / (pair[1].0 - pair[0].0) * (pair[1].1 - pair[0].1);
        (self.width - 60.0 - (y - 64.0) * 1.4, flow)
    }

    #[cfg(test)]
    fn project(&self, x: f64, y: f64) -> (f64, f64) {
        let (x, y) = self.point(x, y);
        (self.dx + x * self.scale, self.dy + y * self.scale)
    }

    fn hit(&self, hit: &mut Hit) {
        let (x, y, w, h) = if self.vertical && matches!(hit.target, Target::Mix(_, None)) {
            let (x, y) = self.point(hit.x, hit.y + 17.0);
            (x - hit.w / 2.0, y - 20.0, hit.w, hit.h)
        } else {
            let (x1, y1) = self.point(hit.x, hit.y);
            let (x2, y2) = self.point(hit.x + hit.w, hit.y + hit.h);
            (x1.min(x2), y1.min(y2), (x2 - x1).abs(), (y2 - y1).abs())
        };
        hit.x = self.dx + x * self.scale;
        hit.y = self.dy + y * self.scale;
        hit.w = w * self.scale;
        hit.h = h * self.scale;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Mix(usize, Option<usize>),
    Output(usize),
    Monitor,
}

pub struct Console {
    detail: gtk::Stack,
    monitor: gtk::Box,
    outputs: Vec<gtk::Box>,
    navigation: Rc<Cell<usize>>,
}

impl Console {
    pub fn new(detail: &gtk::Stack, rows: Vec<gtk::Box>, outputs: Vec<gtk::Box>) -> Self {
        Self { detail: detail.clone(), monitor: rows[2].clone(), outputs, navigation: Rc::default() }
    }

    pub fn show(&self, ui: &Ui, target: Target) {
        self.detail.set_visible_child_name("board");
        let widget = match target {
            Target::Mix(mix, source) => ui.mixer.map_target(mix, source),
            Target::Output(index) => self.outputs[index].clone().upcast(),
            Target::Monitor => self.monitor.clone().upcast(),
        };
        widget.add_css_class("signalmap-target");
        widget.set_focusable(true);
        // Wait for the newly selected mix to receive its allocation before scrolling.
        let target = widget.clone();
        let navigation = self.navigation.clone();
        let request = navigation.get().wrapping_add(1);
        navigation.set(request);
        self.detail.add_tick_callback(move |_, _| {
            if navigation.get() != request { return glib::ControlFlow::Break; }
            let widget = &target;
            if !widget.is_mapped() || widget.width() == 0 { return glib::ControlFlow::Continue; }
            widget.grab_focus();
            let mut parent = widget.parent();
            while let Some(p) = parent {
                if let Some(scroll) = p.downcast_ref::<gtk::ScrolledWindow>()
                    && let Some(child) = scroll.child()
                {
                    let content = child.downcast_ref::<gtk::Viewport>().and_then(|v| v.child()).unwrap_or(child);
                    if let Some(bounds) = widget.compute_bounds(&content) {
                        scroll.hadjustment().clamp_page(f64::from(bounds.x()), f64::from(bounds.x() + bounds.width()));
                        scroll.vadjustment().clamp_page(f64::from(bounds.y()), f64::from(bounds.y() + bounds.height()));
                    }
                }
                parent = p.parent();
            }
            glib::ControlFlow::Break
        });
        glib::timeout_add_local_once(std::time::Duration::from_secs(2), move || widget.remove_css_class("signalmap-target"));
    }
}

struct Hit {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    target: Target,
    tooltip: String,
}

impl Hit {
    fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && x <= self.x + self.w && y >= self.y && y <= self.y + self.h
    }
}

fn hit_at(hits: &[Hit], x: f64, y: f64) -> Option<&Hit> {
    hits.iter().find(|hit| hit.contains(x, y))
}

pub fn page(ui: &Rc<Ui>, stack: &adw::ViewStack) -> gtk::ScrolledWindow {
    let area = gtk::DrawingArea::builder().content_width(600).content_height(480)
        .hexpand(true).vexpand(true).focusable(true).build();
    area.update_property(&[gtk::accessible::Property::Label("Signal map")]);
    let hits: Rc<RefCell<Vec<Hit>>> = Rc::default();
    let hover = Rc::new(Cell::new(None));
    let (u, h, hovered) = (ui.clone(), hits.clone(), hover.clone());
    area.set_draw_func(move |a, cr, _w, _h| draw(&u, a, cr, &mut h.borrow_mut(), hovered.get()));

    let css = gtk::CssProvider::new();
    css.load_from_string(".signalmap-target { outline: 2px solid @accent_color; outline-offset: -2px; }");
    gtk::style_context_add_provider_for_display(&area.display(), &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);

    let click = gtk::GestureClick::new();
    click.set_button(1);
    let h = hits.clone();
    click.connect_pressed(move |gesture, _, x, y| {
        if hit_at(&h.borrow(), x, y).is_some() {
            gesture.set_state(gtk::EventSequenceState::Claimed);
        }
    });
    let (st, u, h) = (stack.clone(), ui.clone(), hits.clone());
    click.connect_released(move |_, _, x, y| {
        if let Some(hit) = hit_at(&h.borrow(), x, y) {
            st.set_visible_child_name("console");
            u.show_map_target(hit.target);
        }
    });
    area.add_controller(click);

    let key = gtk::EventControllerKey::new();
    let (st, u, h, hovered) = (stack.clone(), ui.clone(), hits.clone(), hover.clone());
    key.connect_key_pressed(move |control, key, _, _| {
        let hits = h.borrow();
        let Some(area) = control.widget() else { return glib::Propagation::Proceed };
        let current = hovered.get().filter(|&i| i < hits.len());
        let next = match key {
            gtk::gdk::Key::Left | gtk::gdk::Key::Up => current.and_then(|i| i.checked_sub(1)).or(hits.len().checked_sub(1)),
            gtk::gdk::Key::Right | gtk::gdk::Key::Down => (!hits.is_empty()).then(|| current.map_or(0, |i| (i + 1) % hits.len())),
            gtk::gdk::Key::Return | gtk::gdk::Key::space => {
                if let Some(hit) = current.and_then(|i| hits.get(i)) {
                    st.set_visible_child_name("console");
                    u.show_map_target(hit.target);
                }
                return glib::Propagation::Stop;
            }
            _ => return glib::Propagation::Proceed,
        };
        hovered.set(next);
        if let Some(hit) = next.and_then(|i| hits.get(i)) {
            area.update_property(&[gtk::accessible::Property::Description(&hit.tooltip)]);
        }
        area.queue_draw();
        glib::Propagation::Stop
    });
    area.add_controller(key);

    let motion = gtk::EventControllerMotion::new();
    let (a, h, hovered) = (area.downgrade(), hits, hover.clone());
    motion.connect_motion(move |_, x, y| {
        let Some(a) = a.upgrade() else { return };
        let hits = h.borrow();
        let index = hits.iter().position(|hit| hit.contains(x, y));
        let hit = index.map(|i| &hits[i]);
        a.set_cursor_from_name(hit.map(|_| "pointer"));
        a.set_tooltip_text(hit.map(|h| h.tooltip.as_str()));
        if hovered.replace(index) != index { a.queue_draw(); }
    });
    let a = area.downgrade();
    motion.connect_leave(move |_| {
        if let Some(a) = a.upgrade() {
            hover.set(None);
            a.set_cursor_from_name(None);
            a.set_tooltip_text(None);
            a.queue_draw();
        }
    });
    area.add_controller(motion);

    // Sends and routing change from the device and from other pages; redraw while shown.
    let weak = area.downgrade();
    glib::timeout_add_local(std::time::Duration::from_millis(500), move || match weak.upgrade() {
        Some(a) => {
            if a.is_mapped() {
                a.queue_draw();
            }
            glib::ControlFlow::Continue
        }
        None => glib::ControlFlow::Break,
    });

    let body = gtk::Box::new(gtk::Orientation::Vertical, 8);
    body.set_vexpand(true);
    body.set_margin_top(20);
    body.set_margin_bottom(20);
    body.set_margin_start(28);
    body.set_margin_end(28);
    let head = gtk::Box::new(gtk::Orientation::Horizontal, 18);
    head.append(&gtk::Label::builder().label("Signal map").css_classes(["heading-l"]).build());
    for (i, name) in ["Main Mix", "Mix A", "Mix B", "Reverb"].iter().enumerate() {
        let item = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let swatch = gtk::Box::builder().css_classes([["line-main", "line-a", "line-b", "line-reverb"][i], "swatch"]).valign(gtk::Align::Center).build();
        item.append(&swatch);
        item.append(&gtk::Label::builder().label(*name).css_classes(["dim-label-s"]).build());
        head.append(&item);
    }
    let hint = gtk::Label::builder().label("Select a station to open its controls. Keyboard: use the arrows and Enter.").wrap(true).max_width_chars(76).halign(gtk::Align::Start).xalign(0.0).css_classes(["dim-label-s"]).build();
    body.append(&head);
    body.append(&hint);
    body.append(&area);
    gtk::ScrolledWindow::builder().child(&body).build()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Feed {
    Monitor,
    Mix(usize),
    Host(usize),
    Unknown,
}

fn feed(code: i32) -> Feed {
    match code {
        39..=44 => Feed::Monitor,
        28..=33 => Feed::Mix(((code - 28) / 2) as usize),
        12..=17 => Feed::Host(((code - 12) / 2) as usize),
        _ => Feed::Unknown,
    }
}

fn route_label(pair: u8, code: i32, stereo: bool) -> String {
    let (left, side) = match code {
        39..=44 => (code - (code - 39) % 2, (code - 39) % 2),
        28..=33 | 12..=17 => (code - code % 2, code % 2),
        _ => return if code < 0 { "Unassigned".into() } else { format!("Source {code}") },
    };
    if matches!(feed(code), Feed::Host(_)) && !stereo { return format!("Host {}", code - 11); }
    let label = match left {
        28 => "Main Mix",
        39 => "Main",
        41 => "ALT",
        43 => "Main",
        _ => controls::route_choices(pair).iter().find(|c| c.1 == left).map_or("Unassigned", |c| c.0),
    };
    if stereo { label.into() } else { format!("{label} {}", if side == 0 { "L" } else { "R" }) }
}

fn draw(ui: &Ui, a: &gtk::DrawingArea, cr: &gtk::cairo::Context, hits: &mut Vec<Hit>, hovered: Option<usize>) {
    hits.clear();
    let routing = ui.mixer.routing();
    let layout = Layout::new(f64::from(a.width()), f64::from(a.height()), routing.len());
    let _ = cr.save();
    cr.translate(layout.dx, layout.dy);
    cr.scale(layout.scale, layout.scale);
    let move_to = |x, y| { let (x, y) = layout.point(x, y); cr.move_to(x, y); };
    let line_to = |x, y| { let (x, y) = layout.point(x, y); cr.line_to(x, y); };
    let fg = a.color();
    let (fr, fgg, fb) = (f64::from(fg.red()), f64::from(fg.green()), f64::from(fg.blue()));
    let ink = |cr: &gtk::cairo::Context, alpha: f64| cr.set_source_rgba(fr, fgg, fb, alpha);
    let mixc = |cr: &gtk::cairo::Context, m: usize, alpha: f64| {
        let (r, g, b) = MIX_RGB[m];
        cr.set_source_rgba(r, g, b, alpha);
    };
    cr.select_font_face("Onest", gtk::cairo::FontSlant::Normal, gtk::cairo::FontWeight::Bold);
    let text = |cr: &gtk::cairo::Context, x: f64, y: f64, s: &str, size: f64| {
        let _ = cr.save();
        let (x, y) = layout.point(x, y);
        cr.set_font_size(size);
        let x = if layout.vertical { x - cr.text_extents(s).map_or(0.0, |e| e.width()) / 2.0 } else { x };
        cr.move_to(x, y);
        let _ = cr.show_text(s);
        let _ = cr.restore();
    };
    let circle = |x: f64, y: f64, radius: f64| {
        let (x, y) = layout.point(x, y);
        cr.arc(x, y, radius, 0.0, TAU);
    };
    let values = ui.values.borrow();
    let get = |c: Ctl| values.get(&c).copied();
    let computer_row = routing.len() - 4;
    let y_src = |q: usize| TOP + 24.0 + q as f64 * ROW;
    let x_trunk = |m: usize| X_TRUNK + m as f64 * TRUNK_GAP;
    // Mix stations sit between source rows, spread down the middle.
    let y_mix = |m: usize| TOP + 24.0 + (0.5 + m as f64 * if layout.vertical { 2.7 } else { 2.0 }) * ROW;
    // Direct computer routes bypass the mix capsules in the portrait's left gutter.
    let y_bypass = 64.0 + (layout.width - 125.0) / 1.4;

    // Column heads.
    ink(cr, 0.55);
    for (x, s) in [(28.0, "Sources"), (X_TRUNK - 10.0, "Sends"), (X_MIX - 10.0, "Mixes"), (X_LEVEL - 20.0, "Level"), (X_DEST - 10.0, "Destinations")] {
        text(cr, x, if layout.vertical { 64.0 + (layout.width - 82.0) / 1.4 } else { TOP - 8.0 }, s, 12.0);
    }

    // The grid: every source row across every mix trunk, faint.
    cr.set_line_width(1.5);
    ink(cr, 0.12);
    for q in 0..routing.len() {
        move_to(X_SRC, y_src(q));
        line_to(x_trunk(3) + 10.0, y_src(q));
    }
    for m in 0..4 {
        move_to(x_trunk(m), y_src(0) - 10.0);
        line_to(x_trunk(m), y_src(routing.len() - 1) + 10.0);
    }
    let _ = cr.stroke();

    // Live trunks: from the furthest live send to the mix station.
    cr.set_line_cap(gtk::cairo::LineCap::Round);
    cr.set_line_join(gtk::cairo::LineJoin::Round);
    let mut mix_live = [false; 4];
    for m in 0..4 {
        let live: Vec<usize> = (0..routing.len()).filter(|&q| routing[q].1[m].is_some()).collect();
        if live.is_empty() {
            continue;
        }
        mix_live[m] = true;
        cr.set_line_width(7.0);
        mixc(cr, m, 1.0);
        for &q in &live {
            move_to(X_SRC, y_src(q));
            line_to(x_trunk(m), y_src(q));
        }
        let (lo, hi) = live.iter().fold((y_mix(m), y_mix(m)), |(lo, hi), &q| (lo.min(y_src(q)), hi.max(y_src(q))));
        move_to(x_trunk(m), lo);
        line_to(x_trunk(m), hi);
        move_to(x_trunk(m), y_mix(m));
        line_to(X_MIX, y_mix(m));
        let _ = cr.stroke();
    }

    // Crosspoints: filled dot with the send level, or a faint ring.
    for (q, (_, sends)) in routing.iter().enumerate() {
        for (m, send) in sends.iter().enumerate() {
            let (x, y) = (x_trunk(m), y_src(q));
            // The reverb return cannot send back into itself.
            if m != 3 || q < routing.len() - 1 {
                let mix = if m == 3 { "Reverb sends" } else { MIX_NAMES[m] };
                hits.push(Hit { x: x - 16.0, y: y - 16.0, w: 32.0, h: 32.0,
                    target: Target::Mix(m, Some(q)), tooltip: format!("Open {} · {mix}", routing[q].0) });
            }
            let _ = cr.save();
            cr.new_sub_path();
            match *send {
                Some(db) => {
                    circle(x, y, 7.0);
                    ink(cr, 1.0);
                    let _ = cr.fill_preserve();
                    mixc(cr, m, 1.0);
                    cr.set_line_width(3.0);
                    let _ = cr.stroke();
                    ink(cr, 0.8);
                    text(cr, x - if layout.vertical { 10.0 } else { -10.0 }, y - 8.0, &format!("{db:.0}"), 10.0);
                }
                None => {
                    circle(x, y, 4.0);
                    ink(cr, 0.18);
                    cr.set_line_width(1.5);
                    let _ = cr.stroke();
                }
            }
            let _ = cr.restore();
        }
    }

    // Source stations and names.
    for (q, (name, sends)) in routing.iter().enumerate() {
        let live = sends.iter().any(Option::is_some);
        let y = y_src(q);
        let (sx, sy) = layout.point(X_SRC, y);
        station(cr, sx, sy, if live { 9.0 } else { 6.0 }, live, &ink);
        ink(cr, if live { 1.0 } else { 0.45 });
        if layout.vertical {
            // Pair numbers stack below the name, leaving the send columns clear.
            for (line, word) in name.split_whitespace().filter(|word| *word != "&").enumerate() {
                text(cr, 100.0 + line as f64 * 20.0, y, word, 10.5);
            }
        } else {
            text(cr, 28.0, y + 4.0, name, 13.0);
        }
        hits.push(Hit { x: 20.0, y: y - 16.0, w: X_SRC - 2.0, h: 32.0,
            target: Target::Mix(0, Some(q)), tooltip: format!("Open {name} · Main Mix") });
    }

    // Mix stations.
    let mut mix_widths = [0.0; 4];
    for m in 0..4 {
        let (x, y) = (X_MIX, y_mix(m));
        let label = if m == 3 { "Comfort Reverb" } else { MIX_NAMES[m] };
        cr.set_font_size(13.0);
        let w = cr.text_extents(label).map_or(80.0, |e| e.width()) + 26.0;
        mix_widths[m] = w;
        let _ = cr.save();
        if layout.vertical {
            let (px, py) = layout.point(x, y);
            rounded(cr, px - w / 2.0, py - 20.0, w, 30.0);
        } else {
            rounded(cr, x, y - 15.0, w, 30.0);
        }
        if mix_live[m] {
            mixc(cr, m, 1.0);
            let _ = cr.fill();
            cr.set_source_rgb(1.0, 1.0, 1.0);
        } else {
            mixc(cr, m, 0.8);
            cr.set_line_width(2.0);
            let _ = cr.stroke();
            mixc(cr, m, 1.0);
        }
        let _ = cr.restore();
        // Restore also restores the ink, so select the capsule's label colour explicitly.
        if mix_live[m] { cr.set_source_rgb(1.0, 1.0, 1.0); } else { mixc(cr, m, 1.0); }
        text(cr, if layout.vertical { x } else { x + 13.0 }, if layout.vertical { y } else { y + 5.0 }, label, 13.0);
        hits.push(Hit { x, y: y - 17.0, w, h: 34.0, target: Target::Mix(m, None),
            tooltip: format!("Open {} in Console", if m == 3 { "Reverb sends" } else { label }) });
    }

    // Monitor: follows its source (a mix, or computer 1–2 directly).
    let mon_src = get(Ctl::MonitorSource).map_or(28, |v| v.as_int());
    let mon_mix = match mon_src {
        30 => Some(1),
        32 => Some(2),
        12 => None,
        _ => Some(0),
    };
    let y_mon = y_mix(0);
    let mon_from = |cr: &gtk::cairo::Context| match mon_mix {
        Some(m) => {
            mixc(cr, m, 1.0);
            (if layout.vertical { X_MIX + 18.0 } else { X_MIX + mix_widths[m] }, y_mix(m))
        }
        None => {
            ink(cr, 1.0);
            (X_SRC, y_src(computer_row))
        }
    };
    let monitor_db = get(Ctl::MonitorVolume).map(|v| v.as_f64());
    let monitor_live = mon_mix.is_none_or(|m| mix_live[m]);

    // Destinations: outputs 1–2, 3–4, phones, loopback, each from its route.
    let dests = ["Speakers", "ALT", "Phones", "Loopback"];
    let y_dest = |i: usize| y_mix(i);
    let mut monitor_used = false;
    for (i, name) in dests.iter().enumerate() {
        let codes = [0, 1].map(|side| get(Ctl::Route(2 * i as u8 + side)).map_or(-1, |v| v.as_int()));
        let feeds = codes.map(feed);
        let y = y_dest(i);
        let split = feeds[0] != feeds[1];
        let mut active = false;
        for (side, source) in feeds.into_iter().enumerate().take(if split { 2 } else { 1 }) {
            let end = if split { y + if side == 0 { -4.0 } else { 4.0 } } else { y };
            let (from, live, tint) = match source {
                Feed::Monitor => {
                    monitor_used = true;
                    ((X_LEVEL, y_mon), monitor_live, mon_mix)
                }
                Feed::Mix(m) => ((if layout.vertical { X_MIX + 18.0 } else { X_MIX + mix_widths[m] }, y_mix(m)), mix_live[m], Some(m)),
                Feed::Host(pair) => ((X_SRC, y_src(computer_row + pair)), true, None),
                Feed::Unknown => continue,
            };
            active |= live;
            let alpha = if live { 1.0 } else { 0.25 };
            if let Some(m) = tint { mixc(cr, m, alpha); } else { ink(cr, alpha); }
            cr.set_line_width(if live && !split { 7.0 } else { 3.0 });
            move_to(from.0, from.1);
            let lane = X_LEVEL + 36.0 + i as f64 * 18.0 + side as f64 * 6.0;
            if layout.vertical && from.0 == X_SRC {
                line_to(430.0, from.1);
                line_to(430.0, y_bypass);
                line_to(lane, y_bypass);
                line_to(lane, end);
            } else if (from.1 - end).abs() >= 1.0 {
                if layout.vertical {
                    line_to(lane, from.1);
                    line_to(lane, end);
                } else {
                    let mid = (from.0 + X_DEST) / 2.0;
                    line_to(mid - 20.0, from.1);
                    line_to(mid + 20.0, end);
                }
            }
            line_to(X_DEST, end);
            let _ = cr.stroke();
        }
        let stereo = codes[0] >= 0
            && codes[1] == codes[0] + 1
            && feeds[0] == feeds[1]
            && !matches!(codes[0], 40 | 42);
        let detail = if stereo { route_label(i as u8, codes[0], true) }
            else { format!("L: {} / R: {}", route_label(i as u8, codes[0], false), route_label(i as u8, codes[1], false)) };
        let (dx, dy) = layout.point(X_DEST, y);
        station(cr, dx, dy, if active { 9.0 } else { 6.0 }, active, &ink);
        ink(cr, if active { 1.0 } else { 0.45 });
        text(cr, if layout.vertical { X_DEST + 42.0 } else { X_DEST + 18.0 }, if layout.vertical { y } else { y + 1.0 }, name, 13.0);
        ink(cr, 0.65);
        if layout.vertical && !stereo {
            let (left, right) = detail.split_once(" / ").unwrap_or((&detail, ""));
            text(cr, X_DEST + 62.0, y, left, 10.0);
            text(cr, X_DEST + 78.0, y, right, 10.0);
        } else {
            text(cr, if layout.vertical { X_DEST + 60.0 } else { X_DEST + 18.0 },
                if layout.vertical { y } else { y + 15.0 }, &detail, 10.0);
        }
        // The headphones have their own level; show it on their line.
        if let (2, Some(v)) = (i, get(Ctl::OutVolume(4))) {
            ink(cr, 0.8);
            text(cr, if layout.vertical { X_DEST - 30.0 } else { X_DEST - 48.0 },
                if layout.vertical { y - 25.0 } else { y - 18.0 },
                &format!("{:.0} dB", v.as_f64()).replace('-', "\u{2212}"), 11.0);
        }
        hits.push(Hit { x: X_DEST - 16.0, y: y - 16.0, w: 190.0, h: 36.0,
            target: Target::Output(i), tooltip: format!("{detail} · Open {name} in Console") });
    }

    // The monitor station, fed by its source, with the monitor level.
    if monitor_used || monitor_live {
        let (fx, fy) = mon_from(cr);
        cr.set_line_width(if monitor_live { 7.0 } else { 3.0 });
        if !monitor_live {
            cr.set_source_rgba(fr, fgg, fb, 0.25);
        }
        move_to(fx, fy);
        if layout.vertical && mon_mix.is_none() {
            line_to(430.0, fy);
            line_to(430.0, y_bypass);
            line_to(X_LEVEL - 40.0, y_bypass);
        } else {
            line_to(fx.max(X_MIX + 110.0), fy);
            if layout.vertical { line_to(fx.max(X_MIX + 110.0), y_mon); }
        }
        line_to(X_LEVEL - 40.0, y_mon);
        line_to(X_LEVEL, y_mon);
        let _ = cr.stroke();
    }
    let _ = cr.save();
    cr.new_sub_path();
    circle(X_LEVEL, y_mon, 13.0);
    ink(cr, 1.0);
    let _ = cr.fill();
    let _ = cr.restore();
    ink(cr, 1.0);
    let muted = [Ctl::MonitorMute, Ctl::GlobalMuteActive].into_iter().any(|ctl| get(ctl).is_some_and(|v| v.as_bool()));
    let dimmed = get(Ctl::Dim).is_some_and(|v| v.as_bool());
    text(cr, X_LEVEL - 30.0, y_mon - if layout.vertical { 35.0 } else { 22.0 }, &monitor_db.map_or("Monitor".into(), |d| format!("{d:.0} dB").replace('-', "\u{2212}")), 13.0);
    ink(cr, 0.55);
    let state = if muted { "monitor · muted" } else if dimmed { "monitor · dimmed" } else { "monitor" };
    text(cr, if layout.vertical { X_LEVEL + 20.0 } else { X_LEVEL - 30.0 }, y_mon + if layout.vertical { -35.0 } else { 30.0 }, state, 11.0);
    hits.push(Hit { x: X_LEVEL - 34.0, y: y_mon - 34.0, w: 100.0, h: 74.0,
        target: Target::Monitor, tooltip: "Open Console monitor controls".into() });

    let _ = cr.restore();
    for hit in hits.iter_mut() { layout.hit(hit); }
    if let Some(hit) = hovered.and_then(|i| hits.get(i)) {
        ink(cr, 0.14);
        rounded(cr, hit.x, hit.y, hit.w, hit.h);
        let _ = cr.fill_preserve();
        ink(cr, 0.8);
        cr.set_line_width(2.0);
        let _ = cr.stroke();
    }
}

fn station(cr: &gtk::cairo::Context, x: f64, y: f64, r: f64, live: bool, ink: &dyn Fn(&gtk::cairo::Context, f64)) {
    let _ = cr.save();
    cr.new_sub_path();
    cr.arc(x, y, r, 0.0, TAU);
    cr.set_line_width(if live { 5.0 } else { 2.5 });
    ink(cr, if live { 1.0 } else { 0.3 });
    let _ = cr.stroke();
    let _ = cr.restore();
}

fn rounded(cr: &gtk::cairo::Context, x: f64, y: f64, w: f64, h: f64) {
    let r = h / 2.0;
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -TAU / 4.0, TAU / 4.0);
    cr.arc(x + r, y + r, r, TAU / 4.0, 3.0 * TAU / 4.0);
    cr.close_path();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_sides_resolve_to_their_own_route() {
        assert!(feed(31) == Feed::Mix(1));
        assert!(feed(34) == Feed::Unknown);
        assert!(feed(44) == Feed::Monitor);
        assert!(feed(17) == Feed::Host(2));
        assert_eq!(route_label(2, 13, false), "Host 2");
        assert_eq!(route_label(0, 42, false), "ALT R");
        assert_eq!(route_label(2, 32, true), "Mix B");
    }

    #[test]
    fn canvas_fit_is_uniform_centered_and_uses_the_better_orientation() {
        for (width, height, vertical) in [
            (1344.0, 720.0, false), (904.0, 820.0, true),
            (1844.0, 820.0, false), (644.0, 820.0, true),
            (1064.0, 874.0, false),
        ] {
            let layout = Layout::new(width, height, 10);
            assert_eq!(layout.vertical, vertical);
            let (w, h) = if vertical { (740.0, 850.0) } else { (WIDTH, 470.0) };
            assert!((layout.dx * 2.0 + w * layout.scale - width).abs() < 1e-9);
            assert!((layout.dy * 2.0 + h * layout.scale - height).abs() < 1e-9);
            assert!(layout.dx >= 12.0 - 1e-9 && layout.dy >= 12.0 - 1e-9);
            assert!((layout.dx.min(layout.dy) - 12.0).abs() < 1e-9);
        }
    }

    #[test]
    fn projected_send_hits_work_in_both_orientations() {
        for (width, height, vertical) in [(1344.0, 720.0, false), (904.0, 820.0, true), (1844.0, 820.0, false)] {
            let layout = Layout::new(width, height, 10);
            assert_eq!(layout.vertical, vertical);
            let mut hit = Hit { x: X_TRUNK - 16.0, y: 48.0, w: 32.0, h: 32.0,
                target: Target::Mix(0, Some(0)), tooltip: String::new() };
            layout.hit(&mut hit);
            let (x, y) = layout.project(X_TRUNK, 64.0);
            assert!(hit.contains(x, y));
            let (x, y) = layout.project(X_TRUNK + TRUNK_GAP, 64.0);
            assert!(!hit.contains(x, y));
            assert!(hit.x >= 0.0 && hit.y >= 0.0 && hit.x + hit.w <= width && hit.y + hit.h <= height);
        }
    }

    #[test]
    fn upright_mix_labels_keep_their_full_click_target() {
        let layout = Layout::new(904.0, 820.0, 10);
        let mut hit = Hit { x: X_MIX, y: 84.0 - 17.0, w: 110.0, h: 34.0,
            target: Target::Mix(0, None), tooltip: String::new() };
        layout.hit(&mut hit);
        let (x, y) = layout.project(X_MIX, 84.0);
        let half_width = 55.0 * layout.scale;
        assert!(hit.contains(x - half_width + 1.0, y));
        assert!(hit.contains(x + half_width - 1.0, y));
        assert!(!hit.contains(x + half_width + 1.0, y));
    }

    #[test]
    fn send_cells_select_their_source_and_mix_without_catching_neighbors() {
        for (width, height) in [(1344.0, 720.0), (904.0, 820.0), (644.0, 820.0)] {
            let layout = Layout::new(width, height, 10);
            let hits: Vec<_> = (0..4).map(|mix| {
                let mut hit = Hit {
                    x: X_TRUNK + mix as f64 * TRUNK_GAP - 16.0,
                    y: 48.0, w: 32.0, h: 32.0,
                    target: Target::Mix(mix, Some(0)), tooltip: String::new(),
                };
                layout.hit(&mut hit);
                hit
            }).collect();
            for mix in 0..4 {
                let x = X_TRUNK + mix as f64 * TRUNK_GAP;
                let (px, py) = layout.project(x, 64.0);
                assert_eq!(hit_at(&hits, px, py).map(|h| h.target), Some(Target::Mix(mix, Some(0))));
                let (px, py) = layout.project(x, 88.0);
                assert!(hit_at(&hits, px, py).is_none());
                let (px, py) = layout.project(x + TRUNK_GAP / 2.0, 64.0);
                assert!(hit_at(&hits, px, py).is_none());
            }
        }
    }
}
