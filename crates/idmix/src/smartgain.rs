//! SmartGain overlay for setup, progress, and results (including hardware-initiated runs).

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::glib;
use idmix_core::controls::MIC_INPUTS;

pub(crate) type Selection = [bool; MIC_INPUTS as usize];

pub fn result_summary(selected: Selection, results: [i32; MIC_INPUTS as usize]) -> String {
    let assigned = selected.iter().filter(|&&on| on).count();
    let successful = selected.iter().zip(results).filter(|(on, result)| **on && *result == 1).count();
    format!("Assigned: {assigned} · Successful: {successful} · Unsuccessful: {} · Unassigned: {}",
        assigned - successful, selected.len() - assigned)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum Phase {
    #[default]
    Setup,
    Starting,
    Running,
    Stopping,
    Results,
}

impl Phase {
    pub(crate) fn busy(self) -> bool {
        matches!(self, Self::Starting | Self::Running | Self::Stopping)
    }

    pub(crate) fn acknowledge(self, measuring: bool) -> Self {
        match (self, measuring) {
            (Self::Setup | Self::Starting | Self::Results, true) => Self::Running,
            (Self::Running, false) => Self::Results,
            (Self::Stopping, false) => Self::Setup,
            _ => self,
        }
    }
}

pub struct Panel {
    pub root: gtk::Box,
    pub settings: gtk::Box,
    pub(crate) open: gtk::Button,
    pub(crate) armed: [adw::SwitchRow; MIC_INPUTS as usize],
    pub(crate) start: gtk::Button,
    pub(crate) select_all: gtk::Button,
    pub(crate) clear_all: gtk::Button,
    pub(crate) undo_setup: gtk::Button,
    pub(crate) can_undo: Cell<bool>,
    pub(crate) hardware_armed: Cell<Selection>,
    pub(crate) task: RefCell<Option<glib::SourceId>>,
    phase: Cell<Phase>,
    editable: Cell<bool>,
    ready: Cell<bool>,
    started_at: Cell<Option<Instant>>,
    close: gtk::Button,
    title: gtk::Label,
    big: gtk::Label,
    detail: gtk::Label,
    notice: gtk::Label,
    summary: gtk::Label,
    progress: gtk::ProgressBar,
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
        root.add_css_class("smartgain-scrim");
        root.set_focusable(true);
        let inner = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(18)
            .valign(gtk::Align::Center).margin_top(24).margin_bottom(24).css_classes(["smartgain-card"]).build();
        let card = adw::Clamp::builder().maximum_size(760).tightening_threshold(760)
            .margin_start(24).margin_end(24).vexpand(true).child(&inner).build();
        let close = gtk::Button::builder().icon_name("window-close-symbolic")
            .tooltip_text("Close SmartGain").halign(gtk::Align::End).build();
        close.update_property(&[gtk::accessible::Property::Label("Close SmartGain")]);
        let settings = gtk::Box::builder().orientation(gtk::Orientation::Vertical)
            .vexpand(true).visible(false).build();
        settings.bind_property("visible", &inner, "valign")
            .transform_to(|_, visible: bool| Some(if visible { gtk::Align::Fill } else { gtk::Align::Center }))
            .sync_create().build();
        let title = gtk::Label::builder().label("SmartGain").css_classes(["title-1"]).build();
        let big = gtk::Label::new(None);
        let attrs = gtk::pango::AttrList::new();
        attrs.insert(gtk::pango::AttrFloat::new_scale(3.0));
        attrs.insert(gtk::pango::AttrInt::new_weight(gtk::pango::Weight::Bold));
        big.set_attributes(Some(&attrs));
        let caption = || gtk::Label::builder().wrap(true).justify(gtk::Justification::Center).build();
        let detail = caption();
        let notice = caption();
        let summary = gtk::Label::builder().xalign(0.0).build();
        let progress = gtk::ProgressBar::new();
        progress.update_property(&[gtk::accessible::Property::Label("SmartGain time remaining")]);
        let button = |label, suggested| {
            let b = gtk::Button::with_label(label);
            b.add_css_class("pill");
            if suggested { b.add_css_class("suggested-action"); }
            b
        };
        let open = gtk::Button::with_label("SmartGain");
        open.set_sensitive(false);
        let stop = button("Stop", false);
        let running = gtk::Box::builder().spacing(12).halign(gtk::Align::Center).build();
        running.append(&stop);
        let keep = button("Keep new gains", true);
        let undo = button("Undo", false);
        let retry_failed = button("Retry Failed", false);
        let retry_all = button("Retry All", false);
        let results = gtk::Box::builder().spacing(12).halign(gtk::Align::Center).build();
        for b in [&undo, &retry_failed, &retry_all, &keep] { results.append(b); }
        for w in [close.upcast_ref::<gtk::Widget>(), settings.upcast_ref(), title.upcast_ref(), big.upcast_ref(),
            detail.upcast_ref(), progress.upcast_ref(), notice.upcast_ref(), running.upcast_ref(), results.upcast_ref()]
        {
            inner.append(w);
        }
        root.append(&card);
        let weak = root.downgrade();
        close.connect_clicked(move |_| {
            if let Some(root) = weak.upgrade() { root.set_visible(false); }
        });
        let click = gtk::GestureClick::new();
        let (weak, card, dismiss) = (root.downgrade(), inner.downgrade(), close.downgrade());
        click.connect_released(move |_, _, x, y| {
            if let (Some(root), Some(card), Some(dismiss)) = (weak.upgrade(), card.upgrade(), dismiss.upgrade())
                && dismiss.is_visible()
                && let Some(bounds) = card.compute_bounds(&root)
                && !bounds.contains_point(&gtk::graphene::Point::new(x as f32, y as f32))
            {
                dismiss.emit_clicked();
            }
        });
        root.add_controller(click);
        let keys = gtk::EventControllerKey::new();
        let (dismiss, cancel) = (close.downgrade(), stop.downgrade());
        keys.connect_key_pressed(move |_, key, _, _| {
            if key != gtk::gdk::Key::Escape { return glib::Propagation::Proceed; }
            if let Some(b) = dismiss.upgrade().filter(|b| b.is_visible()) { b.emit_clicked(); }
            else if let Some(b) = cancel.upgrade().filter(|b| b.is_sensitive()) { b.emit_clicked(); }
            glib::Propagation::Stop
        });
        root.add_controller(keys);
        root.set_visible(false);
        Self {
            root, settings, open, close, title, big, detail, notice, summary, progress, running, results,
            armed: std::array::from_fn(|_| adw::SwitchRow::builder().title("Include in measurement").build()),
            start: button("Start", true), select_all: button("Select All", false), clear_all: button("Clear All", false),
            undo_setup: button("Undo Last Run", false), stop, keep, undo, retry_failed, retry_all,
            can_undo: Cell::default(), hardware_armed: Cell::default(), phase: Cell::default(),
            editable: Cell::default(), ready: Cell::default(), started_at: Cell::default(),
            timer: RefCell::default(), task: RefCell::default(),
        }
    }

    pub(crate) fn phase(&self) -> Phase { self.phase.get() }
    pub(crate) fn editable(&self) -> bool { self.editable.get() }
    pub(crate) fn ready(&self) -> bool { self.ready.get() }

    pub(crate) fn set_ready(&self, ready: bool, editable: bool) {
        self.open.set_sensitive(ready);
        self.ready.set(ready);
        self.editable.set(editable);
        self.update_selection();
    }

    pub(crate) fn selected(&self) -> Selection { self.armed.each_ref().map(|row| row.is_active()) }

    pub(crate) fn update_selection(&self) {
        let count = self.armed.iter().filter(|row| row.is_active()).count();
        self.summary.set_label(&format!("Assigned: {count} · Unassigned: {}", self.armed.len() - count));
        let editable = self.editable();
        self.start.set_sensitive(editable && count > 0);
        self.select_all.set_sensitive(editable && count < self.armed.len());
        self.clear_all.set_sensitive(editable && count > 0);
        self.undo_setup.set_visible(self.can_undo.get());
        self.undo_setup.set_sensitive(editable);
        for row in &self.armed { row.set_sensitive(editable); }
    }

    pub(crate) fn summary(&self) -> &gtk::Label { &self.summary }

    pub fn show_settings(&self) {
        if self.ready() && !self.phase().busy() {
            self.show_setup(if self.editable() { "" } else { "Device writes are disabled." });
        }
    }

    pub(crate) fn show_setup(&self, message: &str) {
        self.present(Phase::Setup, "SmartGain", "", false);
        self.update_selection();
        self.message(message);
    }

    fn present(&self, phase: Phase, title: &str, detail: &str, clock: bool) {
        if let Some(id) = self.timer.borrow_mut().take() { id.remove(); }
        self.phase.set(phase);
        self.title.set_label(title);
        self.detail.set_label(detail);
        self.notice.set_visible(false);
        self.close.set_visible(!phase.busy());
        self.settings.set_visible(phase == Phase::Setup);
        self.title.set_visible(phase != Phase::Setup);
        self.detail.set_visible(phase != Phase::Setup);
        self.big.set_visible(clock);
        self.progress.set_visible(false);
        self.running.set_visible(phase.busy());
        self.stop.set_sensitive(self.editable() && phase != Phase::Stopping);
        self.results.set_visible(phase == Phase::Results);
        self.root.set_visible(true);
        self.root.grab_focus();
    }

    pub(crate) fn message(&self, text: &str) {
        self.notice.set_label(text);
        self.notice.set_visible(!text.is_empty());
    }

    pub(crate) fn pending(&self, phase: Phase) {
        self.present(phase, "SmartGain", if phase == Phase::Starting { "Arming inputs…" } else { "Stopping…" }, false);
    }

    pub fn run(&self, countdown_ms: i32, duration_ms: i32) {
        self.started_at.set(Some(Instant::now()));
        self.resume(countdown_ms, duration_ms);
    }

    pub(crate) fn resume(&self, countdown_ms: i32, duration_ms: i32) {
        self.present(Phase::Running, "SmartGain", "", true);
        self.progress.set_visible(true);
        let (countdown, duration) = (f64::from(countdown_ms.max(0)) / 1000.0, f64::from(duration_ms.max(0)) / 1000.0);
        let start = self.started_at.get().unwrap_or_else(Instant::now);
        let (title, big, detail, progress) = (self.title.clone(), self.big.clone(), self.detail.clone(), self.progress.clone());
        let tick = move || {
            let elapsed = start.elapsed().as_secs_f64();
            let (label, total, end, instruction) = if elapsed < countdown {
                ("Get ready", countdown, countdown, "Perform at your loudest when the countdown ends.")
            } else if elapsed < countdown + duration {
                ("Measuring", duration, countdown + duration, "Perform at your loudest.")
            } else {
                ("Reading results…", 1.0, elapsed, "")
            };
            if title.label() != label { title.set_label(label); }
            if detail.label() != instruction { detail.set_label(instruction); }
            let remaining = end - elapsed;
            let number = format!("{:.0} s", remaining.ceil());
            if big.label() != number { big.set_label(&number); }
            progress.set_fraction(remaining / total);
            glib::ControlFlow::Continue
        };
        tick();
        *self.timer.borrow_mut() = Some(glib::timeout_add_local(Duration::from_millis(100), tick));
    }

    pub fn results(&self, head: &str, lines: &str, any_failed: bool, any_assigned: bool) {
        self.present(Phase::Results, head, lines, false);
        self.undo.set_sensitive(self.editable());
        self.retry_failed.set_sensitive(self.editable() && any_failed);
        self.retry_all.set_sensitive(self.editable() && any_assigned);
    }

    pub(crate) fn cancel_task(&self) {
        if let Some(id) = self.task.borrow_mut().take() { id.remove(); }
    }

    pub fn hide(&self) {
        self.cancel_task();
        if let Some(id) = self.timer.borrow_mut().take() { id.remove(); }
        self.started_at.set(None);
        self.phase.set(Phase::Setup);
        self.root.set_visible(false);
    }
}

#[cfg(test)]
mod tests {
    use super::Phase;

    #[test]
    fn stopped_run_does_not_open_a_results_report() {
        assert_eq!(Phase::Starting.acknowledge(false), Phase::Starting);
        assert_eq!(Phase::Starting.acknowledge(true), Phase::Running);
        assert_eq!(Phase::Stopping.acknowledge(true), Phase::Stopping);
        assert_eq!(Phase::Stopping.acknowledge(false), Phase::Setup);
        assert_eq!(Phase::Running.acknowledge(false), Phase::Results);
    }

    #[test]
    fn summary_ignores_results_for_unassigned_inputs() {
        assert_eq!(super::result_summary([true, false], [2, 1]),
            "Assigned: 1 · Successful: 0 · Unsuccessful: 1 · Unassigned: 1");
        assert_eq!(super::result_summary([true, true], [1, 1]),
            "Assigned: 2 · Successful: 2 · Unsuccessful: 0 · Unassigned: 0");
    }
}
