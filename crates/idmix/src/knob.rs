//! Two-axis drag dial shared by channel and processing controls.
use std::cell::{Cell, RefCell};
use std::f64::consts::PI;
use std::rc::Rc;

use adw::prelude::*;

const SWEEP: f64 = 5.0 * PI / 3.0;
const START: f64 = 2.0 * PI / 3.0;
const DRAG_PIXELS: f64 = 200.0;
type Changed = Box<dyn Fn(f64)>;

#[derive(Clone, Copy)]
struct Range { min: f64, max: f64, log: bool }
impl Range {
    fn position(self, value: f64) -> f64 {
        let value = value.clamp(self.min, self.max);
        if self.log { (value / self.min).ln() / (self.max / self.min).ln() }
        else { (value - self.min) / (self.max - self.min) }
    }
    fn value(self, position: f64) -> f64 {
        let position = position.clamp(0.0, 1.0);
        if self.log { self.min * (self.max / self.min).powf(position) }
        else { self.min + position * (self.max - self.min) }
    }
    fn dragged(self, value: f64, dx: f64, dy: f64, fine: bool) -> f64 {
        self.value(self.position(value) + (dx - dy) / DRAG_PIXELS * if fine { 0.1 } else { 1.0 })
    }
    fn update_drag(self, start: &mut (f64, f64, bool), current: f64, delta: f64, fine: bool) -> Option<f64> {
        if fine != start.2 {
            *start = (current, delta, fine);
            return None;
        }
        Some(self.dragged(start.0, delta - start.1, 0.0, fine))
    }
    fn angle(self, value: f64) -> f64 { START + self.position(value) * SWEEP }
}

struct Inner {
    range: Range,
    wheel_kind: Cell<Option<crate::wheel::Kind>>,
    value: Cell<f64>,
    default: f64,
    caption: gtk::Label,
    dial: gtk::DrawingArea,
    label: gtk::Label,
    stack: gtk::Stack,
    fmt: Box<dyn Fn(f64) -> String>,
    changed: RefCell<Vec<Changed>>,
}

