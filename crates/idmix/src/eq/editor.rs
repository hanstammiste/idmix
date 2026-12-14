use super::*;

const TYPES: [(&str, FilterType); 5] = [
    ("Low shelf", FilterType::LowShelf2),
    ("Bell", FilterType::Parametric),
    ("High shelf", FilterType::HighShelf2),
    ("High cut", FilterType::LowPass2),
    ("Low cut", FilterType::HighPass2),
];

impl Eq {
    pub(super) fn refresh(&self) {
        self.loading.set(true);
        for e in self.editors.borrow().iter() {
            let i = e.input;
            let n = self.selected[i].get();
            let b = self.bands.borrow()[i][n];
            e.title.set_label(&format!("Band {} · shape", n + 1));
            for (button, t) in e.types.iter().zip(TYPES) { button.set_active(t.1 == b.kind); }
            e.fields[0].set_value(b.freq);
            e.fields[1].set_value(b.gain_db);
            e.fields[1].root.set_sensitive(has_gain(b.kind));
            e.fields[1].root.set_tooltip_text(Some(if has_gain(b.kind) { "Gain in dB" } else { "No gain for cut filters" }));
            e.fields[2].set_value(b.q);
            for (band, (chip, label)) in e.bands.iter().enumerate() {
                chip.set_active(band == n);
                label.set_label(&format!("{}  {}", band + 1, if self.enabled[i][band].get() { "On" } else { "Off" }));
                if self.enabled[i][band].get() { chip.remove_css_class("eq-band-off"); }
                else { chip.add_css_class("eq-band-off"); }
            }
            e.enabled.set_active(self.enabled[i][n].get());
            e.enabled.set_label(if self.enabled[i][n].get() { "Enabled" } else { "Disabled" });
            e.on.set_active(self.on[i].get());
            e.state.set_label(if self.on[i].get() { "ON" } else { "OFF" });
            if let Some(p) = &e.phase {
                p.polarity.set_active(self.polarity[i].get());
                p.on.set_active(self.phase_on[i].get());
                p.knob.set_value(self.phase[i].get().0);
                p.order.set_selected(u32::from(self.phase[i].get().1));
                p.graph.queue_draw();
            }
            e.graph.queue_draw();
        }
        self.loading.set(false);
    }

