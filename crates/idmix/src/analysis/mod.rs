mod capture;
mod plots;
mod settings;
mod worker;

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

use gtk::{gdk, glib, prelude::*};
use idmix_core::analysis::{BANDS, Demo, FLOOR, Levels};
use idmix_core::controls::{Ctl, Value};

use crate::{prefs, ui::Ui};
use plots::Plot;
use settings::{Palette, Settings, SettingsPanel, Source};
use worker::{Config, Worker};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Meters,
    Idlyser,
    Vector,
    Spectroscope,
}

impl Tab {
    const ALL: [Self; 4] = [
        Self::Meters,
        Self::Idlyser,
        Self::Vector,
        Self::Spectroscope,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Meters => "Meters",
            Self::Idlyser => "idlyser",
            Self::Vector => "Vector Scope",
            Self::Spectroscope => "Spectroscope",
        }
    }
}

struct Frame {
    rate: f64,
    levels: Levels,
    trace: Vec<[f32; 2]>,
    columns: Vec<Vec<f32>>,
    generation: u64,
    live: bool,
    message: Option<String>,
    dropped: u64,
    unknown_gaps: u64,
    over: [u64; 2],
    trace_missed: u64,
}

impl Frame {
    fn new(generation: u64) -> Self {
        Self {
            rate: f64::from(Demo::RATE),
            levels: Levels {
                peak: [FLOOR; 2],
                peak_hold: [FLOOR; 2],
                rms: [FLOOR; 2],
                correlation: 0.0,
                bands: [FLOOR; BANDS],
                band_peaks: [FLOOR; BANDS],
                lufs_momentary: FLOOR,
                lufs_short_term: FLOOR,
                lufs_integrated: FLOOR,
                true_peak: [FLOOR; 2],
            },
            trace: Vec::new(),
            columns: Vec::new(),
            generation,
            live: false,
            message: None,
            dropped: 0,
            unknown_gaps: 0,
            over: [0; 2],
            trace_missed: 0,
        }
    }

    fn invalidate(&mut self, message: &str) {
        self.generation += 1;
        self.live = false;
        self.message = Some(message.into());
        self.trace.clear();
        self.columns.clear();
    }
}

struct View {
    ui: Weak<Ui>,
    window: glib::WeakRef<gtk::Window>,
    tab: Cell<Tab>,
    demo: Cell<bool>,
    settings: Cell<Settings>,
    panel: SettingsPanel,
    worker: RefCell<Option<Worker>>,
    failed: Cell<bool>,
    frame: RefCell<Frame>,
    plot: Plot,
    demo_label: gtk::Label,
    rate: gtk::Label,
    counters: gtk::Label,
    message: gtk::Label,
    route: gtk::Label,
    source: gtk::DropDown,
    undo: gtk::CheckButton,
    reflecting: Cell<bool>,
}

impl View {
    fn tick(&self) {
        let (Some(ui), Some(window)) = (self.ui.upgrade(), self.window.upgrade()) else {
            return;
        };
        let demo = ui.demo.get();
        let hidden = window
            .surface()
            .and_downcast::<gdk::Toplevel>()
            .is_some_and(|surface| {
                let state = surface.state();
                // Only live capture depends on the compositor's occlusion hint.
                state.contains(gdk::ToplevelState::MINIMIZED)
                    || (!demo && state.contains(gdk::ToplevelState::SUSPENDED))
            });
        if hidden || self.tab.get() == Tab::Meters {
            self.stop();
            return;
        }
        if self.demo.replace(demo) != demo {
            self.stop();
            self.apply(load(demo));
        }
        self.demo_label.set_visible(demo);
        self.source.set_visible(!demo);
        let settings = self.settings.get();
        let (rate, gain) = if demo {
            self.route.set_visible(false);
            self.undo.set_visible(false);
            (Demo::RATE, 1.0)
        } else {
            self.monitor(&ui, &settings)
        };
        let tab = self.tab.get();
        let next = Config {
            tab,
            demo,
            rate,
            settings,
            gain,
        };
        let mut frame = self.frame.borrow_mut();
        let mut worker = self.worker.borrow_mut();
        if let Some(worker) = worker.as_ref() {
            worker.configure(next);
        } else if !self.failed.get() {
            *frame = Frame::new(frame.generation + 1);
            match Worker::start(next, frame.generation) {
                Ok(new) => *worker = Some(new),
                Err(error) => {
                    self.failed.set(true);
                    frame.message = Some(format!("Could not start analysis: {error}"));
                }
            }
        }
        if let Some(worker) = worker.as_ref() {
            worker.take_frame(&mut frame);
        }
        self.plot.widget.set_visible(frame.live);
        self.message.set_visible(!frame.live);
        self.rate.set_visible(frame.live);
        if frame.live {
            self.plot.update(tab, &settings, &mut frame);
            let rate = format!("{:.2}", frame.rate / 1000.0);
            label(
                &self.rate,
                &format!("{} kHz", rate.trim_end_matches('0').trim_end_matches('.')),
            );
        } else {
            label(
                &self.message,
                frame.message.as_deref().unwrap_or("Waiting for audio…"),
            );
        }
        let mut counters = format!(
            "Dropped samples: {}     OVR L: {}  R: {}",
            frame.dropped, frame.over[0], frame.over[1]
        );
        if frame.unknown_gaps > 0 {
            counters.push_str(&format!(
                "     Gaps of unknown size: {}",
                frame.unknown_gaps
            ));
        }
        if frame.trace_missed > 0 {
            counters.push_str(&format!("     Scope points missed: {}", frame.trace_missed));
        }
        label(&self.counters, &counters);
        if frame.dropped > 0
            || frame.unknown_gaps > 0
            || frame.over != [0, 0]
            || frame.trace_missed > 0
        {
            self.counters.add_css_class("warning");
        } else {
            self.counters.remove_css_class("warning");
        }
    }

