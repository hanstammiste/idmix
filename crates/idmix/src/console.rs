use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use idmix_core::controls::{self, Ctl, Value};

use idmix_core::session::Event;

use crate::{Binding, MeterGroup, Ui, dynamics, hpf, knob, prefs, signalmap, taper, wheel};
use crate::smartgain_ui::smartgain_settings;
use crate::ui::processing_controls;
use crate::widgets::{combo, group_in, knob, meter_widget, phantom_label, scale, slider, switch};

/// 48V phantom power: turning it on needs the button held (time set in Settings), so a
/// stray click can't send 48V into a mic that can't take it. Turning it off is a plain click.
/// The button is dim red when off and bright red when on; while held, bright red fills it from
/// left to right over the hold time.
fn phantom(ui: &Rc<Ui>, a: u8) -> gtk::Button {
    let ctl = Ctl::Phantom(a);
    let on = Rc::new(Cell::new(false));
    // Fill fraction 0..=1 while holding.
    let fill = Rc::new(Cell::new(0.0f64));
    let area = gtk::DrawingArea::builder().content_width(80).content_height(34).build();
    let (o, f) = (on.clone(), fill.clone());
    area.set_draw_func(move |_, cr, w, h| {
        let (w, h) = (f64::from(w), f64::from(h));
        cr.set_source_rgb(0.40, 0.07, 0.07);
        cr.rectangle(0.0, 0.0, w, h);
        let _ = cr.fill();
        let frac = if o.get() { 1.0 } else { f.get() };
        cr.set_source_rgb(0.86, 0.10, 0.10);
        cr.rectangle(0.0, 0.0, w * frac, h);
        let _ = cr.fill();
    });
    let label = gtk::Label::new(Some(phantom_label(false)));
    // White text reads on both reds in light and dark themes.
    let attrs = gtk::pango::AttrList::new();
    attrs.insert(gtk::pango::AttrColor::new_foreground(u16::MAX, u16::MAX, u16::MAX));
    label.set_attributes(Some(&attrs));
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&area));
    overlay.add_overlay(&label);
    let button = gtk::Button::builder().child(&overlay).valign(gtk::Align::Center).overflow(gtk::Overflow::Hidden).build();
    button.add_css_class("flat");
    let timer: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
    let held = Rc::new(Cell::new(false));

    let press = gtk::GestureClick::new();
    press.set_propagation_phase(gtk::PropagationPhase::Capture);
    let (u, o, t, h, l, f, ar) = (ui.clone(), on.clone(), timer.clone(), held.clone(), label.clone(), fill.clone(), area.clone());
    press.connect_pressed(move |_, _, _, _| {
        h.set(false);
        let secs = prefs::phantom_hold();
        if o.get() || secs <= 0.0 {
            return;
        }
        l.set_label("Holding…");
        let start = std::time::Instant::now();
        let (t3, f2) = (t.clone(), f.clone());
        ar.add_tick_callback(move |a, _| {
            if t3.borrow().is_none() {
                return glib::ControlFlow::Break;
            }
            f2.set((start.elapsed().as_secs_f64() / secs).min(1.0));
            a.queue_draw();
            glib::ControlFlow::Continue
        });
        let (u, h, t2, l, f) = (u.clone(), h.clone(), t.clone(), l.clone(), f.clone());
        *t.borrow_mut() = Some(glib::timeout_add_local_once(std::time::Duration::from_secs_f64(secs), move || {
            t2.borrow_mut().take();
            h.set(true);
            f.set(1.0);
            l.set_label(phantom_label(true));
            u.send(ctl, Value::Bool(true));
        }));
    });
    let (o, t, l, f, ar) = (on.clone(), timer.clone(), label.clone(), fill.clone(), area.clone());
    let cancel = move || {
        if let Some(id) = t.borrow_mut().take() {
            id.remove();
            f.set(0.0);
            ar.queue_draw();
            l.set_label(phantom_label(o.get()));
        }
    };
    let c = cancel.clone();
    press.connect_released(move |_, _, _, _| c());
    let c = cancel.clone();
    press.connect_cancel(move |_, _| c());
    button.add_controller(press);
    let motion = gtk::EventControllerMotion::new();
    motion.connect_leave(move |_| cancel());
    button.add_controller(motion);

    let (u, o, l) = (ui.clone(), on.clone(), label.clone());
    button.connect_clicked(move |_| {
        // The release that ends a successful hold also "clicks"; it mustn't turn 48V off again.
        if held.replace(false) {
            return;
        }
        if o.get() {
            u.send(ctl, Value::Bool(false));
        } else if prefs::phantom_hold() <= 0.0 {
            u.send(ctl, Value::Bool(true));
        } else {
            // A plain click explains itself on the button, then the label returns.
            l.set_label("Hold for 48V");
            let (l, o) = (l.clone(), o.clone());
            glib::timeout_add_local_once(std::time::Duration::from_secs(2), move || {
                if l.label() == "Hold for 48V" {
                    l.set_label(phantom_label(o.get()));
                }
            });
        }
    });
    ui.bind(ctl, Binding::Phantom { label, area, on, fill });
    button
}

