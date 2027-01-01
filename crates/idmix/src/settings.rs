use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use idmix_core::controls::{self, Ctl, Value};

use crate::{Binding, Ui, meter, prefs};
use crate::widgets::{combo, combo_row, group, info, phantom_label, scale, switch};

#[derive(Clone, Copy, Default)]
struct Average {
    power: f64,
    tick: u8,
}

impl Average {
    fn sample(&mut self, db: f64, seconds: f64) -> Option<i32> {
        let input = if db > -60.0 { 10.0_f64.powf(db.min(0.0) / 10.0) } else { 0.0 };
        let weight = if seconds == 0.0 { 1.0 } else { (0.04 / seconds).min(1.0) };
        self.power += weight * (input - self.power);
        self.tick = (self.tick + 1) % 5;
        (seconds == 0.0 || self.tick == 0).then(|| (10.0 * self.power.log10()).max(-60.0).round() as i32)
    }
}

pub(crate) struct PeakReadout {
    pub(crate) root: gtk::Box,
    number: gtk::Label,
    units: gtk::Label,
    average: Cell<Average>,
    level: Cell<i32>,
}

impl PeakReadout {
    pub(crate) fn new() -> Self {
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let number = gtk::Label::builder().label("−∞").css_classes(["heading-l"]).build();
        let units = gtk::Label::builder().label("dBFS average").css_classes(["dim-label"]).build();
        root.append(&number);
        root.append(&units);
        Self { root, number, units, average: Cell::default(), level: Cell::new(-60) }
    }

    pub(crate) fn sample(&self, db: f64) {
        let mut average = self.average.get();
        if let Some(level) = average.sample(db, prefs::peak_average()) {
            self.display(level);
        }
        self.average.set(average);
    }

    pub(crate) fn clear(&self) {
        self.average.set(Average::default());
        self.display(-60);
    }

    fn display(&self, level: i32) {
        if self.level.replace(level) != level {
            if level <= -60 { self.number.set_label("−∞"); }
            else { self.number.set_label(&level.to_string()); }
        }
    }

    fn set_averaging(&self, on: bool) {
        self.units.set_label(if on { "dBFS average" } else { "dBFS now" });
    }
}

pub(crate) fn nav_text_row() -> adw::SwitchRow {
    let row = adw::SwitchRow::builder()
        .title("Text instead of icons in the top bar")
        .active(prefs::nav_text())
        .build();
    row.connect_active_notify(|row| prefs::set_nav_text(row.is_active()));
    row
}

