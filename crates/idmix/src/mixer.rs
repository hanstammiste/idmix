//! GTK presentation of the shared mixer state.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc::Sender;

use adw::prelude::*;
use gtk::{gdk, glib};
use idmix_core::controls::{Ctl, FLOOR_DB, MIXER_PAIRS, MIX_NAMES};
use idmix_core::mixer::{FADER_MAX, INPUTS, MAIN, MIXES, MixerState, PAIRS, REVERB, REVERB_INPUTS, Strip, pair_present, quantise};
use idmix_core::session::Cmd;

/// One channel strip: name, optional link/pan/mute/solo, a tapered fader with its meter, the value.
struct StripW {
    root: gtk::Box,
    name: gtk::Label,
    sub: gtk::Label,
    badge: gtk::Label,
    link: Option<gtk::ToggleButton>,
    pan: Option<gtk::Scale>,
    mute: Option<gtk::ToggleButton>,
    solo: Option<gtk::ToggleButton>,
    fader: gtk::Scale,
    value: gtk::Label,
    reverb: Option<(gtk::Adjustment, gtk::Box)>,
    input: usize,
}

/// A pair in one mix: one stereo strip, or two mono strips when unlinked.
struct PairW {
    stereo: StripW,
    members: [StripW; 2],
}

type LinkChanged = Box<dyn Fn(usize, bool, bool)>;

pub struct Mixer {
    host: MixerState,
    tx: Sender<Cmd>,
    audition: Cell<Option<i32>>,
    audition_buttons: RefCell<Vec<(i32, gtk::Button)>>,
    audition_source_row: glib::WeakRef<adw::ComboRow>,
    audition_timer: RefCell<Option<glib::SourceId>>,
    /// Strips per fader mix, and the reverb-send strips.
    pairs: RefCell<Vec<Vec<PairW>>>,
    reverb_rows: RefCell<Vec<PairW>>,
    masters: RefCell<Vec<(usize, gtk::Scale)>>,
    /// Set while widgets are updated from state, so their signals don't write.
    updating: Cell<bool>,
    /// Active optical channels; Dig pairs beyond them carry nothing and are hidden.
    optical: Cell<u8>,
    dsp_available: Cell<bool>,
    talkback: Cell<Option<usize>>,
    loopback: Cell<Option<usize>>,
    link_changed: RefCell<Option<LinkChanged>>,
    mix_buttons: RefCell<Vec<gtk::ToggleButton>>,
}

/// A vertical console fader over `taper` positions.
fn fader(max: f64) -> gtk::Scale {
    let s = crate::slider(0.0, 100.0, 0.5);
    s.set_orientation(gtk::Orientation::Vertical);
    s.set_inverted(true);
    s.add_css_class("fader");
    s.add_css_class("small");
    s.set_size_request(-1, 96);
    s.set_vexpand(true);
    crate::taper::marks(&s, max);
    s.set_tooltip_text(Some("Drag to adjust · Alt-scroll or arrow keys for 0.1 dB steps"));
    crate::wheel::attach(&s, crate::wheel::Kind::Mix, FLOOR_DB, max,
        move |p| crate::taper::db(p, max), move |db| crate::taper::pos(db, max));
    s
}

fn pan_text(v: f64) -> String {
    match v.round() as i32 {
        0 => "C".into(),
        p if p < 0 => format!("L{}", -p),
        p => format!("R{p}"),
    }
}


fn toggle(label: &str, tooltip: &str, class: &str) -> gtk::ToggleButton {
    let b = gtk::ToggleButton::with_label(label);
    b.set_tooltip_text(Some(tooltip));
    b.add_css_class(class);
    b
}

