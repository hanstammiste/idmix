use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc::{self, TryRecvError};
use std::time::Duration;

use adw::prelude::*;
use gtk::{gio, glib};
use idmix_core::session::{self, Cmd, Event, PresetAction, PresetEvent};
use idmix_core::state::PresetHost;

use crate::Ui;

pub(crate) const OPEN: &str = "win.open-preset";
pub(crate) const SAVE: &str = "win.save-preset";

pub(crate) struct State {
    open: gio::SimpleAction,
    save: gio::SimpleAction,
    ready: Cell<bool>,
    writable: Cell<bool>,
    busy: Cell<bool>,
    connection: Cell<u64>,
    dialog: RefCell<Option<adw::AlertDialog>>,
}

impl State {
    pub(crate) fn install(window: &adw::ApplicationWindow, ui: &Rc<Ui>) -> Rc<Self> {
        let state = Rc::new(Self {
            open: gio::SimpleAction::new("open-preset", None),
            save: gio::SimpleAction::new("save-preset", None),
            ready: Cell::default(),
            writable: Cell::default(),
            busy: Cell::default(),
            connection: Cell::default(),
            dialog: RefCell::default(),
        });
        state.update_actions();
        for (opening, action) in [(true, &state.open), (false, &state.save)] {
            window.add_action(action);
            let (state, ui, window) = (Rc::downgrade(&state), Rc::downgrade(ui), window.downgrade());
            action.connect_activate(move |action, _| {
                let (Some(state), Some(ui), Some(window)) = (state.upgrade(), ui.upgrade(), window.upgrade()) else { return };
                if !action.is_enabled() { return; }
                let connection = state.connection.get();
                state.busy.set(true);
                state.update_actions();
                // Let queued device updates (including disconnects) run before adopting a reply.
                glib::MainContext::default().spawn_local_with_priority(glib::Priority::DEFAULT_IDLE, async move {
                    let result = if opening {
                        state.open(&ui, &window, connection).await
                    } else {
                        state.save(&ui, &window, connection).await
                    };
                    if state.connection.get() == connection {
                        state.busy.set(false);
                        state.update_actions();
                        if let Err(message) = result { toast(&ui, &message); }
                    }
                });
            });
        }
        state
    }

    pub(crate) fn observe(&self, event: &Event) {
        match event {
            Event::Connected { demo, .. } => self.reset(*demo || session::writes_enabled()),
            Event::Disconnected(_) => self.reset(false),
            Event::Ready | Event::Synced(_) => {
                self.ready.set(true);
                self.update_actions();
            }
            _ => {}
        }
    }

    fn reset(&self, writable: bool) {
        self.connection.set(self.connection.get() + 1);
        self.ready.set(false);
        self.writable.set(writable);
        self.busy.set(false);
        self.update_actions();
        let dialog = self.dialog.borrow_mut().take();
        if let Some(dialog) = dialog { dialog.force_close(); }
    }

    fn update_actions(&self) {
        let available = self.ready.get() && !self.busy.get();
        self.open.set_enabled(available && self.writable.get());
        self.save.set_enabled(available);
    }

    async fn request(&self, ui: &Ui, connection: u64, action: PresetAction) -> Result<Option<PresetEvent>, String> {
        if self.connection.get() != connection { return Ok(None); }
        let (reply, result) = mpsc::channel();
        let stopped = "The iD2 session stopped.";
        ui.tx.send(Cmd::Preset { action, reply }).map_err(|_| stopped.to_owned())?;
        while self.connection.get() == connection {
            match result.try_recv() {
                Ok(result) => return result.map(Some),
                Err(TryRecvError::Disconnected) => return Err(stopped.into()),
                Err(TryRecvError::Empty) => glib::timeout_future(Duration::from_millis(10)).await,
            }
        }
        Ok(None)
    }

    async fn choose(&self, dialog: &adw::AlertDialog, window: &adw::ApplicationWindow, connection: u64) -> bool {
        if self.connection.get() != connection { return false; }
        self.dialog.replace(Some(dialog.clone()));
        let response = dialog.clone().choose_future(Some(window)).await;
        if self.connection.get() != connection { return false; }
        self.dialog.take();
        response == "confirm"
    }

