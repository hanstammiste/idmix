use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use idmix_core::controls::{self, Ctl, Value};
use idmix_core::session::Cmd;

use crate::{Binding, Ui, smartgain};
use crate::widgets::{combo, info};

impl Ui {
    /// Starts Smartgain on exactly the included inputs, re-arming them first.
    pub(crate) fn start_smartgain(&self) {
        let sel: [bool; controls::MIC_INPUTS as usize] = std::array::from_fn(|a| {
            self.bindings.borrow().get(&Ctl::SgArmed(a as u8)).into_iter().flatten().any(|b| matches!(b, Binding::Switch(s) if s.is_active()))
        });
        if !sel.iter().any(|&x| x) {
            self.toasts.add_toast(adw::Toast::new("Include at least one input first"));
            return;
        }
        self.run_smartgain(sel);
    }

    /// Arms exactly `sel` (the iD2 clears its arming after a run) and starts a run.
    pub(crate) fn run_smartgain(&self, sel: [bool; controls::MIC_INPUTS as usize]) {
        self.sg_selection.set(sel);
        for (a, &armed) in sel.iter().enumerate() {
            let _ = self.tx.send(Cmd::Set(Ctl::SgArmed(a as u8), Value::Bool(armed)));
        }
        // The iD2 can drop a command that arrives right after a change; give it a moment.
        let tx = self.tx.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(400), move || {
            let _ = tx.send(Cmd::Set(Ctl::SgTrigger, Value::Int(controls::SG_RUN)));
        });
    }

    fn gain(&self, a: usize) -> f64 {
        self.bindings
            .borrow()
            .get(&Ctl::Gain(a as u8))
            .into_iter()
            .flatten()
            .find_map(|b| if let Binding::Knob(k) = b { Some(k.value().round()) } else { None })
            .unwrap_or(0.0)
    }

    /// Inputs of the last run that didn't pass.
    fn smartgain_failed(&self) -> [bool; controls::MIC_INPUTS as usize] {
        let (sel, res) = (self.sg_selection.get(), self.sg_results.get());
        std::array::from_fn(|a| sel[a] && res[a] != 1)
    }

    /// Announces the outcome when a Smartgain run ends (status leaves "measuring").
    pub(crate) fn follow_smartgain(&self, ctl: Ctl, v: Value) {
        match ctl {
            Ctl::SgResult(a) => {
                let mut r = self.sg_results.get();
                r[a as usize] = v.as_int();
                self.sg_results.set(r);
            }
            Ctl::SgCountdown => self.sg_countdown.set(v.as_int()),
            Ctl::SgDuration => self.sg_duration.set(v.as_int()),
            Ctl::SgStatus => {
                let (was, now) = (self.sg_status.replace(v.as_int()), v.as_int());
                if was != 1 && now == 1 {
                    // Also covers runs started with the SMART button: take the iD2's arming.
                    let armed: [bool; controls::MIC_INPUTS as usize] = std::array::from_fn(|a| {
                        self.bindings.borrow().get(&Ctl::SgArmed(a as u8)).into_iter().flatten().any(|b| matches!(b, Binding::Switch(s) if s.is_active()))
                    });
                    if armed.iter().any(|&x| x) {
                        self.sg_selection.set(armed);
                    }
                    self.sg_gains_before.set(std::array::from_fn(|a| self.gain(a)));
                    self.sg_panel.run(self.sg_countdown.get(), self.sg_duration.get());
                } else if was == 1 && now != 1 {
                    let sel = self.sg_selection.get();
                    let mut lines: Vec<String> = (0..sel.len())
                        .filter(|&a| sel[a])
                        .map(|a| {
                            let r = self.sg_results.get()[a];
                            format!(
                                "{}: {}, gain {:.0} dB (was {:.0} dB)",
                                self.mixer.channel_name(a),
                                controls::SG_RESULTS.get(r as usize).copied().unwrap_or("?"),
                                self.gain(a),
                                self.sg_gains_before.get()[a]
                            )
                        })
                        .collect();
                    lines.insert(0, smartgain::result_summary(sel, self.sg_results.get()));
                    if self.sg_results.get().iter().any(|&r| r == 2 || r == 4) {
                        lines.push("Perform louder during the measurement, or choose a longer measurement time.".into());
                    }
                    let head = if now == 2 { "Smartgain done" } else { "Smartgain didn't finish" };
                    let failed = self.smartgain_failed().iter().any(|&x| x);
                    self.sg_panel.results(head, &lines.join("\n"), failed);
                }
            }
            _ => {}
        }
    }
}