/// The inactive Virtual pair is a host preference, not a routing write.
fn loopback_route(ui: &Rc<Ui>) -> gtk::Box {
    let col = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).build();
    let row = gtk::Box::builder().spacing(8).build();
    row.append(&gtk::Label::builder().label("Loopback").xalign(0.0).hexpand(true).css_classes(["heading-l"]).build());
    let source = gtk::DropDown::from_strings(&["Main Mix", "Mix A", "Mix B", "Virtual Thru"]);
    let pair = gtk::DropDown::from_strings(&["Virtual 1+2", "Virtual 3+4", "Virtual 5+6"]);
    pair.set_selected(((ui.mixer.loopback_virtual() - 12) / 2) as u32);
    pair.set_tooltip_text(Some("Remembered even while Main Mix, Mix A or Mix B feeds Loopback"));
    let u = ui.clone();
    source.connect_selected_notify(move |s| {
        if u.updating.get() { return; }
        let value = match s.selected() { 0 => 39, 1 => 30, 2 => 32, 3 => u.mixer.loopback_virtual(), _ => return };
        u.send(Ctl::Route(6), Value::Int(value));
        u.send(Ctl::Route(7), Value::Int(value + 1));
    });
    let (u, s) = (ui.clone(), source.clone());
    pair.connect_selected_notify(move |p| {
        if u.updating.get() || p.selected() > 2 { return; }
        let value = 12 + 2 * p.selected() as i32;
        u.mixer.remember_loopback_virtual(value);
        if s.selected() == 3 {
            u.send(Ctl::Route(6), Value::Int(value));
            u.send(Ctl::Route(7), Value::Int(value + 1));
        }
    });
    row.append(&source);
    col.append(&row);
    col.append(&pair);
    ui.bind(Ctl::Route(6), Binding::Loopback(source, pair));
    col
}

/// Stereo route: writes the left destination and left + 1 to the right one.
fn route(ui: &Rc<Ui>, title: &str, pair: u8) -> gtk::Box {
    let choices = controls::route_choices(pair);
    let row = gtk::Box::builder().spacing(8).build();
    row.append(&gtk::Label::builder().label(title).xalign(0.0).hexpand(true).css_classes(["heading-l"]).build());
    let model = gtk::StringList::new(&[]);
    for &(label, _) in choices { model.append(label); }
    let source = gtk::DropDown::builder().model(&model).css_classes(["output-source"]).build();
    source.set_tooltip_text(Some(&format!("{title} source")));
    let u = ui.clone();
    source.connect_selected_notify(move |source| {
        if u.updating.get() { return; }
        let Some(&(label, value)) = choices.get(source.selected() as usize) else { return };
        let previous = u.values.borrow().get(&Ctl::Route(2 * pair)).copied();
        if previous.is_some_and(|v| v.as_int() == value) { return; }
        if pair < 3 && label.starts_with("Virtual Thru") {
            // Keep the displayed route unchanged until the user accepts the loudness warning.
            u.updating.set(true);
            source.set_selected(previous.and_then(|v| choices.iter().position(|c| c.1 == v.as_int()))
                .map_or(gtk::INVALID_LIST_POSITION, |i| i as u32));
            u.updating.set(false);
            let dialog = adw::AlertDialog::builder()
                .heading("Enable Virtual Thru?")
                .body("Direct computer playback bypasses the monitor level and listening controls and may be unexpectedly loud. Lower the playback level before continuing.")
                .default_response("cancel").close_response("cancel").build();
            dialog.add_response("cancel", "Cancel");
            dialog.add_response("continue", "Enable Virtual Thru");
            let (u, confirmed_source) = (u.clone(), source.clone());
            dialog.connect_response(None, move |_, response| {
                if response == "continue" {
                    u.updating.set(true);
                    confirmed_source.set_selected(choices.iter().position(|c| c.1 == value).unwrap() as u32);
                    u.updating.set(false);
                    u.send(Ctl::Route(2 * pair), Value::Int(value));
                    u.send(Ctl::Route(2 * pair + 1), Value::Int(value + 1));
                }
            });
            dialog.present(Some(source));
        } else {
            u.send(Ctl::Route(2 * pair), Value::Int(value));
            u.send(Ctl::Route(2 * pair + 1), Value::Int(value + 1));
        }
    });
    row.append(&source);
    ui.bind(Ctl::Route(2 * pair), Binding::DropDown(source, choices));
    row
}