    /// One expanding, self-contained input EQ and (for mic inputs) phase editor.
    pub fn panel(self: &Rc<Self>, input: usize) -> gtk::Box {
        let panel = gtk::Box::new(gtk::Orientation::Vertical, 6);
        panel.set_sensitive(self.writable.get());
        self.panels.borrow_mut().push(panel.clone());
        panel.add_css_class("eq-panel");
        panel.set_hexpand(true);
        panel.set_valign(gtk::Align::Start);
        panel.set_size_request(580, -1);
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        header.add_css_class("eq-header");
        let title = gtk::Label::new(Some("Equalizer"));
        title.add_css_class("heading-l");
        title.set_hexpand(true);
        title.set_xalign(0.0);
        header.append(&title);
        let state = gtk::Label::builder().label("OFF").css_classes(["comp-state"]).build();
        header.append(&state);
        let on = gtk::Switch::builder().valign(gtk::Align::Center).tooltip_text("Enable equalizer").build();
        let me = self.clone();
        on.connect_active_notify(move |s| {
            if me.loading.get() { return; }
            me.on[input].set(s.is_active());
            if let Some(other) = me.mirror(input) {
                me.copy_processing(input, other);
                for n in 0..4 { me.upload(other, n); }
            }
            for n in 0..4 { me.upload(input, n); }
            me.refresh();
            me.save();
        });
        header.append(&on);
        let editor = gtk::Box::new(gtk::Orientation::Vertical, 8);
        let phase = (input < MIC).then(|| {
            let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
            let phase = self.phase_editor(input, &body);
            let popover = gtk::Popover::builder().child(&body).build();
            header.append(&gtk::MenuButton::builder().label("Phase / polarity").css_classes(["key", "key-s"]).popover(&popover).build());
            phase
        });
        panel.append(&header);

        let graph = self.graph(input);
        let range = gtk::DropDown::from_strings(&["±3 dB", "±6 dB", "±12 dB"]);
        range.set_selected(2);
        range.add_css_class("eq-range");
        range.set_valign(gtk::Align::Center);
        range.set_tooltip_text(Some("Graph display range · gain always reaches ±12 dB"));
        let (me, g) = (self.clone(), graph.clone());
        range.connect_selected_notify(move |r| {
            me.ranges[input].set([3.0, 6.0, 12.0][r.selected().min(2) as usize]);
            g.queue_draw();
        });
        header.append(&range);
        graph.set_content_width(360);
        graph.set_content_height(168);
        let body = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let plot = gtk::Box::new(gtk::Orientation::Vertical, 8);
        plot.set_hexpand(true);
        plot.append(&graph);

        let shape_row = gtk::Box::new(gtk::Orientation::Vertical, 4);
        let title = gtk::Label::new(Some("Band 1"));
        title.add_css_class("small-label");
        title.set_width_chars(7);
        title.set_xalign(0.0);
        let shapes = gtk::Box::new(gtk::Orientation::Vertical, 0);
        shapes.add_css_class("linked");
        shapes.add_css_class("segment");
        let mut types = Vec::new();
        let mut shape_buttons = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        shapes.append(&shape_buttons);
        for (index, (label, kind)) in TYPES.into_iter().enumerate() {
            if index == 3 {
                shape_buttons = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                shapes.append(&shape_buttons);
            }
            let button = gtk::ToggleButton::with_label(label);
            let me = self.clone();
            button.connect_clicked(move |_| {
                if me.loading.get() { return; }
                let n = me.selected[input].get();
                me.bands.borrow_mut()[input][n].kind = kind;
                me.changed(input, n);
            });
            shape_buttons.append(&button);
            types.push(button);
        }
        shapes.set_hexpand(true);
        shape_row.append(&shapes);
        let enabled = gtk::ToggleButton::with_label("Enabled");
        enabled.add_css_class("key");
        enabled.add_css_class("key-s");
        enabled.set_tooltip_text(Some("Enable or bypass the selected band"));
        let me = self.clone();
        enabled.connect_toggled(move |b| {
            if me.loading.get() { return; }
            let n = me.selected[input].get();
            me.enabled[input][n].set(b.is_active());
            me.changed(input, n);
        });
        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        actions.append(&enabled);
        shape_row.append(&actions);
        editor.prepend(&title);
        editor.append(&shape_row);
        let numbers = gtk::Box::new(gtk::Orientation::Vertical, 8);
        let knobs = gtk::Box::builder().spacing(4).homogeneous(true).hexpand(true).css_classes(["comp-knobs"]).build();
        let fields = [
            crate::knob::Knob::new("Frequency", 20.0, 20000.0, 1000.0, true, |v| if v >= 1000.0 { format!("{:.2} kHz", v / 1000.0) } else { format!("{v:.0} Hz") }),
            crate::knob::Knob::new("Gain", -12.0, 12.0, 0.0, false, |v| format!("{v:+.1} dB")),
            crate::knob::Knob::new("Q", 0.5, 12.0, 2.0, true, |v| format!("{v:.2}")),
        ].map(|knob| knob.small().editable(parse_value));
        for (field, knob) in fields.iter().enumerate() {
            let me = self.clone();
            knob.connect_changed(move |v| me.set_value(input, field, v));
            knobs.append(&knob.root);
        }
        numbers.append(&knobs);
        let reset = gtk::Button::with_label("Reset");
        reset.add_css_class("key");
        reset.add_css_class("key-s");
        let me = self.clone();
        reset.connect_clicked(move |_| me.reset(input, me.selected[input].get()));
        reset.set_valign(gtk::Align::Center);
        actions.append(&reset);
        editor.append(&numbers);
        let band_bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        band_bar.set_halign(gtk::Align::Center);
        let bands = std::array::from_fn(|n| {
            let chip = gtk::ToggleButton::new();
            chip.add_css_class("chip");
            chip.add_css_class("eq-band-chip");
            let contents = gtk::Box::builder().spacing(6).build();
            let swatch = gtk::Box::builder().valign(gtk::Align::Center).css_classes(["eq-band-swatch", &format!("eq-band-{}", n + 1)]).build();
            let label = gtk::Label::new(None);
            contents.append(&swatch);
            contents.append(&label);
            chip.set_child(Some(&contents));
            chip.set_tooltip_text(Some(&format!("Select band {}", n + 1)));
            let me = self.clone();
            chip.connect_clicked(move |_| {
                if me.loading.get() { return; }
                me.selected[input].set(n);
                me.refresh();
            });
            band_bar.append(&chip);
            (chip, label)
        });
        plot.append(&band_bar);
        body.append(&plot);
        body.append(&editor);
        panel.append(&body);
        self.editors.borrow_mut().push(Editor { input, graph, title, types, fields, bands, enabled, on, state, phase });
        self.refresh();
        panel
    }

