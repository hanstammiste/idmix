//! idmix: control panel for Audient iD MK3 interfaces.

mod dynamics;
mod eq;
mod hpf;
mod knob;
mod level_history;
mod meter;
mod mixer;
mod prefs;
mod signalmap;
mod smartgain;
mod strip_controls;
mod taper;
mod wheel;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::mpsc::Sender;

use adw::prelude::*;
use gtk::glib;
use idmix_core::controls::{self, Choice, Ctl, Value};
use idmix_core::session::{self, Cmd, Event, SyncChoice};

const APP_ID: &str = "io.github.idmix";

fn processing_controls(a: u8) -> [Ctl; 9] {
    [Ctl::CompAttack(a), Ctl::CompRelease(a), Ctl::CompThreshold(a), Ctl::CompRatio(a),
     Ctl::CompMix(a), Ctl::CompMakeup(a), Ctl::DspOrder(a), Ctl::RecordFx(a), Ctl::InMute(a)]
}

fn processing_peer(ctl: Ctl) -> Option<(usize, Ctl)> {
    let (a, peer) = match ctl {
        Ctl::CompAttack(a) => (a, Ctl::CompAttack(a ^ 1)),
        Ctl::CompRelease(a) => (a, Ctl::CompRelease(a ^ 1)),
        Ctl::CompThreshold(a) => (a, Ctl::CompThreshold(a ^ 1)),
        Ctl::CompRatio(a) => (a, Ctl::CompRatio(a ^ 1)),
        Ctl::CompMix(a) => (a, Ctl::CompMix(a ^ 1)),
        Ctl::CompMakeup(a) => (a, Ctl::CompMakeup(a ^ 1)),
        Ctl::DspOrder(a) => (a, Ctl::DspOrder(a ^ 1)),
        Ctl::RecordFx(a) => (a, Ctl::RecordFx(a ^ 1)),
        Ctl::InMute(a) => (a, Ctl::InMute(a ^ 1)),
        _ => return None,
    };
    (controls::MIC_INPUTS..controls::INPUTS).contains(&a).then_some((usize::from(a / 2), peer))
}

