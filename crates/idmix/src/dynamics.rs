//! The compressor as a transfer curve: input level across, output level up. Dragging the knee
//! sets the threshold (sideways) and the makeup gain (up/down); a dot shows where the signal is
//! right now. Ratio, mix, attack and release sit under the curve.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use idmix_core::controls::{self, Ctl, Value};

use crate::{Binding, Ui};

const IN_LO: f64 = -60.0;
const OUT_LO: f64 = -60.0;
const OUT_HI: f64 = 12.0;

/// Output level for `inp` (dBFS) through the compressor, with the wet/dry mix applied in
/// amplitude, as a parallel compressor blends.
fn transfer(inp: f64, thr: f64, ratio: f64, makeup: f64, mix: f64) -> f64 {
    let wet = if inp < thr { inp } else { thr + (inp - thr) / ratio.max(1.0) } + makeup;
    let amp = (1.0 - mix) * 10f64.powf(inp / 20.0) + mix * 10f64.powf(wet / 20.0);
    20.0 * amp.max(1e-9).log10()
}

pub fn panel(ui: &Rc<Ui>, a: u8) -> gtk::Box {
    let col = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).hexpand(true).build();
    col.append(&gtk::Label::builder().label("Compressor").xalign(0.0).css_classes(["heading-l"]).build());
    let area = gtk::DrawingArea::builder().content_height(230).hexpand(true).build();
    // While dragging, the curve follows the pointer until the device confirms the values.
    let pending: Rc<Cell<Option<(f64, f64)>>> = Rc::default();
    let (u, pend) = (ui.clone(), pending.clone());
    area.set_draw_func(move |a_, cr, w, h| {
        let (w, h) = (f64::from(w), f64::from(h));
        let v = u.values.borrow();
        let num = |c: Ctl, d: f64| v.get(&c).map_or(d, |x| x.as_f64());
        let (mut thr, ratio, mut makeup, mix) = (num(Ctl::CompThreshold(a), -18.0), num(Ctl::CompRatio(a), 4.0), num(Ctl::CompMakeup(a), 0.0), num(Ctl::CompMix(a), 0.0));
        drop(v);
        if let Some((t, m)) = pend.get() {
            (thr, makeup) = (t, m);
        }
        let x = |db: f64| (db - IN_LO) / -IN_LO * w;
        let y = |db: f64| h - (db.clamp(OUT_LO, OUT_HI) - OUT_LO) / (OUT_HI - OUT_LO) * h;
        let fg = a_.color();
        let ink = |alpha: f64| cr.set_source_rgba(fg.red().into(), fg.green().into(), fg.blue().into(), alpha);
        ink(0.06);
        cr.rectangle(0.0, 0.0, w, h);
        let _ = cr.fill();
        // Grid every 12 dB and the unity line.
        cr.set_line_width(1.0);
        ink(0.12);
        for db in (-48..=0).step_by(12) {
            let db = f64::from(db);
            cr.move_to(x(db).round() + 0.5, 0.0);
            cr.line_to(x(db).round() + 0.5, h);
            cr.move_to(0.0, y(db).round() + 0.5);
            cr.line_to(w, y(db).round() + 0.5);
        }
        let _ = cr.stroke();
        ink(0.25);
        cr.set_dash(&[4.0, 4.0], 0.0);
        cr.move_to(x(IN_LO), y(IN_LO));
        cr.line_to(x(0.0), y(0.0));
        let _ = cr.stroke();
        cr.set_dash(&[], 0.0);
        // The curve: red when the compressor is in, faint when its mix is 0 (off).
        let on = mix > 0.0;
        cr.set_line_width(3.0);
        if on {
            cr.set_source_rgb(0.886, 0.137, 0.102);
        } else {
            ink(0.35);
        }
        let mut px = 0.0;
        while px <= w {
            let inp = IN_LO + px / w * -IN_LO;
            let out = transfer(inp, thr, ratio, makeup, mix.max(if on { 0.0 } else { 1.0 }));
            if px == 0.0 { cr.move_to(px, y(out)) } else { cr.line_to(px, y(out)) }
            px += 2.0;
        }
        let _ = cr.stroke();
        // The knee: drag it.
        let ky = y(thr + makeup);
        cr.new_sub_path();
        cr.arc(x(thr), ky, 8.0, 0.0, std::f64::consts::TAU);
        ink(1.0);
        let _ = cr.fill();
        // Where the signal is now.
        if let Some(&level) = u.input_levels.borrow().get(usize::from(a))
            && level > IN_LO
        {
            let out = transfer(level, thr, ratio, makeup, if on { mix } else { 0.0 });
            cr.new_sub_path();
            cr.arc(x(level), y(out), 5.0, 0.0, std::f64::consts::TAU);
            cr.set_source_rgb(0.184, 0.702, 0.267);
            let _ = cr.fill();
        }
        ink(0.6);
        cr.set_font_size(11.0);
        cr.move_to(6.0, 14.0);
        let label = if on { format!("{} dB · {ratio:.0}:1 · +{makeup:.1} dB", crate::taper::text(thr, 1)) } else { "off (mix 0 %)".into() };
        let _ = cr.show_text(&label);
    });

    let drag = gtk::GestureDrag::new();
    let start: Rc<Cell<(f64, f64)>> = Rc::default();
    let (u, st, pend) = (ui.clone(), start.clone(), pending.clone());
    drag.connect_drag_begin(move |_, _, _| {
        let v = u.values.borrow();
        let num = |c: Ctl, d: f64| v.get(&c).map_or(d, |x| x.as_f64());
        st.set((num(Ctl::CompThreshold(a), -18.0), num(Ctl::CompMakeup(a), 0.0)));
        pend.set(Some(st.get()));
    });
    let (u, st, pend) = (ui.clone(), start.clone(), pending.clone());
    drag.connect_drag_update(move |g, dx, dy| {
        let Some(w) = g.widget() else { return };
        let (t0, m0) = st.get();
        let thr = ((t0 + dx / f64::from(w.width()) * -IN_LO).clamp(-60.0, 0.0) * 2.0).round() / 2.0;
        let makeup = ((m0 - dy / f64::from(w.height()) * (OUT_HI - OUT_LO)).clamp(0.0, 12.0) * 2.0).round() / 2.0;
        pend.set(Some((thr, makeup)));
        u.send(Ctl::CompThreshold(a), Value::Real(thr));
        u.send(Ctl::CompMakeup(a), Value::Real(makeup));
        w.queue_draw();
    });
    let pend = pending.clone();
    drag.connect_drag_end(move |g, _, _| {
        pend.set(None);
        if let Some(w) = g.widget() {
            w.queue_draw();
        }
    });
    area.add_controller(drag);
    ui.comp_graphs.borrow_mut().push((a, area.clone()));
    col.append(&area);

    let ratios = gtk::Box::builder().css_classes(["linked", "segment"]).build();
    let mut first: Option<gtk::ToggleButton> = None;
    let mut items = Vec::new();
    for &(label, value) in controls::COMP_RATIOS {
        let b = gtk::ToggleButton::builder().label(label).hexpand(true).build();
        b.set_group(first.as_ref());
        first.get_or_insert_with(|| b.clone());
        let u = ui.clone();
        b.connect_toggled(move |b| {
            if b.is_active() {
                u.send(Ctl::CompRatio(a), Value::Real(f64::from(value)));
            }
        });
        ratios.append(&b);
        items.push((b, value));
    }
    ui.bind(Ctl::CompRatio(a), Binding::Segment(items));
    col.append(&ratios);
    let g = adw::PreferencesGroup::new();
    crate::knob(ui, &g, "Mix (0 % = off)", Ctl::CompMix(a), (0.0, 1.0, 0.01), |v| {
        if v <= 0.0 { "off".into() } else { format!("{:.0} %", v * 100.0) }
    });
    crate::knob(ui, &g, "Attack", Ctl::CompAttack(a), (3.4, 1000.0, 0.5), |v| format!("{v:.1} ms"));
    crate::knob(ui, &g, "Release", Ctl::CompRelease(a), (3.4, 10000.0, 1.0), |v| format!("{v:.0} ms"));
    col.append(&g);
    col
}

#[cfg(test)]
mod tests {
    use super::transfer;

    #[test]
    fn transfer_follows_threshold_ratio_makeup_and_mix() {
        // Below the threshold: unchanged (plus makeup). Above: the excess divided by the ratio.
        assert!((transfer(-30.0, -18.0, 4.0, 0.0, 1.0) + 30.0).abs() < 1e-9);
        assert!((transfer(-6.0, -18.0, 4.0, 0.0, 1.0) + 15.0).abs() < 1e-9);
        assert!((transfer(-6.0, -18.0, 4.0, 3.0, 1.0) + 12.0).abs() < 1e-9);
        // Mix 0 is the dry signal; a 50 % blend sits between dry and wet.
        assert!((transfer(-6.0, -18.0, 4.0, 0.0, 0.0) + 6.0).abs() < 1e-9);
        let half = transfer(-6.0, -18.0, 4.0, 0.0, 0.5);
        assert!(half < -6.0 && half > -15.0, "{half}");
    }
}
