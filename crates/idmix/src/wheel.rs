//! Shared fader and knob wheel handling; steps use the value domain, not tapered travel.

use gtk::{gdk, glib, prelude::*};
use idmix_core::controls::FLOOR_DB;

#[derive(Clone, Copy)]
pub enum Kind {
    Mix,
    Volume,
    Gain,
}

impl Kind {
    /// Large / Medium / Fine, in dB: sends and masters 3 / 1 / 0.1;
    /// output and monitor 5 / 3 / 1; input gain 5 / 1 / 1.
    /// Mix values are displayed at 0.1 dB and encoded as 1/256 dB;
    /// volume and gain retain the app's integer-dB device controls.
    pub(crate) fn steps(self) -> [f64; 3] {
        match self {
            Self::Mix => [3.0, 1.0, 0.1],
            Self::Volume => [5.0, 3.0, 1.0],
            Self::Gain => [5.0, 1.0, 1.0],
        }
    }
}

#[derive(Clone, Copy)]
enum Target { Fader, Knob }

const MODIFIERS: [gdk::ModifierType; 4] = [
    gdk::ModifierType::CONTROL_MASK, gdk::ModifierType::SHIFT_MASK, gdk::ModifierType::ALT_MASK,
    if cfg!(target_os = "macos") { gdk::ModifierType::META_MASK } else { gdk::ModifierType::SUPER_MASK },
];

#[cfg(target_os = "macos")]
#[derive(Clone, Default)]
pub(crate) struct TrackpadSteps(std::rc::Rc<std::cell::Cell<f64>>);

#[cfg(target_os = "macos")]
impl TrackpadSteps {
    pub(crate) fn new(controller: &gtk::EventControllerScroll) -> Self {
        let steps = Self::default();
        let state = steps.clone();
        controller.connect_scroll_end(move |_| state.reset());
        steps
    }

    pub(crate) fn reset(&self) {
        self.0.set(0.0);
    }

    pub(crate) fn take(&self, dy: f64, unit: gdk::ScrollUnit) -> f64 {
        if unit != gdk::ScrollUnit::Surface {
            self.reset();
            return dy;
        }
        // Surface events are pixels, not notches; keep sub-step motion until the next event.
        const PIXELS_PER_STEP: f64 = 24.0;
        let delta = self.0.get() + dy;
        self.0.set(delta % PIXELS_PER_STEP);
        (delta / PIXELS_PER_STEP).trunc()
    }
}

fn allowed(prefs: crate::prefs::FaderWheel, target: Target, state: gdk::ModifierType) -> bool {
    let enabled = match target {
        Target::Fader => prefs.targets == 0 || prefs.targets == 1,
        Target::Knob => prefs.targets == 0 || prefs.targets == 2,
    };
    let modifier = MODIFIERS[prefs.key as usize];
    enabled && (!prefs.require_key || state.contains(modifier))
}

fn connect(widget: &impl IsA<gtk::Widget>, target: Target, change: impl Fn(f64, usize) + 'static) {
    use gtk::EventControllerScrollFlags as Flags;
    let flags = if cfg!(target_os = "macos") { Flags::BOTH_AXES } else { Flags::VERTICAL | Flags::DISCRETE };
    let wheel = gtk::EventControllerScroll::new(flags);
    wheel.set_propagation_phase(gtk::PropagationPhase::Capture);
    #[cfg(target_os = "macos")]
    let trackpad = TrackpadSteps::new(&wheel);
    wheel.connect_scroll(move |c, _dx, dy| {
        let prefs = crate::prefs::fader_wheel();
        let vertical = !cfg!(target_os = "macos") || dy.abs() > _dx.abs();
        if !vertical || dy == 0.0 || !allowed(prefs, target, c.current_event_state()) {
            #[cfg(target_os = "macos")]
            trackpad.reset();
            return glib::Propagation::Proceed;
        }
        #[cfg(target_os = "macos")]
        let dy = trackpad.take(dy, c.unit());
        if dy != 0.0 {
            change(-dy, prefs.step as usize);
        }
        glib::Propagation::Stop
    });
    widget.add_controller(wheel);
}