/// Comfort Reverb settings. The return level is the Reverb Return channel in each mix.
fn reverb_group(ui: &Rc<Ui>, p: &gtk::Box) {
    ui.gate_dsp(p);
    p.append(&gtk::Label::builder().label("Comfort Reverb").xalign(0.0).css_classes(["heading-l"])
        .tooltip_text("Unavailable above 96 kHz. Damping is the frequency stored by the iD2.").build());
    let row = gtk::Box::builder().spacing(12).homogeneous(true).build();
    for (title, ctl, range, fmt) in [
        ("Decay", Ctl::ReverbDecay, (0.0, 1.0, 0.01), (|v| format!("{:.0} %", v * 100.0)) as fn(f64) -> String),
        ("Damping", Ctl::ReverbDamping, (20.0, 20000.0, 10.0), (|v| format!("{v:.0} Hz")) as fn(f64) -> String),
        ("Blend", Ctl::ReverbBlend, (0.0, 1.0, 0.01), (|v| format!("{:.0} %", v * 100.0)) as fn(f64) -> String),
    ] {
        let g = adw::PreferencesGroup::new();
        knob(ui, &g, title, ctl, range, fmt);
        row.append(&g);
    }
    p.append(&row);
}

pub(crate) fn fader_pos(db: f64) -> f64 {
    taper::pos(db, 0.0)
}

fn fader_db(pos: f64) -> f64 {
    taper::db(pos, 0.0)
}

fn key(ui: &Rc<Ui>, label: &str, ctl: Ctl) -> gtk::ToggleButton {
    let b = gtk::ToggleButton::with_label(label);
    b.add_css_class("key");
    b.set_hexpand(true);
    let u = ui.clone();
    b.connect_toggled(move |b| u.send(ctl, Value::Bool(b.is_active())));
    ui.bind(ctl, Binding::Toggle(b.clone()));
    b
}

/// A compact output fader with its meters, value and mute. `outputs` are the volume controls it
/// drives together; `meters` the output meters shown beside it.
fn output_fader(ui: &Rc<Ui>, title: &str, outputs: &'static [u8], meters: &[usize]) -> gtk::Box {
    let col = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).width_request(96).vexpand(true).build();
    let heading = gtk::Box::builder().spacing(6).build();
    heading.append(&gtk::Label::builder().label(title).xalign(0.0).hexpand(true).css_classes(["small-label"]).build());
    let value = gtk::Label::builder().xalign(0.0).css_classes(["output-value"]).build();
    heading.append(&value);
    col.append(&heading);
    let row = gtk::Box::builder().spacing(4).vexpand(true).build();
    let f = slider(0.0, 100.0, 0.5);
    taper::marks(&f, 0.0);
    wheel::attach(&f, wheel::Kind::Volume, controls::FLOOR_DB, 0.0, fader_db, fader_pos);
    f.set_orientation(gtk::Orientation::Vertical);
    f.set_inverted(true);
    f.add_css_class("fader");
    f.add_css_class("small");
    f.set_size_request(-1, 96);
    f.set_vexpand(true);
    let (u, v) = (ui.clone(), value.clone());
    f.connect_value_changed(move |s| {
        let db = fader_db(s.value()).round();
        v.set_label(&taper::text(db, 0));
        for &o in outputs {
            u.send(Ctl::OutVolume(o), Value::Real(db));
        }
    });
    ui.bind(Ctl::OutVolume(outputs[0]), Binding::Fader(f.clone()));
    row.append(&f);
    for &i in meters {
        let m = meter_widget(ui, MeterGroup::Outputs, i, i, gtk::Orientation::Vertical);
        m.set_content_height(96);
        row.append(&m);
    }
    col.append(&row);
    let mute = gtk::ToggleButton::with_label("Mute");
    mute.add_css_class("key");
    mute.add_css_class("key-s");
    let u = ui.clone();
    mute.connect_toggled(move |b| {
        for &o in outputs {
            u.send(Ctl::OutMute(o), Value::Bool(b.is_active()));
        }
    });
    ui.bind(Ctl::OutMute(outputs[0]), Binding::Toggle(mute.clone()));
    col.append(&mute);
    col
}

