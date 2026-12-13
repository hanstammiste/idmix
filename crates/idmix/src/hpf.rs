use std::rc::Rc;

use gtk::prelude::*;
use idmix_core::controls::{self, Ctl, Value};

use crate::{Binding, Ui};

pub fn freq_control(ui: &Rc<Ui>, a: u8) -> gtk::Widget {
    let button = gtk::MenuButton::builder()
        .label("100 Hz")
        .css_classes(["flat", "caption"])
        .tooltip_text("High-pass cutoff (20–250 Hz)")
        .build();
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    content.append(&gtk::Label::new(Some("High-pass cutoff")));
    let value = gtk::Label::new(None);
    content.append(&value);
    let scale = crate::slider(20f64.ln(), 250f64.ln(), 0.01);
    scale.set_round_digits(-1);
    scale.set_draw_value(false);
    scale.set_size_request(220, -1);
    let weak = scale.downgrade();
    crate::wheel::attach_knob(&scale, 20.0, 250.0, true, move |direction, step, _| {
        if let Some(s) = weak.upgrade() {
            s.set_value(crate::wheel::knob_value(s.value().exp(), direction, step, 20.0, 250.0).ln());
        }
    });
    content.append(&scale);
    let reset = gtk::Button::with_label("Reset to 100 Hz");
    content.append(&reset);
    button.set_popover(Some(&gtk::Popover::builder().child(&content).build()));

    let ctl = Ctl::HpfFreq(a);
    let freq = ui.values.borrow().get(&ctl).map_or(f64::from(controls::HPF_DEFAULT_HZ), |v| v.as_f64());
    update(&scale, &button, &value, freq);
    let (u, b, label) = (Rc::downgrade(ui), button.downgrade(), value.clone());
    scale.connect_value_changed(move |s| {
        let Some(u) = u.upgrade() else { return };
        if u.updating.get() {
            return;
        }
        let hz = s.value().exp().round().clamp(20.0, 250.0);
        let text = format!("{hz:.0} Hz");
        label.set_label(&text);
        if let Some(b) = b.upgrade() {
            b.set_label(&text);
        }
        u.send(ctl, Value::Int(hz as i32));
    });
    let s = scale.clone();
    reset.connect_clicked(move |_| s.set_value(f64::from(controls::HPF_DEFAULT_HZ).ln()));
    ui.bind(ctl, Binding::HpfFreq(scale, button.clone(), value));
    button.upcast()
}

pub(super) fn update(scale: &gtk::Scale, button: &gtk::MenuButton, label: &gtk::Label, hz: f64) {
    scale.set_value(hz.ln());
    let text = format!("{hz:.0} Hz");
    button.set_label(&text);
    label.set_label(&text);
}
