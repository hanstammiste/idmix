//! Console fader taper. Positions run 0..=100; gain faders keep their own linear scale.

use idmix_core::controls::FLOOR_DB;

// Reserve most travel for useful mixing levels, compressing the quiet tail.
const POINTS: [(f64, f64); 7] = [(FLOOR_DB, 0.0), (-60.0, 8.0), (-40.0, 20.0), (-20.0, 40.0), (-10.0, 60.0), (0.0, 80.0), (6.0, 100.0)];

fn interpolate(value: f64, inverse: bool) -> f64 {
    for pair in POINTS.windows(2) {
        let [(a, x), (b, y)] = [pair[0], pair[1]];
        let (a, b, x, y) = if inverse { (x, y, a, b) } else { (a, b, x, y) };
        if value <= b {
            return x + (value.max(a) - a) / (b - a) * (y - x);
        }
    }
    if inverse { 6.0 } else { 100.0 }
}

pub fn pos(db: f64, max: f64) -> f64 {
    interpolate(db.min(max), false) / interpolate(max, false) * 100.0
}

pub fn db(pos: f64, max: f64) -> f64 {
    interpolate(pos.clamp(0.0, 100.0) / 100.0 * interpolate(max, false), true)
}

/// A level as signage sets it: real minus sign, "−∞" for off.
pub fn text(db: f64, digits: usize) -> String {
    if db <= FLOOR_DB { "\u{2212}\u{221e}".into() } else { format!("{db:.digits$}").replace('-', "\u{2212}") }
}

/// Scale marks share exactly the fader's taper, including its real upper limit.
pub fn marks(scale: &gtk::Scale, max: f64) {
    use gtk::prelude::*;
    fn update(scale: &gtk::Scale, max: f64, short: bool) {
        scale.clear_marks();
        scale.add_mark(pos(max, max), gtk::PositionType::Left, Some(if max > 0.0 { "+6" } else { "0" }));
        for (db, text) in [(0.0, "0"), (-10.0, "−10"), (-20.0, "−20"), (-40.0, "−40"), (FLOOR_DB, "−∞")] {
            if db >= max || (short && (db == -10.0 || db == -40.0)) { continue; }
            scale.add_mark(pos(db, max), gtk::PositionType::Left, Some(text));
        }
    }
    update(scale, max, false);
    let short = std::cell::Cell::new(false);
    scale.add_tick_callback(move |s, _| {
        let now = s.height() < 100;
        if short.replace(now) != now { update(s, max, now); }
        gtk::glib::ControlFlow::Continue
    });
}

#[cfg(test)]
mod tests {
    use super::{POINTS, db, pos};

    #[test]
    fn round_trips_and_keeps_the_ends() {
        for max in [0.0, 6.0] {
            for i in -32768..=(max * 256.0) as i32 {
                let d = f64::from(i) / 256.0;
                assert!((db(pos(d, max), max) - d).abs() < 1e-9, "{d} at max {max}");
            }
            assert_eq!((pos(-128.0, max), pos(max, max)), (0.0, 100.0));
        }
    }

    #[test]
    fn mixing_marks_have_room_at_minimum_travel() {
        for (d, p) in POINTS { assert_eq!(pos(d, 6.0), p); }
        for max in [0.0, 6.0] {
            let marks = if max > 0.0 { vec![-128.0, -40.0, -20.0, -10.0, 0.0, max] } else { vec![-128.0, -40.0, -20.0, -10.0, max] };
            for pair in marks.windows(2) {
                assert!((pos(pair[1], max) - pos(pair[0], max)) * 1.04 >= 20.0);
            }
        }
    }
}