/// Meter zone thresholds and colours (green → yellow → red), applied to every meter at once.
fn meter_settings(ui: &Rc<Ui>, p: &adw::PreferencesPage) {
    let g = adw::PreferencesGroup::builder()
        .title("Meters")
        .description("Green is a normal level, yellow is getting hot, red is close to clipping.")
        .build();
    p.add(&g);
    let history = adw::SwitchRow::builder().title("Level history").active(prefs::show_history()).build();
    history.bind_property("active", &ui.level_history.card, "visible").sync_create().build();
    history.connect_active_notify(|r| prefs::set_show_history(r.is_active()));
    g.add(&history);
    let average = adw::SpinRow::builder().title("Level number averaging (s)")
        .subtitle("Time to smooth the monitor level number; 0 = off")
        .adjustment(&gtk::Adjustment::new(prefs::peak_average(), 0.0, 5.0, 0.1, 0.5, 0.0))
        .digits(1).build();
    ui.peak_readout.set_averaging(average.value() > 0.0);
    let weak = Rc::downgrade(ui);
    average.connect_value_notify(move |r| {
        prefs::set_peak_average(r.value());
        if let Some(ui) = weak.upgrade() { ui.peak_readout.set_averaging(r.value() > 0.0); }
    });
    let (history_init, average_init) = (history.clone(), average.clone());
    ui.write_access.connect_visible_notify(move |row| {
        if !row.is_visible() {
            history_init.set_active(prefs::show_history());
            average_init.set_value(prefs::peak_average());
        }
    });
    g.add(&average);
    let z = meter::zones();
    let redraw = {
        let u = ui.clone();
        move || {
            for (_, _, _, m) in u.meters.borrow().iter() {
                m.area.queue_draw();
            }
            u.level_history.card.queue_draw();
        }
    };
    let spin = |title: &str, value: f64| {
        adw::SpinRow::builder()
            .use_markup(false)
            .title(title)
            .adjustment(&gtk::Adjustment::new(value, -60.0, 0.0, 1.0, 3.0, 0.0))
            .digits(0)
            .build()
    };
    let yellow = spin("Yellow from (dBFS)", z.yellow);
    let red = spin("Red from (dBFS)", z.red);
    let resetting = Rc::new(Cell::new(false));
    yellow.adjustment().set_upper(z.red);
    red.adjustment().set_lower(z.yellow);
    yellow.adjustment().bind_property("value", &red.adjustment(), "lower").build();
    red.adjustment().bind_property("value", &yellow.adjustment(), "upper").build();
    for (row, is_red) in [(&yellow, false), (&red, true)] {
        let r = redraw.clone();
        let resetting = resetting.clone();
        row.connect_value_notify(move |row| {
            if resetting.get() { return; }
            let mut z = meter::zones();
            if is_red { z.red = row.value() } else { z.yellow = row.value() }
            meter::set_zones(z);
            r();
        });
        g.add(row);
    }
    let colours = adw::ActionRow::builder().use_markup(false).title("Colours").build();
    let dialog = gtk::ColorDialog::builder().with_alpha(false).build();
    let buttons: [_; 3] = std::array::from_fn(|i| {
        let b = gtk::ColorDialogButton::builder().dialog(&dialog).rgba(&z.colours[i]).valign(gtk::Align::Center).build();
        let label = ["Normal", "Hot", "Clipping"][i];
        b.set_tooltip_text(Some(label));
        b.update_property(&[gtk::accessible::Property::Label(label)]);
        let r = redraw.clone();
        let resetting = resetting.clone();
        b.connect_rgba_notify(move |b| {
            if resetting.get() { return; }
            let mut z = meter::zones();
            z.colours[i] = b.rgba();
            meter::set_zones(z);
            r();
        });
        colours.add_suffix(&b);
        b
    });
    g.add(&colours);
    ui.write_access.connect_visible_notify(move |row| {
        if row.is_visible() { return; }
        let zones = prefs::meter_zones();
        resetting.set(true);
        yellow.adjustment().set_upper(0.0);
        red.adjustment().set_lower(-60.0);
        yellow.set_value(zones.yellow);
        red.set_value(zones.red);
        yellow.adjustment().set_upper(zones.red);
        red.adjustment().set_lower(zones.yellow);
        for (button, colour) in buttons.iter().zip(zones.colours) { button.set_rgba(&colour); }
        resetting.set(false);
        meter::set_zones(zones);
        redraw();
    });
}

pub(crate) fn write_confirmation(first_launch: bool) -> adw::AlertDialog {
    let warning = "Allowing changes lets idmix change loudness, switch 48V phantom power, and reroute audio.";
    let body = if first_launch {
        format!("idmix is read-only until you allow changes. {warning}")
    } else {
        warning.to_owned()
    };
    let dialog = adw::AlertDialog::new(Some("Allow changes to the iD2?"), Some(&body));
    dialog.add_response("no", if first_launch { "Keep read-only" } else { "Cancel" });
    dialog.add_response("allow", "Allow changes");
    dialog.set_default_response(Some("no"));
    dialog.set_close_response("no");
    dialog
}

pub(crate) fn write_error(parent: &impl IsA<gtk::Widget>, text: &str) {
    let dialog = adw::AlertDialog::new(Some("Device access"), Some(text));
    dialog.add_response("ok", "OK");
    dialog.set_default_response(Some("ok"));
    dialog.present(Some(parent));
}

