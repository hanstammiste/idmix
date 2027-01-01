use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use idmix_core::controls::{self, Ctl, Value};

use std::collections::HashMap;
use std::sync::mpsc::Sender;
use idmix_core::controls::Choice;
use idmix_core::session::{self, Cmd, Event, SyncChoice};

use crate::{dynamics, eq, hpf, knob, level_history, meter, mixer, prefs, settings, signalmap, smartgain};
use crate::console::fader_pos;
use crate::widgets::phantom_label;

pub(crate) fn processing_controls(a: u8) -> [Ctl; 9] {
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

type Refresh = Rc<dyn Fn(&Ui, Value)>;

pub(crate) enum Binding {
    Switch(adw::SwitchRow),
    Combo(adw::ComboRow, &'static [Choice]),
    DropDown(gtk::DropDown, &'static [Choice]),
    Refresh(Refresh),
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
pub(crate) enum MeterGroup {
    Inputs,
    Mixes,
    Outputs,
    Monitor,
}

pub(crate) struct Ui {
    pub(crate) tx: Sender<Cmd>,
    /// Set while applying device values so widget signals don't echo them back.
    pub(crate) updating: Cell<bool>,
    /// Widgets showing each control; a control can appear on several pages.
    pub(crate) bindings: RefCell<HashMap<Ctl, Vec<Binding>>>,
    pub(crate) dsp_widgets: RefCell<Vec<gtk::Widget>>,
    /// Meter bars showing the loudest of meters `first..=last` of a group.
    pub(crate) meters: RefCell<Vec<(MeterGroup, usize, usize, meter::Meter)>>,
    pub(crate) level_history: level_history::LevelHistory,
    pub(crate) peak_readout: settings::PeakReadout,
    pub(crate) nav_text: adw::SwitchRow,
    /// Latest value of every control, for views that combine several (status, signal map).
    pub(crate) values: RefCell<std::collections::HashMap<Ctl, Value>>,
    pub(crate) band_status: gtk::Label,
    /// "Changed on the iD2" marker on the Monitor page, and when idmix last set the level.
    pub(crate) monitor_lit: gtk::Label,
    pub(crate) monitor_sent: Cell<Option<std::time::Instant>>,
    pub(crate) lit_timer: Rc<RefCell<Option<glib::SourceId>>>,
    /// When the controls appeared; changes in the first moments are the initial read.
    pub(crate) shown_at: Cell<Option<std::time::Instant>>,
    /// FX toggles, including the stereo and mono representations in each mix.
    pub(crate) fx_buttons: RefCell<Vec<(usize, bool, gtk::ToggleButton)>>,
    /// GLOW chips per mic input: lit while both HMX and LIFT are on.
    pub(crate) glow: RefCell<Vec<(u8, gtk::ToggleButton)>>,
    /// Compressor curves per input, and the latest input levels for their live dot.
    pub(crate) comp_graphs: RefCell<Vec<(u8, gtk::DrawingArea)>>,
    pub(crate) input_levels: RefCell<[f64; controls::METER_INPUTS.1 as usize]>,
    /// Running against the simulated iD2.
    pub(crate) demo: Cell<bool>,
    pub(crate) save_session: Cell<bool>,
    pub(crate) banner: adw::Banner,
    pub(crate) write_access: adw::SwitchRow,
    pub(crate) hardware_settings: RefCell<Vec<adw::PreferencesGroup>>,
    pub(crate) mixer: Rc<mixer::Mixer>,
    pub(crate) console: RefCell<Option<signalmap::Console>>,
    pub(crate) eq: Rc<eq::Eq>,
    pub(crate) root: gtk::Stack,
    pub(crate) status: adw::StatusPage,
    pub(crate) switcher: gtk::Box,
    pub(crate) serial: adw::ActionRow,
    pub(crate) serial_reveal: gtk::ToggleButton,
    pub(crate) firmware: adw::ActionRow,
    pub(crate) toasts: adw::ToastOverlay,
    pub(crate) sync_page: gtk::Label,
    /// Serial of the connected device, for its saved mixer state.
    pub(crate) serial_no: RefCell<String>,
    /// Inputs included in the last Smartgain run; the iD2 clears its arming after a run.
    pub(crate) sg_selection: Cell<[bool; controls::MIC_INPUTS as usize]>,
    pub(crate) sg_results: Cell<[i32; controls::MIC_INPUTS as usize]>,
    pub(crate) sg_status: Cell<i32>,
    pub(crate) sg_countdown: Cell<i32>,
    pub(crate) sg_duration: Cell<i32>,
    pub(crate) sg_panel: smartgain::Panel,
    /// Gains when the current Smartgain run started, to show before → after.
    pub(crate) sg_gains_before: Cell<[f64; controls::MIC_INPUTS as usize]>,
}

impl Ui {
    pub(crate) fn show_map_target(&self, target: signalmap::Target) {
        self.console.borrow().as_ref().unwrap().show(self, target);
    }

    pub(crate) fn send(&self, ctl: Ctl, v: Value) {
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

    fn refresh_fx_buttons(&self, pair: usize, on: bool) {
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
        let buttons = self.fx_buttons.borrow();
        let was_stereo = buttons.iter().any(|(i, stereo, b)| *i / 2 == pair && *stereo && b.is_active());
        let was_mono = buttons.iter().any(|(i, stereo, b)| *i / 2 == pair && !*stereo && b.is_active());
        let changes: Vec<_> = buttons.iter().filter(|(i, _, _)| *i / 2 == pair)
            .map(|(i, stereo, b)| (b.clone(), if *stereo { on && (was_stereo || was_mono) }
                else { !on && (b.is_active() || (i.is_multiple_of(2) && was_stereo)) })).collect();
        drop(buttons);
        for (button, active) in changes { button.set_active(active); }
    }

    pub(crate) fn reflect_link(&self, pair: usize, on: bool) {
        if (1..=4).contains(&pair) { self.eq.restore_link(pair, on); }
        self.refresh_fx_buttons(pair, on);
    }

    pub(crate) fn link_processing(&self, pair: usize, on: bool) {
        if (1..=4).contains(&pair) {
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
        }
        self.refresh_fx_buttons(pair, on);
    }

    pub(crate) fn adopt_preset(&self, host: &idmix_core::state::PresetHost) {
        let linked: [bool; 5] = std::array::from_fn(|pair| self.mixer.linked(pair));
        if !host.mixer.is_empty() { self.mixer.adopt_preset(&host.mixer); }
        for (pair, previous) in linked.into_iter().enumerate() {
            let on = self.mixer.linked(pair);
            if pair != 0 { self.eq.restore_link(pair, on); }
            if previous != on { self.refresh_fx_buttons(pair, on); }
        }
        if !host.eq.is_empty() {
            self.eq.load_text(&host.eq);
            self.eq.sync(SyncChoice::ToDevice);
        }
        // The remembered virtual pair may have changed without a device route change.
        let route = self.values.borrow().get(&Ctl::Route(6)).copied();
        if let Some(value) = route { self.apply(Event::Value(Ctl::Route(6), value)); }
    }

    pub(crate) fn gate_dsp(&self, widget: &impl IsA<gtk::Widget>) {
        widget.set_sensitive(self.values.borrow().get(&Ctl::SampleRate).is_none_or(|v| v.as_int() <= 96_000));
        widget.set_tooltip_text(Some("EQ, compressor and Comfort Reverb are unavailable above 96 kHz"));
        self.dsp_widgets.borrow_mut().push(widget.clone().upcast());
    }

    pub(crate) fn bind(&self, ctl: Ctl, b: Binding) {
        self.bindings.borrow_mut().entry(ctl).or_default().push(b);
    }

    pub(crate) fn apply(&self, e: Event) {
        match e {
            Event::Connected { serial, firmware, demo } => {
                self.level_history.clear();
                self.peak_readout.clear();
                self.reset_smartgain();
                self.shown_at.set(None);
                self.demo.set(demo);
                self.save_session.set(true);
                prefs::set_demo(demo);
                prefs::apply_appearance(prefs::appearance());
                self.eq.set_writable(demo || session::writes_enabled());
                if let Some(c) = self.status.child() {
                    c.set_visible(false);
                }
                if demo {
                    self.write_access.set_visible(false);
                    self.banner.set_title("Demo: a simulated iD2. Nothing is sent to any hardware.");
                    self.banner.set_button_label(None);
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
                self.shown_at.set(None);
                for group in self.hardware_settings.borrow().iter() { group.set_sensitive(false); }
                self.level_history.clear();
                self.peak_readout.clear();
                self.reset_smartgain();
                if let Some(c) = self.status.child() {
                    c.set_visible(true);
                }
                let hint = if cfg!(target_os = "linux") && why.contains("ermission") {
                    "\n\nInstall the udev rule from the idmix repository (platform/linux/udev/70-idmix.rules)."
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
            Event::Value(ctl @ Ctl::Send { .. }, v) => self.mixer.on_value(ctl, v.as_f64()),
            Event::Value(ctl, v) => {
                if matches!(ctl, Ctl::MixMaster(_)) { self.mixer.on_value(ctl, v.as_f64()); }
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
                    Binding::Refresh(refresh) => refresh(self, v),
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
            Event::Meters { inputs, mixes, mut outputs } => {
                let value = |ctl| self.values.borrow().get(&ctl).map(|v| v.as_int());
                let alt_on = value(Ctl::AltSpeakers) == Some(1);
                let alt = [2, 3].map(|i| alt_meter(value(Ctl::Route(i)), alt_on, value(Ctl::MonitorSource), &inputs, &outputs, &mixes));
                for (i, db) in alt.into_iter().enumerate() {
                    outputs[2 + i] = db.unwrap_or(controls::FLOOR_DB);
                }
                let monitor = if alt_on { &outputs[2..4] } else { &outputs[..2] };
                let peak = monitor[0].max(monitor[1]);
                self.peak_readout.sample(peak);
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
                        MeterGroup::Monitor => monitor,
                    };
                    let unavailable = match group {
                        MeterGroup::Outputs if (2..4).contains(first) => alt[*first - 2].is_none(),
                        MeterGroup::Monitor if alt_on => alt[*first].is_none(),
                        _ => false,
                    };
                    let db = (!unavailable).then(|| src.get(*first..=*last)?.iter().copied().reduce(f64::max)).flatten();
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
        for group in self.hardware_settings.borrow().iter() { group.set_sensitive(true); }
        self.root.set_visible_child_name("main");
        self.switcher.set_visible(true);
        self.shown_at.set(Some(std::time::Instant::now()));
        self.mixer.set_audition_enabled(self.demo.get() || session::writes_enabled());
        self.ready_smartgain();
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
pub(crate) fn sync_page(ui: &Rc<Ui>) {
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


/// The ALT meter slots mirror Main on the hardware. Use each side's routed source instead.
fn alt_meter(route: Option<i32>, alt_on: bool, monitor: Option<i32>, inputs: &[f64], outputs: &[f64], mixes: &[f64]) -> Option<f64> {
    let source = route?;
    let (bus, index) = match source {
        39..=40 => (outputs, source - 39),
        41..=42 if !alt_on => return Some(controls::FLOOR_DB),
        41..=42 => {
            let side = source - 41;
            match monitor? {
                mix @ (28 | 30 | 32) => (mixes, mix - 28 + side),
                12 => (inputs, 10 + side),
                _ => return None,
            }
        }
        28..=33 => (mixes, source - 28),
        12..=17 => (inputs, source - 2),
        _ => return None,
    };
    bus.get(index as usize).copied()
}

#[cfg(test)]
mod alt_meter_tests {
    use super::alt_meter;
    use idmix_core::controls::FLOOR_DB;

    #[test]
    fn alt_sides_follow_their_own_routed_channel_and_the_switch() {
        let (outputs, mixes) = ([1.0, 2.0, 9.0, 9.0, 5.0, 6.0], [10.0, 11.0, 12.0, 13.0, 14.0, 15.0]);
        let inputs = std::array::from_fn::<_, 18, _>(|i| -f64::from(i as u8));
        let meter = |route, on, monitor| alt_meter(route, on, monitor, &inputs, &outputs, &mixes);
        assert_eq!(meter(Some(39), false, None), Some(1.0));
        assert_eq!(meter(Some(40), false, None), Some(2.0));
        assert_eq!(meter(Some(31), false, Some(28)), Some(13.0));
        assert_eq!(meter(Some(32), false, Some(28)), Some(14.0));
        assert_eq!(meter(Some(42), false, Some(28)), Some(FLOOR_DB));
        assert_eq!(meter(Some(42), true, Some(28)), Some(11.0));
        assert_eq!(meter(Some(41), true, Some(30)), Some(12.0));
        assert_eq!(meter(Some(42), true, Some(12)), Some(-11.0));
        assert_eq!(meter(Some(14), true, Some(28)), Some(-12.0));
        assert_eq!(meter(None, true, Some(28)), None);
    }
}