/// Natural units: 1 for dB, Hz, ms, degrees and percentage-position knobs;
/// 0.01 for normalised values, 0.05 for small logarithmic ratios (Q).
/// Large/Medium round range/20 and range/50 up to a clean 1/2/5 decade.
pub(crate) fn knob_steps(min: f64, max: f64, log: bool) -> [f64; 3] {
    let unit: f64 = if max - min <= 1.0 { 0.01 } else if log && max <= 20.0 { 0.05 } else { 1.0 };
    let clean = |divisor: f64| {
        let raw = ((max - min) / divisor).max(unit);
        let decade = 10.0_f64.powf(raw.log10().floor());
        [1.0, 2.0, 5.0, 10.0].into_iter().map(|n| n * decade)
            .find(|step| *step >= raw - 1e-12).unwrap_or(raw).max(unit)
    };
    [clean(20.0), clean(50.0), unit]
}

pub fn attach_knob(
    widget: &impl IsA<gtk::Widget>,
    min: f64,
    max: f64,
    log: bool,
    change: impl Fn(f64, f64, usize) + 'static,
) {
    let steps = knob_steps(min, max, log);
    connect(widget, Target::Knob, move |direction, size| change(direction, steps[size], size));
}

/// Pan, HPF and EQ nodes share the knob wheel scope and modifier requirement.
pub(crate) fn knob_allowed(state: gdk::ModifierType) -> bool {
    allowed(crate::prefs::fader_wheel(), Target::Knob, state)
}

pub(crate) const PAN_STEPS: [f64; 3] = [8.0, 4.0, 1.0];

pub(crate) fn attach_pan(scale: &gtk::Scale) {
    let weak = scale.downgrade();
    connect(scale, Target::Knob, move |direction, size| {
        if let Some(scale) = weak.upgrade() {
            scale.set_value(next(scale.value(), direction, PAN_STEPS[size], -64.0, 64.0));
        }
    });
}

pub fn knob_value(value: f64, direction: f64, step: f64, min: f64, max: f64) -> f64 {
    next(value, direction, step, min, max)
}

fn next(db: f64, direction: f64, step: f64, min: f64, max: f64) -> f64 {
    let first = (min / step).floor() + 1.0;
    let grid = if min == FLOOR_DB && db <= min {
        if direction > 0.0 { first + direction - 1.0 } else { return min; }
    } else {
        (db / step).round() + direction
    };
    let value = grid * step;
    if value <= min { min } else { value.min(max) }
}