pub(crate) fn write_access(demo: bool, forced: bool) -> adw::SwitchRow {
    let active = idmix_core::session::writes_enabled();
    let row = adw::SwitchRow::builder()
        .title("Allow changes")
        .subtitle(if forced { "Forced on by IDMIX_ENABLE_WRITES=1." }
                  else { "Changes to this switch take effect after reopening idmix." })
        .active(active)
        .sensitive(!forced)
        .visible(!demo)
        .build();
    if demo || forced { return row }
    let quit = gtk::Button::builder().label("Quit idmix").action_name("app.quit")
        .visible(false).valign(gtk::Align::Center).build();
    row.add_suffix(&quit);
    let saved = Rc::new(Cell::new(active));
    let stored = saved.clone();
    let store = move |row: &adw::SwitchRow, allow: bool| {
        if prefs::set_allow_changes(allow) {
            stored.set(allow);
            row.set_active(allow);
            quit.set_visible(allow != active);
        } else {
            row.set_active(stored.get());
            write_error(row, "Could not save your choice. No setting was changed.");
        }
    };
    row.connect_active_notify(move |row| {
        if row.is_active() == saved.get() { return }
        if !row.is_active() {
            store(row, false);
            return;
        }
        // Leave it off until the user confirms; the unchanged value is not saved again.
        row.set_active(false);
        let dialog = write_confirmation(false);
        let store = store.clone();
        let weak = row.downgrade();
        dialog.connect_response(Some("allow"), move |_, _| {
            if let Some(row) = weak.upgrade() {
                store(&row, true);
            }
        });
        dialog.present(Some(row));
    });
    row
}

fn writes_sensitive(ui: &Ui, widget: &impl IsA<gtk::Widget>) {
    ui.write_access.bind_property("visible", widget, "sensitive")
        .transform_to(|_, visible: bool| Some(!visible || idmix_core::session::writes_enabled()))
        .sync_create().build();
}

fn sample_rate(ui: &Rc<Ui>, group: &adw::PreferencesGroup) {
    let ctl = Ctl::SampleRate;
    let choices = controls::SAMPLE_RATES;
    let row = combo_row("Sample rate", choices);
    writes_sensitive(ui, &row);
    let weak = Rc::downgrade(ui);
    row.connect_selected_notify(move |row| {
        let Some(ui) = weak.upgrade() else { return };
        if ui.updating.get() || !row.is_sensitive() { return; }
        let Some(&(_, choice)) = choices.get(row.selected() as usize) else { return };
        let current = ui.values.borrow().get(&ctl).copied().map(Value::as_int);
        if current == Some(choice) { return; }
        if ui.demo.get() {
            ui.send(ctl, Value::Int(choice));
        } else {
            ui.updating.set(true);
            row.set_selected(choices.iter().position(|&(_, v)| current == Some(v))
                .map_or(gtk::INVALID_LIST_POSITION, |i| i as u32));
            ui.updating.set(false);
            let dialog = adw::AlertDialog::new(Some("Change sample rate?"),
                Some("Changing the sample rate through PipeWire can briefly interrupt playback and recording."));
            dialog.add_response("cancel", "Cancel");
            dialog.add_response("change", "Change Sample Rate");
            dialog.set_close_response("cancel");
            dialog.set_default_response(Some("cancel"));
            let weak = Rc::downgrade(&ui);
            let connection = ui.shown_at.get();
            dialog.connect_response(Some("change"), move |_, _| {
                if let Some(ui) = weak.upgrade()
                    && connection.is_some() && connection == ui.shown_at.get()
                {
                    ui.send(ctl, Value::Int(choice));
                }
            });
            dialog.present(Some(row));
        }
    });
    group.add(&row);
    ui.bind(ctl, Binding::Combo(row, choices));
}