pub(crate) fn smartgain_settings(ui: &Rc<Ui>) -> adw::PreferencesPage {
    let p = adw::PreferencesPage::new();
    let g = adw::PreferencesGroup::builder()
        .title("Smartgain")
        .description("Include the inputs to measure, press Start, then perform at your loudest after the countdown. “Undo last run” puts back the gains from just before the most recent run. Later runs reuse the last selection.")
        .build();
    p.add(&g);
    combo(ui, &g, "Measurement time", Ctl::SgDuration, controls::SG_DURATIONS);
    combo(ui, &g, "Countdown", Ctl::SgCountdown, controls::SG_COUNTDOWNS);
    info(ui, &g, "Status", Ctl::SgStatus, |v| controls::SG_STATUS.get(v.as_int() as usize).copied().unwrap_or("?").to_owned());
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    buttons.set_valign(gtk::Align::Center);
    for (label, value, class) in [("Start", controls::SG_RUN, "suggested-action"), ("Stop", controls::SG_STOP, ""), ("Undo last run", controls::SG_RESTORE, "")] {
        let b = gtk::Button::with_label(label);
        if !class.is_empty() {
            b.add_css_class(class);
        }
        let u = ui.clone();
        b.connect_clicked(move |_| {
            if value == controls::SG_RUN {
                u.start_smartgain();
            } else {
                let _ = u.tx.send(Cmd::Set(Ctl::SgTrigger, Value::Int(value)));
            }
        });
        buttons.append(&b);
    }
    let row = adw::ActionRow::builder().use_markup(false).title("Run").build();
    row.add_suffix(&buttons);
    g.add(&row);
    let summary = gtk::Label::builder().xalign(0.0).build();
    let selection_buttons = gtk::Box::builder().spacing(6).build();
    let selection_row = adw::ActionRow::builder().title("Inputs to measure").build();
    selection_row.add_suffix(&selection_buttons);
    g.add(&selection_row);
    let mut groups = Vec::new();
    let mut switches = Vec::new();
    for a in 0..controls::MIC_INPUTS {
        let input = adw::PreferencesGroup::builder().title(ui.mixer.channel_name(a as usize)).build();
        let armed = adw::SwitchRow::builder().title("Include in measurement").build();
        let u = ui.clone();
        armed.connect_active_notify(move |row| u.send(Ctl::SgArmed(a), Value::Bool(row.is_active())));
        ui.bind(Ctl::SgArmed(a), Binding::Switch(armed.clone()));
        input.add(&armed);
        combo(ui, &input, "Target", Ctl::SgTarget(a), controls::SG_TARGETS);
        info(ui, &input, "Last result", Ctl::SgResult(a), |v| {
            controls::SG_RESULTS.get(v.as_int() as usize).copied().unwrap_or("?").to_owned()
        });
        p.add(&input);
        groups.push(input);
        switches.push(armed);
    }
    let switches = Rc::new(switches);
    for switch in switches.iter() {
        let (switches, summary) = (switches.clone(), summary.clone());
        switch.connect_active_notify(move |_| {
            let count = switches.iter().filter(|s| s.is_active()).count();
            summary.set_label(&format!("Assigned: {count} · Unassigned: {}", switches.len() - count));
        });
    }
    for (label, active) in [("Select All", true), ("Clear All", false)] {
        let button = gtk::Button::with_label(label);
        let switches = switches.clone();
        button.connect_clicked(move |_| {
            for switch in switches.iter() { switch.set_active(active); }
        });
        selection_buttons.append(&button);
    }
    g.add(&summary);
    let weak = Rc::downgrade(ui);
    ui.sg_panel.root.connect_visible_notify(move |panel| {
        if !panel.is_visible() { return; }
        let Some(ui) = weak.upgrade() else { return };
        if !ui.sg_panel.settings.is_visible() { return; }
        for (a, group) in groups.iter().enumerate() {
            group.set_title(&ui.mixer.channel_name(a));
        }
        // The device clears arming after a run; restore the remembered UI selection only.
        if !switches.iter().any(|s| s.is_active()) {
            ui.updating.set(true);
            for (switch, selected) in switches.iter().zip(ui.sg_selection.get()) {
                switch.set_active(selected);
            }
            ui.updating.set(false);
        }
        let count = switches.iter().filter(|s| s.is_active()).count();
        summary.set_label(&format!("Assigned: {count} · Unassigned: {}", switches.len() - count));
    });
    p
}

pub(crate) fn wire_smartgain_panel(ui: &Rc<Ui>) {
    let p = &ui.sg_panel;
    let u = ui.clone();
    p.stop.connect_clicked(move |_| {
        // Mark the run as ended here, so the status change doesn't show results.
        u.sg_status.set(0);
        u.sg_panel.hide();
        let _ = u.tx.send(Cmd::Set(Ctl::SgTrigger, Value::Int(controls::SG_STOP)));
    });
    let u = ui.clone();
    p.keep.connect_clicked(move |_| u.sg_panel.hide());
    let u = ui.clone();
    p.undo.connect_clicked(move |_| {
        u.sg_panel.hide();
        let _ = u.tx.send(Cmd::Set(Ctl::SgTrigger, Value::Int(controls::SG_RESTORE)));
    });
    let u = ui.clone();
    p.retry_failed.connect_clicked(move |_| u.run_smartgain(u.smartgain_failed()));
    let u = ui.clone();
    p.retry_all.connect_clicked(move |_| u.run_smartgain(u.sg_selection.get()));
}
