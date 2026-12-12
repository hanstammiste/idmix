//! Console fader taper: the top 85 % of the travel covers −60 dB up to the fader's maximum, the
//! bottom 15 % −60 dB down to −128 dB (off). Positions run 0..=100.

use idmix_core::controls::FLOOR_DB;

const KNEE_DB: f64 = -60.0;
const KNEE_POS: f64 = 15.0;

pub fn pos(db: f64, max: f64) -> f64 {
    if db >= KNEE_DB {
        KNEE_POS + (db.min(max) - KNEE_DB) / (max - KNEE_DB) * (100.0 - KNEE_POS)
    } else {
        (db.max(FLOOR_DB) - FLOOR_DB) / (KNEE_DB - FLOOR_DB) * KNEE_POS
    }
}

pub fn db(pos: f64, max: f64) -> f64 {
    if pos >= KNEE_POS {
        (pos.min(100.0) - KNEE_POS) / (100.0 - KNEE_POS) * (max - KNEE_DB) + KNEE_DB
    } else {
        pos.max(0.0) / KNEE_POS * (KNEE_DB - FLOOR_DB) + FLOOR_DB
    }
}

/// A level as signage sets it: real minus sign, "−∞" for off.
pub fn text(db: f64, digits: usize) -> String {
    if db <= FLOOR_DB { "\u{2212}\u{221e}".into() } else { format!("{db:.digits$}").replace('-', "\u{2212}") }
}

/// Scale marks share exactly the fader's taper, including its real upper limit.
pub fn marks(scale: &gtk::Scale, max: f64) {
    use gtk::prelude::*;
    let top = if max > 0.0 { "+6" } else { "0" };
    scale.add_mark(pos(max, max), gtk::PositionType::Left, Some(top));
    if max > 0.0 {
        scale.add_mark(pos(0.0, max), gtk::PositionType::Left, Some("0"));
    }
    for (db, text) in [(-10.0, "−10"), (-20.0, "−20"), (-40.0, "−40"), (-128.0, "−∞")] {
        scale.add_mark(pos(db, max), gtk::PositionType::Left, Some(text));
    }
}

#[cfg(test)]
mod tests {
    use super::{db, pos};

    #[test]
    fn round_trips_and_keeps_the_ends() {
        for max in [0.0, 6.0] {
            for d in [-128.0, -100.0, -60.0, -44.0, -20.0, 0.0] {
                assert!((db(pos(d, max), max) - d).abs() < 1e-9, "{d} at max {max}");
            }
            assert_eq!((pos(-128.0, max), pos(-60.0, max), pos(max, max)), (0.0, 15.0, 100.0));
        }
    }
}
