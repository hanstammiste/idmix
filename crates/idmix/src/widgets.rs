use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use idmix_core::controls::{Choice, Ctl, Value};

use crate::{Binding, MeterGroup, Ui, meter, strip_controls};

/// libadwaita settings pages cap their width at 600 px internally; idmix's pages hold channel
/// panels and meters, so let them use up to `max` like the Monitor page.
pub(crate) fn widen(page: &adw::PreferencesPage, max: i32) -> &adw::PreferencesPage {
    let mut stack: Vec<gtk::Widget> = vec![page.clone().upcast()];
    while let Some(w) = stack.pop() {
        if let Some(clamp) = w.downcast_ref::<adw::Clamp>() {
            clamp.set_maximum_size(max);
            clamp.set_tightening_threshold(max * 3 / 4);
        }
        let mut child = w.first_child();
        while let Some(c) = child {
            child = c.next_sibling();
            stack.push(c);
        }
    }
    page
}

/// A titled group appended to a plain box (pages built without `PreferencesPage`).
pub(crate) fn group_in(body: &gtk::Box, title: &str) -> adw::PreferencesGroup {
    let g = adw::PreferencesGroup::builder().title(title).build();
    body.append(&g);
    g
}

pub(crate) fn group(page: &adw::PreferencesPage, title: &str) -> adw::PreferencesGroup {
    let g = adw::PreferencesGroup::builder().title(title).build();
    page.add(&g);
    g
}

pub(crate) fn switch(ui: &Rc<Ui>, g: &adw::PreferencesGroup, title: &str, ctl: Ctl) {
    let row = adw::SwitchRow::builder().use_markup(false).title(title).build();
    let u = ui.clone();
    row.connect_active_notify(move |r| u.send(ctl, Value::Bool(r.is_active())));
    g.add(&row);
    ui.bind(ctl, Binding::Switch(row));
}

pub(crate) fn combo_row(title: &str, choices: &[Choice]) -> adw::ComboRow {
    let names: Vec<&str> = choices.iter().map(|c| c.0).collect();
    adw::ComboRow::builder().use_markup(false).title(title).model(&gtk::StringList::new(&names)).build()
}

pub(crate) fn combo(ui: &Rc<Ui>, g: &adw::PreferencesGroup, title: &str, ctl: Ctl, choices: &'static [Choice]) {
    let row = combo_row(title, choices);
    let u = ui.clone();
    row.connect_selected_notify(move |r| {
        if let Some(c) = choices.get(r.selected() as usize) {
            u.send(ctl, Value::Int(c.1));
        }
    });
    g.add(&row);
    ui.bind(ctl, Binding::Combo(row, choices));
}

pub(crate) fn scale(ui: &Rc<Ui>, g: &adw::PreferencesGroup, title: &str, ctl: Ctl, min: f64, max: f64) {
    knob(ui, g, title, ctl, (min, max, 1.0), |v| format!("{v:.0} dB"));
}

/// A slider row for a real-valued setting; `range` is (min, max, step).
pub(crate) fn knob(ui: &Rc<Ui>, g: &adw::PreferencesGroup, title: &str, ctl: Ctl, range: (f64, f64, f64), fmt: fn(f64) -> String) {
    let (min, max, step) = range;
    let s = slider(min, max, step);
    s.set_hexpand(true);
    s.set_draw_value(true);
    s.set_value_pos(gtk::PositionType::Right);
    s.set_format_value_func(move |_, v| fmt(v));
    let u = ui.clone();
    s.connect_value_changed(move |s| u.send(ctl, Value::Real((s.value() / step).round() * step)));
    let row = adw::ActionRow::builder().use_markup(false).title(title).build();
    row.add_suffix(&s);
    g.add(&row);
    ui.bind(ctl, Binding::Scale(s));
}

pub(crate) fn info(ui: &Rc<Ui>, g: &adw::PreferencesGroup, title: &str, ctl: Ctl, fmt: fn(Value) -> String) {
    let row = adw::ActionRow::builder().use_markup(false).title(title).subtitle_selectable(true).build();
    g.add(&row);
    ui.bind(ctl, Binding::Info(row, fmt));
}

