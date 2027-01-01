//! Segmented level meters coloured like hardware: green, then yellow, then red near clipping.
//! The zone thresholds and colours are user settings (`prefs`), shared by every meter.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;

/// Bottom of the scale: meters show the top 60 dB.
const FLOOR_DB: f64 = -60.0;
/// Segment pitch and gap in pixels.
const SEG: f64 = 6.0;
const GAP: f64 = 2.0;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Zones {
    /// Yellow from this level (dBFS), red from `red`.
    pub yellow: f64,
    pub red: f64,
    pub colours: [gtk::gdk::RGBA; 3],
}

thread_local! {
    static ZONES: Cell<Option<Zones>> = const { Cell::new(None) };
}

pub fn zones() -> Zones {
    ZONES.with(|z| {
        z.get().unwrap_or_else(|| {
            let loaded = crate::prefs::meter_zones();
            z.set(Some(loaded));
            loaded
        })
    })
}

pub fn set_zones(new: Zones) {
    ZONES.with(|z| z.set(Some(new)));
    crate::prefs::set_meter_zones(&new);
}

#[derive(Clone)]
pub struct Meter {
    pub area: gtk::DrawingArea,
    db: Rc<Cell<f64>>,
    readout: Option<(gtk::Label, Cell<i32>)>,
}

impl Meter {
    pub fn new(orientation: gtk::Orientation) -> Self {
        let area = gtk::DrawingArea::new();
        match orientation {
            gtk::Orientation::Vertical => {
                area.set_content_width(14);
                area.set_content_height(220);
            }
            _ => {
                area.set_content_height(8);
                area.set_hexpand(true);
                area.set_valign(gtk::Align::Center);
            }
        }
        area.add_css_class("meter");
        let db = Rc::new(Cell::new(f64::NEG_INFINITY));
        let level = db.clone();
        let vertical = orientation == gtk::Orientation::Vertical;
        area.set_draw_func(move |a, cr, w, h| {
            let (w, h) = (f64::from(w), f64::from(h));
            let z = zones();
            let len = if vertical { h } else { w };
            let n = ((len + GAP) / SEG).floor().max(1.0) as usize;
            let lit = ((level.get() - FLOOR_DB) / -FLOOR_DB).clamp(0.0, 1.0) * n as f64;
            // Unlit segments: the foreground at low alpha, so they read in light and dark themes.
            let fg = a.color();
            for i in 0..n {
                let seg_db = FLOOR_DB + (i as f64 + 1.0) / n as f64 * -FLOOR_DB;
                let c = if (i as f64) < lit {
                    if seg_db > z.red {
                        z.colours[2]
                    } else if seg_db > z.yellow {
                        z.colours[1]
                    } else {
                        z.colours[0]
                    }
                } else {
                    gtk::gdk::RGBA::new(fg.red(), fg.green(), fg.blue(), 0.10)
                };
                cr.set_source_rgba(c.red().into(), c.green().into(), c.blue().into(), c.alpha().into());
                let p = i as f64 * SEG;
                if vertical {
                    cr.rectangle(0.0, h - p - (SEG - GAP), w, SEG - GAP);
                } else {
                    cr.rectangle(p, 0.0, SEG - GAP, h);
                }
                let _ = cr.fill();
            }
        });
        Self { area, db, readout: None }
    }

    pub(crate) fn with_readout(mut self, label: &gtk::Label) -> Self {
        self.readout = Some((label.clone(), Cell::new(i32::MIN)));
        self
    }

    pub fn set_db(&self, db: Option<f64>) {
        if let Some((label, shown)) = &self.readout && label.is_mapped() {
            let rounded = db.map_or(i32::MIN, |v| v.round() as i32);
            if shown.replace(rounded) != rounded {
                if rounded == i32::MIN { label.set_label("—"); }
                else if rounded as f64 <= FLOOR_DB { label.set_label("−∞"); }
                else { label.set_label(&rounded.to_string()); }
            }
        }
        let v = db.unwrap_or(f64::NEG_INFINITY);
        if v != self.db.get() {
            self.db.set(v);
            self.area.queue_draw();
        }
    }
}