fn monitor_row(ui: &Rc<Ui>, header: &gtk::Box) -> gtk::Box {
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 16);

    // Keep the number and frequent keys together; the fader and history absorb extra height.
    let left = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    left.set_hexpand(true);
    let fader = slider(0.0, 100.0, 0.5);
    fader.set_orientation(gtk::Orientation::Vertical);
    fader.set_inverted(true);
    fader.add_css_class("fader");
    fader.set_size_request(-1, 96);
    fader.set_vexpand(true);
    taper::marks(&fader, 0.0);
    wheel::attach(&fader, wheel::Kind::Volume, controls::FLOOR_DB, 0.0, fader_db, fader_pos);
    let info = gtk::Box::new(gtk::Orientation::Vertical, 4);
    info.set_hexpand(true);
    let title = gtk::Label::builder().label("Monitor level").xalign(0.0).css_classes(["heading-l"]).build();
    let number = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let hero = gtk::Label::builder().label("\u{2212}\u{221e}").css_classes(["hero"]).build();
    let unit = gtk::Label::builder().label("dB").valign(gtk::Align::Start).css_classes(["hero-unit"]).build();
    number.append(&hero);
    number.append(&unit);
    ui.monitor_lit.set_halign(gtk::Align::Start);
    ui.monitor_lit.set_visible(false);
    let (u, h) = (ui.clone(), hero.clone());
    fader.connect_value_changed(move |s| {
        let db = fader_db(s.value()).round();
        h.set_label(&taper::text(db, 0));
        u.send(Ctl::MonitorVolume, Value::Real(db));
    });
    ui.bind(Ctl::MonitorVolume, Binding::Fader(fader.clone()));
    let keys = gtk::Box::builder().spacing(8).homogeneous(true).valign(gtk::Align::End).vexpand(true).build();
    keys.append(&key(ui, "Mute", Ctl::MonitorMute));
    keys.append(&key(ui, "Dim", Ctl::Dim));
    for w in [title.upcast_ref::<gtk::Widget>(), number.upcast_ref(), ui.monitor_lit.upcast_ref(), keys.upcast_ref()] {
        info.append(w);
    }
    let fader_row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    fader_row.append(&fader);
    for i in 0..2 {
        let m = meter_widget(ui, MeterGroup::Outputs, i, i, gtk::Orientation::Vertical);
        m.set_content_height(96);
        fader_row.append(&m);
    }
    left.append(&fader_row);
    left.append(&info);
    left.set_vexpand(true);
    top.set_vexpand(true);

    top.append(&left);
    let listening = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(8).hexpand(true).build();
    let g = group_in(&listening, "Listening");
    combo(ui, &g, "Source", Ctl::MonitorSource, controls::MONITOR_SOURCES);
    let toggles = gtk::Box::builder().spacing(6).homogeneous(true).build();
    for (name, ctl) in [("Reference", Ctl::Reference), ("Talk", Ctl::TalkbackOn), ("Mono", Ctl::Mono)] {
        let b = key(ui, name, ctl);
        b.add_css_class("key-s");
        toggles.append(&b);
    }
    listening.append(&toggles);
    top.append(&listening);
    top.append(&ui.level_history.card);

    let settings = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).width_request(440).build();
    let g = group_in(&settings, "Listening");
    scale(ui, &g, "Dim amount", Ctl::DimAmount, -12.0, 0.0);
    switch(ui, &g, "Volume recall", Ctl::VolumeRecall);
    let g = group_in(&settings, "Talkback");
    combo(ui, &g, "Source", Ctl::TalkbackSource, controls::TALKBACK_SOURCES);
    let g = group_in(&settings, "Mono");
    combo(ui, &g, "Channel", Ctl::MonoChannel, controls::MONO_CHANNELS);
    switch(ui, &g, "Mid/side", Ctl::MidSide);
    let popover = gtk::Popover::builder().child(&settings).build();
    header.append(&gtk::MenuButton::builder().label("Monitor settings").popover(&popover).build());
    top
}