#[derive(Clone)]
pub struct Knob {
    pub root: gtk::Widget,
    inner: Rc<Inner>,
}
impl Knob {
    pub fn new(caption: &str, min: f64, max: f64, default: f64, log: bool, fmt: impl Fn(f64) -> String + 'static) -> Self {
        assert!(min < max && (!log || min > 0.0));
        let root = gtk::Box::new(gtk::Orientation::Vertical, 2);
        root.add_css_class("knob-control");
        root.set_halign(gtk::Align::Center);
        let caption = gtk::Label::new(Some(caption));
        caption.add_css_class("knob-caption");
        let dial = gtk::DrawingArea::builder().content_width(64).content_height(60).focusable(true).accessible_role(gtk::AccessibleRole::Slider).build();
        dial.update_property(&[
            gtk::accessible::Property::Label(caption.text().as_str()),
            gtk::accessible::Property::ValueMin(min),
            gtk::accessible::Property::ValueMax(max),
        ]);
        dial.set_tooltip_text(Some(&format!("Drag right/up to increase, left/down to decrease · Shift: fine · Wheel or arrow keys · Double-click or {0}+double-click: reset on release · {0}-drag never changes the value", crate::widgets::OPTION_KEY)));
        let label = gtk::Label::new(None);
        label.add_css_class("knob-value");
        let stack = gtk::Stack::builder().hhomogeneous(false).vhomogeneous(false).build();
        stack.add_named(&label, Some("value"));
        root.append(&caption);
        root.append(&dial);
        root.append(&stack);
        let inner = Rc::new(Inner { range: Range { min, max, log }, wheel_kind: Cell::new(None), value: Cell::new(default.clamp(min, max)), default: default.clamp(min, max), caption, dial, label, stack, fmt: Box::new(fmt), changed: RefCell::default() });
        let knob = Self { root: root.upcast(), inner };
        let weak = Rc::downgrade(&knob.inner);
        knob.inner.dial.set_draw_func(move |area, cr, w, h| {
            let Some(k) = weak.upgrade() else { return };
            let (cx, cy) = (f64::from(w) / 2.0, f64::from(h) / 2.0);
            let radius = cx.min(cy) - 6.0;
            let fg = area.color();
            let ink = |alpha| cr.set_source_rgba(fg.red().into(), fg.green().into(), fg.blue().into(), alpha);
            cr.set_line_cap(gtk::cairo::LineCap::Round);
            cr.set_line_width(3.0);
            ink(0.2);
            cr.arc(cx, cy, radius, START, START + SWEEP);
            let _ = cr.stroke();
            let angle = k.range.angle(k.value.get());
            cr.set_source_rgb(0.886, 0.137, 0.102);
            cr.arc(cx, cy, radius, START, angle);
            let _ = cr.stroke();
            ink(if area.is_sensitive() { 1.0 } else { 0.35 });
            cr.move_to(cx + angle.cos() * radius * 0.35, cy + angle.sin() * radius * 0.35);
            cr.line_to(cx + angle.cos() * radius * 0.78, cy + angle.sin() * radius * 0.78);
            let _ = cr.stroke();
            if area.has_focus() {
                ink(0.65);
                cr.set_line_width(1.0);
                cr.arc(cx, cy, radius + 4.0, 0.0, PI * 2.0);
                let _ = cr.stroke();
            }
        });
        let drag = gtk::GestureDrag::new();
        drag.set_propagation_phase(gtk::PropagationPhase::Capture);
        let start = Rc::new(Cell::new((default, 0.0, false)));
        let (weak, st) = (Rc::downgrade(&knob.inner), start.clone());
        drag.connect_drag_begin(move |g, _, _| {
            let Some(k) = weak.upgrade() else { return };
            k.dial.grab_focus();
            st.set((k.value.get(), 0.0, g.current_event_state().contains(gtk::gdk::ModifierType::SHIFT_MASK)));
            g.set_state(gtk::EventSequenceState::Claimed);
        });
        let weak = Rc::downgrade(&knob.inner);
        drag.connect_drag_update(move |g, dx, dy| {
            let Some(k) = weak.upgrade() else { return };
            if g.current_event_state().contains(gtk::gdk::ModifierType::ALT_MASK) { return; }
            let fine = g.current_event_state().contains(gtk::gdk::ModifierType::SHIFT_MASK);
            let mut origin = start.get();
            let value = k.range.update_drag(&mut origin, k.value.get(), dx - dy, fine);
            start.set(origin);
            if let Some(value) = value { k.change(value); }
        });
        knob.inner.dial.add_controller(drag.clone());
        let weak = Rc::downgrade(&knob.inner);
        let click = crate::widgets::reset_click(move || {
            if let Some(k) = weak.upgrade() { k.change(k.default); }
        });
        knob.inner.dial.add_controller(click.clone());
        click.group_with(&drag);
        let weak = Rc::downgrade(&knob.inner);
        crate::wheel::attach_knob(&knob.inner.dial, min, max, log, move |direction, step, size| {
            if let Some(k) = weak.upgrade() {
                let step = k.wheel_kind.get().map_or(step, |kind| kind.steps()[size]);
                k.change(crate::wheel::knob_value(k.value.get(), direction, step, min, max));
            }
        });
        let key = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(&knob.inner);
        let steps = crate::wheel::knob_steps(min, max, log);
        key.connect_key_pressed(move |_, key, _, state| {
            let direction = match key {
                gtk::gdk::Key::Left | gtk::gdk::Key::Down => -1.0,
                gtk::gdk::Key::Right | gtk::gdk::Key::Up => 1.0,
                _ => return gtk::glib::Propagation::Proceed,
            };
            if let Some(k) = weak.upgrade() {
                let size = if state.contains(gtk::gdk::ModifierType::SHIFT_MASK) { 2 } else { 1 };
                let step = k.wheel_kind.get().map_or(steps[size], |kind| kind.steps()[size]);
                k.change(crate::wheel::knob_value(k.value.get(), direction, step, min, max));
            }
            gtk::glib::Propagation::Stop
        });
        knob.inner.dial.add_controller(key);
        knob.set_value(default);
        knob
    }
    pub fn set_value(&self, value: f64) {
        self.inner.set(value);
        self.inner.stack.set_visible_child_name("value");
    }
    pub fn value(&self) -> f64 { self.inner.value.get() }
    pub fn wheel_kind(self, kind: crate::wheel::Kind) -> Self {
        self.inner.wheel_kind.set(Some(kind));
        self
    }
    pub fn connect_changed(&self, f: impl Fn(f64) + 'static) { self.inner.changed.borrow_mut().push(Box::new(f)); }
    pub fn small(self) -> Self {
        self.inner.dial.set_content_width(48);
        self.inner.dial.set_content_height(44);
        self
    }
    pub fn compact(self) -> Self {
        self.root.add_css_class("knob-compact");
        self.inner.caption.set_visible(false);
        self.inner.stack.set_visible(false);
        self.inner.dial.set_content_width(28);
        self.inner.dial.set_content_height(28);
        self
    }
    pub fn editable(self, parse: fn(&str) -> Option<f64>) -> Self {
        let entry = gtk::Entry::builder().width_chars(8).max_width_chars(9).build();
        entry.set_tooltip_text(Some("Enter applies · Escape cancels"));
        self.inner.stack.add_named(&entry, Some("entry"));
        self.inner.label.set_tooltip_text(Some("Double-click to type an exact value"));
        let click = gtk::GestureClick::new();
        let (weak, e) = (Rc::downgrade(&self.inner), entry.clone());
        click.connect_pressed(move |_, count, _, _| {
            if count == 2 && let Some(k) = weak.upgrade() {
                e.set_text(&k.value.get().to_string());
                e.remove_css_class("error");
                k.stack.set_visible_child_name("entry");
                e.grab_focus();
                e.select_region(0, -1);
            }
        });
        self.inner.label.add_controller(click);
        let key = gtk::EventControllerKey::new();
        let (weak, e) = (Rc::downgrade(&self.inner), entry.clone());
        key.connect_key_pressed(move |_, key, _, _| {
            if key != gtk::gdk::Key::Return && key != gtk::gdk::Key::KP_Enter { return gtk::glib::Propagation::Proceed }
            if let Some(k) = weak.upgrade() {
                e.set_text(&k.value.get().to_string());
                e.remove_css_class("error");
                k.stack.set_visible_child_name("entry");
                e.grab_focus();
                e.select_region(0, -1);
            }
            gtk::glib::Propagation::Stop
        });
        self.inner.dial.add_controller(key);
        let weak = Rc::downgrade(&self.inner);
        entry.connect_activate(move |e| {
            let Some(k) = weak.upgrade() else { return };
            if let Some(v) = parse(&e.text()).filter(|v| v.is_finite()) {
                k.change(v);
                k.stack.set_visible_child_name("value");
                k.dial.grab_focus();
            } else { e.add_css_class("error"); }
        });
        let key = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(&self.inner);
        key.connect_key_pressed(move |_, key, _, _| {
            if key != gtk::gdk::Key::Escape { return gtk::glib::Propagation::Proceed };
            if let Some(k) = weak.upgrade() { k.stack.set_visible_child_name("value"); k.dial.grab_focus(); }
            gtk::glib::Propagation::Stop
        });
        entry.add_controller(key);
        self
    }
}
impl Inner {
    fn set(&self, value: f64) {
        if !value.is_finite() { return }
        self.value.set(value.clamp(self.range.min, self.range.max));
        let text = (self.fmt)(self.value.get());
        self.label.set_label(&text);
        self.dial.update_property(&[gtk::accessible::Property::ValueNow(self.value.get()), gtk::accessible::Property::ValueText(&text)]);
        self.dial.set_tooltip_text(Some(&format!("{}: {text}\nDrag right/up to increase, left/down to decrease · Shift: fine · Wheel or arrows · Double-click or {key}+double-click: reset on release · {key}-drag never changes the value", self.caption.text(), key = crate::widgets::OPTION_KEY)));
        self.dial.queue_draw();
    }
    fn change(&self, value: f64) {
        let previous = self.value.get();
        self.set(value);
        if self.value.get() != previous {
            for callback in self.changed.borrow().iter() { callback(self.value.get()); }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn linear_drag_combines_axes_and_angle_follows_range() {
        let r = Range { min: -12.0, max: 12.0, log: false };
        assert!((r.angle(-12.0) - START).abs() < 1e-10);
        assert!((r.angle(12.0) - START - SWEEP).abs() < 1e-10);
        assert_eq!(r.dragged(-12.0, 200.0, 0.0, false), 12.0);
        assert_eq!(r.dragged(-12.0, 0.0, -200.0, false), 12.0);
        assert_eq!(r.dragged(-12.0, 100.0, -100.0, false), 12.0);
        assert_eq!(r.dragged(0.0, 100.0, 100.0, false), 0.0);
        assert!((r.dragged(0.0, 50.0, -50.0, true) - 1.2).abs() < 1e-10);
        assert_eq!(r.dragged(0.0, -1000.0, 0.0, false), -12.0);
        assert_eq!(r.dragged(0.0, 0.0, 1000.0, false), -12.0);
    }
    #[test]
    fn changing_shift_rebases_without_applying_the_old_delta() {
        let r = Range { min: 0.0, max: 100.0, log: false };
        let mut start = (50.0, 0.0, false);
        assert_eq!(r.update_drag(&mut start, 50.0, 40.0, false), Some(70.0));
        assert_eq!(r.update_drag(&mut start, 70.0, 60.0, true), None);
        assert_eq!(r.update_drag(&mut start, 70.0, 60.0, true), Some(70.0));
        assert_eq!(r.update_drag(&mut start, 70.0, 80.0, true), Some(71.0));
        assert_eq!(r.update_drag(&mut start, 71.0, 100.0, false), None);
        assert_eq!(r.update_drag(&mut start, 71.0, 100.0, false), Some(71.0));
        assert_eq!(r.update_drag(&mut start, 71.0, 80.0, false), Some(61.0));
    }

    #[test]
    fn logarithmic_mapping_roundtrips_and_uses_geometric_midpoint() {
        let r = Range { min: 20.0, max: 20000.0, log: true };
        for value in [20.0, 100.0, 1000.0, 20000.0] {
            assert!((r.value(r.position(value)) - value).abs() < 1e-8);
        }
        assert!((r.dragged(20.0, 50.0, -50.0, false) - (20.0_f64 * 20000.0).sqrt()).abs() < 1e-8);
    }
}
