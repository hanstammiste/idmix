//! Full-window Smartgain progress and results: countdown, measuring, then per-input results
//! with Keep / Undo / Retry. Shown for runs started in idmix or with the iD2's SMART button.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::glib;

pub struct Panel {
    pub root: gtk::Box,
    title: gtk::Label,
    big: gtk::Label,
    detail: gtk::Label,
    running: gtk::Box,
    results: gtk::Box,
    pub stop: gtk::Button,
    pub keep: gtk::Button,
    pub undo: gtk::Button,
    pub retry_failed: gtk::Button,
    pub retry_all: gtk::Button,
    timer: RefCell<Option<glib::SourceId>>,
}

impl Panel {
    pub fn new() -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 18);
        // Opaque, so the controls underneath can't be touched mid-run.
        root.add_css_class("background");
        root.set_valign(gtk::Align::Fill);
        root.set_halign(gtk::Align::Fill);
        let inner = gtk::Box::new(gtk::Orientation::Vertical, 18);
        inner.set_valign(gtk::Align::Center);
        inner.set_vexpand(true);
        inner.set_margin_start(24);
        inner.set_margin_end(24);
        let title = gtk::Label::new(Some("Smartgain"));
        title.add_css_class("title-1");
        let big = gtk::Label::new(None);
        let attrs = gtk::pango::AttrList::new();
        attrs.insert(gtk::pango::AttrFloat::new_scale(3.0));
        attrs.insert(gtk::pango::AttrInt::new_weight(gtk::pango::Weight::Bold));
        big.set_attributes(Some(&attrs));
        let detail = gtk::Label::new(None);
        detail.set_wrap(true);
        detail.set_justify(gtk::Justification::Center);
        let button = |label: &str, class: Option<&str>| {
            let b = gtk::Button::with_label(label);
            if let Some(c) = class {
                b.add_css_class(c);
            }
            b.add_css_class("pill");
            b
        };
        let stop = button("Stop", None);
        let running = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        running.set_halign(gtk::Align::Center);
        running.append(&stop);
        let keep = button("Keep new gains", Some("suggested-action"));
        let undo = button("Undo", None);
        let retry_failed = button("Retry failed", None);
        let retry_all = button("Retry all", None);
        let results = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        results.set_halign(gtk::Align::Center);
        for b in [&keep, &undo, &retry_failed, &retry_all] {
            results.append(b);
        }
        for w in [title.upcast_ref::<gtk::Widget>(), big.upcast_ref(), detail.upcast_ref(), running.upcast_ref(), results.upcast_ref()] {
            inner.append(w);
        }
        root.append(&inner);
        root.set_visible(false);
        Self { root, title, big, detail, running, results, stop, keep, undo, retry_failed, retry_all, timer: RefCell::default() }
    }

    fn stop_timer(&self) {
        if let Some(id) = self.timer.borrow_mut().take() {
            id.remove();
        }
    }

    /// A run started: count down, then show the measuring time left (both from the iD2's settings).
    pub fn run(&self, countdown_ms: i32, duration_ms: i32) {
        self.stop_timer();
        self.title.set_label("Smartgain");
        self.running.set_visible(true);
        self.results.set_visible(false);
        self.big.set_visible(true);
        self.root.set_visible(true);
        let (c, d) = (f64::from(countdown_ms.max(0)) / 1000.0, f64::from(duration_ms.max(0)) / 1000.0);
        let start = Instant::now();
        let (big, detail) = (self.big.clone(), self.detail.clone());
        let tick = move || {
            let e = start.elapsed().as_secs_f64();
            if e < c {
                big.set_label(&format!("{:.0}", (c - e).ceil()));
                detail.set_label("Get ready: perform at your loudest when the countdown ends.");
            } else if e < c + d {
                big.set_label("Perform now");
                detail.set_label(&format!("Measuring… {:.0} s left. Don't touch the gain.", (c + d - e).ceil()));
            } else {
                big.set_label("…");
                detail.set_label("Finishing…");
            }
            glib::ControlFlow::Continue
        };
        tick();
        *self.timer.borrow_mut() = Some(glib::timeout_add_local(Duration::from_millis(100), tick));
    }

    /// The run ended: `lines` lists each input's result.
    pub fn results(&self, head: &str, lines: &str, any_failed: bool) {
        self.stop_timer();
        self.title.set_label(head);
        self.big.set_visible(false);
        self.detail.set_label(lines);
        self.running.set_visible(false);
        self.results.set_visible(true);
        self.retry_failed.set_sensitive(any_failed);
        self.root.set_visible(true);
    }

    pub fn hide(&self) {
        self.stop_timer();
        self.root.set_visible(false);
    }
}