/// One reusable host-only window; its six bars consume the existing event stream.
fn output_meters_button(ui: &Rc<Ui>) -> gtk::Button {
    let button = gtk::Button::with_label("Output meters");
    let window: Rc<RefCell<Option<gtk::Window>>> = Rc::default();
    let u = ui.clone();
    button.connect_clicked(move |button| {
        if let Some(window) = window.borrow().as_ref() {
            window.present();
            return;
        }
        let Some(parent) = button.root().and_downcast::<gtk::Window>() else { return };
        let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
        let bars = gtk::Box::builder().spacing(24).homogeneous(true)
            .margin_start(24).margin_end(24).margin_top(12).margin_bottom(24).vexpand(true).build();
        for (pair, title) in ["Main", "ALT", "Phones"].iter().enumerate() {
            let column = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(8).build();
            column.append(&gtk::Label::builder().label(*title).css_classes(["heading-l"]).build());
            let stereo = gtk::Box::builder().spacing(6).homogeneous(true).vexpand(true).build();
            for side in 0..2 {
                let i = pair * 2 + side;
                let bar = meter_widget(&u, MeterGroup::Outputs, i, i, gtk::Orientation::Vertical);
                bar.set_content_height(280);
                bar.set_hexpand(true);
                bar.set_vexpand(true);
                bar.set_tooltip_text(Some(if side == 0 { "Left" } else { "Right" }));
                stereo.append(&bar);
            }
            column.append(&stereo);
            bars.append(&column);
        }
        let detached = gtk::Window::builder().title("idmix · Output meters")
            .transient_for(&parent).destroy_with_parent(true).hide_on_close(true)
            .default_width(420).default_height(420).child(&content).build();
        detached.add_css_class("idmix");
        let header = adw::HeaderBar::new();
        let dock = gtk::Button::with_label("Close & Dock");
        let weak = detached.downgrade();
        dock.connect_clicked(move |_| {
            if let Some(window) = weak.upgrade() { window.close(); }
        });
        header.pack_start(&dock);
        content.append(&header);
        content.append(&bars);
        detached.present();
        *window.borrow_mut() = Some(detached);
    });
    button
}

fn outputs_row(ui: &Rc<Ui>) -> gtk::Box {
    let cols = gtk::Box::builder().spacing(16).build();
    for (pair, title) in ["Main", "ALT", "Phones", "Loopback"].iter().enumerate() {
        let col = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).hexpand(true).vexpand(true).css_classes(["console-output"]).build();
        col.append(&if pair == 3 { loopback_route(ui) } else { route(ui, title, pair as u8) });
        let faders = gtk::Box::builder().spacing(12).homogeneous(true).vexpand(true).build();
        match pair {
            0 => {
                faders.append(&output_fader(ui, "Left", &[0], &[0]));
                faders.append(&output_fader(ui, "Right", &[1], &[1]));
            }
            1 => {
                faders.append(&output_fader(ui, "Left", &[2], &[2]));
                faders.append(&output_fader(ui, "Right", &[3], &[3]));
            }
            2 => faders.append(&output_fader(ui, "Level", &[4], &[4, 5])),
            _ => {
                col.append(&gtk::Label::builder().label("To computer\ninputs 11–12").xalign(0.0).css_classes(["dim-label-s"]).build());
                col.append(&gtk::Label::builder()
                    .label("Main follows monitor level, mute, dim, mono and correction. A/B are independent; Virtual Thru bypasses the mixer.\nAvoid feedback: do not route captured Loopback audio back into its own source.")
                    .wrap(true).max_width_chars(32).xalign(0.0).css_classes(["dim-label-s"]).build());
            }
        }
        col.append(&faders);
        cols.append(&col);
    }
    cols
}

