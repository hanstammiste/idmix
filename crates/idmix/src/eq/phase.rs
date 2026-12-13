use super::*;
use super::graph::{GRAPH_FS, freq_of, text, x_of};

impl Eq {
    pub(super) fn phase_kind(&self, input: usize) -> FilterType {
        match (self.phase_on[input].get(), self.phase[input].get().1) {
            (false, _) => FilterType::Bypass,
            (true, false) => FilterType::AllPass1,
            (true, true) => FilterType::AllPass2,
        }
    }

    pub(super) fn upload_phase(&self, input: usize) {
        let _ = self.tx.send(Cmd::Apf {
            input: input as u8, kind: self.phase_kind(input), phase: self.phase[input].get().0,
            polarity: self.polarity[input].get(),
        });
    }

    pub(super) fn phase_changed(&self, input: usize) {
        self.refresh();
        self.upload_phase(input);
        self.save();
    }

    pub(super) fn phase_editor(self: &Rc<Self>, input: usize, panel: &gtk::Box) -> PhaseEditor {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 16);
        row.add_css_class("eq-phase");
        let controls = gtk::Box::new(gtk::Orientation::Vertical, 10);
        let switches = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let polarity = gtk::ToggleButton::with_label("Polarity 180°");
        polarity.add_css_class("key");
        polarity.add_css_class("key-s");
        polarity.set_tooltip_text(Some("Invert microphone polarity"));
        let me = self.clone();
        polarity.connect_toggled(move |b| {
            if me.loading.get() { return; }
            me.polarity[input].set(b.is_active());
            me.phase_changed(input);
        });
        switches.append(&polarity);
        switches.append(&gtk::Label::new(Some("Phase")));
        let on = gtk::Switch::builder().valign(gtk::Align::Center).tooltip_text("Enable variable phase").build();
        let me = self.clone();
        on.connect_active_notify(move |s| {
            if me.loading.get() { return; }
            me.phase_on[input].set(s.is_active());
            me.phase_changed(input);
        });
        switches.append(&on);
        let order = gtk::DropDown::from_strings(&["First order", "Second order"]);
        let me = self.clone();
        order.connect_selected_notify(move |d| {
            if me.loading.get() { return; }
            me.phase[input].set((me.phase[input].get().0, d.selected() == 1));
            me.phase_changed(input);
        });
        switches.append(&order);
        controls.append(&switches);
        let knob = crate::knob::Knob::new("Phase", 0.0, 180.0, 90.0, false, |v| format!("{v:.0}°")).editable(parse_value);
        let me = self.clone();
        knob.connect_changed(move |v| {
            if me.loading.get() { return; }
            me.phase[input].set((v.round(), me.phase[input].get().1));
            me.phase_changed(input);
        });
        controls.append(&knob.root);
        row.append(&controls);
        let graph = gtk::DrawingArea::builder().content_width(220).content_height(90).hexpand(true).build();
        let me = self.clone();
        graph.set_draw_func(move |_, cr, w, h| {
            let (w, h) = (f64::from(w), f64::from(h));
            let (left, top, width, height) = (8.0, 14.0, w - 44.0, h - 32.0);
            cr.set_source_rgb(0.065, 0.065, 0.065); let _ = cr.paint();
            cr.set_line_width(1.0);
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.15);
            for f in [100.0, 1000.0, 10000.0] {
                let x = left + x_of(f, width);
                cr.move_to(x, top); cr.line_to(x, top + height);
            }
            let span = if me.polarity[input].get() { 540.0 } else { 360.0 };
            for degree in [0.0, -span / 2.0, -span] {
                let y = top - degree / span * height;
                cr.move_to(left, y); cr.line_to(left + width, y);
            }
            let _ = cr.stroke();
            cr.set_source_rgb(0.72, 0.72, 0.72);
            text(cr, left, h - 4.0, 9.0, "20 Hz");
            text(cr, left + width - 25.0, h - 4.0, 9.0, "20k");
            text(cr, left + width + 5.0, top + 3.0, 9.0, "0°");
            text(cr, left + width + 5.0, top + height / 2.0 + 3.0, 9.0, &format!("−{:.0}", span / 2.0));
            text(cr, left + width + 5.0, top + height + 3.0, 9.0, &format!("−{span:.0}"));
            let coeffs = dsp::apf_coeffs(me.phase_kind(input), me.phase[input].get().0, me.polarity[input].get(), GRAPH_FS);
            let mut previous = 0.0;
            let mut offset = 0.0;
            for n in 0..=200 {
                let fraction = f64::from(n) / 200.0;
                let phase = dsp::response(coeffs, freq_of(fraction * width, width), GRAPH_FS).1.to_degrees();
                if n > 0 {
                    if phase - previous > 180.0 { offset -= 360.0; }
                    else if phase - previous < -180.0 { offset += 360.0; }
                } else if phase > 0.0 { offset = -360.0; }
                previous = phase;
                let (x, y) = (left + fraction * width, top - (phase + offset) / span * height);
                if n == 0 { cr.move_to(x, y); } else { cr.line_to(x, y); }
            }
            if me.phase_on[input].get() || me.polarity[input].get() { cr.set_source_rgb(0.886, 0.137, 0.102); }
            else { cr.set_source_rgb(0.38, 0.43, 0.47); }
            cr.set_line_width(1.6); let _ = cr.stroke();
        });
        graph.set_tooltip_text(Some("Phase response · log frequency 20 Hz–20 kHz · includes polarity inversion"));
        row.append(&graph);
        panel.append(&row);
        PhaseEditor { polarity, on, knob, order, graph }
    }
}