/// Faders support relative cap drags and wheel steps; other scales scroll the page.
pub(crate) fn slider(min: f64, max: f64, step: f64) -> gtk::Scale {
    let s = gtk::Scale::with_range(gtk::Orientation::Horizontal, min, max, step);
    let drag = gtk::GestureDrag::new();
    drag.set_propagation_phase(gtk::PropagationPhase::Capture);
    let start = Rc::new(Cell::new(None));
    let (weak, value) = (s.downgrade(), start.clone());
    drag.connect_drag_begin(move |g, _, y| {
        let Some(s) = weak.upgrade() else { return };
        value.set(None);
        if !s.has_css_class("fader") { return; }
        if g.current_event_state().contains(gtk::gdk::ModifierType::ALT_MASK) {
            g.set_state(gtk::EventSequenceState::Claimed);
            return;
        }
        let (top, bottom) = s.slider_range();
        let rect = s.range_rect();
        // Half-cap CSS margins make the trough ends the cap-centre limits.
        let travel = f64::from(rect.height()).max(1.0);
        if gtk::Settings::default().is_some_and(|settings| settings.property::<bool>("gtk-primary-button-warps-slider")) {
            let adj = s.adjustment();
            s.set_value(strip_controls::pointer_value(y, f64::from(rect.y()), travel, adj.lower(), adj.upper()));
            value.set(Some(s.value()));
        } else if (f64::from(top)..=f64::from(bottom)).contains(&y) {
            value.set(Some(s.value()));
        }
        s.grab_focus();
        // Claim even a track click: GTK's non-warp default would otherwise page-step.
        g.set_state(gtk::EventSequenceState::Claimed);
    });
    let weak = s.downgrade();
    drag.connect_drag_update(move |g, _, dy| {
        if g.current_event_state().contains(gtk::gdk::ModifierType::ALT_MASK) { return; }
        if let (Some(s), Some(value)) = (weak.upgrade(), start.get()) {
            let adj = s.adjustment();
            let travel = f64::from(s.range_rect().height()).max(1.0);
            s.set_value(strip_controls::drag_value(value, dy, travel, adj.lower(), adj.upper()));
        }
    });
    s.add_controller(drag);
    let controllers = s.observe_controllers();
    for i in 0..controllers.n_items() {
        if let Some(c) = controllers.item(i).and_downcast::<gtk::EventControllerScroll>() {
            c.set_propagation_phase(gtk::PropagationPhase::None);
        }
    }
    s
}

/// A completed double-click only: GTK still emits `released` after movement stops a click.
pub(crate) fn reset_click(alt_only: bool, reset: impl Fn() + 'static) -> gtk::GestureClick {
    let click = gtk::GestureClick::new();
    click.set_propagation_phase(gtk::PropagationPhase::Capture);
    let armed = Rc::new(Cell::new(false));
    let state = armed.clone();
    click.connect_pressed(move |g, count, _, _| {
        state.set(count == 2 && (!alt_only || g.current_event_state().contains(gtk::gdk::ModifierType::ALT_MASK)));
    });
    let state = armed.clone();
    click.connect_stopped(move |_| state.set(false));
    click.connect_released(move |g, count, _, _| {
        if armed.replace(false) && count == 2
            && (!alt_only || g.current_event_state().contains(gtk::gdk::ModifierType::ALT_MASK)) {
                reset();
            }
    });
    click
}

/// Reset on the second release, never on a press that could start a desktop window drag.
pub(crate) fn fader_reset(scale: &gtk::Scale, default: f64) {
    let weak = scale.downgrade();
    let click = reset_click(true, move || {
        if let Some(s) = weak.upgrade() { s.set_value(default); }
    });
    scale.add_controller(click.clone());
    let controllers = scale.observe_controllers();
    for i in 0..controllers.n_items() {
        // Pair only with our capture-phase drag, not GtkRange's native bubble-phase drag.
        if let Some(drag) = controllers.item(i).and_downcast::<gtk::GestureDrag>()
            && drag.propagation_phase() == gtk::PropagationPhase::Capture {
                click.group_with(&drag);
            }
    }
}

pub(crate) fn meter_widget(ui: &Ui, which: MeterGroup, first: usize, last: usize, o: gtk::Orientation) -> gtk::DrawingArea {
    let m = meter::Meter::new(o);
    let area = m.area.clone();
    ui.meters.borrow_mut().push((which, first, last, m));
    area
}


pub(crate) fn phantom_label(on: bool) -> &'static str {
    if on { "48V on" } else { "48V" }
}

