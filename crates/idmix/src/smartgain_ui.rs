use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::glib;
use idmix_core::controls::{self, Ctl, Value};
use idmix_core::session;

use crate::{Ui, smartgain::{self, Phase, Selection}};
use crate::widgets::{combo, info};

impl Ui {
    fn set_smartgain_selection(&self, selected: Selection) {
        let updating = self.updating.replace(true);
        for (row, selected) in self.sg_panel.armed.iter().zip(selected) { row.set_active(selected); }
        self.updating.set(updating);
        self.sg_panel.update_selection();
    }

    pub(crate) fn reset_smartgain(&self) {
        self.sg_panel.hide();
        self.sg_panel.set_ready(false, false);
        self.sg_panel.can_undo.set(false);
        self.sg_panel.hardware_armed.set(Selection::default());
        self.sg_selection.set(Selection::default());
        self.sg_results.set(Default::default());
        self.sg_status.set(0);
        self.sg_countdown.set(0);
        self.sg_duration.set(0);
        self.set_smartgain_selection(Selection::default());
    }

    pub(crate) fn ready_smartgain(&self) {
        self.sg_panel.set_ready(true, self.demo.get() || session::writes_enabled());
        if self.sg_status.get() == 1 { self.follow_smartgain(Ctl::SgStatus, Value::Int(1)); }
    }

    fn run_smartgain(self: &Rc<Self>, selected: Selection) {
        let panel = &self.sg_panel;
        if !panel.editable() || panel.phase().busy() || !selected.contains(&true) { return; }
        self.sg_selection.set(selected);
        panel.pending(Phase::Starting);
        for (a, armed) in (0..controls::MIC_INPUTS).zip(selected) {
            self.send(Ctl::SgArmed(a), Value::Bool(armed));
        }
        // The iD2 can drop a trigger sent immediately after arming.
        self.smartgain_after(Duration::from_millis(400), |ui| {
            ui.send(Ctl::SgTrigger, Value::Int(controls::SG_RUN));
            ui.smartgain_after(Duration::from_secs(3), |ui| {
                ui.sg_panel.show_setup("SmartGain did not start. Check the input selection and try again.");
            });
        });
    }

    fn smartgain_after(self: &Rc<Self>, delay: Duration, action: impl FnOnce(&Rc<Self>) + 'static) {
        self.sg_panel.cancel_task();
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(delay, move || {
            if let Some(ui) = weak.upgrade() {
                ui.sg_panel.task.borrow_mut().take();
                action(&ui);
            }
        });
        *self.sg_panel.task.borrow_mut() = Some(id);
    }

    fn stop_smartgain(self: &Rc<Self>) {
        let panel = &self.sg_panel;
        if !panel.editable() || !matches!(panel.phase(), Phase::Starting | Phase::Running) { return; }
        panel.pending(Phase::Stopping);
        self.send(Ctl::SgTrigger, Value::Int(controls::SG_STOP));
        self.smartgain_after(Duration::from_secs(2), |ui| {
            if ui.sg_status.get() == 1 {
                ui.sg_panel.resume(ui.sg_countdown.get(), ui.sg_duration.get());
                ui.sg_panel.message("SmartGain is still measuring. Try stopping again.");
            } else {
                ui.sg_panel.hide();
            }
        });
    }

    fn undo_smartgain(&self) {
        let panel = &self.sg_panel;
        if !panel.editable() || panel.phase().busy() || !panel.can_undo.replace(false) { return; }
        self.send(Ctl::SgTrigger, Value::Int(controls::SG_RESTORE));
        panel.hide();
    }

    fn smartgain_gains(&self) -> [f64; controls::MIC_INPUTS as usize] {
        let values = self.values.borrow();
        std::array::from_fn(|a| values.get(&Ctl::Gain(a as u8)).map_or(0.0, |v| v.as_f64()))
    }

