//! Shared fader wheel handling; steps are on a dB grid, never on the tapered travel.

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
    fn steps(self) -> [f64; 3] {
        match self {
            Self::Mix => [3.0, 1.0, 0.1],
            Self::Volume => [5.0, 3.0, 1.0],
            Self::Gain => [5.0, 1.0, 1.0],
        }
    }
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
    let wheel = gtk::EventControllerScroll::new(
        gtk::EventControllerScrollFlags::VERTICAL | gtk::EventControllerScrollFlags::DISCRETE,
    );
    wheel.set_propagation_phase(gtk::PropagationPhase::Capture);
    wheel.connect_scroll(move |c, _, dy| {
        let prefs = crate::prefs::fader_wheel();
        let modifier = [gdk::ModifierType::CONTROL_MASK, gdk::ModifierType::SHIFT_MASK,
            gdk::ModifierType::ALT_MASK, gdk::ModifierType::SUPER_MASK][prefs.key as usize];
        if (prefs.require_key && !c.current_event_state().contains(modifier)) || dy == 0.0 {
            return glib::Propagation::Proceed;
        }
        if let Some(scale) = c.widget().and_downcast::<gtk::Scale>() {
            let step = kind.steps()[prefs.step as usize];
            let db = next(to_db(scale.value()), -dy, step, min, max);
            scale.set_value(to_position(db));
        }
        glib::Propagation::Stop
    });
    scale.add_controller(wheel);
}

#[cfg(test)]
mod tests {
    use super::*;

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
