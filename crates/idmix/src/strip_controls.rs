use adw::prelude::*;

pub fn drag_value(start: f64, delta: f64, travel: f64, lower: f64, upper: f64) -> f64 {
    (start - delta / travel * (upper - lower)).clamp(lower, upper)
}

pub fn pointer_value(pointer: f64, top: f64, travel: f64, lower: f64, upper: f64) -> f64 {
    drag_value(upper, pointer - top, travel, lower, upper)
}

fn row_scroll_delta(dx: f64, dy: f64, surface: bool) -> f64 {
    let delta = if dx != 0.0 { dx } else { dy };
    delta * if surface { 1.0 } else { 48.0 }
}

/// Bubble after the controls, so enabled fader/knob wheel handlers get first refusal.
pub fn horizontal_scroll(board: &gtk::Box, scroll: &gtk::ScrolledWindow) {
    let controller = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
    controller.set_propagation_phase(gtk::PropagationPhase::Bubble);
    let weak = scroll.downgrade();
    controller.connect_scroll(move |controller, dx, dy| {
        let Some(scroll) = weak.upgrade() else { return gtk::glib::Propagation::Proceed };
        if !scroll.is_mapped() {
            return gtk::glib::Propagation::Proceed;
        }
        let adjustment = scroll.hadjustment();
        if adjustment.upper() <= adjustment.page_size() {
            return gtk::glib::Propagation::Proceed;
        }
        let delta = row_scroll_delta(dx, dy, controller.unit() == gtk::gdk::ScrollUnit::Surface);
        adjustment.set_value(adjustment.value() + delta);
        gtk::glib::Propagation::Stop
    });
    board.add_controller(controller);
}

/// The adjustment is shared with the accessible, keyboard-operable scale.
pub fn pan() -> gtk::Scale {
    let scale = crate::slider(-64.0, 64.0, 1.0);
    scale.set_size_request(68, 20);
    scale.set_draw_value(false);
    scale.set_has_origin(false);
    scale.add_css_class("pan");
    scale.set_tooltip_text(Some(&format!("Pan · drag left/right · Double-click or {0}+double-click: centre on release · {0}-drag never changes pan · Wheel follows knob settings", crate::widgets::OPTION_KEY)));
    // The invisible, zero-width native thumb cannot be grabbed reliably.
    let drag = gtk::GestureDrag::new();
    drag.set_propagation_phase(gtk::PropagationPhase::Capture);
    let start = std::rc::Rc::new(std::cell::Cell::new(0.0));
    let (weak, value) = (scale.downgrade(), start.clone());
    drag.connect_drag_begin(move |g, x, _| {
        let Some(s) = weak.upgrade() else { return };
        if g.current_event_state().contains(gtk::gdk::ModifierType::ALT_MASK) {
            g.set_state(gtk::EventSequenceState::Claimed);
            return;
        }
        if crate::prefs::fader_jump() {
            let rect = s.range_rect();
            s.set_value(drag_value(-64.0, f64::from(rect.x()) - x, f64::from(rect.width()).max(1.0), -64.0, 64.0));
        }
        value.set(s.value());
        s.grab_focus();
        g.set_state(gtk::EventSequenceState::Claimed);
    });
    let weak = scale.downgrade();
    drag.connect_drag_update(move |g, dx, _| {
        if g.current_event_state().contains(gtk::gdk::ModifierType::ALT_MASK) { return; }
        let Some(s) = weak.upgrade() else { return };
        s.set_value(drag_value(start.get(), -dx, f64::from(s.range_rect().width()).max(1.0), -64.0, 64.0));
    });
    scale.add_controller(drag.clone());
    let weak = scale.downgrade();
    let click = crate::widgets::reset_click(move || {
        if let Some(s) = weak.upgrade() { s.set_value(0.0); }
    });
    scale.add_controller(click.clone());
    click.group_with(&drag);
    crate::wheel::attach_pan(&scale);
    scale
}