fn clock_source(ui: &Rc<Ui>, group: &adw::PreferencesGroup) {
    let source = adw::ActionRow::builder().title("Clock source").build();
    let lock = adw::ActionRow::builder().title("Optical clock").build();
    let choices = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).build();
    let popover = gtk::Popover::builder().child(&choices).build();
    let menu = gtk::MenuButton::builder().label("Choose").popover(&popover).valign(gtk::Align::Center).build();
    menu.update_property(&[gtk::accessible::Property::Label("Choose clock source")]);
    writes_sensitive(ui, &menu);
    for &(name, code) in controls::CLOCK_SOURCES {
        let button = gtk::Button::with_label(name);
        if code == 1 {
            lock.bind_property("subtitle", &button, "sensitive")
                .transform_to(|_, subtitle: Option<String>| Some(subtitle.as_deref() == Some("Locked")))
                .sync_create().build();
            button.set_tooltip_text(Some("Optical is available only with a locked optical signal."));
        }
        let (weak, popover) = (Rc::downgrade(ui), popover.downgrade());
        button.connect_clicked(move |_| {
            if let Some(popover) = popover.upgrade() { popover.popdown(); }
            if let Some(ui) = weak.upgrade()
                && !ui.values.borrow().get(&Ctl::ClockSource).is_some_and(|v| v.as_int() == code)
            {
                ui.send(Ctl::ClockSource, Value::Int(code));
            }
        });
        choices.append(&button);
    }
    source.add_suffix(&menu);
    group.add(&source);
    group.add(&lock);
    ui.bind(Ctl::ClockSource, Binding::Info(source, |v| if v.as_int() == 1 { "Optical" } else { "Internal" }.to_owned()));
    ui.bind(Ctl::DigitalLock, Binding::Info(lock, |v| if v.as_bool() { "Locked" } else { "No signal" }.to_owned()));
}