    fn monitor(&self, ui: &Ui, settings: &Settings) -> (u32, f32) {
        let values = ui.values.borrow();
        let get = |ctl| values.get(&ctl).copied();
        let on = |ctl| get(ctl).is_some_and(Value::as_bool);
        let rate = get(Ctl::SampleRate).map_or(0, |v| v.as_int().max(0) as u32);
        let pair = (get(Ctl::Route(6)), get(Ctl::Route(7)));
        let loopback = settings.source == Source::Loopback;
        let main = loopback && pair == (Some(Value::Int(39)), Some(Value::Int(40)));
        let level = get(Ctl::MonitorVolume).map(Value::as_f64);
        let silent = on(Ctl::MonitorMute)
            || on(Ctl::GlobalMuteActive)
            || level.is_some_and(|db| db <= -90.0);
        self.undo.set_visible(main && !silent && level.is_some());
        self.route.set_visible(false);
        if main && silent {
            label(
                &self.route,
                "The monitor is muted or fully down, so Loopback is silent.",
            );
            self.route.set_visible(true);
        } else if loopback
            && !main
            && let (Some(left), Some(right)) = pair
        {
            let left = Ctl::Route(6).format_value(left);
            let right = Ctl::Route(7).format_value(right);
            let name = if left == right {
                left
            } else {
                format!("{left} / {right}")
            };
            label(&self.route, &format!("Measuring {name}, not Main Mix."));
            self.route.set_visible(true);
        }
        if main
            && !silent
            && let Some(level) = level
        {
            let attenuation = level
                + if on(Ctl::Dim) {
                    get(Ctl::DimAmount).map_or(0.0, Value::as_f64)
                } else {
                    0.0
                };
            let text = format!("Undo monitor level ({:+.0} dB)", -attenuation);
            if self.undo.label().as_deref() != Some(&text) {
                self.undo.set_label(Some(&text));
            }
            if settings.undo_monitor {
                return (rate, 10.0_f32.powf(-attenuation as f32 / 20.0));
            }
        }
        (rate, 1.0)
    }

    fn stop(&self) {
        self.worker.borrow_mut().take();
        self.failed.set(false);
    }

    fn apply(&self, settings: Settings) {
        self.reflecting.set(true);
        self.source
            .set_selected(u32::from(settings.source == Source::Mic));
        self.undo.set_active(settings.undo_monitor);
        self.reflecting.set(false);
        self.settings.set(settings);
    }
}

fn label(widget: &gtk::Label, text: &str) {
    if widget.label().as_str() != text {
        widget.set_label(text);
    }
}

fn save(settings: &Settings) {
    if let Ok(value) = serde_json::to_string(settings) {
        prefs::set("analysis_settings", &value);
    }
}

fn load(demo: bool) -> Settings {
    if demo {
        return Settings::default();
    }
    prefs::get("analysis_settings")
        .and_then(|value| {
            serde_json::from_str::<Settings>(&value)
                .ok()?
                .validated()
                .ok()
        })
        .unwrap_or_default()
}

