use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;

pub fn drag_value(start: f64, delta: f64, travel: f64, lower: f64, upper: f64) -> f64 {
    (start - delta / travel * (upper - lower)).clamp(lower, upper)
}

/// The adjustment is shared with the accessible, keyboard-operable scale.
pub fn pan() -> gtk::Scale {
    let scale = crate::slider(-64.0, 64.0, 1.0);
    scale.set_size_request(68, 20);
    scale.set_draw_value(false);
    scale.set_has_origin(false);
    scale.add_css_class("pan");
    scale.set_tooltip_text(Some("Pan · double-click or click centre to reset"));
    let click = gtk::GestureClick::new();
    click.set_propagation_phase(gtk::PropagationPhase::Capture);
    let weak = scale.downgrade();
    click.connect_pressed(move |g, n, x, _| {
        if let Some(s) = weak.upgrade()
            && (n == 2 || (x - f64::from(s.width()) / 2.0).abs() <= 5.0)
        {
            s.set_value(0.0);
            g.set_state(gtk::EventSequenceState::Claimed);
        }
    });
    scale.add_controller(click);
    scale
}

pub fn pan_view(scale: &gtk::Scale) -> gtk::Overlay {
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(scale));
    let area = gtk::DrawingArea::builder().can_target(false).build();
    let weak = scale.downgrade();
    area.set_draw_func(move |a, cr, w, h| {
        let Some(s) = weak.upgrade() else { return };
        let ink = a.color();
        let (cx, cy) = (f64::from(w) / 2.0, f64::from(h) / 2.0);
        let end = cx + s.value() / 64.0 * (cx - 9.0);
        cr.set_source_rgba(ink.red().into(), ink.green().into(), ink.blue().into(), 0.8);
        cr.rectangle(cx.min(end), cy - 2.0, (end - cx).abs(), 4.0);
        let _ = cr.fill();
        cr.rectangle(cx - 0.5, cy - 5.0, 1.0, 10.0);
        let _ = cr.fill();
    });
    let weak = area.downgrade();
    scale.connect_value_changed(move |_| {
        if let Some(a) = weak.upgrade() { a.queue_draw(); }
    });
    overlay.add_overlay(&area);
    overlay
}

pub fn reverb(adjustment: &gtk::Adjustment) -> gtk::Box {
    let root = gtk::Box::builder().spacing(2).halign(gtk::Align::Center).build();
    let knob = gtk::DrawingArea::builder().content_width(26).content_height(26).build();
    let weak = adjustment.downgrade();
    knob.set_draw_func(move |a, cr, w, h| {
        let Some(adj) = weak.upgrade() else { return };
        let (x, y) = (f64::from(w) / 2.0, f64::from(h) / 2.0);
        let angle = (135.0 + adj.value() / 100.0 * 270.0).to_radians();
        let c = a.color();
        cr.set_source_rgba(c.red().into(), c.green().into(), c.blue().into(), 0.3);
        cr.set_line_width(2.0);
        cr.arc(x, y, 9.0, 135f64.to_radians(), 405f64.to_radians());
        let _ = cr.stroke();
        cr.set_source_rgb(0.96, 0.62, 0.04);
        cr.move_to(x + angle.cos() * 3.0, y + angle.sin() * 3.0);
        cr.line_to(x + angle.cos() * 9.0, y + angle.sin() * 9.0);
        let _ = cr.stroke();
    });
    let accessible = gtk::Scale::new(gtk::Orientation::Horizontal, Some(adjustment));
    accessible.set_draw_value(false);
    accessible.set_can_target(false);
    accessible.add_css_class("reverb-dial");
    accessible.set_tooltip_text(Some("Reverb send · drag up/down · double-click for off"));
    let dial = gtk::Overlay::new();
    dial.set_child(Some(&accessible));
    knob.set_can_target(false);
    dial.add_overlay(&knob);
    let start = Rc::new(Cell::new(0.0));
    let drag = gtk::GestureDrag::new();
    let (a, v, focus) = (adjustment.clone(), start.clone(), accessible.downgrade());
    drag.connect_drag_begin(move |_, _, _| {
        v.set(a.value());
        if let Some(s) = focus.upgrade() { s.grab_focus(); }
    });
    let (a, v) = (adjustment.clone(), start);
    drag.connect_drag_update(move |_, _, dy| a.set_value((v.get() - dy).clamp(0.0, 100.0)));
    dial.add_controller(drag);
    let click = gtk::GestureClick::new();
    let a = adjustment.clone();
    click.connect_pressed(move |_, n, _, _| { if n == 2 { a.set_value(0.0); } });
    dial.add_controller(click);
    let (drawing, scale, control) = (knob.downgrade(), accessible.downgrade(), dial.downgrade());
    let update = move |adj: &gtk::Adjustment| {
        let text = format!("Reverb send: {} dB · drag up/down · double-click for off", crate::taper::text(crate::taper::db(adj.value(), 6.0), 1));
        if let Some(s) = scale.upgrade() {
            s.set_tooltip_text(Some(&text));
        }
        if let Some(d) = control.upgrade() {
            d.set_tooltip_text(Some(&text));
        }
        if let Some(a) = drawing.upgrade() { a.queue_draw(); }
    };
    update(adjustment);
    adjustment.connect_value_changed(update);
    root.append(&dial);
    root.append(&gtk::Label::builder().label("REV").css_classes(["sub"]).build());
    root
}

#[cfg(test)]
mod tests {
    use super::drag_value;

    #[test]
    fn grabbing_does_not_jump_and_relative_drag_reaches_both_limits() {
        assert_eq!(drag_value(37.0, 0.0, 100.0, 0.0, 100.0), 37.0);
        assert_eq!(drag_value(37.0, -10.0, 100.0, 0.0, 100.0), 47.0);
        assert_eq!(drag_value(37.0, -100.0, 100.0, 0.0, 100.0), 100.0);
        assert_eq!(drag_value(37.0, 100.0, 100.0, 0.0, 100.0), 0.0);
    }
}
