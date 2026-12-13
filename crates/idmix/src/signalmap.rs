//! The signal map: every source, mix, level and destination as stations on a transit diagram,
//! drawn from the device's real state. Sources cross one vertical line per mix; a filled dot
//! in the mix's colour marks a live send, a faint ring a possible one. Live paths continue to
//! the monitor, the headphone level and the outputs. Stations and send cells open the Console.

use std::cell::{Cell, RefCell};
use std::f64::consts::TAU;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use idmix_core::controls::{Ctl, MIX_NAMES};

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
pub const WIDTH: i32 = 1040;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Mix(usize, Option<usize>),
    Output(usize),
    Monitor,
}

pub struct Console {
    detail: gtk::Stack,
    rows: Vec<gtk::Box>,
    navigation: Rc<Cell<usize>>,
}

impl Console {
    pub fn new(detail: &gtk::Stack, rows: Vec<gtk::Box>) -> Self {
        Self { detail: detail.clone(), rows, navigation: Rc::default() }
    }

    pub fn show(&self, ui: &Ui, target: Target) {
        self.detail.set_visible_child_name("board");
        let widget = match target {
            Target::Mix(mix, source) => ui.mixer.map_target(mix, source),
            Target::Output(index) => {
                let mut col = self.rows[1].first_child().unwrap();
                for _ in 0..index { col = col.next_sibling().unwrap(); }
                col
            }
            Target::Monitor => self.rows[2].clone().upcast(),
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
    let area = gtk::DrawingArea::builder().content_width(WIDTH).content_height(TOP as i32 + 10 * ROW as i32 + 60).build();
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
    body.set_margin_top(20);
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
    let hint = gtk::Label::builder().label("Click a send dot for its mix, a source for Main, or a mix/output for Console.").wrap(true).max_width_chars(65).halign(gtk::Align::Start).xalign(0.0).css_classes(["dim-label-s"]).build();
    body.append(&head);
    body.append(&hint);
    body.append(&area);
    gtk::ScrolledWindow::builder().child(&body).build()
}

fn draw(ui: &Ui, a: &gtk::DrawingArea, cr: &gtk::cairo::Context, hits: &mut Vec<Hit>, hovered: Option<usize>) {
    hits.clear();
    let fg = a.color();
    let (fr, fgg, fb) = (f64::from(fg.red()), f64::from(fg.green()), f64::from(fg.blue()));
    let ink = |cr: &gtk::cairo::Context, alpha: f64| cr.set_source_rgba(fr, fgg, fb, alpha);
    let mixc = |cr: &gtk::cairo::Context, m: usize, alpha: f64| {
        let (r, g, b) = MIX_RGB[m];
        cr.set_source_rgba(r, g, b, alpha);
    };
    cr.select_font_face("Onest", gtk::cairo::FontSlant::Normal, gtk::cairo::FontWeight::Bold);
    let text = |cr: &gtk::cairo::Context, x: f64, y: f64, s: &str, size: f64| {
        cr.set_font_size(size);
        cr.move_to(x, y);
        let _ = cr.show_text(s);
    };
    let values = ui.values.borrow();
    let get = |c: Ctl| values.get(&c).copied();
    let routing = ui.mixer.routing();
    let computer_row = routing.len() - 4;
    let y_src = |q: usize| TOP + 24.0 + q as f64 * ROW;
    let x_trunk = |m: usize| X_TRUNK + m as f64 * TRUNK_GAP;
    // Mix stations sit between source rows, spread down the middle.
    let y_mix = |m: usize| TOP + 24.0 + (0.5 + m as f64 * 2.0) * ROW;

    // Column heads.
    ink(cr, 0.55);
    for (x, s) in [(28.0, "Sources"), (X_TRUNK - 10.0, "Sends"), (X_MIX - 10.0, "Mixes"), (X_LEVEL - 20.0, "Level"), (X_DEST - 10.0, "Destinations")] {
        text(cr, x, TOP - 8.0, s, 12.0);
    }

    // The grid: every source row across every mix trunk, faint.
    cr.set_line_width(1.5);
    ink(cr, 0.12);
    for q in 0..routing.len() {
        cr.move_to(X_SRC, y_src(q));
        cr.line_to(x_trunk(3) + 10.0, y_src(q));
    }
    for m in 0..4 {
        cr.move_to(x_trunk(m), y_src(0) - 10.0);
        cr.line_to(x_trunk(m), y_src(routing.len() - 1) + 10.0);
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
            cr.move_to(X_SRC, y_src(q));
            cr.line_to(x_trunk(m), y_src(q));
        }
        let (lo, hi) = live.iter().fold((y_mix(m), y_mix(m)), |(lo, hi), &q| (lo.min(y_src(q)), hi.max(y_src(q))));
        cr.move_to(x_trunk(m), lo);
        cr.line_to(x_trunk(m), hi);
        cr.move_to(x_trunk(m), y_mix(m));
        cr.line_to(X_MIX, y_mix(m));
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
            cr.new_sub_path();
            match *send {
                Some(db) => {
                    cr.arc(x, y, 7.0, 0.0, TAU);
                    ink(cr, 1.0);
                    let _ = cr.fill_preserve();
                    mixc(cr, m, 1.0);
                    cr.set_line_width(3.0);
                    let _ = cr.stroke();
                    ink(cr, 0.8);
                    text(cr, x + 10.0, y - 8.0, &format!("{db:.0}"), 10.0);
                }
                None => {
                    cr.arc(x, y, 4.0, 0.0, TAU);
                    ink(cr, 0.18);
                    cr.set_line_width(1.5);
                    let _ = cr.stroke();
                }
            }
        }
    }