    fn smartgain_failed(&self) -> Selection {
        let (sel, res) = (self.sg_selection.get(), self.sg_results.get());
        std::array::from_fn(|a| sel[a] && res[a] != 1)
    }

    pub(crate) fn follow_smartgain(&self, ctl: Ctl, v: Value) {
        let panel = &self.sg_panel;
        match ctl {
            Ctl::SgArmed(a) => {
                let a = usize::from(a);
                let mut armed = panel.hardware_armed.get();
                let changed = armed[a] != v.as_bool();
                armed[a] = v.as_bool();
                panel.hardware_armed.set(armed);
                if changed && panel.phase() == Phase::Setup {
                    let mut selected = panel.selected();
                    selected[a] = armed[a];
                    self.set_smartgain_selection(selected);
                }
            }
            Ctl::SgResult(a) => {
                let mut results = self.sg_results.get();
                results[usize::from(a)] = v.as_int();
                self.sg_results.set(results);
            }
            Ctl::SgCountdown => self.sg_countdown.set(v.as_int()),
            Ctl::SgDuration => self.sg_duration.set(v.as_int()),
            Ctl::SgStatus => {
                let status = v.as_int();
                self.sg_status.set(status);
                if !panel.ready() { return; }
                let phase = panel.phase();
                let next = phase.acknowledge(status == 1);
                if next == phase { return; }
                if next == Phase::Running {
                    panel.cancel_task();
                    panel.can_undo.set(false);
                    if phase != Phase::Starting {
                        let armed = panel.hardware_armed.get();
                        self.sg_selection.set(if armed.contains(&true) { armed } else { panel.selected() });
                    }
                    self.sg_gains_before.set(self.smartgain_gains());
                    panel.run(self.sg_countdown.get(), self.sg_duration.get());
                } else if next == Phase::Setup {
                    panel.hide();
                } else if next == Phase::Results {
                    let results = self.sg_results.get();
                    let mut selected = self.sg_selection.get();
                    if !selected.contains(&true) {
                        selected = results.map(|r| r != 0);
                        self.sg_selection.set(selected);
                    }
                    let any_assigned = selected.contains(&true);
                    if any_assigned { self.set_smartgain_selection(selected); }
                    panel.can_undo.set(true);
                    let before = self.sg_gains_before.get();
                    let after = self.smartgain_gains();
                    let mut lines = smartgain::result_summary(selected, results);
                    for (a, _) in selected.into_iter().enumerate().filter(|&(_, assigned)| assigned) {
                        let result = controls::SG_RESULTS.get(results[a] as usize).copied().unwrap_or("Unknown result");
                        lines.push_str(&format!("\n{}: {result} · {:.0} dB (was {:.0} dB)",
                            self.mixer.channel_name(a), after[a], before[a]));
                    }
                    if results.iter().zip(selected).any(|(&r, assigned)| assigned && (r == 2 || r == 4)) {
                        lines.push_str("\nPerform louder during the measurement, or choose a longer measurement time.");
                    }
                    let head = if status == 2 { "Measurement complete" } else { "SmartGain didn’t finish" };
                    panel.results(head, &lines, self.smartgain_failed().contains(&true), any_assigned);
                }
            }
            _ => {}
        }
    }
}