    pub(super) fn set_value(&self, input: usize, field: usize, value: f64) {
        let n = self.selected[input].get();
        {
            let mut bands = self.bands.borrow_mut();
            let b = &mut bands[input][n];
            match field {
                0 => b.freq = value.clamp(20.0, 20000.0).round(),
                1 if has_gain(b.kind) => b.gain_db = (value.clamp(-GAIN_DB, GAIN_DB) * 10.0).round() / 10.0,
                2 => b.q = round_q(value),
                _ => return,
            }
        }
        self.changed(input, n);
    }

    pub(super) fn step_value(&self, input: usize, field: usize, direction: f64, fine: bool) {
        let b = self.bands.borrow()[input][self.selected[input].get()];
        let value = match field {
            0 => b.freq * 2f64.powf(direction / if fine { 120.0 } else { 12.0 }),
            1 => b.gain_db + direction * if fine { 0.1 } else { 0.5 },
            _ => b.q + direction * if fine { 0.05 } else { 0.1 },
        };
        self.set_value(input, field, value);
    }

    pub(super) fn band_menu(self: &Rc<Self>, input: usize, band: usize, widget: &gtk::Widget, x: f64, y: f64) {
        let menu = gtk::Popover::new();
        menu.set_parent(widget);
        menu.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        let items = gtk::Box::new(gtk::Orientation::Vertical, 3);
        for (label, kind) in TYPES {
            let button = gtk::Button::with_label(label);
            button.add_css_class("flat");
            let (me, popover) = (self.clone(), menu.downgrade());
            button.connect_clicked(move |_| {
                me.bands.borrow_mut()[input][band].kind = kind;
                me.changed(input, band);
                if let Some(popover) = popover.upgrade() { popover.popdown(); }
            });
            items.append(&button);
        }
        items.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        let enable = gtk::Button::with_label(if self.enabled[input][band].get() { "Disable band" } else { "Enable band" });
        let (me, popover) = (self.clone(), menu.downgrade());
        enable.connect_clicked(move |_| {
            me.enabled[input][band].set(!me.enabled[input][band].get());
            me.changed(input, band);
            if let Some(popover) = popover.upgrade() { popover.popdown(); }
        });
        items.append(&enable);
        let reset = gtk::Button::with_label("Reset band");
        let (me, popover) = (self.clone(), menu.downgrade());
        reset.connect_clicked(move |_| {
            me.reset(input, band);
            if let Some(popover) = popover.upgrade() { popover.popdown(); }
        });
        items.append(&reset);
        menu.set_child(Some(&items));
        menu.connect_closed(|p| p.unparent());
        menu.popup();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eq() -> Rc<Eq> { Eq::new(std::sync::mpsc::channel().0) }

    #[test]
    fn q_fine_wheel_survives_editor_quantisation() {
        let eq = eq();
        eq.selected[0].set(1);
        let step = crate::wheel::knob_steps(0.5, 12.0, true)[2];
        let value = crate::wheel::knob_value(2.0, 1.0, step, 0.5, 12.0);
        eq.set_value(0, 2, value);
        assert_eq!(eq.bands.borrow()[0][1].q, 2.05);
    }

    #[test]
    fn gain_editor_keeps_fine_drag_and_typed_tenths() {
        let eq = eq();
        eq.selected[0].set(1);
        eq.set_value(0, 1, 0.1);
        assert_eq!(eq.bands.borrow()[0][1].gain_db, 0.1);
        eq.set_value(0, 1, -6.3);
        assert_eq!(eq.bands.borrow()[0][1].gain_db, -6.3);
        eq.step_value(0, 1, 1.0, true);
        assert_eq!(eq.bands.borrow()[0][1].gain_db, -6.2);
        eq.step_value(0, 1, -1.0, false);
        assert_eq!(eq.bands.borrow()[0][1].gain_db, -6.7);
    }
}