    // Source stations and names.
    for (q, (name, sends)) in routing.iter().enumerate() {
        let live = sends.iter().any(Option::is_some);
        let y = y_src(q);
        station(cr, X_SRC, y, if live { 9.0 } else { 6.0 }, live, &ink);
        ink(cr, if live { 1.0 } else { 0.45 });
        text(cr, 28.0, y + 4.0, name, 13.0);
        hits.push(Hit { x: 20.0, y: y - 16.0, w: X_SRC - 2.0, h: 32.0,
            target: Target::Mix(0, Some(q)), tooltip: format!("Open {name} · Main Mix") });
    }

    // Mix stations.
    for m in 0..4 {
        let (x, y) = (X_MIX, y_mix(m));
        let label = if m == 3 { "Comfort Reverb" } else { MIX_NAMES[m] };
        cr.set_font_size(13.0);
        let w = cr.text_extents(label).map_or(80.0, |e| e.width()) + 26.0;
        rounded(cr, x, y - 15.0, w, 30.0);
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
        text(cr, x + 13.0, y + 5.0, label, 13.0);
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
            (X_MIX + 110.0, y_mix(m))
        }
        None => {
            ink(cr, 1.0);
            (X_SRC, y_src(computer_row))
        }
    };
    let monitor_db = get(Ctl::MonitorVolume).map(|v| v.as_f64());
    let monitor_live = mon_mix.is_none_or(|m| mix_live[m]);

    // Destinations: outputs 1–2, 3–4, phones, loopback, each from its route.
    let dests: [(&str, &str, Ctl); 4] = [
        ("Speakers", "outputs 1–2", Ctl::Route(0)),
        ("ALT", "outputs 3–4", Ctl::Route(2)),
        ("Phones", "headphones", Ctl::Route(4)),
        ("Loopback", "to the computer", Ctl::Route(6)),
    ];
    let y_dest = |i: usize| y_mon + i as f64 * 2.0 * ROW;
    let mut monitor_used = false;
    for (i, (name, sub, ctl)) in dests.iter().enumerate() {
        let code = get(*ctl).map_or(0, |v| v.as_int());
        let y = y_dest(i);
        // Where this destination's signal comes from, its colour, and whether it carries sound.
        let (from, live) = match code {
            39 | 41 | 43 => {
                monitor_used = true;
                ((X_LEVEL, y_mon), monitor_live)
            }
            30 => ((X_MIX + 70.0, y_mix(1)), mix_live[1]),
            32 => ((X_MIX + 70.0, y_mix(2)), mix_live[2]),
            12 | 14 | 16 => ((X_SRC, y_src(computer_row + ((code - 12) / 2) as usize)), true),
            _ => ((X_MIX, y), false),
        };
        let colour = |cr: &gtk::cairo::Context, alpha: f64| match code {
            39 | 41 | 43 => match mon_mix {
                Some(m) => mixc(cr, m, alpha),
                None => ink(cr, alpha),
            },
            30 => mixc(cr, 1, alpha),
            32 => mixc(cr, 2, alpha),
            _ => ink(cr, alpha),
        };
        cr.set_line_width(if live { 7.0 } else { 3.0 });
        colour(cr, if live { 1.0 } else { 0.25 });
        let mid = (from.0 + X_DEST) / 2.0;
        cr.move_to(from.0, from.1);
        if (from.1 - y).abs() < 1.0 {
            cr.line_to(X_DEST, y);
        } else {
            cr.line_to(mid - 20.0, from.1);
            cr.line_to(mid + 20.0, y);
            cr.line_to(X_DEST, y);
        }
        let _ = cr.stroke();
        station(cr, X_DEST, y, if live { 9.0 } else { 6.0 }, live, &ink);
        ink(cr, if live { 1.0 } else { 0.45 });
        text(cr, X_DEST + 18.0, y + 1.0, name, 13.0);
        ink(cr, 0.55);
        text(cr, X_DEST + 18.0, y + 15.0, sub, 11.0);
        // The headphones have their own level; show it on their line.
        if let (2, Some(v)) = (i, get(Ctl::OutVolume(4))) {
            ink(cr, 0.8);
            text(cr, X_DEST - 70.0, y - 10.0, &format!("{:.0} dB", v.as_f64()).replace('-', "\u{2212}"), 11.0);
        }
        hits.push(Hit { x: X_DEST - 16.0, y: y - 16.0, w: 190.0, h: 36.0,
            target: Target::Output(i), tooltip: format!("Open {name} · Console outputs") });
    }

    // The monitor station, fed by its source, with the monitor level.
    if monitor_used || monitor_live {
        let (fx, fy) = mon_from(cr);
        cr.set_line_width(if monitor_live { 7.0 } else { 3.0 });
        if !monitor_live {
            cr.set_source_rgba(fr, fgg, fb, 0.25);
        }
        cr.move_to(fx, fy);
        cr.line_to(fx.max(X_MIX + 110.0), fy);
        cr.line_to(X_LEVEL - 40.0, y_mon);
        cr.line_to(X_LEVEL, y_mon);
        let _ = cr.stroke();
    }
    cr.new_sub_path();
    cr.arc(X_LEVEL, y_mon, 13.0, 0.0, TAU);
    ink(cr, 1.0);
    let _ = cr.fill();
    let muted = get(Ctl::MonitorMute).is_some_and(|v| v.as_bool());
    let dimmed = get(Ctl::Dim).is_some_and(|v| v.as_bool());
    text(cr, X_LEVEL - 30.0, y_mon - 22.0, &monitor_db.map_or("Monitor".into(), |d| format!("{d:.0} dB").replace('-', "\u{2212}")), 13.0);
    ink(cr, 0.55);
    let state = if muted { "monitor · muted" } else if dimmed { "monitor · dimmed" } else { "monitor" };
    text(cr, X_LEVEL - 30.0, y_mon + 30.0, state, 11.0);
    hits.push(Hit { x: X_LEVEL - 34.0, y: y_mon - 34.0, w: 100.0, h: 74.0,
        target: Target::Monitor, tooltip: "Open Console monitor controls".into() });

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
    cr.new_sub_path();
    cr.arc(x, y, r, 0.0, TAU);
    // Hollow station: the window background shows through; the ring is the line or faint ink.
    cr.set_line_width(if live { 5.0 } else { 2.5 });
    ink(cr, if live { 1.0 } else { 0.3 });
    let _ = cr.stroke();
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
    fn send_cells_select_their_source_and_mix_without_catching_neighbors() {
        let hits: Vec<_> = (0..4).map(|mix| Hit {
            x: X_TRUNK + mix as f64 * TRUNK_GAP - 16.0,
            y: 48.0, w: 32.0, h: 32.0,
            target: Target::Mix(mix, Some(0)), tooltip: String::new(),
        }).collect();
        for mix in 0..4 {
            let x = X_TRUNK + mix as f64 * TRUNK_GAP;
            assert_eq!(hit_at(&hits, x, 64.0).map(|h| h.target), Some(Target::Mix(mix, Some(0))));
            assert!(hit_at(&hits, x, 88.0).is_none());
            assert!(hit_at(&hits, x + TRUNK_GAP / 2.0, 64.0).is_none());
        }
    }
}
