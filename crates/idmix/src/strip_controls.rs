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
    let knob = crate::knob::Knob::new("REV", 0.0, 100.0, 0.0, false, |v| {
        format!("{} dB", crate::taper::text(crate::taper::db(v, 6.0), 1))
    }).compact();
    knob.set_value(adjustment.value());
    let weak = adjustment.downgrade();
    knob.connect_changed(move |v| {
        if let Some(a) = weak.upgrade() { a.set_value(v); }
    });
    root.append(&knob.root);
    adjustment.connect_value_changed(move |a| {
        if knob.value() != a.value() { knob.set_value(a.value()); }
    });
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