pub(crate) fn settings_page(ui: &Rc<Ui>) -> adw::PreferencesPage {
    let p = adw::PreferencesPage::new();
    let access = group(&p, "Device access");
    access.add(&ui.write_access);
    ui.write_access.bind_property("visible", &access, "visible").sync_create().build();
    let g = group(&p, "Device");
    for (title, simulated, real) in [
        ("Interface", "iD2 MK3 (simulated)", "iD2 MK3"),
        ("Device writes", "Simulated · No hardware access",
            if idmix_core::session::writes_enabled() { "Enabled" } else { "Read-only" }),
    ] {
        let row = adw::ActionRow::builder().title(title).build();
        ui.write_access.bind_property("visible", &row, "subtitle")
            .transform_to(move |_, visible: bool| Some(if visible { real } else { simulated }))
            .sync_create().build();
        g.add(&row);
    }
    ui.hardware_settings.borrow_mut().push(g.clone());
    g.set_sensitive(false);
    g.add(&ui.serial);
    ui.serial.add_suffix(&ui.serial_reveal);
    let u = ui.clone();
    ui.serial_reveal.connect_toggled(move |button| {
        let revealed = button.is_active();
        if revealed { u.serial.set_subtitle(&u.serial_no.borrow()); }
        else { u.serial.set_subtitle("Hidden"); }
        u.serial.set_subtitle_selectable(revealed);
        let label = if revealed { "Hide serial number" } else { "Show serial number" };
        button.set_tooltip_text(Some(label));
        button.update_property(&[gtk::accessible::Property::Label(label)]);
        if revealed { button.add_css_class("serial-revealed"); }
        else { button.remove_css_class("serial-revealed"); }
        if let Some(icon) = button.child() { icon.queue_draw(); }
    });
    ui.serial_reveal.update_property(&[gtk::accessible::Property::Label("Show serial number")]);
    let button = ui.serial_reveal.clone();
    p.connect_unmap(move |_| button.set_active(false));
    g.add(&ui.firmware);
    for row in [&ui.serial, &ui.firmware] {
        ui.write_access.bind_property("visible", row, "visible").sync_create().build();
    }
    let g = group(&p, "Clock and optical input");
    ui.hardware_settings.borrow_mut().push(g.clone());
    g.set_sensitive(false);
    sample_rate(ui, &g);
    clock_source(ui, &g);
    combo(ui, &g, "Optical input", Ctl::OpticalInMode, controls::OPTICAL_MODES);
    let g = group(&p, "Front panel");
    ui.hardware_settings.borrow_mut().push(g.clone());
    g.set_sensitive(false);
    combo(ui, &g, "Front panel meters", Ctl::FrontMeterSource, controls::FRONT_METER_SOURCES);
    combo(ui, &g, "FN button", Ctl::FnAssign, controls::FN_ASSIGNMENTS);
    switch(ui, &g, "Volume knob press mutes", Ctl::GlobalMute);
    info(ui, &g, "Global mute active", Ctl::GlobalMuteActive, |v| if v.as_bool() { "Yes" } else { "No" }.to_owned());
    let g = group(&p, "Listening");
    ui.hardware_settings.borrow_mut().push(g.clone());
    g.set_sensitive(false);
    scale(ui, &g, "Dim amount", Ctl::DimAmount, -15.0, 0.0);
    combo(ui, &g, "Mono channel", Ctl::MonoChannel, controls::MONO_CHANNELS);
    switch(ui, &g, "Mid/side", Ctl::MidSide);
    combo(ui, &g, "Talkback source", Ctl::TalkbackSource, controls::TALKBACK_SOURCES);
    switch(ui, &g, "Volume recall", Ctl::VolumeRecall);
    for ctl in [Ctl::OpticalInMode, Ctl::FrontMeterSource, Ctl::FnAssign, Ctl::GlobalMute,
        Ctl::DimAmount, Ctl::MonoChannel, Ctl::MidSide, Ctl::TalkbackSource, Ctl::VolumeRecall]
    {
        match ui.bindings.borrow().get(&ctl).and_then(|b| b.last()) {
            Some(Binding::Combo(row, _)) => writes_sensitive(ui, row),
            Some(Binding::Switch(row)) => writes_sensitive(ui, row),
            Some(Binding::Scale(scale)) => writes_sensitive(ui, scale),
            _ => {}
        }
    }
    let g = group(&p, "Appearance");
    let mode = adw::ComboRow::builder().title("Mode")
        .model(&gtk::StringList::new(&["System", "Light", "Dark"]))
        .selected(prefs::appearance()).build();
    mode.connect_selected_notify(|row| prefs::set_appearance(row.selected()));
    let (theme, nav) = (mode.clone(), ui.nav_text.clone());
    ui.write_access.connect_visible_notify(move |row| {
        if !row.is_visible() {
            theme.set_selected(prefs::appearance());
            nav.set_active(prefs::nav_text());
        }
    });
    g.add(&mode);
    g.add(&ui.nav_text);
    meter_settings(ui, &p);
    let g = group(&p, "Faders and knobs");
    g.add(&adw::ActionRow::builder()
        .title("Reset pan or a knob")
        .subtitle("Double-click or Alt+double-click and release without dragging: pan returns to centre, knobs to their default. Alt-drag changes nothing. If your desktop reserves Alt+mouse, it takes priority. All faders, including sends and mix masters, have no reset.")
        .build());
    let jump = adw::SwitchRow::builder()
        .title("Click on a fader or pan jumps to that value")
        .subtitle("Off: drag the fader cap or anywhere on a pan bar. On: clicking the track jumps immediately.")
        .active(prefs::fader_jump())
        .build();
    jump.connect_active_notify(|r| prefs::set_fader_jump(r.is_active()));
    g.add(&jump);
    let wheel_prefs = prefs::fader_wheel();
    let targets = adw::ComboRow::builder()
        .title("Mouse wheel changes")
        .subtitle("Knobs includes pan bars, HPF cutoff and EQ nodes")
        .model(&gtk::StringList::new(&["Faders and knobs", "Faders only", "Knobs only", "Nothing"]))
        .selected(wheel_prefs.targets)
        .build();
    targets.connect_selected_notify(|r| {
        let mut prefs = prefs::fader_wheel();
        prefs.targets = r.selected();
        prefs::set_fader_wheel(prefs);
    });
    g.add(&targets);
    let when = adw::ComboRow::builder()
        .title("When the wheel changes a control")
        .model(&gtk::StringList::new(&["Always", "Only while a key is held"]))
        .selected(u32::from(wheel_prefs.require_key))
        .build();
    let modifier = adw::ComboRow::builder()
        .title("Hold key")
        .model(&gtk::StringList::new(&["Ctrl", "Shift", "Alt", "Super"]))
        .selected(wheel_prefs.key)
        .sensitive(wheel_prefs.require_key)
        .build();
    let key_row = modifier.clone();
    when.connect_selected_notify(move |r| {
        let mut prefs = prefs::fader_wheel();
        prefs.require_key = r.selected() == 1;
        key_row.set_sensitive(prefs.require_key);
        prefs::set_fader_wheel(prefs);
    });
    modifier.connect_selected_notify(|r| {
        let mut prefs = prefs::fader_wheel();
        prefs.key = r.selected();
        prefs::set_fader_wheel(prefs);
    });
    let step = adw::ComboRow::builder()
        .title("Wheel step size")
        .subtitle("Pan: 8 / 4 / 1; Fine: 0.1 dB for mixes, 1 dB for volume and gain; knobs use their natural units")
        .model(&gtk::StringList::new(&["Large", "Medium", "Fine"]))
        .selected(wheel_prefs.step)
        .build();
    step.connect_selected_notify(|r| {
        let mut prefs = prefs::fader_wheel();
        prefs.step = r.selected();
        prefs::set_fader_wheel(prefs);
    });
    g.add(&when);
    g.add(&modifier);
    g.add(&step);
    ui.write_access.connect_visible_notify(move |access| {
        if !access.is_visible() {
            let wheel = prefs::fader_wheel();
            jump.set_active(prefs::fader_jump());
            targets.set_selected(wheel.targets);
            when.set_selected(u32::from(wheel.require_key));
            modifier.set_selected(wheel.key);
            step.set_selected(wheel.step);
        }
    });
    let g = group(&p, "idmix");
    let hold = adw::SpinRow::builder()
        .use_markup(false)
        .title("48V safety: hold time (s)")
        .subtitle("How long to hold the 48V button to turn phantom power on; 0 = a plain click")
        .adjustment(&gtk::Adjustment::new(prefs::phantom_hold(), 0.0, 10.0, 0.1, 0.5, 0.0))
        .digits(1)
        .build();
    let u = ui.clone();
    hold.connect_value_notify(move |r| {
        prefs::set_phantom_hold(r.value());
        for b in u.bindings.borrow().values().flatten() {
            if let Binding::Phantom { label, on, .. } = b {
                label.set_label(phantom_label(on.get()));
            }
        }
    });
    g.add(&hold);
    let row = adw::ComboRow::builder()
        .use_markup(false)
        .title("When settings differ on connect")
        .model(&gtk::StringList::new(&prefs::SyncPref::ALL.map(|e| e.2)))
        .build();
    let current = prefs::sync();
    row.set_selected(prefs::SyncPref::ALL.iter().position(|e| e.0 == current).unwrap_or(0) as u32);
    row.connect_selected_notify(|r| {
        if let Some(e) = prefs::SyncPref::ALL.get(r.selected() as usize) {
            prefs::set_sync(e.0);
        }
    });
    g.add(&row);
    ui.write_access.connect_visible_notify(move |access| {
        if !access.is_visible() {
            hold.set_value(prefs::phantom_hold());
            let sync = prefs::sync();
            row.set_selected(prefs::SyncPref::ALL.iter().position(|e| e.0 == sync).unwrap_or(0) as u32);
        }
    });
    p
}

#[cfg(test)]
mod tests {
    use super::Average;

    #[test]
    fn level_number_averages_power_and_off_reads_the_current_sample() {
        let mut average = Average::default();
        for _ in 0..4 {
            assert_eq!(average.sample(0.0, 1.0), None);
        }
        assert_eq!(average.sample(0.0, 1.0), Some(-7));
        assert_eq!(average.sample(-35.0, 0.0), Some(-35));
        assert_eq!(average.sample(f64::NEG_INFINITY, 0.0), Some(-60));
    }
}