/// Replaces every existing scroll controller, including GtkRange's default handler.
/// `to_db` and `to_position` must describe the scale's actual (possibly tapered) domain.
pub fn attach(
    scale: &gtk::Scale,
    kind: Kind,
    min: f64,
    max: f64,
    to_db: impl Fn(f64) -> f64 + 'static,
    to_position: impl Fn(f64) -> f64 + 'static,
) {
    let controllers = scale.observe_controllers();
    for i in 0..controllers.n_items() {
        if let Some(c) = controllers.item(i).and_downcast::<gtk::EventControllerScroll>() {
            c.set_propagation_phase(gtk::PropagationPhase::None);
        }
    }
    // GTK must not round tapered positions before the dB callback sees them.
    scale.set_round_digits(-1);
    let weak = scale.downgrade();
    connect(scale, Target::Fader, move |direction, size| {
        if let Some(scale) = weak.upgrade() {
            let db = next(to_db(scale.value()), direction, kind.steps()[size], min, max);
            scale.set_value(to_position(db));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wheel_targets_and_all_modifier_keys_gate_both_controls() {
        let modifiers = MODIFIERS;
        for targets in 0..4 {
            for target in [Target::Fader, Target::Knob] {
                let enabled = targets == 0 || matches!((targets, target), (1, Target::Fader) | (2, Target::Knob));
                for (key, modifier) in modifiers.into_iter().enumerate() {
                    let mut prefs = crate::prefs::FaderWheel { targets, require_key: true, key: key as u32, step: 1 };
                    assert!(!allowed(prefs, target, gdk::ModifierType::empty()));
                    assert_eq!(allowed(prefs, target, modifier), enabled);
                    assert!(!allowed(prefs, target, modifiers[(key + 1) % 4]));
                    prefs.require_key = false;
                    assert_eq!(allowed(prefs, target, gdk::ModifierType::empty()), enabled);
                }
            }
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn trackpad_accumulates_pixels_without_scaling_wheel_notches() {
        let steps = TrackpadSteps::default();
        use gdk::ScrollUnit::{Surface, Wheel};
        assert_eq!(steps.take(11.0, Surface), 0.0);
        assert_eq!(steps.take(20.0, Surface), 1.0);
        assert_eq!(steps.take(-33.0, Surface), -1.0);
        steps.reset();
        assert_eq!(steps.take(-23.0, Surface), 0.0);
        assert_eq!(steps.take(-1.0, Wheel), -1.0);
        assert_eq!(steps.take(-1.0, Surface), 0.0);
    }

    #[test]
    fn pan_steps_use_an_exact_centred_grid() {
        for step in PAN_STEPS {
            assert_eq!(next(-step, 1.0, step, -64.0, 64.0), 0.0);
            assert_eq!(next(step, -1.0, step, -64.0, 64.0), 0.0);
            assert_eq!(next(-64.0, -1.0, step, -64.0, 64.0), -64.0);
            assert_eq!(next(64.0, 1.0, step, -64.0, 64.0), 64.0);
            assert_eq!(next(-step - 0.1, 1.0, step, -64.0, 64.0), 0.0);
        }
    }

    #[test]
    fn eq_nodes_follow_knob_scope_and_ctrl_requirement() {
        let prefs = crate::prefs::FaderWheel { targets: 0, require_key: true, key: 0, step: 1 };
        assert!(!allowed(prefs, Target::Knob, gdk::ModifierType::empty()));
        assert!(allowed(prefs, Target::Knob, gdk::ModifierType::CONTROL_MASK));
        assert!(!allowed(crate::prefs::FaderWheel { targets: 1, ..prefs }, Target::Knob, gdk::ModifierType::CONTROL_MASK));
        assert!(allowed(crate::prefs::FaderWheel { targets: 2, ..prefs }, Target::Knob, gdk::ModifierType::CONTROL_MASK));
    }

    #[test]
    fn knob_steps_are_clean_and_snap_to_natural_units() {
        assert_eq!(knob_steps(0.0, 1.0, false), [0.05, 0.02, 0.01]);
        assert_eq!(knob_steps(-12.0, 12.0, false), [2.0, 1.0, 1.0]);
        assert_eq!(knob_steps(20.0, 20000.0, true), [1000.0, 500.0, 1.0]);
        assert_eq!(knob_steps(0.5, 12.0, true), [1.0, 0.5, 0.05]);
        assert_eq!(knob_value(2.4, 1.0, 1.0, 0.0, 15.0), 3.0);
        assert_eq!(knob_value(14.9, 1.0, 1.0, 0.0, 15.0), 15.0);
        assert_eq!(knob_value(20.0, -1.0, 1.0, 20.0, 20000.0), 20.0);
    }

    #[test]
    fn each_kind_and_step_hits_unity_and_clamps() {
        for kind in [Kind::Mix, Kind::Volume, Kind::Gain] {
            for step in kind.steps() {
                assert_eq!(next(-step, 1.0, step, FLOOR_DB, 6.0), 0.0);
                assert_eq!(next(step, -1.0, step, FLOOR_DB, 6.0), 0.0);
                assert_eq!(next(6.0, 1.0, step, FLOOR_DB, 6.0), 6.0);
                assert_eq!(next(0.0, -1.0, step, 0.0, 75.0), 0.0);
                assert_eq!(next(75.0, 1.0, step, 0.0, 75.0), 75.0);
                assert!((next(0.0, 1.0, step, FLOOR_DB, 6.0) - step).abs() < 1e-12);
            }
        }
    }

    #[test]
    fn infinity_is_below_first_finite_grid_value() {
        for step in [5.0, 3.0, 1.0, 0.1] {
            let first = next(FLOOR_DB, 1.0, step, FLOOR_DB, 6.0);
            assert!(first > FLOOR_DB);
            assert_eq!(next(first, -1.0, step, FLOOR_DB, 6.0), FLOOR_DB);
            assert_eq!(next(FLOOR_DB, -1.0, step, FLOOR_DB, 6.0), FLOOR_DB);
        }
    }

    #[test]
    fn snaps_in_db_before_stepping_and_survives_taper_round_trip() {
        assert_eq!(next(-3.0, 3.0, 1.0, FLOOR_DB, 6.0), 0.0);
        assert_eq!(next(FLOOR_DB, 2.0, 1.0, FLOOR_DB, 6.0), -126.0);
        assert_eq!(next(-0.02, 1.0, 1.0, FLOOR_DB, 6.0), 1.0);
        assert_eq!(next(-0.98, 1.0, 1.0, FLOOR_DB, 6.0), 0.0);
        for max in [0.0, 6.0] {
            for step in Kind::Mix.steps() {
                let db = crate::taper::db(crate::taper::pos(-step, max), max);
                assert_eq!(next(db, 1.0, step, FLOOR_DB, max), 0.0);
            }
        }
    }
}
