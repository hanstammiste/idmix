use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use idmix_core::controls::{self, Ctl};

use crate::{Binding, Ui, meter, prefs};
use crate::widgets::{combo, group, info, phantom_label, switch};

/// Meter zone thresholds and colours (green → yellow → red), applied to every meter at once.
fn meter_settings(ui: &Rc<Ui>, p: &adw::PreferencesPage) {
    let g = adw::PreferencesGroup::builder()
        .title("Meters")
        .description("Green is a normal level, yellow is getting hot, red is close to clipping.")
        .build();
    p.add(&g);
    let z = meter::zones();
    let redraw = {
        let u = ui.clone();
        move || {
            for (_, _, _, m) in u.meters.borrow().iter() {
                m.area.queue_draw();
            }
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
    for (row, is_red) in [(&yellow, false), (&red, true)] {
        let r = redraw.clone();
        row.connect_value_notify(move |row| {
            let mut z = meter::zones();
            if is_red { z.red = row.value() } else { z.yellow = row.value() }
            meter::set_zones(z);
            r();
        });
        g.add(row);
    }
    let colours = adw::ActionRow::builder().use_markup(false).title("Colours").build();
    let dialog = gtk::ColorDialog::builder().with_alpha(false).build();
    for i in 0..3 {
        let b = gtk::ColorDialogButton::builder().dialog(&dialog).rgba(&z.colours[i]).valign(gtk::Align::Center).build();
        b.set_tooltip_text(Some(["Normal (green)", "Hot (yellow)", "Clipping (red)"][i]));
        let r = redraw.clone();
        b.connect_rgba_notify(move |b| {
            let mut z = meter::zones();
            z.colours[i] = b.rgba();
            meter::set_zones(z);
            r();
        });
        colours.add_suffix(&b);
    }
    g.add(&colours);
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

pub(crate) fn settings_page(ui: &Rc<Ui>) -> adw::PreferencesPage {
    let p = adw::PreferencesPage::new();
    let access = group(&p, "Device access");
    access.add(&ui.write_access);
    ui.write_access.bind_property("visible", &access, "visible").sync_create().build();
    let g = group(&p, "Device");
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
    combo(ui, &g, "Sample rate (via PipeWire, briefly interrupts audio)", Ctl::SampleRate, controls::SAMPLE_RATES);
    combo(ui, &g, "Clock source", Ctl::ClockSource, controls::CLOCK_SOURCES);
    info(ui, &g, "Optical clock", Ctl::DigitalLock, |v| if v.as_bool() { "Locked" } else { "No signal" }.to_owned());
    info(ui, &g, "Muted (volume knob press)", Ctl::GlobalMuteActive, |v| if v.as_bool() { "Yes" } else { "No" }.to_owned());
    let g = group(&p, "Hardware");
    ui.hardware_settings.borrow_mut().push(g.clone());
    g.set_sensitive(false);
    combo(ui, &g, "Optical input", Ctl::OpticalInMode, controls::OPTICAL_MODES);
    combo(ui, &g, "Front panel meters", Ctl::FrontMeterSource, controls::FRONT_METER_SOURCES);
    combo(ui, &g, "FN button", Ctl::FnAssign, controls::FN_ASSIGNMENTS);
    switch(ui, &g, "Volume knob press mutes", Ctl::GlobalMute);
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
    p
}