pub fn pan_view(scale: &gtk::Scale) -> gtk::Overlay {
    let overlay = gtk::Overlay::new();
    overlay.set_overflow(gtk::Overflow::Hidden);
    overlay.set_halign(gtk::Align::Fill);
    scale.set_halign(gtk::Align::Fill);
    overlay.set_child(Some(scale));
    let area = gtk::DrawingArea::builder().can_target(false).build();
    let weak = scale.downgrade();
    area.set_draw_func(move |a, cr, w, h| {
        let Some(s) = weak.upgrade() else { return };
        let ink = a.color();
        let (cx, cy) = (f64::from(w) / 2.0, f64::from(h) / 2.0);
        cr.rectangle(8.0, 0.0, (f64::from(w) - 16.0).max(0.0), f64::from(h));
        cr.clip();
        let end = cx + s.value().clamp(-64.0, 64.0) / 64.0 * (cx - 9.0).max(0.0);
        cr.set_source_rgba(ink.red().into(), ink.green().into(), ink.blue().into(), 0.8);
        cr.rectangle(cx.min(end), cy - 2.0, (end - cx).abs(), 4.0);
        let _ = cr.fill();
        cr.rectangle(end - 1.0, cy - 4.0, 2.0, 8.0);
        cr.rectangle(cx - 0.5, cy - 5.0, 1.0, 10.0);
        let _ = cr.fill();
    });
    let weak = area.downgrade();
    scale.connect_value_changed(move |_| {
        if let Some(a) = weak.upgrade() { a.queue_draw(); }
    });
    overlay.add_overlay(&area);
    overlay.set_clip_overlay(&area, true);
    overlay
}

pub fn reverb(adjustment: &gtk::Adjustment) -> gtk::Box {
    let root = gtk::Box::builder().spacing(2).halign(gtk::Align::Center).build();
    let knob = crate::knob::Knob::new("REV", idmix_core::controls::FLOOR_DB, 6.0, idmix_core::controls::FLOOR_DB, false, |v| {
        format!("{} dB", crate::taper::text(v, 1))
    }).wheel_kind(crate::wheel::Kind::Mix).compact();
    knob.set_value(crate::taper::db(adjustment.value(), 6.0));
    let weak = adjustment.downgrade();
    knob.connect_changed(move |v| {
        if let Some(a) = weak.upgrade() { a.set_value(crate::taper::pos(v, 6.0)); }
    });
    root.append(&knob.root);
    adjustment.connect_value_changed(move |a| {
        knob.set_value(crate::taper::db(a.value(), 6.0));
    });
    root.append(&gtk::Label::builder().label("REV").css_classes(["sub"]).build());
    root
}

#[cfg(test)]
mod tests {
    use super::{drag_value, pointer_value, row_scroll_delta};

    #[test]
    fn row_wheel_maps_vertical_and_preserves_trackpad_horizontal_pixels() {
        assert_eq!(row_scroll_delta(0.0, 1.0, false), 48.0);
        assert_eq!(row_scroll_delta(-2.0, 0.0, false), -96.0);
        assert_eq!(row_scroll_delta(2.5, 0.0, true), 2.5);
        assert_eq!(row_scroll_delta(0.0, -3.5, true), -3.5);
        assert_eq!(row_scroll_delta(4.0, 1.0, true), 4.0);
    }

    #[test]
    fn pointer_tracks_cap_centre_and_clamps_outside_travel() {
        assert_eq!(pointer_value(20.0, 20.0, 100.0, 0.0, 100.0), 100.0);
        assert_eq!(pointer_value(57.0, 20.0, 100.0, 0.0, 100.0), 63.0);
        assert_eq!(pointer_value(120.0, 20.0, 100.0, 0.0, 100.0), 0.0);
        assert_eq!(pointer_value(-50.0, 20.0, 100.0, 0.0, 100.0), 100.0);
        assert_eq!(pointer_value(200.0, 20.0, 100.0, 0.0, 100.0), 0.0);
    }

    #[test]
    fn pan_pointer_and_relative_drag_reach_centre_and_both_ends() {
        for (x, expected) in [(8.0, -64.0), (34.0, 0.0), (60.0, 64.0)] {
            assert_eq!(drag_value(-64.0, 8.0 - x, 52.0, -64.0, 64.0), expected);
        }
        assert_eq!(drag_value(16.0, 0.0, 52.0, -64.0, 64.0), 16.0);
        assert_eq!(drag_value(16.0, 6.5, 52.0, -64.0, 64.0), 0.0);
        assert_eq!(drag_value(0.0, -52.0, 52.0, -64.0, 64.0), 64.0);
        assert_eq!(drag_value(0.0, 52.0, 52.0, -64.0, 64.0), -64.0);
    }

    #[test]
    fn grabbing_does_not_jump_and_relative_drag_reaches_both_limits() {
        assert_eq!(drag_value(37.0, 0.0, 100.0, 0.0, 100.0), 37.0);
        assert_eq!(drag_value(37.0, -10.0, 100.0, 0.0, 100.0), 47.0);
        assert_eq!(drag_value(37.0, -100.0, 100.0, 0.0, 100.0), 100.0);
        assert_eq!(drag_value(37.0, 100.0, 100.0, 0.0, 100.0), 0.0);
    }
}
