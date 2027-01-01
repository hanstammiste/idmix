use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use serde::{Deserialize, Serialize};

use super::Tab;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Source {
    #[serde(rename = "Loopback (in 11+12)")]
    Loopback,
    #[serde(rename = "Mic 1+2")]
    Mic,
}

impl Source {
    pub(super) fn first(self) -> usize {
        match self {
            Self::Loopback => 10,
            Self::Mic => 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Channel {
    Left,
    Right,
    Mid,
    Side,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Palette {
    #[serde(rename = "Blue–Red–Yellow–White")]
    Heat,
    Ice,
    Grayscale,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Settings {
    pub(super) source: Source,
    pub(super) release: f64,
    #[serde(rename = "decodeMS")]
    pub(super) decode_ms: bool,
    pub(super) xy_mode: bool,
    pub(super) auto_gain: bool,
    pub(super) agc_rise: f64,
    pub(super) phase_meter: bool,
    pub(super) phase_integration: f64,
    pub(super) channel: Channel,
    pub(super) reassign: bool,
    pub(super) fft_size: usize,
    pub(super) reference: f64,
    pub(super) range: f64,
    pub(super) curve: f64,
    pub(super) palette: Palette,
    pub(super) speed: usize,
    pub(super) low: usize,
    pub(super) high: usize,
    pub(super) grid: bool,
    pub(super) note_cursor: bool,
    pub(super) undo_monitor: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            source: Source::Loopback,
            release: 1.0,
            decode_ms: false,
            xy_mode: false,
            auto_gain: true,
            agc_rise: 5.0,
            phase_meter: true,
            phase_integration: 0.5,
            channel: Channel::Mid,
            reassign: false,
            fft_size: 8192,
            reference: 0.0,
            range: 80.0,
            curve: 1.0,
            palette: Palette::Heat,
            speed: 120,
            low: 20,
            high: 20_000,
            grid: true,
            note_cursor: true,
            undo_monitor: true,
        }
    }
}

type Bounds = (f64, f64);
const RELEASE: Bounds = (0.1, 3.0);
const AGC_RISE: Bounds = (0.1, 10.0);
const PHASE_INTEGRATION: Bounds = (0.1, 2.0);
const REFERENCE: Bounds = (-60.0, 12.0);
const RANGE: Bounds = (20.0, 120.0);
const FFT: &[(&str, usize)] = &[
    ("512 samples", 512),
    ("1024 samples", 1024),
    ("2048 samples", 2048),
    ("4096 samples", 4096),
    ("8192 samples", 8192),
    ("16384 samples", 16384),
];
const CURVE: &[(&str, f64)] = &[("Compress", 0.55), ("Linear", 1.0), ("Expand", 1.75)];
const SPEED: &[(&str, usize)] = &[
    ("Slow (30 columns/s)", 30),
    ("Medium (60 columns/s)", 60),
    ("Fast (120 columns/s)", 120),
    ("Very fast (240 columns/s)", 240),
];
const LOW: &[(&str, usize)] = &[
    ("20 Hz", 20),
    ("50 Hz", 50),
    ("100 Hz", 100),
    ("200 Hz", 200),
    ("500 Hz", 500),
    ("1000 Hz", 1000),
    ("2000 Hz", 2000),
];
const HIGH: &[(&str, usize)] = &[
    ("4000 Hz", 4000),
    ("8000 Hz", 8000),
    ("12000 Hz", 12000),
    ("16000 Hz", 16000),
    ("20000 Hz", 20_000),
    ("40000 Hz", 40_000),
    ("80000 Hz", 80_000),
];

fn index<T: PartialEq>(choices: &[(&str, T)], value: T) -> Option<usize> {
    choices.iter().position(|choice| choice.1 == value)
}

impl Settings {
    pub(super) fn frequencies(self, rate: f64) -> (f64, f64) {
        let upper = (rate / 2.0).min(self.high as f64);
        ((self.low as f64).min(upper / 2.0), upper)
    }

    pub(super) fn validated(self) -> Result<Self, &'static str> {
        for (name, value, (low, high)) in [
            (
                "Release time is outside its supported range.",
                self.release,
                RELEASE,
            ),
            (
                "AGC rise time is outside its supported range.",
                self.agc_rise,
                AGC_RISE,
            ),
            (
                "Phase integration time is outside its supported range.",
                self.phase_integration,
                PHASE_INTEGRATION,
            ),
            (
                "Reference level is outside its supported range.",
                self.reference,
                REFERENCE,
            ),
            (
                "Display range is outside its supported range.",
                self.range,
                RANGE,
            ),
        ] {
            if !(low..=high).contains(&value) {
                return Err(name);
            }
        }
        for (position, error) in [
            (index(FFT, self.fft_size), "Unsupported FFT size."),
            (
                index(CURVE, self.curve),
                "Unsupported compression/expansion curve.",
            ),
            (index(SPEED, self.speed), "Unsupported scroll speed."),
            (index(LOW, self.low), "Unsupported lowest frequency."),
            (index(HIGH, self.high), "Unsupported highest frequency."),
        ] {
            if position.is_none() {
                return Err(error);
            }
        }
        Ok(self)
    }
}

pub(super) struct SettingsPanel {
    demo_saved: Rc<Cell<Option<Settings>>>,
}

impl SettingsPanel {
    pub(super) fn new() -> Self {
        Self {
            demo_saved: Rc::default(),
        }
    }

    pub(super) fn open(
        &self,
        parent: &gtk::Window,
        tab: Tab,
        demo: bool,
        current: Settings,
        change: impl Fn(Settings) + 'static,
        commit: impl Fn(Settings) + 'static,
    ) {
        let title = match tab {
            Tab::Meters => "Meters Settings",
            Tab::Idlyser => "idlyser Settings",
            Tab::Vector => "Vector Scope Settings",
            Tab::Spectroscope => "Spectroscope Settings",
        };
        let window = gtk::Window::builder()
            .title(title)
            .transient_for(parent)
            .modal(true)
            .destroy_with_parent(true)
            .default_width(510)
            .build();
        window.add_css_class("idmix");
        let header = gtk::HeaderBar::builder().show_title_buttons(false).build();
        let cancel = gtk::Button::with_label("Cancel");
        let done = gtk::Button::with_label("Done");
        done.add_css_class("suggested-action");
        header.pack_start(&cancel);
        header.pack_end(&done);
        window.set_titlebar(Some(&header));
        window.set_default_widget(Some(&done));

        let editor = Rc::new(Editor {
            settings: Cell::new(current),
            change: Box::new(change),
        });
        let (controls, refresh) = controls(tab, editor.clone());
        let apply: Rc<dyn Fn(Settings)> = Rc::new({
            let editor = editor.clone();
            move |settings| {
                editor.set(settings);
                for refresh in &refresh {
                    refresh(settings);
                }
            }
        });

        let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
        body.set_width_request(460);
        if matches!(tab, Tab::Idlyser | Tab::Meters) {
            body.append(&controls);
        } else {
            let scroll = gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Never)
                .overlay_scrolling(false)
                .propagate_natural_height(true)
                .min_content_height(330)
                .max_content_height(740)
                .vexpand(true)
                .child(&controls)
                .build();
            body.append(&scroll);
        }
        body.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

        let footer = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .margin_start(16)
            .margin_end(16)
            .margin_top(12)
            .margin_bottom(12)
            .build();
        if demo {
            let note = gtk::Label::builder()
                .xalign(0.0)
                .wrap(true)
                .label("Demo: Load and Save use this session’s memory only, not files.")
                .build();
            footer.append(&note);
        }
        let status = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .selectable(true)
            .visible(false)
            .build();
        footer.append(&status);
        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let load = gtk::Button::with_label(if demo { "Load" } else { "Load…" });
        let save = gtk::Button::with_label(if demo { "Save" } else { "Save…" });
        let defaults = gtk::Button::with_label("Default");
        defaults.set_tooltip_text(Some("Restore all analysis settings to their defaults"));
        actions.append(&load);
        actions.append(&save);
        actions.append(&defaults);
        footer.append(&actions);
        body.append(&footer);
        window.set_child(Some(&body));

        defaults.connect_clicked({
            let (apply, status) = (apply.clone(), status.clone());
            move |_| {
                apply(Settings::default());
                show_status(&status, "Defaults restored.", false);
            }
        });
        if demo {
            let (saved, label) = (self.demo_saved.clone(), status.clone());
            load.connect_clicked(move |_| match saved.get() {
                Some(settings) => {
                    apply(settings);
                    show_status(&label, "Loaded from demo memory.", false);
                }
                None => show_status(&label, "No settings saved in demo memory yet.", false),
            });
            let (saved, editor) = (self.demo_saved.clone(), editor.clone());
            save.connect_clicked(move |_| {
                saved.set(Some(editor.settings.get()));
                show_status(&status, "Saved in demo memory.", false);
            });
        } else {
            let (parent, body) = (window.downgrade(), body.downgrade());
            load.connect_clicked({
                let (parent, body, status, apply) =
                    (parent.clone(), body.clone(), status.clone(), apply.clone());
                move |_| {
                    if let (Some(window), Some(body)) = (parent.upgrade(), body.upgrade()) {
                        file_dialog(window, body, status.clone(), None, apply.clone());
                    }
                }
            });
            let editor = editor.clone();
            save.connect_clicked(move |_| {
                if let (Some(window), Some(body)) = (parent.upgrade(), body.upgrade()) {
                    file_dialog(
                        window,
                        body,
                        status.clone(),
                        Some(editor.settings.get()),
                        apply.clone(),
                    );
                }
            });
        }

        let committed = Rc::new(Cell::new(false));
        done.connect_clicked({
            let (window, editor, committed) =
                (window.downgrade(), editor.clone(), committed.clone());
            move |done| {
                if let Some(window) = window.upgrade() {
                    done.grab_focus();
                    committed.set(true);
                    commit(editor.settings.get());
                    window.close();
                }
            }
        });
        cancel.connect_clicked({
            let window = window.downgrade();
            move |_| {
                if let Some(window) = window.upgrade() {
                    window.close();
                }
            }
        });
        window.connect_close_request(move |window| {
            if !committed.get() {
                gtk::prelude::GtkWindowExt::set_focus(window, None::<&gtk::Widget>);
                editor.set(current);
            }
            glib::Propagation::Proceed
        });
        let keys = gtk::EventControllerKey::new();
        let weak = window.downgrade();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gtk::gdk::Key::Escape {
                if let Some(window) = weak.upgrade() {
                    window.close();
                }
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        window.add_controller(keys);
        window.present();
    }
}

struct Editor {
    settings: Cell<Settings>,
    change: Box<dyn Fn(Settings)>,
}

impl Editor {
    fn set(&self, settings: Settings) {
        if self.settings.replace(settings) != settings {
            (self.change)(settings);
        }
    }

    fn update<T>(&self, field: Field<T>, value: T) {
        let mut settings = self.settings.get();
        *field(&mut settings) = value;
        self.set(settings);
    }
}

type Field<T> = fn(&mut Settings) -> &mut T;
type Refresh = Vec<Box<dyn Fn(Settings)>>;

struct Form {
    group: adw::PreferencesGroup,
    editor: Rc<Editor>,
    refresh: Refresh,
}

impl Form {
    fn toggle(&mut self, title: &str, field: Field<bool>) -> adw::SwitchRow {
        let row = adw::SwitchRow::builder()
            .title(title)
            .active(*field(&mut self.editor.settings.get()))
            .build();
        let editor = self.editor.clone();
        row.connect_active_notify(move |row| editor.update(field, row.is_active()));
        self.group.add(&row);
        self.refresh.push(Box::new({
            let row = row.clone();
            move |mut s| row.set_active(*field(&mut s))
        }));
        row
    }

    fn adjustment(&mut self, (low, high): Bounds, digits: u32, field: Field<f64>) -> gtk::Adjustment {
        let step = 10_f64.powi(-(digits as i32));
        let adjustment = gtk::Adjustment::new(
            *field(&mut self.editor.settings.get()),
            low,
            high,
            step,
            step * 10.0,
            0.0,
        );
        let editor = self.editor.clone();
        adjustment.connect_value_changed(move |adjustment| editor.update(field, adjustment.value()));
        self.refresh.push(Box::new({
            let adjustment = adjustment.clone();
            move |mut s| adjustment.set_value(*field(&mut s))
        }));
        adjustment
    }

    fn number(&mut self, title: &str, bounds: Bounds, digits: u32, field: Field<f64>) {
        let row = adw::SpinRow::builder()
            .title(title)
            .digits(digits)
            .adjustment(&self.adjustment(bounds, digits, field))
            .build();
        self.group.add(&row);
    }

    fn time(&mut self, title: &str, bounds: Bounds, digits: u32, field: Field<f64>) -> adw::ActionRow {
        let adjustment = self.adjustment(bounds, digits, field);
        let scale = gtk::Scale::builder()
            .orientation(gtk::Orientation::Horizontal)
            .adjustment(&adjustment)
            .draw_value(false)
            .round_digits(digits as i32)
            .width_request(112)
            .build();
        scale.update_property(&[gtk::accessible::Property::Label(title)]);

        let digits = digits as usize;
        let format = move |value: f64| format!("{value:.digits$}");
        let entry = gtk::Entry::builder()
            .width_chars(5)
            .max_width_chars(5)
            .xalign(1.0)
            .input_purpose(gtk::InputPurpose::Number)
            .valign(gtk::Align::Center)
            .text(format(adjustment.value()))
            .build();
        entry.update_property(&[
            gtk::accessible::Property::Label(title),
            gtk::accessible::Property::Description("Seconds"),
        ]);
        adjustment.connect_value_changed({
            let entry = entry.downgrade();
            move |adjustment| {
                if let Some(entry) = entry.upgrade() {
                    entry.set_text(&format(adjustment.value()));
                }
            }
        });
        let apply = move |entry: &gtk::Entry| {
            let text = entry.text();
            if text == format(adjustment.value()) {
                return;
            }
            if let Ok(value) = text.trim().replace(',', ".").parse::<f64>()
                && value.is_finite()
            {
                adjustment.set_value(value);
            }
            entry.set_text(&format(adjustment.value()));
        };
        entry.connect_activate(apply.clone());
        let focus = gtk::EventControllerFocus::new();
        focus.connect_leave({
            let entry = entry.downgrade();
            move |_| {
                if let Some(entry) = entry.upgrade() {
                    apply(&entry);
                }
            }
        });
        entry.add_controller(focus);

        let row = adw::ActionRow::builder().title(title).build();
        row.add_suffix(&entry);
        row.add_suffix(&gtk::Label::new(Some("s")));
        row.add_suffix(&scale);
        self.group.add(&row);
        row
    }

    fn choices<T: Copy + PartialEq + 'static>(
        &mut self,
        title: &str,
        choices: &'static [(&str, T)],
        field: Field<T>,
    ) {
        let names: Vec<_> = choices.iter().map(|(name, _)| *name).collect();
        let selected = move |mut settings| {
            index(choices, *field(&mut settings)).map_or(gtk::INVALID_LIST_POSITION, |i| i as u32)
        };
        let row = adw::ComboRow::builder()
            .title(title)
            .model(&gtk::StringList::new(&names))
            .selected(selected(self.editor.settings.get()))
            .build();
        let editor = self.editor.clone();
        row.connect_selected_notify(move |row| {
            if let Some(&(_, value)) = choices.get(row.selected() as usize) {
                editor.update(field, value);
            }
        });
        self.group.add(&row);
        self.refresh.push(Box::new(move |settings| {
            row.set_selected(selected(settings))
        }));
    }
}

fn controls(tab: Tab, editor: Rc<Editor>) -> (gtk::Box, Refresh) {
    let body = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .margin_start(16)
        .margin_end(16)
        .margin_top(16)
        .margin_bottom(16)
        .build();
    let mut form = Form {
        group: adw::PreferencesGroup::new(),
        editor,
        refresh: Vec::new(),
    };
    match tab {
        Tab::Vector => {
            form.time("Release time", RELEASE, 1, |s| &mut s.release);
            form.toggle("Decode M/S", |s| &mut s.decode_ms);
            form.toggle("X/Y mode", |s| &mut s.xy_mode);
            let agc = form.toggle("Enable auto gain", |s| &mut s.auto_gain);
            let rise = form.time("AGC rise time", AGC_RISE, 1, |s| &mut s.agc_rise);
            agc.bind_property("active", &rise, "sensitive")
                .sync_create()
                .build();
            let phase = form.toggle("Show phase meter", |s| &mut s.phase_meter);
            let integration = form.time("Phase integration time", PHASE_INTEGRATION, 2, |s| {
                &mut s.phase_integration
            });
            phase
                .bind_property("active", &integration, "sensitive")
                .sync_create()
                .build();
            body.append(&form.group);
        }
        Tab::Spectroscope => {
            form.choices(
                "Channel",
                &[
                    ("Left", Channel::Left),
                    ("Right", Channel::Right),
                    ("Mid", Channel::Mid),
                    ("Side", Channel::Side),
                ],
                |s| &mut s.channel,
            );
            form.toggle("Frequency reassignment", |s| &mut s.reassign);
            form.choices("FFT size", FFT, |s| &mut s.fft_size);
            form.number("Reference level (dB)", REFERENCE, 0, |s| &mut s.reference);
            form.number("Display range (dB)", RANGE, 0, |s| &mut s.range);
            form.choices("Compress / expand", CURVE, |s| &mut s.curve);
            form.choices(
                "Colour scheme",
                &[
                    ("Blue–Red–Yellow–White", Palette::Heat),
                    ("Ice", Palette::Ice),
                    ("Grayscale", Palette::Grayscale),
                ],
                |s| &mut s.palette,
            );
            form.choices("Scroll speed", SPEED, |s| &mut s.speed);
            form.choices("Lowest frequency", LOW, |s| &mut s.low);
            form.choices("Highest frequency", HIGH, |s| &mut s.high);
            form.toggle("Show frequency grid", |s| &mut s.grid);
            form.toggle("Note cursor (A4 = 440 Hz)", |s| &mut s.note_cursor);
            body.append(&form.group);
        }
        Tab::Meters | Tab::Idlyser => {
            body.append(&gtk::Label::builder().wrap(true).xalign(0.0)
                .label("Peak shows sample peaks. RMS uses AES17 calibration: a full-scale sine reads 0 dBFS.")
                .build());
        }
    }
    (body, form.refresh)
}

fn show_status(label: &gtk::Label, message: &str, error: bool) {
    if error {
        label.add_css_class("error");
    } else {
        label.remove_css_class("error");
    }
    label.set_label(message);
    label.set_visible(true);
}

fn file_dialog(
    window: gtk::Window,
    body: gtk::Box,
    status: gtk::Label,
    save: Option<Settings>,
    apply: Rc<dyn Fn(Settings)>,
) {
    let filter = gtk::FileFilter::new();
    filter.set_name(Some("JSON files"));
    filter.add_pattern("*.json");
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&filter);
    let title = if save.is_some() {
        "Save Analysis Settings"
    } else {
        "Open Analysis Settings"
    };
    let picker = gtk::FileDialog::builder()
        .title(title)
        .modal(true)
        .filters(&filters)
        .default_filter(&filter)
        .initial_name("idmix analysis settings.json")
        .build();
    body.set_sensitive(false);
    status.set_visible(false);
    glib::spawn_future_local(async move {
        let file = if save.is_some() {
            picker.save_future(Some(&window)).await
        } else {
            picker.open_future(Some(&window)).await
        };
        let result = match file {
            Ok(file) => transfer_settings(&file, save).await,
            Err(error)
                if error.matches(gtk::DialogError::Dismissed)
                    || error.matches(gtk::DialogError::Cancelled) =>
            {
                body.set_sensitive(true);
                return;
            }
            Err(error) => Err(error.to_string()),
        };
        body.set_sensitive(true);
        if window.is_visible() {
            match result {
                Ok(Some(settings)) => {
                    apply(settings);
                    show_status(&status, "Settings loaded.", false);
                }
                Ok(None) => show_status(&status, "Settings saved.", false),
                Err(error) => {
                    let action = if save.is_some() { "save" } else { "load" };
                    show_status(
                        &status,
                        &format!("Could not {action} analysis settings: {error}"),
                        true,
                    );
                }
            }
        }
    });
}