/// Compact preamp controls; the surrounding viewport keeps their minimum out of row sizing.
fn channel_panel(ui: &Rc<Ui>, a: u8) -> gtk::Box {
    let panel = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(0)
        .width_request(180).hexpand(false).vexpand(true).css_classes(["channel", "strip"]).build();
    let group = |caption: &str| {
        let group = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2).build();
        group.append(&gtk::Label::builder().label(caption).xalign(0.0).css_classes(["small-label"]).build());
        group
    };
    let input = group(&format!("Input {}", a + 1));
    let row = gtk::Box::builder().spacing(6).build();
    let gain_meter = gtk::Box::builder().spacing(4).halign(gtk::Align::Center).build();
    let gain = knob::Knob::new("Gain", 0.0, 75.0, 0.0, false, |v| format!("{v:.0} dB"))
        .wheel_kind(wheel::Kind::Gain);
    let u = ui.clone();
    gain.connect_changed(move |v| u.send(Ctl::Gain(a), Value::Real(v.round())));
    gain.root.set_valign(gtk::Align::Center);
    gain_meter.append(&gain.root);
    ui.bind(Ctl::Gain(a), Binding::Knob(gain));
    let meter = meter_widget(ui, MeterGroup::Inputs, a as usize, a as usize, gtk::Orientation::Vertical);
    meter.set_content_height(60);
    gain_meter.append(&meter);
    row.append(&gain_meter);
    let trim = knob::Knob::new("Trim", 0.0, 15.0, 0.0, false, |v| format!("{v:.0} dB"));
    trim.root.set_valign(gtk::Align::Center);
    trim.root.set_tooltip_text(Some("Adds 0–15 dB of digital gain after the preamp; it reduces headroom and can clip. Hiding Trim does not reset its value."));
    trim.root.set_visible(false);
    let show_trim = gtk::CheckButton::with_label("Show trim");
    show_trim.set_tooltip_text(Some("Gain raises the analogue signal before conversion. Trim adds digital gain afterwards, so it cannot recover a clipped recording. Headroom is the space left before clipping: extra gain or trim uses it up. Hiding Trim keeps its current value."));
    let trim_root = trim.root.clone();
    show_trim.connect_toggled(move |button| trim_root.set_visible(button.is_active()));
    input.append(&show_trim);
    let u = ui.clone();
    trim.connect_changed(move |v| u.send(Ctl::Trim(a), Value::Real(v.round())));
    row.append(&trim.root);
    ui.bind(Ctl::Trim(a), Binding::Knob(trim));
    input.append(&row);
    panel.append(&input);
    panel.append(&gtk::Box::builder().vexpand(true).build());

    let switches = group("Switches");
    let keys = gtk::Box::builder().spacing(4).build();
    keys.append(&phantom(ui, a));
    let mute = gtk::ToggleButton::with_label("Mute");
    mute.set_valign(gtk::Align::Center);
    mute.add_css_class("key");
    mute.add_css_class("key-s");
    let u = ui.clone();
    mute.connect_toggled(move |b| u.send(Ctl::InMute(a), Value::Bool(b.is_active())));
    ui.bind(Ctl::InMute(a), Binding::Toggle(mute.clone()));
    keys.append(&mute);
    switches.append(&keys);
    panel.append(&switches);
    panel.append(&gtk::Box::builder().vexpand(true).build());
    let character_group = group("Character");
    let filter_group = group("Filter");
    let character = gtk::Box::builder().spacing(4).homogeneous(true).build();
    // GLOW, as on the hardware: HMX and LIFT together.
    let glow = gtk::ToggleButton::builder().label("GLOW").tooltip_text("HMX and LIFT together").css_classes(["chip", "chip-l", "glow"]).build();
    let u = ui.clone();
    glow.connect_toggled(move |b| {
        u.send(Ctl::Hmx(a), Value::Bool(b.is_active()));
        u.send(Ctl::Lift(a), Value::Bool(b.is_active()));
    });
    ui.glow.borrow_mut().push((a, glow.clone()));
    character.append(&glow);
    for (label, ctl, tip) in [
        ("HMX", Ctl::Hmx(a), "Harmonic saturation"),
        ("LIFT", Ctl::Lift(a), "High-frequency lift"),
        ("HPF", Ctl::Hpf(a), "High-pass filter"),
    ] {
        let b = gtk::ToggleButton::builder().label(label).tooltip_text(tip).css_classes(["chip", "chip-l", &label.to_lowercase()]).build();
        let u = ui.clone();
        b.connect_toggled(move |b| u.send(ctl, Value::Bool(b.is_active())));
        ui.bind(ctl, Binding::Toggle(b.clone()));
        if ctl == Ctl::Hpf(a) {
            let filter = gtk::Box::builder().spacing(4).build();
            filter.append(&b);
            filter.append(&hpf::freq_control(ui, a));
            filter_group.append(&filter);
        } else {
            character.append(&b);
        }
    }
    character_group.append(&character);
    panel.append(&character_group);
    panel.append(&gtk::Box::builder().vexpand(true).build());
    panel.append(&filter_group);
    panel.append(&gtk::Box::builder().vexpand(true).build());
    let seg = gtk::Box::builder().tooltip_text("ORBIT preamp impedance").css_classes(["linked", "segment"]).build();
    let mut first: Option<gtk::ToggleButton> = None;
    let mut items = Vec::new();
    for &(label, value) in controls::IMPEDANCES {
        let short = label.split(' ').next().unwrap_or(label);
        let b = gtk::ToggleButton::builder().label(short).tooltip_text(label).hexpand(true).css_classes([short.to_lowercase()]).build();
        b.set_group(first.as_ref());
        first.get_or_insert_with(|| b.clone());
        let u = ui.clone();
        b.connect_toggled(move |b| {
            if b.is_active() {
                u.send(Ctl::Impedance(a), Value::Int(value));
            }
        });
        seg.append(&b);
        items.push((b, value));
    }
    ui.bind(Ctl::Impedance(a), Binding::Segment(items));
    let orbit = group("ORBIT");
    orbit.append(&seg);
    panel.append(&orbit);
    panel
}