pub(crate) fn smartgain_settings(ui: &Rc<Ui>) {
    let panel = &ui.sg_panel;
    let p = adw::PreferencesPage::new();
    p.set_vexpand(true);
    let g = adw::PreferencesGroup::builder().title("SmartGain")
        .description("Choose the inputs to measure, then perform at your loudest after the countdown.").build();
    p.add(&g);
    info(ui, &g, "Status", Ctl::SgStatus, |v| controls::SG_STATUS.get(v.as_int() as usize).copied().unwrap_or("Unavailable").to_owned());
    let selection_buttons = gtk::Box::builder().spacing(6).valign(gtk::Align::Center).build();
    selection_buttons.append(&panel.select_all);
    selection_buttons.append(&panel.clear_all);
    let row = adw::ActionRow::builder().title("Inputs to measure").build();
    row.add_suffix(&selection_buttons);
    g.add(&row);
    g.add(panel.summary());
    let mut groups = Vec::new();
    for (a, armed) in (0..controls::MIC_INPUTS).zip(&panel.armed) {
        let group = adw::PreferencesGroup::builder().title(ui.mixer.channel_name(a as usize)).build();
        let weak = Rc::downgrade(ui);
        armed.connect_active_notify(move |row| {
            let Some(ui) = weak.upgrade() else { return };
            if ui.sg_panel.editable() && ui.sg_panel.phase() == Phase::Setup {
                ui.send(Ctl::SgArmed(a), Value::Bool(row.is_active()));
            }
            ui.sg_panel.update_selection();
        });
        group.add(armed);
        combo(ui, &group, "Target", Ctl::SgTarget(a), controls::SG_TARGETS);
        info(ui, &group, "Last result", Ctl::SgResult(a), |v| {
            controls::SG_RESULTS.get(v.as_int() as usize).copied().unwrap_or("Unknown result").to_owned()
        });
        p.add(&group);
        groups.push(group);
    }
    let timing = adw::PreferencesGroup::new();
    combo(ui, &timing, "Measurement time", Ctl::SgDuration, controls::SG_DURATIONS);
    combo(ui, &timing, "Countdown", Ctl::SgCountdown, controls::SG_COUNTDOWNS);
    p.add(&timing);
    let buttons = gtk::Box::builder().spacing(6).halign(gtk::Align::End).margin_top(8).build();
    buttons.append(&panel.undo_setup);
    buttons.append(&panel.start);
    panel.settings.append(&p);
    panel.settings.append(&buttons);
    let weak = Rc::downgrade(ui);
    panel.settings.connect_map(move |_| {
        let Some(ui) = weak.upgrade() else { return };
        for (a, group) in groups.iter().enumerate() {
            group.set_title(&ui.mixer.channel_name(a));
            group.set_sensitive(ui.sg_panel.editable());
        }
        timing.set_sensitive(ui.sg_panel.editable());
    });
}

pub(crate) fn wire_smartgain_panel(ui: &Rc<Ui>) {
    let p = &ui.sg_panel;
    let weak = Rc::downgrade(ui);
    p.root.connect_visible_notify(move |root| {
        if !root.is_visible() && let Some(ui) = weak.upgrade() { ui.sg_panel.hide(); }
    });
    let weak = Rc::downgrade(ui);
    p.start.connect_clicked(move |_| {
        if let Some(ui) = weak.upgrade() { ui.run_smartgain(ui.sg_panel.selected()); }
    });
    let weak = Rc::downgrade(ui);
    p.stop.connect_clicked(move |_| { if let Some(ui) = weak.upgrade() { ui.stop_smartgain(); } });
    let weak = Rc::downgrade(ui);
    p.keep.connect_clicked(move |_| { if let Some(ui) = weak.upgrade() { ui.sg_panel.hide(); } });
    for b in [&p.undo_setup, &p.undo] {
        let weak = Rc::downgrade(ui);
        b.connect_clicked(move |_| { if let Some(ui) = weak.upgrade() { ui.undo_smartgain(); } });
    }
    let weak = Rc::downgrade(ui);
    p.retry_failed.connect_clicked(move |_| {
        if let Some(ui) = weak.upgrade() { ui.run_smartgain(ui.smartgain_failed()); }
    });
    let weak = Rc::downgrade(ui);
    p.retry_all.connect_clicked(move |_| {
        if let Some(ui) = weak.upgrade() { ui.run_smartgain(ui.sg_selection.get()); }
    });
    for (b, on) in [(&p.select_all, true), (&p.clear_all, false)] {
        let weak = Rc::downgrade(ui);
        b.connect_clicked(move |_| {
            if let Some(ui) = weak.upgrade() {
                for row in &ui.sg_panel.armed { row.set_active(on); }
            }
        });
    }
}