enum Binding {
    Switch(adw::SwitchRow),
    Combo(adw::ComboRow, &'static [Choice]),
    DropDown(gtk::DropDown, &'static [Choice]),
    Loopback(gtk::DropDown, gtk::DropDown),
    Scale(gtk::Scale),
    HpfFreq(gtk::Scale, gtk::MenuButton, gtk::Label),
    Knob(knob::Knob),
    CompMix(dynamics::MixControl),
    Info(adw::ActionRow, fn(Value) -> String),
    /// A large key (Mute, Dim) on the Monitor page.
    Toggle(gtk::ToggleButton),
    /// A tapered fader: its position is `fader_pos(dB)`.
    Fader(gtk::Scale),
    /// 48V: the row, the button's label and drawing, the device state and the hold progress.
    Phantom { label: gtk::Label, area: gtk::DrawingArea, on: Rc<Cell<bool>>, fill: Rc<Cell<f64>> },
    /// A segmented choice: one toggle per value.
    Segment(Vec<(gtk::ToggleButton, i32)>),
}

#[derive(Clone, Copy)]
enum MeterGroup {
    Inputs,
    Mixes,
    Outputs,
}

struct Ui {
    tx: Sender<Cmd>,
    /// Set while applying device values so widget signals don't echo them back.
    updating: Cell<bool>,
    /// Widgets showing each control; a control can appear on several pages.
    bindings: RefCell<HashMap<Ctl, Vec<Binding>>>,
    dsp_widgets: RefCell<Vec<gtk::Widget>>,
    /// Meter bars showing the loudest of meters `first..=last` of a group.
    meters: RefCell<Vec<(MeterGroup, usize, usize, meter::Meter)>>,
    level_history: level_history::LevelHistory,
    /// Latest value of every control, for views that combine several (status, signal map).
    values: RefCell<std::collections::HashMap<Ctl, Value>>,
    band_status: gtk::Label,
    /// "Changed on the iD2" marker on the Monitor page, and when idmix last set the level.
    monitor_lit: gtk::Label,
    monitor_sent: Cell<Option<std::time::Instant>>,
    lit_timer: Rc<RefCell<Option<glib::SourceId>>>,
    /// When the controls appeared; changes in the first moments are the initial read.
    shown_at: Cell<Option<std::time::Instant>>,
    /// FX toggles, including the stereo and mono representations in each mix.
    fx_buttons: RefCell<Vec<(usize, bool, gtk::ToggleButton)>>,
    /// GLOW chips per mic input: lit while both HMX and LIFT are on.
    glow: RefCell<Vec<(u8, gtk::ToggleButton)>>,
    /// Compressor curves per input, and the latest input levels for their live dot.
    comp_graphs: RefCell<Vec<(u8, gtk::DrawingArea)>>,
    input_levels: RefCell<[f64; controls::METER_INPUTS.1 as usize]>,
    /// Running against the simulated iD2.
    demo: Cell<bool>,
    save_session: Cell<bool>,
    banner: adw::Banner,
    mixer: Rc<mixer::Mixer>,
    console: RefCell<Option<signalmap::Console>>,
    eq: Rc<eq::Eq>,
    root: gtk::Stack,
    status: adw::StatusPage,
    switcher: gtk::Box,
    serial: adw::ActionRow,
    serial_reveal: gtk::ToggleButton,
    firmware: adw::ActionRow,
    toasts: adw::ToastOverlay,
    sync_page: gtk::Label,
    /// Serial of the connected device, for its saved mixer state.
    serial_no: RefCell<String>,
    /// Inputs included in the last Smartgain run; the iD2 clears its arming after a run.
    sg_selection: Cell<[bool; controls::MIC_INPUTS as usize]>,
    sg_results: Cell<[i32; controls::MIC_INPUTS as usize]>,
    sg_status: Cell<i32>,
    sg_countdown: Cell<i32>,
    sg_duration: Cell<i32>,
    sg_panel: smartgain::Panel,
    /// Gains when the current Smartgain run started, to show before → after.
    sg_gains_before: Cell<[f64; controls::MIC_INPUTS as usize]>,
}

impl Ui {
    fn show_map_target(&self, target: signalmap::Target) {
        self.console.borrow().as_ref().unwrap().show(self, target);
    }

    fn send(&self, ctl: Ctl, v: Value) {
        if !self.updating.get() {
            if ctl == Ctl::MonitorVolume {
                self.monitor_sent.set(Some(std::time::Instant::now()));
            }
            let _ = self.tx.send(Cmd::Set(ctl, v));
            if let Some((pair, peer)) = processing_peer(ctl) {
                // A link click must copy the latest edit, even before its device echo arrives.
                self.values.borrow_mut().insert(ctl, v);
                if self.mixer.linked(pair) {
                    self.values.borrow_mut().insert(peer, v);
                    let _ = self.tx.send(Cmd::Set(peer, v));
                }
            }
        }
    }

    fn link_processing(&self, pair: usize, on: bool) {
        if pair == 0 {
            let buttons = self.fx_buttons.borrow();
            let open: [bool; 2] = std::array::from_fn(|input| buttons.iter().any(|(i, _, b)| *i == input && b.is_active()));
            let changes: Vec<_> = buttons.iter().filter(|(i, _, _)| *i < 2)
                .map(|(i, stereo, b)| (b.clone(), *stereo == on && open[*i])).collect();
            drop(buttons);
            for (button, active) in changes { button.set_active(active); }
            return;
        }
        if !(1..=4).contains(&pair) { return; }
        self.eq.set_link(pair, on);
        if on {
            for ctl in processing_controls((2 * pair) as u8) {
                if let Some(value) = self.values.borrow().get(&ctl).copied()
                    && let Some((_, peer)) = processing_peer(ctl)
                {
                    let _ = self.tx.send(Cmd::Set(peer, value));
                }
            }
        }
        let buttons = self.fx_buttons.borrow();
        let was_stereo = buttons.iter().any(|(i, stereo, b)| *i / 2 == pair && *stereo && b.is_active());
        let was_mono = buttons.iter().any(|(i, stereo, b)| *i / 2 == pair && !*stereo && b.is_active());
        let changes: Vec<_> = buttons.iter().filter(|(i, _, _)| *i / 2 == pair)
            .map(|(i, stereo, b)| (b.clone(), if *stereo { on && (was_stereo || was_mono) }
                else { !on && (b.is_active() || (i.is_multiple_of(2) && was_stereo)) })).collect();
        drop(buttons);
        for (button, active) in changes { button.set_active(active); }
    }

    fn gate_dsp(&self, widget: &impl IsA<gtk::Widget>) {
        widget.set_sensitive(self.values.borrow().get(&Ctl::SampleRate).is_none_or(|v| v.as_int() <= 96_000));
        widget.set_tooltip_text(Some("EQ, compressor and Comfort Reverb are unavailable above 96 kHz"));
        self.dsp_widgets.borrow_mut().push(widget.clone().upcast());
    }

    fn bind(&self, ctl: Ctl, b: Binding) {
        self.bindings.borrow_mut().entry(ctl).or_default().push(b);
    }

    fn apply(&self, e: Event) {
        match e {
            Event::Connected { serial, firmware, demo } => {
                self.level_history.clear();
                self.shown_at.set(None);
                self.demo.set(demo);
                self.save_session.set(true);
                prefs::set_demo(demo);
                self.eq.set_writable(demo || session::writes_enabled());
                if let Some(c) = self.status.child() {
                    c.set_visible(false);
                }
                if demo {
                    self.banner.set_title("Demo: a simulated iD2. Nothing is sent to any hardware.");
                    self.banner.set_revealed(true);
                }
                self.serial_reveal.set_active(false);
                self.serial.set_subtitle("Hidden");
                if demo {
                    self.eq.load_demo();
                    self.mixer.attach(None);
                } else {
                    self.eq.attach(&serial);
                }
                *self.serial_no.borrow_mut() = serial;
                self.firmware.set_subtitle(&firmware);
                self.status.set_title("Reading the iD2…");
                self.status.set_description(None);
            }
            Event::Ready => {
                if self.demo.get() { self.eq.sync(SyncChoice::FromDevice); }
                self.attach_saved();
                self.show_controls();
            }
            Event::Disconnected(why) => {
                self.level_history.clear();
                if let Some(c) = self.status.child() {
                    c.set_visible(true);
                }
                let hint = if why.contains("ermission") {
                    "\n\nInstall the udev rule from the idmix repository (udev/70-idmix.rules)."
                } else if why.contains("fault") || why.contains("timed out") {
                    "\n\nThe iD2 isn't answering. If it's connected through a monitor or USB hub, that hub may have \
                     gone to sleep: wake the display, or use a USB port on the computer. Replugging the iD2 also helps."
                } else {
                    ""
                };
                self.mixer.detach();
                self.eq.detach();
                self.status.set_title("No iD2 MK3 connected");
                self.status.set_description(Some(&format!("{why}{hint}")));
                self.root.set_visible_child_name("status");
                self.switcher.set_visible(false);
            }
            Event::DspState { input, slot, band } => self.eq.receive(input, slot, band),
            Event::Value(ctl @ (Ctl::Send { .. } | Ctl::MixMaster(_)), v) => self.mixer.on_value(ctl, v.as_f64()),
            Event::Value(ctl, v) => {
                self.values.borrow_mut().insert(ctl, v);
                self.follow_smartgain(ctl, v);
                self.follow_status(ctl);
                if ctl == Ctl::SampleRate {
                    let available = v.as_int() <= 96_000;
                    for widget in self.dsp_widgets.borrow().iter() { widget.set_sensitive(available); }
                    self.mixer.set_dsp_available(available);
                }
                if matches!(ctl, Ctl::TalkbackSource | Ctl::Route(6)) {
                    self.mixer.set_marker(ctl, v.as_int());
                }
                if matches!(ctl, Ctl::OpticalInMode | Ctl::SampleRate) {
                    self.follow_optical();
                }
                if let Ctl::CompThreshold(a) | Ctl::CompRatio(a) | Ctl::CompMakeup(a) | Ctl::CompMix(a) = ctl {
                    for (_, g) in self.comp_graphs.borrow().iter().filter(|(i, _)| *i == a) {
                        g.queue_draw();
                    }
                }
                if let Ctl::Hmx(a) | Ctl::Lift(a) = ctl {
                    let v = self.values.borrow();
                    let both = [Ctl::Hmx(a), Ctl::Lift(a)].iter().all(|c| v.get(c).is_some_and(|x| x.as_bool()));
                    drop(v);
                    self.updating.set(true);
                    for (_, b) in self.glow.borrow().iter().filter(|(i, _)| *i == a) {
                        b.set_active(both);
                    }
                    self.updating.set(false);
                }
                if ctl == Ctl::MonitorVolume {
                    self.mark_device_change();
                }
                self.updating.set(true);
                for b in self.bindings.borrow().get(&ctl).into_iter().flatten() {
                match b {
                    Binding::Switch(r) => r.set_active(v.as_bool()),
                    Binding::Combo(r, choices) => r.set_selected(
                        choices.iter().position(|c| c.1 == v.as_int()).map_or(gtk::INVALID_LIST_POSITION, |i| i as u32),
                    ),
                    Binding::DropDown(r, choices) => r.set_selected(
                        choices.iter().position(|c| c.1 == v.as_int()).map_or(gtk::INVALID_LIST_POSITION, |i| i as u32),
                    ),
                    Binding::Loopback(source, pair) => {
                        let value = v.as_int();
                        source.set_selected(match value { 39 => 0, 30 => 1, 32 => 2, 12 | 14 | 16 => 3, _ => gtk::INVALID_LIST_POSITION });
                        pair.set_selected(((self.mixer.loopback_virtual() - 12) / 2) as u32);
                    }
                    Binding::Scale(s) => {
                        // Device values can sit outside the documented range (e.g. dim at −15 dB); show them as-is.
                        let adj = s.adjustment();
                        adj.set_lower(adj.lower().min(v.as_f64()));
                        s.set_value(v.as_f64());
                    }
                    Binding::HpfFreq(scale, button, label) => {
                        hpf::update(scale, button, label, v.as_f64());
                    }
                    Binding::Knob(knob) => knob.set_value(v.as_f64()),
                    Binding::CompMix(control) => control.set_value(v.as_f64()),
                    Binding::Info(r, fmt) => r.set_subtitle(&fmt(v)),
                    Binding::Toggle(b) => b.set_active(v.as_bool()),
                    Binding::Fader(s) => s.set_value(fader_pos(v.as_f64())),
                    Binding::Segment(items) => {
                        for (b, value) in items {
                            b.set_active(*value == v.as_int());
                        }
                    }
                    Binding::Phantom { label, area, on, fill } => {
                        on.set(v.as_bool());
                        fill.set(0.0);
                        label.set_label(phantom_label(v.as_bool()));
                        area.queue_draw();
                    }
                }
                }
                self.updating.set(false);
            }
            Event::Meters { inputs, mixes, outputs } => {
                self.level_history.sample(&mixes, &outputs);
                *self.input_levels.borrow_mut() = inputs;
                for (_, g) in self.comp_graphs.borrow().iter().filter(|(_, g)| g.is_mapped()) {
                    g.queue_draw();
                }
                for (group, first, last, bar) in self.meters.borrow().iter() {
                    let src: &[f64] = match group {
                        MeterGroup::Inputs => &inputs,
                        MeterGroup::Mixes => &mixes,
                        MeterGroup::Outputs => &outputs,
                    };
                    let db = src.get(*first..=*last).and_then(|s| s.iter().copied().reduce(f64::max));
                    bar.set_db(db);
                }
            }
            Event::SyncNeeded { mut differences } => {
                differences.extend(self.eq.differences());
                if differences.is_empty() {
                    self.choose(SyncChoice::FromDevice);
                } else {
                    match prefs::sync() {
                        prefs::SyncPref::KeepDevice => self.choose(SyncChoice::FromDevice),
                        prefs::SyncPref::RestoreSaved if session::writes_enabled() => self.choose(SyncChoice::ToDevice),
                        _ => self.ask_sync(&differences),
                    }
                }
            }
            Event::Error(msg) => self.toasts.add_toast(adw::Toast::new(&msg)),
            Event::Synced(msg) => {
                self.attach_saved();
                self.show_controls();
                self.toasts.add_toast(adw::Toast::new(&msg));
            }
        }
    }

    /// Starts Smartgain on exactly the included inputs, re-arming them first.
    fn start_smartgain(&self) {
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
    fn run_smartgain(&self, sel: [bool; controls::MIC_INPUTS as usize]) {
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
    fn follow_smartgain(&self, ctl: Ctl, v: Value) {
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

    /// Adopts the saved mixer and EQ for this device; a demo keeps its own state and saves nothing.
    fn attach_saved(&self) {
        let serial = self.serial_no.borrow();
        self.mixer.attach((!self.demo.get() && self.save_session.get()).then_some(serial.as_str()));
        for pair in 1..=4 {
            self.eq.restore_link(pair, self.mixer.linked(pair));
        }
        let route = self.values.borrow().get(&Ctl::Route(6)).copied();
        if let Some(value) = route { self.apply(Event::Value(Ctl::Route(6), value)); }
    }

    fn show_controls(&self) {
        self.root.set_visible_child_name("main");
        self.switcher.set_visible(true);
        self.shown_at.set(Some(std::time::Instant::now()));
    }

    /// Shows only the optical channels the current mode and sample rate carry.
    fn follow_optical(&self) {
        let v = self.values.borrow();
        let (Some(mode), Some(rate)) = (v.get(&Ctl::OpticalInMode), v.get(&Ctl::SampleRate)) else { return };
        let n = controls::optical_channels(mode.as_int(), rate.as_int());
        drop(v);
        self.mixer.set_optical(n);
    }

    /// "iD2 MK3 · 48 kHz · Internal clock" in the band.
    fn follow_status(&self, ctl: Ctl) {
        if !matches!(ctl, Ctl::SampleRate | Ctl::ClockSource) {
            return;
        }
        let v = self.values.borrow();
        let rate = v.get(&Ctl::SampleRate).map(|r| {
            let khz = f64::from(r.as_int()) / 1000.0;
            if khz.fract() == 0.0 { format!("{khz:.0} kHz") } else { format!("{khz:.1} kHz") }
        });
        let clock = v.get(&Ctl::ClockSource).map(|c| if c.as_int() == 1 { "Optical clock" } else { "Internal clock" });
        let parts: Vec<String> = ["iD2 MK3".to_owned()].into_iter().chain(rate).chain(clock.map(str::to_owned)).collect();
        self.band_status.set_label(&parts.join(" · "));
    }

    /// Lights the Monitor page's marker when the level changed on the iD2 (its knob), not by
    /// idmix: no idmix change in the last 1.5 s, and not the initial read.
    fn mark_device_change(&self) {
        let now = std::time::Instant::now();
        let recent = |t: Option<std::time::Instant>, s: f64| t.is_some_and(|t| now.duration_since(t).as_secs_f64() < s);
        if recent(self.monitor_sent.get(), 1.5) || self.shown_at.get().is_none() || recent(self.shown_at.get(), 2.0) {
            return;
        }
        self.monitor_lit.set_label("Changed on the iD2");
        self.monitor_lit.set_visible(true);
        if let Some(id) = self.lit_timer.borrow_mut().take() {
            id.remove();
        }
        let (lit, timer) = (self.monitor_lit.clone(), self.lit_timer.clone());
        *self.lit_timer.borrow_mut() = Some(glib::timeout_add_local_once(std::time::Duration::from_secs(4), move || {
            // The source is finished once this runs; forget it so it's never removed twice.
            timer.borrow_mut().take();
            lit.set_visible(false);
        }));
    }

    fn choose(&self, choice: SyncChoice) {
        self.save_session.set(choice != SyncChoice::Skip);
        self.eq.sync(choice);
        self.status.set_title("Syncing…");
        self.status.set_description(None);
        self.root.set_visible_child_name("status");
        let _ = self.tx.send(Cmd::Sync(choice));
    }

    /// Shows the in-window sync prompt; the controls stay hidden until a choice is made.
    fn ask_sync(&self, differences: &[String]) {
        let n = differences.len();
        let mut body = format!(
            "{n} setting{} differ{} between the iD2 and idmix's saved settings:\n\n",
            if n == 1 { "" } else { "s" },
            if n == 1 { "s" } else { "" }
        );
        for d in differences {
            body += &format!("• {d}\n");
        }
        body += "\nMonitor, output and headphone levels and 48V phantom power are never synced.";
        self.sync_page.set_label(&body);
        self.root.set_visible_child_name("sync");
        self.switcher.set_visible(false);
    }
}

/// The in-window sync prompt: a page with the three choices.
fn sync_page(ui: &Rc<Ui>) {
    let page = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(24)
        .halign(gtk::Align::Center).valign(gtk::Align::Center)
        .margin_top(32).margin_bottom(32).margin_start(24).margin_end(24).build();
    let icon = gtk::DrawingArea::builder().content_width(64).content_height(64).halign(gtk::Align::Center).build();
    icon.set_draw_func(|area, cr, _, _| {
        let fg = area.color();
        cr.set_source_rgba(f64::from(fg.red()), f64::from(fg.green()), f64::from(fg.blue()), f64::from(fg.alpha()));
        cr.set_line_width(4.0);
        cr.set_line_cap(gtk::cairo::LineCap::Round);
        cr.set_line_join(gtk::cairo::LineJoin::Round);
        for angle in [0.0, std::f64::consts::PI] {
            let _ = cr.save();
            cr.translate(32.0, 32.0);
            cr.rotate(angle);
            cr.arc(0.0, 0.0, 22.0, -2.6, -0.3);
            cr.move_to(13.0, -15.0);
            cr.line_to(21.0, -6.5);
            cr.line_to(27.0, -17.0);
            let _ = cr.stroke();
            let _ = cr.restore();
        }
    });
    page.append(&icon);
    page.append(&gtk::Label::builder().label("Sync settings").css_classes(["title-1"]).build());
    let differences = gtk::ScrolledWindow::builder().child(&ui.sync_page).overlay_scrolling(false).width_request(720)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .max_content_height(360).propagate_natural_height(true).build();
    page.append(&differences);
    let buttons = gtk::Box::new(gtk::Orientation::Vertical, 12);
    buttons.set_halign(gtk::Align::Center);
    let choices = [
        ("Restore Saved Settings", SyncChoice::ToDevice, true),
        ("Keep iD2 Settings", SyncChoice::FromDevice, false),
        ("Don't Sync", SyncChoice::Skip, false),
    ];
    for (label, choice, suggested) in choices {
        // Restoring writes to the device, so it needs writes enabled.
        if choice == SyncChoice::ToDevice && !session::writes_enabled() {
            continue;
        }
        let b = gtk::Button::with_label(label);
        b.add_css_class("pill");
        if suggested {
            b.add_css_class("suggested-action");
        }
        let u = ui.clone();
        b.connect_clicked(move |_| u.choose(choice));
        buttons.append(&b);
    }
    let hint = gtk::Label::new(Some("You can choose a default in Settings."));
    hint.add_css_class("dim-label");
    buttons.append(&hint);
    page.append(&buttons);
    let scroll = gtk::ScrolledWindow::builder().child(&page).hscrollbar_policy(gtk::PolicyType::Never).build();
    ui.root.add_named(&scroll, Some("sync"));
}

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

/// libadwaita settings pages cap their width at 600 px internally; idmix's pages hold channel
/// panels and meters, so let them use up to `max` like the Monitor page.
fn widen(page: &adw::PreferencesPage, max: i32) -> &adw::PreferencesPage {
    let mut stack: Vec<gtk::Widget> = vec![page.clone().upcast()];
    while let Some(w) = stack.pop() {
        if let Some(clamp) = w.downcast_ref::<adw::Clamp>() {
            clamp.set_maximum_size(max);
            clamp.set_tightening_threshold(max * 3 / 4);
        }
        let mut child = w.first_child();
        while let Some(c) = child {
            child = c.next_sibling();
            stack.push(c);
        }
    }
    page
}

/// A titled group appended to a plain box (pages built without `PreferencesPage`).
fn group_in(body: &gtk::Box, title: &str) -> adw::PreferencesGroup {
    let g = adw::PreferencesGroup::builder().title(title).build();
    body.append(&g);
    g
}

fn group(page: &adw::PreferencesPage, title: &str) -> adw::PreferencesGroup {
    let g = adw::PreferencesGroup::builder().title(title).build();
    page.add(&g);
    g
}

fn switch(ui: &Rc<Ui>, g: &adw::PreferencesGroup, title: &str, ctl: Ctl) {
    let row = adw::SwitchRow::builder().use_markup(false).title(title).build();
    let u = ui.clone();
    row.connect_active_notify(move |r| u.send(ctl, Value::Bool(r.is_active())));
    g.add(&row);
    ui.bind(ctl, Binding::Switch(row));
}

fn phantom_label(on: bool) -> &'static str {
    if on { "48V on" } else { "48V" }
}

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

fn combo_row(title: &str, choices: &[Choice]) -> adw::ComboRow {
    let names: Vec<&str> = choices.iter().map(|c| c.0).collect();
    adw::ComboRow::builder().use_markup(false).title(title).model(&gtk::StringList::new(&names)).build()
}

fn combo(ui: &Rc<Ui>, g: &adw::PreferencesGroup, title: &str, ctl: Ctl, choices: &'static [Choice]) {
    let row = combo_row(title, choices);
    let u = ui.clone();
    row.connect_selected_notify(move |r| {
        if let Some(c) = choices.get(r.selected() as usize) {
            u.send(ctl, Value::Int(c.1));
        }
    });
    g.add(&row);
    ui.bind(ctl, Binding::Combo(row, choices));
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

fn scale(ui: &Rc<Ui>, g: &adw::PreferencesGroup, title: &str, ctl: Ctl, min: f64, max: f64) {
    knob(ui, g, title, ctl, (min, max, 1.0), |v| format!("{v:.0} dB"));
}

/// A slider row for a real-valued setting; `range` is (min, max, step).
fn knob(ui: &Rc<Ui>, g: &adw::PreferencesGroup, title: &str, ctl: Ctl, range: (f64, f64, f64), fmt: fn(f64) -> String) {
    let (min, max, step) = range;
    let s = slider(min, max, step);
    s.set_hexpand(true);
    s.set_draw_value(true);
    s.set_value_pos(gtk::PositionType::Right);
    s.set_format_value_func(move |_, v| fmt(v));
    let u = ui.clone();
    s.connect_value_changed(move |s| u.send(ctl, Value::Real((s.value() / step).round() * step)));
    let row = adw::ActionRow::builder().use_markup(false).title(title).build();
    row.add_suffix(&s);
    g.add(&row);
    ui.bind(ctl, Binding::Scale(s));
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

fn info(ui: &Rc<Ui>, g: &adw::PreferencesGroup, title: &str, ctl: Ctl, fmt: fn(Value) -> String) {
    let row = adw::ActionRow::builder().use_markup(false).title(title).subtitle_selectable(true).build();
    g.add(&row);
    ui.bind(ctl, Binding::Info(row, fmt));
}

/// Faders support relative cap drags and wheel steps; other scales scroll the page.
pub(crate) fn slider(min: f64, max: f64, step: f64) -> gtk::Scale {
    let s = gtk::Scale::with_range(gtk::Orientation::Horizontal, min, max, step);
    let drag = gtk::GestureDrag::new();
    drag.set_propagation_phase(gtk::PropagationPhase::Capture);
    let start = Rc::new(Cell::new(None));
    let (weak, value) = (s.downgrade(), start.clone());
    drag.connect_drag_begin(move |g, _, y| {
        let Some(s) = weak.upgrade() else { return };
        value.set(None);
        if !s.has_css_class("fader") { return; }
        let (top, bottom) = s.slider_range();
        let rect = s.range_rect();
        // Half-cap CSS margins make the trough ends the cap-centre limits.
        let travel = f64::from(rect.height()).max(1.0);
        if gtk::Settings::default().is_some_and(|settings| settings.property::<bool>("gtk-primary-button-warps-slider")) {
            let adj = s.adjustment();
            s.set_value(strip_controls::pointer_value(y, f64::from(rect.y()), travel, adj.lower(), adj.upper()));
            value.set(Some(s.value()));
        } else if (f64::from(top)..=f64::from(bottom)).contains(&y) {
            value.set(Some(s.value()));
        }
        s.grab_focus();
        // Claim even a track click: GTK's non-warp default would otherwise page-step.
        g.set_state(gtk::EventSequenceState::Claimed);
    });
    let weak = s.downgrade();
    drag.connect_drag_update(move |_, _, dy| {
        if let (Some(s), Some(value)) = (weak.upgrade(), start.get()) {
            let adj = s.adjustment();
            let travel = f64::from(s.range_rect().height()).max(1.0);
            s.set_value(strip_controls::drag_value(value, dy, travel, adj.lower(), adj.upper()));
        }
    });
    s.add_controller(drag);
    let controllers = s.observe_controllers();
    for i in 0..controllers.n_items() {
        if let Some(c) = controllers.item(i).and_downcast::<gtk::EventControllerScroll>() {
            c.set_propagation_phase(gtk::PropagationPhase::None);
        }
    }
    s
}

fn meter_widget(ui: &Ui, which: MeterGroup, first: usize, last: usize, o: gtk::Orientation) -> gtk::DrawingArea {
    let m = meter::Meter::new(o);
    let area = m.area.clone();
    ui.meters.borrow_mut().push((which, first, last, m));
    area
}

fn fader_pos(db: f64) -> f64 {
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

fn smartgain_settings(ui: &Rc<Ui>) -> adw::PreferencesPage {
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
    show_trim.set_tooltip_text(Some("Reveal digital preamp trim. Adds gain, not analogue recording headroom; hiding it keeps the current value."));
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

fn console_page(ui: &Rc<Ui>) -> gtk::Stack {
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


fn settings_page(ui: &Rc<Ui>) -> adw::PreferencesPage {
    let p = adw::PreferencesPage::new();
    let g = group(&p, "Settings");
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
    combo(ui, &g, "Optical input", Ctl::OpticalInMode, controls::OPTICAL_MODES);
    combo(ui, &g, "Front panel meters", Ctl::FrontMeterSource, controls::FRONT_METER_SOURCES);
    combo(ui, &g, "FN button", Ctl::FnAssign, controls::FN_ASSIGNMENTS);
    switch(ui, &g, "Volume knob press mutes", Ctl::GlobalMute);
    meter_settings(ui, &p);
    let g = group(&p, "Faders and knobs");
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

fn build(app: &adw::Application) {
    let demo = std::env::args().any(|a| a == "--demo");
    prefs::set_demo(demo);
    prefs::apply_fader_jump(prefs::fader_jump());
    let stack = adw::ViewStack::new();
    let switcher = gtk::Box::builder().spacing(2).css_classes(["tabs"]).visible(false).build();
    let status = adw::StatusPage::builder()
        .icon_name("audio-card-symbolic")
        .title("No iD2 MK3 connected")
        .description("Looking for the device…")
        .build();
    let root = gtk::Stack::new();
    let toasts = adw::ToastOverlay::new();
    root.add_named(&status, Some("status"));
    root.add_named(&stack, Some("main"));

    let (etx, erx) = async_channel::unbounded();
    let (tx, device_thread) = session::spawn(demo, move |e| {
        let _ = etx.send_blocking(e);
    });
    let mixer = mixer::Mixer::new(tx.clone());
    let eq = eq::Eq::new(tx.clone());
    let weak_eq = Rc::downgrade(&eq);
    glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
        let Some(eq) = weak_eq.upgrade() else { return glib::ControlFlow::Break };
        eq.save_if_due();
        glib::ControlFlow::Continue
    });
    // On quit, let the device thread save the latest settings before the process exits.
    let device_thread = RefCell::new(Some(device_thread));
    let quit_tx = tx.clone();
    let quit_mixer = mixer.clone();
    let quit_eq = eq.clone();
    app.connect_shutdown(move |_| {
        // Un-solo first so the device isn't left with the Main mix soloed; then save and stop.
        quit_mixer.prepare_quit();
        quit_eq.flush();
        let _ = quit_tx.send(Cmd::Quit);
        if let Some(t) = device_thread.take() {
            let _ = t.join();
        }
    });
    let ui = Rc::new(Ui {
        tx,
        updating: Cell::new(false),
        bindings: RefCell::default(),
        dsp_widgets: RefCell::default(),
        meters: RefCell::default(),
        level_history: level_history::LevelHistory::new(),
        mixer: mixer.clone(),
        console: RefCell::default(),
        eq: eq.clone(),
        root: root.clone(),
        toasts: toasts.clone(),
        status,
        serial_no: RefCell::default(),
        sg_selection: Cell::default(),
        sg_results: Cell::default(),
        sg_status: Cell::default(),
        sg_countdown: Cell::default(),
        sg_duration: Cell::default(),
        sg_panel: smartgain::Panel::new(),
        sg_gains_before: Cell::default(),
        sync_page: gtk::Label::builder().wrap(true).max_width_chars(90).xalign(0.0).build(),
        switcher: switcher.clone(),
        values: RefCell::default(),
        band_status: gtk::Label::builder().css_classes(["status"]).build(),
        monitor_lit: gtk::Label::builder().css_classes(["lit"]).build(),
        monitor_sent: Cell::new(None),
        lit_timer: Rc::default(),
        shown_at: Cell::new(None),
        fx_buttons: RefCell::default(),
        glow: RefCell::default(),
        comp_graphs: RefCell::default(),
        input_levels: RefCell::new([f64::NEG_INFINITY; controls::METER_INPUTS.1 as usize]),
        demo: Cell::new(false),
        save_session: Cell::new(true),
        banner: adw::Banner::new("Read-only: changes are not sent to the device (set IDMIX_ENABLE_WRITES=1 to allow)"),
        serial: adw::ActionRow::builder().use_markup(false).title("Serial number").subtitle("Hidden").build(),
        serial_reveal: gtk::ToggleButton::builder().child(&navigation_icon("serial"))
            .tooltip_text("Show serial number").valign(gtk::Align::Center).build(),
        firmware: adw::ActionRow::builder().use_markup(false).title("Firmware").build(),
    });
    let weak = Rc::downgrade(&ui);
    mixer.on_link_changed(move |pair, on| {
        if let Some(ui) = weak.upgrade()
            && ui.shown_at.get().is_some()
        {
            ui.link_processing(pair, on);
        }
    });
    sync_page(&ui);
    stack.add_titled_with_icon(&console_page(&ui), Some("console"), "Console", "audio-speakers-symbolic");
    stack.add_titled_with_icon(&signalmap::page(&ui, &stack), Some("map"), "Signal map", "network-workgroup-symbolic");
    stack.add_titled_with_icon(widen(&settings_page(&ui), 1000), Some("settings"), "Settings", "preferences-system-symbolic");
    let serial_reveal = ui.serial_reveal.clone();
    stack.connect_visible_child_name_notify(move |stack| {
        if stack.visible_child_name().as_deref() != Some("settings") {
            serial_reveal.set_active(false);
        }
    });

    let header = adw::HeaderBar::new();
    header.add_css_class("band");
    header.set_show_title(false);
    header.pack_start(&gtk::Label::builder().label("idmix").css_classes(["logo"]).build());
    header.pack_start(&switcher);
    let status_button = gtk::Button::builder().child(&ui.band_status)
        .tooltip_text("Open device Settings").css_classes(["flat"]).build();
    let st = stack.clone();
    status_button.connect_clicked(move |_| st.set_visible_child_name("settings"));
    header.pack_end(&status_button);
    let smartgain = gtk::Button::with_label("SmartGain");
    let u = ui.clone();
    smartgain.connect_clicked(move |_| u.sg_panel.show_settings());
    header.pack_end(&smartgain);
    let menu_content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6)
        .margin_top(6).margin_bottom(6).margin_start(6).margin_end(6).build();
    let menu = gtk::Popover::builder().child(&menu_content).build();
    let about = gtk::Button::with_label("About idmix");
    let pop = menu.clone();
    about.connect_clicked(move |button| {
        let parent = button.root().and_downcast::<gtk::Window>();
        pop.popdown();
        adw::AboutDialog::builder().application_name("idmix")
            .version(env!("CARGO_PKG_VERSION")).developer_name("hanstammiste")
            .license_type(gtk::License::Gpl30)
            .comments("Unofficial Linux control panel for Audient iD2 MK3. Not affiliated with Audient. Other models are untested.")
            .build().present(parent.as_ref());
    });
    menu_content.append(&about);
    let quit = gtk::Button::with_label("Quit");
    let application = app.clone();
    quit.connect_clicked(move |_| application.quit());
    menu_content.append(&quit);
    header.pack_end(&gtk::MenuButton::builder().icon_name("open-menu-symbolic")
        .tooltip_text("Application menu").popover(&menu).build());
    tab_buttons(&stack, &switcher, &header);
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    ui.banner.set_revealed(!session::writes_enabled());
    view.add_top_bar(&ui.banner);
    // Without an iD2, offer the simulated one.
    let demo = gtk::Button::builder().label("Try the demo").halign(gtk::Align::Center).css_classes(["pill", "suggested-action"]).build();
    let tx = ui.tx.clone();
    demo.connect_clicked(move |_| {
        let _ = tx.send(Cmd::Demo);
    });
    ui.status.set_child(Some(&demo));
    let overlay = gtk::Overlay::new();
    view.set_content(Some(&root));
    overlay.set_child(Some(&view));
    overlay.add_overlay(&ui.sg_panel.root);
    toasts.set_child(Some(&overlay));
    let background = view.clone();
    ui.sg_panel.root.connect_visible_notify(move |panel| {
        background.set_sensitive(!panel.is_visible());
        if panel.is_visible() { background.add_css_class("smartgain-background"); }
        else { background.remove_css_class("smartgain-background"); }
    });
    wire_smartgain_panel(&ui);
    let css = gtk::CssProvider::new();
    css.load_from_string(include_str!("style.css"));
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(&display, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    }
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("idmix")
        .default_width(1400)
        .default_height(940)
        .content(&toasts)
        .build();
    // Added, not set: setting css-classes would drop GTK's own window classes (background).
    window.add_css_class("idmix");
    window.present();

    glib::spawn_future_local(async move {
        while let Ok(e) = erx.recv().await {
            ui.apply(e);
        }
    });
}

/// Theme-independent symbolic navigation, drawn at the output's native scale.
fn navigation_icon(name: &str) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::builder().content_width(16).content_height(16)
        .valign(gtk::Align::Center).can_target(false).build();
    let name = name.to_owned();
    area.set_draw_func(move |area, cr, _, _| {
        let color = area.color();
        cr.set_source_rgba(color.red().into(), color.green().into(), color.blue().into(), color.alpha().into());
        cr.set_line_width(1.5);
        match name.as_str() {
            "console" => {
                for (x, y) in [(3.0, 5.0), (8.0, 11.0), (13.0, 7.0)] {
                    cr.move_to(x, 1.0); cr.line_to(x, y - 2.0);
                    cr.move_to(x, y + 2.0); cr.line_to(x, 15.0);
                    cr.rectangle(x - 2.0, y - 2.0, 4.0, 4.0);
                }
            }
            "serial" => {
                cr.move_to(1.0, 8.0);
                cr.curve_to(4.0, 2.0, 12.0, 2.0, 15.0, 8.0);
                cr.curve_to(12.0, 14.0, 4.0, 14.0, 1.0, 8.0);
                cr.move_to(10.0, 8.0);
                cr.arc(8.0, 8.0, 2.0, 0.0, std::f64::consts::TAU);
                if !area.parent().is_some_and(|p| p.has_css_class("serial-revealed")) {
                    cr.move_to(2.0, 14.0); cr.line_to(14.0, 2.0);
                }
            }
            "map" => {
                cr.move_to(8.0, 5.0); cr.line_to(8.0, 8.0);
                cr.move_to(3.0, 11.0); cr.line_to(3.0, 8.0);
                cr.line_to(13.0, 8.0); cr.line_to(13.0, 11.0);
                for (x, y) in [(6.0, 1.0), (1.0, 11.0), (11.0, 11.0)] {
                    cr.rectangle(x, y, 4.0, 4.0);
                }
            }
            _ => {
                for i in 0..8 {
                    let a = f64::from(i) * std::f64::consts::FRAC_PI_4;
                    cr.move_to(8.0 + a.cos() * 5.0, 8.0 + a.sin() * 5.0);
                    cr.line_to(8.0 + a.cos() * 7.5, 8.0 + a.sin() * 7.5);
                }
                cr.move_to(13.0, 8.0);
                cr.arc(8.0, 8.0, 5.0, 0.0, std::f64::consts::TAU);
                cr.move_to(10.0, 8.0);
                cr.arc(8.0, 8.0, 2.0, 0.0, std::f64::consts::TAU);
            }
        }
        let _ = cr.stroke();
    });
    area
}

/// Text tabs for the band: the current page gets the red dot.
fn tab_buttons(stack: &adw::ViewStack, bar: &gtk::Box, header: &adw::HeaderBar) {
    let pages = stack.pages();
    let mut first: Option<gtk::ToggleButton> = None;
    let mut buttons = Vec::new();
    for i in 0..pages.n_items() {
        let Some(page) = pages.item(i).and_downcast::<adw::ViewStackPage>() else { continue };
        let (Some(name), Some(title)) = (page.name(), page.title()) else { continue };
        if name == "settings" { continue; }
        let content = gtk::Box::new(gtk::Orientation::Horizontal, 7);
        let dot = gtk::Box::builder().css_classes(["dot"]).valign(gtk::Align::Center).build();
        content.append(&dot);
        content.append(&navigation_icon(&name));
        content.append(&gtk::Label::new(Some(&title)));
        let b = gtk::ToggleButton::builder().child(&content).tooltip_text(title.as_str()).build();
        b.set_group(first.as_ref());
        first.get_or_insert_with(|| b.clone());
        let st = stack.clone();
        let n = name.clone();
        b.connect_toggled(move |b| {
            if b.is_active() {
                st.set_visible_child_name(&n);
            }
        });
        bar.append(&b);
        buttons.push((name, b));
    }
    let settings = gtk::ToggleButton::builder().child(&navigation_icon("settings"))
        .tooltip_text("Settings").css_classes(["settings-button"]).build();
    let previous = Rc::new(RefCell::new("console".to_owned()));
    let (st, last) = (stack.clone(), previous.clone());
    settings.connect_clicked(move |_| {
        if st.visible_child_name().as_deref() == Some("settings") {
            let name = last.borrow().clone();
            st.set_visible_child_name(&name);
        } else {
            if let Some(name) = st.visible_child_name() { *last.borrow_mut() = name.to_string(); }
            st.set_visible_child_name("settings");
        }
    });
    settings.update_property(&[gtk::accessible::Property::Label("Settings")]);
    header.pack_end(&settings);
    let sync = move |st: &adw::ViewStack| {
        let current = st.visible_child_name();
        settings.set_active(current.as_deref() == Some("settings"));
        if let Some(name) = current.as_deref().filter(|&n| n != "settings") {
            *previous.borrow_mut() = name.to_owned();
        }
        for (n, b) in &buttons {
            b.set_active(Some(n) == current.as_ref());
        }
    };
    sync(stack);
    stack.connect_visible_child_name_notify(sync);
}

fn wire_smartgain_panel(ui: &Rc<Ui>) {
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

/// idmix's typeface, Onest (SIL OFL 1.1, `fonts/OFL.txt`), shipped inside the binary.
const FONT: &[u8] = include_bytes!("../fonts/Onest-wght.ttf");

#[link(name = "fontconfig")]
unsafe extern "C" {
    fn FcConfigAppFontAddFile(config: *mut std::ffi::c_void, file: *const std::ffi::c_char) -> std::ffi::c_int;
}

/// Makes Onest available to this process only: fontconfig needs a file, so the embedded font is
/// written to the cache directory once. Must run before GTK starts. Without it idmix falls back
/// to the next family in the stylesheet.
fn register_font() {
    let dir = std::env::var_os("XDG_CACHE_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".cache")))
        .map(|c| c.join("idmix"));
    let Some(dir) = dir else { return };
    let path = dir.join("Onest-wght.ttf");
    let stale = std::fs::metadata(&path).map(|m| m.len()).ok() != Some(FONT.len() as u64);
    if stale && let Err(e) = std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&path, FONT)) {
        eprintln!("idmix: couldn't install the font: {e}");
        return;
    }
    let Ok(c) = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()) else { return };
    // SAFETY: a null config means the current default; the path is a valid C string for the call.
    if unsafe { FcConfigAppFontAddFile(std::ptr::null_mut(), c.as_ptr()) } == 0 {
        eprintln!("idmix: fontconfig didn't accept {}", path.display());
    }
}

fn main() -> glib::ExitCode {
    register_font();
    // The simulated device runs as its own copy, next to the real app or another demo.
    let flags = if std::env::args().any(|a| a == "--demo") { gtk::gio::ApplicationFlags::NON_UNIQUE } else { gtk::gio::ApplicationFlags::default() };
    let app = adw::Application::builder().application_id(APP_ID).flags(flags).build();
    app.connect_activate(|app| {
        if let Some(window) = app.active_window() {
            window.present();
        } else {
            build(app);
        }
    });
    // `--demo` is ours (read in `build`); GApplication would reject it as unknown.
    let args: Vec<String> = std::env::args().filter(|a| a != "--demo").collect();
    app.run_with_args(&args)
}

#[cfg(test)]
mod tests {
    use super::{processing_controls, processing_peer};
    use idmix_core::controls::Ctl;

    #[test]
    fn processing_mirroring_covers_only_digital_processing_and_is_symmetric() {
        for left in (2..10).step_by(2) {
            for (l, r) in processing_controls(left).into_iter().zip(processing_controls(left + 1)) {
                assert_eq!(processing_peer(l), Some((usize::from(left / 2), r)));
                assert_eq!(processing_peer(r), Some((usize::from(left / 2), l)));
            }
        }
        for mic in 0..2 {
            for ctl in processing_controls(mic) { assert_eq!(processing_peer(ctl), None); }
        }
        assert_eq!(processing_peer(Ctl::InMute(2)), Some((1, Ctl::InMute(3))));
        assert_eq!(processing_peer(Ctl::Gain(0)), None);
    }
}