fn processing(ui: &Rc<Ui>, a: u8) -> gtk::Box {
    let panel = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6)
        .width_request(1000).hexpand(false).vexpand(true).css_classes(["fx-panel", "strip"]).build();
    let header = gtk::Box::builder().spacing(10).build();
    let name = if a >= controls::MIC_INPUTS && ui.mixer.linked(usize::from(a / 2)) {
        format!("Dig {} & {} · Processing", a - controls::MIC_INPUTS + 1, a - controls::MIC_INPUTS + 2)
    } else { format!("{} · Processing", controls::input_name(a)) };
    header.append(&gtk::Label::builder().label(name).xalign(0.0).hexpand(true).css_classes(["heading-l"]).build());
    header.append(&gtk::Label::new(Some("Order")));
    let order = gtk::DropDown::from_strings(&controls::DSP_ORDERS.iter().map(|c| c.0).collect::<Vec<_>>());
    let u = ui.clone();
    order.connect_selected_notify(move |d| {
        if let Some(choice) = controls::DSP_ORDERS.get(d.selected() as usize) {
            u.send(Ctl::DspOrder(a), Value::Int(choice.1));
        }
    });
    ui.bind(Ctl::DspOrder(a), Binding::DropDown(order.clone(), controls::DSP_ORDERS));
    ui.gate_dsp(&order);
    header.append(&order);
    let record = key(ui, "Record FX", Ctl::RecordFx(a));
    record.set_tooltip_text(Some("Include input processing in the signal recorded by the computer"));
    ui.gate_dsp(&record);
    header.append(&record);
    let mute = key(ui, "Input mute", Ctl::InMute(a));
    mute.set_tooltip_text(Some("Mute this hardware input before all mixes"));
    header.append(&mute);
    panel.append(&header);
    let body = gtk::Box::builder().spacing(12).vexpand(true).build();
    let compressor = gtk::Box::builder().orientation(gtk::Orientation::Vertical).width_request(312).build();
    compressor.append(&dynamics::panel(ui, a));
    ui.gate_dsp(&body);
    body.append(&compressor);
    body.append(&ui.eq.panel(a as usize));
    panel.append(&body);
    // Panels are built on first use, after the initial device read.
    let values: Vec<_> = processing_controls(a).into_iter()
        .filter_map(|ctl| ui.values.borrow().get(&ctl).copied().map(|v| (ctl, v))).collect();
    for (ctl, value) in values { ui.apply(Event::Value(ctl, value)); }
    panel
}