async fn transfer_settings(
    file: &gio::File,
    save: Option<Settings>,
) -> Result<Option<Settings>, String> {
    if let Some(settings) = save {
        let data = serde_json::to_vec_pretty(&settings).map_err(|error| error.to_string())?;
        file.replace_contents_future(data, None, false, gio::FileCreateFlags::NONE)
            .await
            .map_err(|(_, error)| error.to_string())?;
        Ok(None)
    } else {
        let (data, _) = file
            .load_contents_future()
            .await
            .map_err(|error| error.to_string())?;
        decode(&data).map(Some)
    }
}

fn decode(data: &[u8]) -> Result<Settings, String> {
    serde_json::from_slice::<Settings>(data)
        .map_err(|error| error.to_string())?
        .validated()
        .map_err(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn default_settings_match_swift_codable() {
        let swift = json!({
            "source": "Loopback (in 11+12)", "release": 1.0, "decodeMS": false,
            "xyMode": false, "autoGain": true, "agcRise": 5.0, "phaseMeter": true,
            "phaseIntegration": 0.5, "channel": "Mid", "reassign": false, "fftSize": 8192,
            "reference": 0.0, "range": 80.0, "curve": 1.0, "palette": "Blue–Red–Yellow–White",
            "speed": 120, "low": 20, "high": 20_000, "grid": true, "noteCursor": true, "undoMonitor": true,
        });
        assert_eq!(serde_json::to_value(Settings::default()).unwrap(), swift);
        assert_eq!(
            decode(&serde_json::to_vec(&swift).unwrap()).unwrap(),
            Settings::default()
        );
    }

    #[test]
    fn rejects_malformed_and_unsupported_imports() {
        assert!(decode(b"{").is_err());
        let mut json = serde_json::to_value(Settings::default()).unwrap();
        json["fftSize"] = json!(999);
        assert_eq!(
            decode(&serde_json::to_vec(&json).unwrap()).unwrap_err(),
            "Unsupported FFT size."
        );
        json["fftSize"] = json!(8192);
        json["source"] = json!("loopback");
        assert!(decode(&serde_json::to_vec(&json).unwrap()).is_err());
    }
}