    async fn save(&self, ui: &Ui, window: &adw::ApplicationWindow, connection: u64) -> Result<(), String> {
        let dialog = prompt("Save Mixer Preset", None, "Save");
        let entry = gtk::Entry::builder().placeholder_text("Preset name").activates_default(true).build();
        entry.update_property(&[gtk::accessible::Property::Label("Preset name")]);
        dialog.set_extra_child(Some(&entry));
        dialog.set_focus(Some(&entry));
        dialog.set_response_enabled("confirm", false);
        let weak = dialog.downgrade();
        entry.connect_changed(move |entry| {
            if let Some(dialog) = weak.upgrade() {
                dialog.set_response_enabled("confirm", !entry.text().trim().is_empty());
            }
        });
        if !self.choose(&dialog, window, connection).await { return Ok(()); }
        let name = entry.text().trim().to_owned();
        for overwrite in [false, true] {
            let host = PresetHost { mixer: ui.mixer.preset_text(), eq: ui.eq.preset_text() };
            let action = PresetAction::Save { name: name.clone(), host, overwrite };
            match self.request(ui, connection, action).await? {
                Some(PresetEvent::Saved) => {
                    toast(ui, &format!("Saved preset “{name}”."));
                    break;
                }
                Some(PresetEvent::OverwriteRequired) => {
                    let message = format!("A mixer preset named “{name}” already exists.");
                    let dialog = prompt("Replace mixer preset?", Some(&message), "Replace");
                    dialog.set_response_appearance("confirm", adw::ResponseAppearance::Destructive);
                    dialog.set_default_response(Some("cancel"));
                    if !self.choose(&dialog, window, connection).await { break; }
                }
                _ => break,
            }
        }
        Ok(())
    }

    async fn open(&self, ui: &Ui, window: &adw::ApplicationWindow, connection: u64) -> Result<(), String> {
        let Some(PresetEvent::Listed(names)) = self.request(ui, connection, PresetAction::List).await? else { return Ok(()) };
        if names.is_empty() {
            let dialog = adw::AlertDialog::new(Some("Open Mixer Preset"), Some("There are no saved mixer presets."));
            dialog.add_response("close", "Close");
            dialog.set_close_response("close");
            dialog.set_default_response(Some("close"));
            self.choose(&dialog, window, connection).await;
            return Ok(());
        }

        let dialog = prompt("Open Mixer Preset", None, "Open");
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::Single).css_classes(["boxed-list"]).build();
        list.update_property(&[gtk::accessible::Property::Label("Saved mixer presets")]);
        for name in &names {
            let label = gtk::Label::builder().label(name).xalign(0.0).wrap(true)
                .wrap_mode(gtk::pango::WrapMode::WordChar)
                .margin_top(8).margin_bottom(8).margin_start(12).margin_end(12).build();
            list.append(&label);
        }
        let scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never)
            .min_content_height(100).max_content_height(220).propagate_natural_height(true).child(&list).build();
        dialog.set_extra_child(Some(&scroll));
        dialog.set_response_enabled("confirm", false);
        let weak = dialog.downgrade();
        list.connect_row_selected(move |_, row| {
            if let Some(dialog) = weak.upgrade() { dialog.set_response_enabled("confirm", row.is_some()); }
        });
        if !self.choose(&dialog, window, connection).await { return Ok(()); }
        let Some(row) = list.selected_row() else { return Ok(()) };
        let name = &names[row.index() as usize];
        let action = PresetAction::Apply { name: name.clone() };
        if let Some(PresetEvent::Applied { host, applied, remaining }) = self.request(ui, connection, action).await? {
            ui.adopt_preset(&host);
            let mut message = format!("Opened “{name}” · {applied} settings applied.");
            if remaining > 0 {
                message.push_str(&format!(" The iD2 did not accept {remaining} preset settings."));
            }
            toast(ui, &message);
        }
        Ok(())
    }
}

fn prompt(heading: &str, body: Option<&str>, confirm: &str) -> adw::AlertDialog {
    let dialog = adw::AlertDialog::new(Some(heading), body);
    dialog.add_response("cancel", "Cancel");
    dialog.add_response("confirm", confirm);
    dialog.set_close_response("cancel");
    dialog.set_default_response(Some("confirm"));
    dialog.set_response_appearance("confirm", adw::ResponseAppearance::Suggested);
    dialog
}

fn toast(ui: &Ui, message: &str) {
    let toast = adw::Toast::new(message);
    toast.set_use_markup(false);
    ui.toasts.add_toast(toast);
}