fn inputs_row(ui: &Rc<Ui>, wheel_host: &gtk::Box, header: &gtk::Box) -> gtk::Box {
    let (row, reverb, selector) = ui.mixer.page(
        wheel_host,
        &|a, b| meter_widget(ui, MeterGroup::Inputs, a, b, gtk::Orientation::Vertical),
        &|a, b| meter_widget(ui, MeterGroup::Mixes, a, b, gtk::Orientation::Vertical),
        &|inputs, container| {
            let mic = inputs[0] < controls::MIC_INPUTS as usize;
            let controls = gtk::Box::builder().orientation(if mic { gtk::Orientation::Vertical } else { gtk::Orientation::Horizontal }).spacing(2).height_request(20).halign(gtk::Align::Center).build();
            for &i in inputs.iter().filter(|&&i| i < controls::INPUTS as usize && (mic || inputs.len() == 1 || i.is_multiple_of(2))) {
                let buttons = gtk::Box::builder().spacing(2).halign(gtk::Align::Center).build();
                if i < controls::MIC_INPUTS as usize {
                    let b = gtk::ToggleButton::builder().label(format!("Pre {}", i + 1)).css_classes(["strip-tool"]).build();
                    let panel = channel_panel(ui, i as u8);
                    let viewport = gtk::ScrolledWindow::builder().child(&panel).width_request(180)
                        .hscrollbar_policy(gtk::PolicyType::Never).vscrollbar_policy(gtk::PolicyType::Automatic)
                        .propagate_natural_height(false).vexpand(true).build();
                    viewport.set_visible(false);
                    container.append(&viewport);
                    let p = viewport.downgrade();
                    b.connect_toggled(move |b| {
                        if let Some(p) = p.upgrade() { p.set_visible(b.is_active()); }
                    });
                    buttons.append(&b);
                }
                let stereo = !mic && inputs.len() == 2;
                let label = if mic || stereo { "FX" } else if i.is_multiple_of(2) { "FX L" } else { "FX R" };
                let b = gtk::ToggleButton::builder().label(label).css_classes(["strip-tool"]).build();
                let slot = gtk::ScrolledWindow::builder().width_request(1000).hexpand(false).vexpand(true)
                    .hscrollbar_policy(gtk::PolicyType::Never).vscrollbar_policy(gtk::PolicyType::Automatic)
                    .propagate_natural_height(false).build();
                slot.set_visible(false);
                container.append(&slot);
                let (u, slot) = (ui.clone(), slot.downgrade());
                b.connect_toggled(move |b| {
                    let Some(slot) = slot.upgrade() else { return };
                    if b.is_active() && slot.child().is_none() {
                        slot.set_child(Some(&processing(&u, i as u8)));
                    }
                    slot.set_visible(b.is_active());
                });
                ui.fx_buttons.borrow_mut().push((i, inputs.len() == 2, b.clone()));
                buttons.append(&b);
                controls.append(&buttons);
            }
            controls
        },
    );
    reverb_group(ui, &reverb);
    header.append(&selector);
    row
}

pub(crate) fn console_page(ui: &Rc<Ui>) -> gtk::Stack {
    let detail = gtk::Stack::builder().hhomogeneous(false).vhomogeneous(false).build();
    // Row minima plus headings stay below 760 px, leaving room for the band and banner at 900 px.
    let board = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(0).vexpand(true)
        .margin_start(12).margin_end(12).margin_bottom(16).build();
    let mut rows = Vec::new();
    for label in ["INPUTS", "OUTPUTS", "MONITOR"] {
        let header = gtk::Box::builder().spacing(12).css_classes(["console-header"]).build();
        header.append(&gtk::Label::builder().label(label).xalign(0.0).css_classes(["small-label"]).build());
        header.append(&gtk::Separator::builder().orientation(gtk::Orientation::Horizontal)
            .hexpand(true).valign(gtk::Align::Center).build());
        let row = gtk::Box::builder().css_classes(["console-row"]).build();
        let content = if label == "INPUTS" { inputs_row(ui, &row, &header) }
            else if label == "OUTPUTS" { outputs_row(ui) }
            else { monitor_row(ui, &header) };
        if label == "OUTPUTS" {
            header.append(&output_meters_button(ui));
        }
        rows.push(content.clone());
        content.set_hexpand(true);
        content.set_vexpand(true);
        row.set_vexpand(true);
        row.append(&content);
        board.append(&header);
        board.append(&row);
    }
    let scroll = gtk::ScrolledWindow::builder().child(&board).hscrollbar_policy(gtk::PolicyType::Never).build();
    *ui.console.borrow_mut() = Some(signalmap::Console::new(&detail, rows));
    detail.add_named(&scroll, Some("board"));
    let smartgain = smartgain_settings(ui);
    ui.sg_panel.settings.append(&smartgain);
    detail.set_visible_child_name("board");
    detail
}