impl Mixer {
    pub fn new(tx: Sender<Cmd>) -> Rc<Self> {
        let me = Rc::new(Self {
            host: MixerState::new(tx.clone()),
            tx,
            audition: Cell::new(None),
            audition_buttons: RefCell::default(),
            audition_source_row: glib::WeakRef::new(),
            audition_timer: RefCell::default(),
            pairs: RefCell::default(),
            reverb_rows: RefCell::default(),
            masters: RefCell::default(),
            updating: Cell::new(false),
            optical: Cell::new(8),
            dsp_available: Cell::new(true),
            talkback: Cell::new(None),
            loopback: Cell::new(None),
            link_changed: RefCell::default(),
            mix_buttons: RefCell::default(),
        });
        // Save at most once a second; fader drags change the state many times per second.
        let weak = Rc::downgrade(&me);
        glib::timeout_add_seconds_local(1, move || match weak.upgrade() {
            Some(m) => {
                m.host.save_if_dirty();
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
        me
    }

    pub fn routing(&self) -> Vec<(String, [Option<f64>; MIXES + 1])> {
        self.host.routing(self.optical.get())
    }

    pub fn on_value(&self, ctl: Ctl, db: f64) {
        match ctl {
            Ctl::Send { input, .. } => {
                let q = usize::from(input) / 2;
                let was_linked = self.linked(q);
                if self.host.on_value(ctl, db) {
                    let linked = self.linked(q);
                    if was_linked != linked && let Some(changed) = self.link_changed.borrow().as_ref() {
                        changed(q, linked, false);
                    }
                    self.refresh_pair(q);
                }
            }
            _ => {
                self.host.on_value(ctl, db);
                self.refresh_masters();
            }
        }
    }

    pub fn attach(&self, serial: Option<&str>) {
        self.host.attach(serial);
        if serial.is_some() { self.refresh_all(); }
    }

    pub fn detach(&self) {
        self.set_audition_enabled(false);
        self.host.detach();
    }
    pub fn prepare_quit(&self) { self.host.prepare_quit(); }

    fn refresh_pair(&self, q: usize) {
        let pairs = self.pairs.borrow();
        if pairs.is_empty() {
            return;
        }
        self.updating.set(true);
        let st = self.host.state();
        let linked = st.linked[q];
        // Pairs 1..=4 are Dig 1–2 … Dig 7–8.
        let present = self.pair_present(q);
        let renamed = !st.names[q].is_empty();
        let show = |w: &StripW, s: Strip, name: String, sub: String, solo: bool| {
            w.name.set_label(&name);
            w.sub.set_label(&sub);
            let contains = |input: usize| if linked { input / 2 == q } else { input == w.input };
            let talkback = self.talkback.get().is_some_and(contains);
            let loopback = self.loopback.get().is_some_and(|pair| w.input / 2 == pair);
            w.badge.set_label(match (talkback, loopback) {
                (true, true) => "Talkback · Loopback",
                (true, false) => "Talkback",
                (false, true) => "Loopback",
                _ => "",
            });
            w.fader.set_value(crate::taper::pos(s.level, FADER_MAX));
            w.value.set_label(&crate::taper::text(s.level, 1));
            if let Some((a, control)) = &w.reverb {
                control.set_sensitive(self.dsp_available.get());
                control.set_tooltip_text(Some("Comfort Reverb is unavailable above 96 kHz"));
                a.set_value(crate::taper::pos(st.strips[REVERB][w.input].level, FADER_MAX));
            }
            if let Some(l) = &w.link {
                l.set_active(linked);
            }
            if let Some(p) = &w.pan {
                p.set_value(s.pan);
            }
            if let Some(m) = &w.mute {
                m.set_active(s.muted);
            }
            if let Some(b) = &w.solo {
                b.set_active(solo);
            }
        };
        let reverb = self.reverb_rows.borrow();
        let boards = pairs.iter().map(|p| &p[q]).enumerate().chain(reverb.get(q).map(|p| (REVERB, p)));
        for (mix, w) in boards {
            let (a, b) = (st.strips[mix][2 * q], st.strips[mix][2 * q + 1]);
            let gated = (mix == REVERB || q == PAIRS - 1) && !self.dsp_available.get();
            for strip in std::iter::once(&w.stereo).chain(&w.members) {
                strip.root.set_sensitive(!gated);
                strip.root.set_tooltip_text(gated.then_some("Comfort Reverb is unavailable above 96 kHz"));
            }
            w.stereo.root.set_visible(linked && present);
            let sub = if renamed { MIXER_PAIRS[q].to_owned() } else { "stereo".to_owned() };
            show(&w.stereo, a, st.pair_name(q), sub, st.solo[2 * q]);
            for (side, (m, s)) in w.members.iter().zip([a, b]).enumerate() {
                let input = 2 * q + side;
                m.root.set_visible(!linked && present);
                show(m, s, st.channel_name(input), pan_text(s.pan), st.solo[input]);
            }
        }
        drop(st);
        self.updating.set(false);
    }

    fn pair_present(&self, q: usize) -> bool {
        pair_present(q, self.optical.get())
    }

    pub fn map_target(&self, mix: usize, source: Option<usize>) -> gtk::Widget {
        let buttons = self.mix_buttons.borrow();
        buttons[mix].set_active(true);
        let Some(row) = source else { return buttons[mix].clone().upcast() };
        let q = (0..PAIRS).filter(|&q| self.pair_present(q)).nth(row).unwrap();
        let pairs = self.pairs.borrow();
        let reverb = self.reverb_rows.borrow();
        let pair = if mix == REVERB { &reverb[q] } else { &pairs[mix][q] };
        let strip = if self.linked(q) { &pair.stereo } else { &pair.members[0] };
        strip.root.clone().upcast()
    }

    pub fn set_optical(&self, n: u8) {
        if self.optical.replace(n) != n {
            self.refresh_all();
        }
    }

    fn refresh_all(&self) {
        for q in 0..PAIRS {
            self.refresh_pair(q);
        }
    }

    fn refresh_masters(&self) {
        self.updating.set(true);
        for (mix, s) in self.masters.borrow().iter() {
            s.set_value(crate::taper::pos(self.host.coeff(Ctl::MixMaster(2 * (*mix as u8))), 0.0));
        }
        self.updating.set(false);
    }

    pub fn preset_text(&self) -> String { self.host.to_text() }

    pub fn adopt_preset(&self, text: &str) {
        self.host.adopt_preset(text);
        self.refresh_all();
    }

    pub fn linked(&self, q: usize) -> bool {
        self.host.linked(q)
    }

    pub fn on_link_changed(&self, changed: impl Fn(usize, bool, bool) + 'static) {
        *self.link_changed.borrow_mut() = Some(Box::new(changed));
    }

    fn set_link(&self, q: usize, on: bool) {
        self.host.set_link(q, on);
        self.refresh_pair(q);
        if let Some(changed) = self.link_changed.borrow().as_ref() { changed(q, on, true); }
    }

    fn edit(&self, mix: usize, input: usize, f: impl Fn(&mut Strip)) {
        if !self.updating.get() { self.host.edit(mix, input, f); }
    }

    fn set_solo(&self, inputs: &[usize], on: bool) {
        if !self.updating.get() {
            self.host.set_solo(inputs, on);
            self.refresh_all();
        }
    }

    pub fn loopback_virtual(&self) -> i32 { self.host.loopback_virtual() }
    pub fn remember_loopback_virtual(&self, source: i32) { self.host.remember_loopback_virtual(source); }

    pub fn set_dsp_available(&self, available: bool) {
        self.dsp_available.set(available);
        self.refresh_all();
    }

    pub fn set_marker(&self, ctl: Ctl, value: i32) {
        match ctl {
            Ctl::TalkbackSource => self.talkback.set(usize::try_from(value).ok().filter(|&i| i < 10)),
            Ctl::Route(6) => {
                self.loopback.set(match value { 12 => Some(5), 14 => Some(6), 16 => Some(7), _ => None });
                if matches!(value, 12 | 14 | 16) { self.host.remember_loopback_virtual(value); }
            }
            _ => return,
        }
        self.refresh_all();
    }

    pub fn channel_name(&self, input: usize) -> String { self.host.channel_name(input) }

    fn rename(&self, q: usize, mono: Option<usize>, name: &str) {
        self.host.rename(q, mono, name);
        self.refresh_pair(q);
    }

    /// Names are shared across mixes; mono labels remain independent of the stereo name.
    fn renamable(self: &Rc<Self>, q: usize, mono: Option<usize>, name: &gtk::Label) {
        let entry = gtk::Entry::builder().placeholder_text(MIXER_PAIRS[q]).build();
        let pop = gtk::Popover::builder().child(&entry).build();
        pop.set_parent(name);
        let (me, p) = (self.clone(), pop.clone());
        entry.connect_activate(move |e| {
            me.rename(q, mono, &e.text());
            p.popdown();
        });
        let click = gtk::GestureClick::new();
        let (me, e) = (self.clone(), entry.clone());
        click.connect_pressed(move |_, n, _, _| {
            if n == 2 {
                let state = me.host.state();
                e.set_text(state.custom_name(q, mono));
                pop.popup();
            }
        });
        name.add_controller(click);
        name.set_tooltip_text(Some("Double-click to rename"));
    }

    /// One strip. `inputs` are the channels it drives (both for a stereo strip); `pan` only for
    /// mono strips; mute/solo only in fader mixes (solo only in Main); `link` on the stereo
    /// strip and the left member.
    #[allow(clippy::too_many_arguments)]
    fn strip(
        self: &Rc<Self>,
        mix: usize,
        q: usize,
        inputs: &'static [usize],
        meter: gtk::DrawingArea,
        extras: &dyn Fn(&'static [usize], &gtk::Box) -> gtk::Box,
        with_pan: bool,
        with_link: bool,
    ) -> StripW {
        let container = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        container.set_hexpand(false);
        let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2).width_request(92).hexpand(true).css_classes(["strip"]).build();
        // Only the strip is capped; inline Pre/FX panels keep their own widths.
        container.append(&adw::Clamp::builder().maximum_size(150).tightening_threshold(150).width_request(92).hexpand(false).child(&root).build());
        let name = gtk::Label::builder().css_classes(["name"]).ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(12).build();
        let sub = gtk::Label::builder().css_classes(["sub"]).ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(13).build();
        self.renamable(q, (inputs.len() == 1).then_some(inputs[0]), &name);
        root.append(&name);
        root.append(&sub);
        let badge = gtk::Label::builder().css_classes(["sub"]).height_request(16).build();
        badge.set_tooltip_text(Some("Assigned Talkback input or active Virtual Thru loopback source"));
        root.append(&badge);
        root.append(&extras(inputs, &container));
        let link = with_link.then(|| toggle("Stereo", "Stereo pair (applies to every mix)", "chip"));
        if let Some(l) = &link {
            l.set_halign(gtk::Align::Center);
            root.append(l);
            let me = self.clone();
            l.connect_toggled(move |b| {
                if !me.updating.get() {
                    me.set_link(q, b.is_active());
                }
            });
        }
        // Every strip has a pan row so all strips line up; stereo strips keep it as an empty slot.
        let slot = crate::strip_controls::pan();
        slot.set_halign(gtk::Align::Center);
        let pan_view = crate::strip_controls::pan_view(&slot);
        root.append(&pan_view);
        if !with_pan {
            pan_view.set_opacity(0.0);
            slot.set_can_target(false);
            slot.set_can_focus(false);
        }
        let pan = with_pan.then_some(slot);
        if let Some(p) = &pan {
            let (me, input, s) = (self.clone(), inputs[0], sub.clone());
            p.connect_value_changed(move |p| {
                let v = p.value().round();
                s.set_label(&pan_text(v));
                me.edit(mix, input, |st| st.pan = v);
            });
        }
        let ms = gtk::Box::builder().spacing(6).halign(gtk::Align::Center).css_classes(["ms"]).build();
        let mute = (mix != REVERB).then(|| toggle("M", "Mute", "mute"));
        let solo = (mix == MAIN).then(|| toggle("S", "Solo in the Main mix", "solo"));
        if let Some(m) = &mute {
            ms.append(m);
            let me = self.clone();
            m.connect_toggled(move |b| {
                let on = b.is_active();
                for &i in inputs {
                    me.edit(mix, i, |st| st.muted = on);
                }
            });
        }
        if let Some(b) = &solo {
            ms.append(b);
            let me = self.clone();
            b.connect_toggled(move |b| me.set_solo(inputs, b.is_active()));
        }
        ms.set_height_request(24);
        root.append(&ms);
        // Every strip's fader sits at the same baseline (the master has no link or M/S rows).
        let row = gtk::Box::builder().spacing(4).halign(gtk::Align::Center).vexpand(true).build();
        let f = fader(FADER_MAX);
        f.update_relation(&[gtk::accessible::Relation::LabelledBy(&[name.upcast_ref()])]);
        meter.set_content_height(96);
        meter.set_valign(gtk::Align::Fill);
        row.append(&f);
        row.append(&meter);
        root.append(&row);
        let value = gtk::Label::builder().css_classes(["value"]).build();
        root.append(&value);
        let (me, v) = (self.clone(), value.clone());
        f.connect_value_changed(move |f| {
            if me.updating.get() {
                return;
            }
            let db = quantise(crate::taper::db(f.value(), FADER_MAX));
            v.set_label(&crate::taper::text(db, 1));
            me.host.set_level(mix, inputs, db);
            me.refresh_pair(q);
        });
        let reverb = (mix != REVERB && inputs[0] < REVERB_INPUTS).then(|| {
            let adj = gtk::Adjustment::new(0.0, 0.0, 100.0, 0.5, 5.0, 0.0);
            let control = crate::strip_controls::reverb(&adj);
            control.set_sensitive(self.dsp_available.get());
            root.append(&control);
            let me = self.clone();
            adj.connect_value_changed(move |a| {
                if me.updating.get() {
                    return;
                }
                let db = quantise(crate::taper::db(a.value(), FADER_MAX));
                me.host.set_level(REVERB, inputs, db);
                me.refresh_pair(q);
            });
            (adj, control)
        });
        if mix != REVERB && reverb.is_none() {
            root.append(&gtk::Box::builder().height_request(28).build());
        }
        StripW { root: container, name, sub, badge, link, pan, mute, solo, fader: f, value, reverb, input: inputs[0] }
    }

    /// A pair's strips in one mix, appended to `board`.
    fn pair(self: &Rc<Self>, mix: usize, q: usize, board: &gtk::Box, meter: &dyn Fn(usize, usize) -> gtk::DrawingArea, extras: &dyn Fn(&'static [usize], &gtk::Box) -> gtk::Box) -> PairW {
        // `inputs` slices must live as long as the closures; pairs are fixed, so leak-free statics.
        static BOTH: [[usize; 2]; PAIRS] = {
            let mut a = [[0; 2]; PAIRS];
            let mut q = 0;
            while q < PAIRS {
                a[q] = [2 * q, 2 * q + 1];
                q += 1;
            }
            a
        };
        static ONE: [usize; INPUTS] = {
            let mut a = [0; INPUTS];
            let mut i = 0;
            while i < INPUTS {
                a[i] = i;
                i += 1;
            }
            a
        };
        let fader_mix = mix != REVERB;
        let stereo = self.strip(mix, q, &BOTH[q], meter(2 * q, 2 * q + 1), extras, false, fader_mix);
        board.append(&stereo.root);
        let members = [0, 1].map(|side| {
            let i = 2 * q + side;
            let w = self.strip(mix, q, std::slice::from_ref(&ONE[i]), meter(i, i), extras, fader_mix, fader_mix);
            board.append(&w.root);
            w
        });
        PairW { stereo, members }
    }

    /// Mix A/B masters sit alongside the physical outputs they can feed.
    pub fn master_column(self: &Rc<Self>, mix: usize, mix_meter: &dyn Fn(usize, usize) -> gtk::DrawingArea) -> gtk::Box {
        let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4)
            .width_request(96).hexpand(true).vexpand(true).css_classes(["console-output"]).build();
        let heading = gtk::Box::builder().spacing(6).build();
        heading.append(&gtk::Label::builder().label(MIX_NAMES[mix]).xalign(0.0).hexpand(true).css_classes(["heading-l"]).build());
        let value = gtk::Label::builder().css_classes(["output-value"]).build();
        heading.append(&value);
        root.append(&heading);
        root.append(&gtk::Label::builder().label("Master").xalign(0.0).css_classes(["small-label"]).build());
        let row = gtk::Box::builder().spacing(4).halign(gtk::Align::Center).vexpand(true).build();
        let f = fader(0.0);
        f.update_property(&[gtk::accessible::Property::Label(&format!("{} master level", MIX_NAMES[mix]))]);
        row.append(&f);
        for side in 0..2 {
            let m = mix_meter(2 * mix + side, 2 * mix + side);
            m.set_content_height(96);
            row.append(&m);
        }
        root.append(&row);
        let me = self.clone();
        f.connect_value_changed(move |f| {
            let db = quantise(crate::taper::db(f.value(), 0.0));
            value.set_label(&crate::taper::text(db, 1));
            if !me.updating.get() {
                me.host.send(Ctl::MixMaster(2 * mix as u8), db);
                me.host.send(Ctl::MixMaster(2 * mix as u8 + 1), db);
            }
        });
        self.masters.borrow_mut().push((mix, f));
        root.append(&self.audition_button(mix));
        root
    }

    pub fn set_audition_source_row(&self, row: &adw::ComboRow) {
        self.audition_source_row.set(Some(row));
    }

    pub fn set_audition_enabled(&self, enabled: bool) {
        if !enabled { self.cancel_audition(); }
        for (_, button) in self.audition_buttons.borrow().iter() { button.set_sensitive(enabled); }
    }

    fn set_audition(&self, source: Option<i32>) {
        if let Some(timer) = self.audition_timer.borrow_mut().take() { timer.remove(); }
        if self.audition.replace(source) == source { return; }
        let _ = self.tx.send(Cmd::Audition(source));
        for (code, button) in self.audition_buttons.borrow().iter() {
            if source == Some(*code) { button.add_css_class("suggested-action"); }
            else { button.remove_css_class("suggested-action"); }
        }
        if let Some(row) = self.audition_source_row.upgrade() { row.set_sensitive(source.is_none()); }
    }

    pub fn cancel_audition(&self) { self.set_audition(None); }

    fn audition_button(self: &Rc<Self>, mix: usize) -> gtk::Button {
        let source = if mix == 1 { 30 } else { 32 };
        let label = format!("Hold to hear {} on the monitors", MIX_NAMES[mix]);
        let title = if mix == 1 { "Solo A" } else { "Solo B" };
        let button = gtk::Button::builder().label(title).tooltip_text(&label)
            .css_classes(["key", "key-s"]).sensitive(false).build();
        button.update_property(&[gtk::accessible::Property::Label(&label)]);
        // The native pointer click would start a second, timed audition on release.
        let controllers = button.observe_controllers();
        for i in 0..controllers.n_items() {
            if let Some(click) = controllers.item(i).and_downcast::<gtk::GestureClick>() {
                click.set_propagation_phase(gtk::PropagationPhase::None);
            }
        }
        self.audition_buttons.borrow_mut().push((source, button.clone()));
        let start = {
            let weak = Rc::downgrade(self);
            move || { if let Some(me) = weak.upgrade() { me.set_audition(Some(source)); } }
        };
        let stop = {
            let weak = Rc::downgrade(self);
            move || {
                if let Some(me) = weak.upgrade() && me.audition.get() == Some(source) { me.cancel_audition(); }
            }
        };
        let pointer = gtk::GestureClick::builder().button(1).propagation_phase(gtk::PropagationPhase::Capture).build();
        let press = start.clone();
        pointer.connect_pressed(move |gesture, _, _, _| {
            if gesture.set_state(gtk::EventSequenceState::Claimed) {
                if let Some(widget) = gesture.widget() { widget.grab_focus(); }
                press();
            }
        });
        let release = stop.clone();
        pointer.connect_released(move |_, _, _, _| release());
        let cancel = stop.clone();
        pointer.connect_cancel(move |_, _| cancel());
        button.add_controller(pointer);

        let key = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        key.connect_key_pressed(move |_, key, _, _| {
            if key != gdk::Key::space { return glib::Propagation::Proceed; }
            start();
            glib::Propagation::Stop
        });
        let release = stop.clone();
        key.connect_key_released(move |_, key, _, _| { if key == gdk::Key::space { release(); } });
        button.add_controller(key);
        let focus = gtk::EventControllerFocus::new();
        let blur = stop.clone();
        focus.connect_leave(move |_| blur());
        button.add_controller(focus);
        button.connect_unmap(move |_| stop());

        // Activation without a key or pointer sequence (e.g. a screen reader) is timed.
        let weak = Rc::downgrade(self);
        button.connect_clicked(move |_| {
            let Some(me) = weak.upgrade() else { return };
            me.set_audition(Some(source));
            let weak = Rc::downgrade(&me);
            *me.audition_timer.borrow_mut() = Some(glib::timeout_add_local_once(std::time::Duration::from_secs(1), move || {
                if let Some(me) = weak.upgrade() {
                    me.audition_timer.borrow_mut().take();
                    me.cancel_audition();
                }
            }));
        });
        button
    }

    /// Only the selected mix occupies the Console's inputs row.
    pub fn page(
        self: &Rc<Self>,
        wheel_host: &gtk::Box,
        meter: &dyn Fn(usize, usize) -> gtk::DrawingArea,
        extras: &dyn Fn(&'static [usize], &gtk::Box) -> gtk::Box,
    ) -> (gtk::Box, gtk::Box, gtk::Box) {
        let stack = gtk::Stack::builder().hhomogeneous(false).vhomogeneous(false).hexpand(true).build();
        let selector = gtk::Box::builder().css_classes(["linked", "mix-selector"]).build();
        let reverb_settings = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).build();
        let mut all_pairs = Vec::new();
        let mut group: Option<gtk::ToggleButton> = None;
        for m in 0..=REVERB {
            let name = if m == REVERB { "Reverb sends" } else { MIX_NAMES[m] };
            let section = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).build();
            let board = gtk::Box::builder().hexpand(true).margin_bottom(18)
                .css_classes(["board", ["board-main", "board-a", "board-b", "board-reverb"][m]]).build();
            let n = if m == REVERB { REVERB_INPUTS / 2 } else { PAIRS };
            let pairs: Vec<PairW> = (0..n).map(|q| self.pair(m, q, &board, meter, extras)).collect();
            if m == REVERB {
                *self.reverb_rows.borrow_mut() = pairs;
            } else {
                all_pairs.push(pairs);
            }
            // Keep the overflow scrollbar exposed, with its own space below the strips.
            let scroll = gtk::ScrolledWindow::builder().child(&board).overlay_scrolling(false).vscrollbar_policy(gtk::PolicyType::Never).hexpand(true).vexpand(true).height_request(320).propagate_natural_height(true).build();
            // Size strips from the viewport, never from space left over after an inline panel.
            let weak_board = board.downgrade();
            scroll.add_tick_callback(move |scroll, _| {
                let Some(board) = weak_board.upgrade() else { return gtk::glib::ControlFlow::Break };
                let mut count = 0;
                let mut child = board.first_child();
                while let Some(container) = child {
                    child = container.next_sibling();
                    if container.is_visible() { count += 1; }
                }
                let width = (scroll.width() / count.max(1)).clamp(92, 150);
                let mut child = board.first_child();
                while let Some(container) = child {
                    child = container.next_sibling();
                    if !container.is_visible() { continue; }
                    let strip = if container.is::<adw::Clamp>() { Some(container) } else { container.first_child() };
                    if let Some(strip) = strip
                        && strip.width_request() != width
                    {
                        strip.set_width_request(width);
                    }
                }
                gtk::glib::ControlFlow::Continue
            });
            crate::strip_controls::horizontal_scroll(&board, &scroll);
            crate::strip_controls::horizontal_scroll(wheel_host, &scroll);
            section.append(&scroll);
            if m == REVERB {
                section.append(&reverb_settings);
            }
            stack.add_named(&section, Some(&m.to_string()));
            let label = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            label.append(&gtk::Box::builder().css_classes([["line-main", "line-a", "line-b", "line-reverb"][m], "swatch"]).valign(gtk::Align::Center).build());
            label.append(&gtk::Label::new(Some(name)));
            let b = gtk::ToggleButton::builder().child(&label).tooltip_text(name).build();
            b.set_group(group.as_ref());
            group.get_or_insert_with(|| b.clone());
            let st = stack.clone();
            b.connect_toggled(move |b| {
                if b.is_active() {
                    st.set_visible_child_name(&m.to_string());
                }
            });
            selector.append(&b);
            self.mix_buttons.borrow_mut().push(b);
        }
        if let Some(b) = &group { b.set_active(true); }
        let body = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        body.set_vexpand(true);
        body.append(&stack);
        *self.pairs.borrow_mut() = all_pairs;
        self.refresh_all();
        self.refresh_masters();
        (body, reverb_settings, selector)
    }
}