pub(super) fn attach(window: &gtk::Window, content: &gtk::Box, meters: &gtk::Box, ui: &Rc<Ui>) {
    let demo = ui.demo.get();
    let tab = if demo {
        None
    } else {
        prefs::get("analysis_tab")
    }
    .and_then(|label| Tab::ALL.into_iter().find(|tab| tab.label() == label))
    .unwrap_or(Tab::Meters);
    let stack = gtk::Stack::builder()
        .hhomogeneous(false)
        .vhomogeneous(false)
        .vexpand(true)
        .build();
    let analysis = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .margin_start(12)
        .margin_end(12)
        .margin_bottom(12)
        .width_request(700)
        .height_request(520)
        .build();
    let toolbar = gtk::Box::builder().spacing(10).build();
    let open = gtk::Button::builder().label("Analysis Settings").build();
    let message = gtk::Label::builder()
        .label("Waiting for audio…")
        .wrap(true)
        .vexpand(true)
        .build();
    let route = gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .css_classes(["dim-label-s"])
        .visible(false)
        .build();
    let source = gtk::DropDown::from_strings(&["Loopback (in 11+12)", "Mic 1+2"]);
    source.set_visible(!demo);
    source.update_property(&[gtk::accessible::Property::Label("Analysis input")]);
    let undo = gtk::CheckButton::builder().visible(false).tooltip_text("Loopback on Main Mix follows the monitor level and dim. Add that level back to measure the mix itself.").build();
    let rate = gtk::Label::builder()
        .hexpand(true)
        .xalign(1.0)
        .css_classes(["small-label"])
        .build();
    let counters = gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["small-label"])
        .tooltip_text("OVR counts runs of three or more full-scale samples. Missing input frames are counted when known; otherwise the discontinuity is counted separately.").build();
    let demo_label = gtk::Label::builder()
        .label("Demo test signal")
        .css_classes(["heading-l"])
        .visible(demo)
        .build();
    let view = Rc::<View>::new_cyclic(|weak| {
        let reset: Weak<View> = weak.clone();
        let plot = Plot::new(move || {
            if let Some(view) = reset.upgrade()
                && let Some(worker) = view.worker.borrow().as_ref()
            {
                worker.reset();
            }
        });
        View {
            ui: Rc::downgrade(ui),
            window: window.downgrade(),
            tab: Cell::new(tab),
            demo: Cell::new(demo),
            settings: Cell::default(),
            panel: SettingsPanel::new(),
            worker: RefCell::new(None),
            failed: Cell::new(false),
            frame: RefCell::new(Frame::new(0)),
            plot,
            demo_label,
            rate,
            counters,
            message,
            route,
            source,
            undo,
            reflecting: Cell::new(false),
        }
    });
    view.apply(load(demo));
    toolbar.append(&view.demo_label);
    toolbar.append(&view.source);
    toolbar.append(&view.rate);
    toolbar.append(&open);
    analysis.append(&toolbar);
    analysis.append(&view.counters);
    analysis.append(&view.route);
    analysis.append(&view.undo);
    analysis.append(&view.plot.widget);
    analysis.append(&view.message);
    view.plot.widget.set_visible(false);
    stack.add_named(meters, Some("meters"));
    stack.add_named(&analysis, Some("analysis"));
    let tabs = gtk::Box::builder()
        .halign(gtk::Align::Center)
        .css_classes(["linked", "mix-selector"])
        .build();
    let mut group = None::<gtk::ToggleButton>;
    for item in Tab::ALL {
        let button = gtk::ToggleButton::with_label(item.label());
        button.set_group(group.as_ref());
        if group.is_none() {
            group = Some(button.clone());
        }
        button.set_active(item == tab);
        let view = Rc::downgrade(&view);
        let stack = stack.downgrade();
        button.connect_clicked(move |button| {
            let (Some(view), Some(stack)) = (view.upgrade(), stack.upgrade()) else {
                return;
            };
            button.set_active(true);
            view.tab.set(item);
            stack.set_visible_child_name(if item == Tab::Meters {
                "meters"
            } else {
                "analysis"
            });
            if view.ui.upgrade().is_some_and(|ui| !ui.demo.get()) {
                prefs::set("analysis_tab", item.label());
            }
        });
        tabs.append(&button);
    }
    stack.set_visible_child_name(if tab == Tab::Meters {
        "meters"
    } else {
        "analysis"
    });
    content.append(&tabs);
    content.append(&stack);

    let weak = Rc::downgrade(&view);
    view.source.connect_selected_notify(move |picker| {
        let Some(view) = weak.upgrade() else { return };
        if !view.reflecting.get() {
            let mut s = view.settings.get();
            s.source = if picker.selected() == 0 {
                Source::Loopback
            } else {
                Source::Mic
            };
            view.settings.set(s);
            save(&s);
        }
    });
    let weak = Rc::downgrade(&view);
    view.undo.connect_toggled(move |check| {
        let Some(view) = weak.upgrade() else { return };
        if !view.reflecting.get() {
            let mut s = view.settings.get();
            s.undo_monitor = check.is_active();
            view.settings.set(s);
            save(&s);
        }
    });
    let weak = Rc::downgrade(&view);
    open.connect_clicked(move |_| {
        let Some(view) = weak.upgrade() else { return };
        let (Some(window), Some(ui)) = (view.window.upgrade(), view.ui.upgrade()) else {
            return;
        };
        let settings = view.settings.get();
        let weak = Rc::downgrade(&view);
        view.panel.open(
            &window,
            view.tab.get(),
            ui.demo.get(),
            settings,
            move |settings| {
                if let Some(view) = weak.upgrade() {
                    view.apply(settings);
                }
            },
            |settings| save(&settings),
        );
    });

    let timer = Rc::new(RefCell::new(None::<glib::SourceId>));
    let tick = view.clone();
    let running = timer.clone();
    analysis.connect_map(move |_| {
        tick.tick();
        let weak = Rc::downgrade(&tick);
        *running.borrow_mut() = Some(glib::timeout_add_local(
            Duration::from_millis(33),
            move || {
                let Some(view) = weak.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                view.tick();
                glib::ControlFlow::Continue
            },
        ));
    });
    analysis.connect_unmap(move |_| {
        if let Some(timer) = timer.borrow_mut().take() {
            timer.remove();
        }
        view.stop();
    });
}
