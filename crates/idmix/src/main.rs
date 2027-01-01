//! idmix: control panel for Audient iD MK3 interfaces.

mod analysis;
mod dynamics;
mod eq;
mod hpf;
mod knob;
mod level_history;
mod meter;
mod mixer;
mod prefs;
mod presets;
mod signalmap;
mod smartgain;
mod strip_controls;
mod taper;
mod wheel;

mod chrome;
mod console;
#[cfg(target_os = "linux")]
mod font;
mod settings;
mod smartgain_ui;
mod ui;
mod updates;
mod widgets;

use std::cell::{Cell, RefCell};
use std::os::unix::process::CommandExt;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use idmix_core::controls;
use idmix_core::session::{self, Cmd};

use ui::{Binding, MeterGroup, Ui};
use widgets::slider;

const APP_ID: &str = "io.github.idmix";

fn build(app: &adw::Application, demo: bool, writes_forced: bool) -> adw::ApplicationWindow {
    prefs::set_demo(demo);
    prefs::apply_appearance(prefs::appearance());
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
        demo: Cell::new(demo),
        save_session: Cell::new(true),
        banner: adw::Banner::new("Read-only · To edit the iD2, turn on Allow changes in Settings."),
        write_access: settings::write_access(demo, writes_forced),
        nav_text: settings::nav_text_row(),
        peak_readout: settings::PeakReadout::new(),
        hardware_settings: RefCell::default(),
        serial: adw::ActionRow::builder().use_markup(false).title("Serial number").subtitle("Hidden").build(),
        serial_reveal: gtk::ToggleButton::builder().child(&chrome::navigation_icon("serial"))
            .tooltip_text("Show serial number").valign(gtk::Align::Center).build(),
        firmware: adw::ActionRow::builder().use_markup(false).title("Firmware").build(),
    });
    let weak = Rc::downgrade(&ui);
    mixer.on_link_changed(move |pair, on, user_edit| {
        if let Some(ui) = weak.upgrade()
            && ui.shown_at.get().is_some()
        {
            if user_edit {
                ui.link_processing(pair, on);
            } else {
                ui.reflect_link(pair, on);
            }
        }
    });
    ui::sync_page(&ui);
    stack.add_titled_with_icon(&console::console_page(&ui), Some("console"), "Console", "audio-speakers-symbolic");
    stack.add_titled_with_icon(&signalmap::page(&ui, &stack), Some("map"), "Signal map", "network-workgroup-symbolic");
    stack.add_titled_with_icon(widgets::widen(&settings::settings_page(&ui), 1000), Some("settings"), "Settings", "preferences-system-symbolic");
    let weak = Rc::downgrade(&ui);
    stack.connect_visible_child_name_notify(move |stack| {
        let Some(ui) = weak.upgrade() else { return };
        let settings = stack.visible_child_name().as_deref() == Some("settings");
        if !settings {
            ui.serial_reveal.set_active(false);
        }
        if ui.shown_at.get().is_none() && ui.root.visible_child_name().as_deref() != Some("sync") {
            ui.root.set_visible_child_name(if settings { "main" } else { "status" });
        }
    });

    let header = chrome::header(&ui, &stack, &switcher);
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    ui.banner.set_revealed(!demo && !session::writes_enabled());
    ui.banner.set_button_label(Some("Settings"));
    let pages = stack.clone();
    let content = root.clone();
    ui.banner.connect_button_clicked(move |_| {
        if content.visible_child_name().as_deref() != Some("sync") {
            pages.set_visible_child_name("settings");
            content.set_visible_child_name("main");
        }
    });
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
    smartgain_ui::wire_smartgain_panel(&ui);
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
    let weak = Rc::downgrade(&mixer);
    window.connect_is_active_notify(move |window| {
        if !window.is_active() && let Some(mixer) = weak.upgrade() {
            mixer.cancel_audition();
        }
    });
    let presets = presets::State::install(&window, &ui);
    window.set_size_request(900, 640);
    // Added, not set: setting css-classes would drop GTK's own window classes (background).
    window.add_css_class("idmix");
    window.present();

    glib::spawn_future_local(async move {
        while let Ok(e) = erx.recv().await {
            presets.observe(&e);
            ui.apply(e);
        }
    });
    window
}


fn welcome(app: &adw::Application, reopen: Rc<Cell<bool>>) {
    let window = adw::ApplicationWindow::builder().application(app).title("idmix")
        .default_width(500).default_height(300)
        .content(&adw::StatusPage::builder().title("idmix").icon_name("audio-card-symbolic").build())
        .build();
    window.present();
    let app = app.clone();
    glib::spawn_future_local(async move {
        let dialog = settings::write_confirmation(true);
        let allow = dialog.choose_future(Some(&window)).await == "allow";
        let error = if !prefs::set_allow_changes(allow) {
            Some("Could not save your choice. idmix remains read-only.")
        } else if allow {
            reopen.set(true);
            app.quit();
            return;
        } else {
            None
        };
        let main = build(&app, false, false);
        window.close();
        if let Some(text) = error {
            settings::write_error(&main, text);
        }
    });
}

fn main() -> glib::ExitCode {
    let demo = std::env::args_os().any(|a| a == "--demo");
    let writes_forced = !demo && session::writes_enabled();
    let write_pref = if demo || writes_forced { None } else { prefs::allow_changes() };
    if write_pref == Some(true) {
        // SAFETY: this is before GTK or any other library that starts threads is initialized.
        unsafe { std::env::set_var("IDMIX_ENABLE_WRITES", "1") };
    }
    let first_launch = !demo && !writes_forced && write_pref.is_none();
    #[cfg(target_os = "linux")]
    font::register_font();
    // The simulated device runs as its own copy, next to the real app or another demo.
    let flags = if demo { gtk::gio::ApplicationFlags::NON_UNIQUE } else { gtk::gio::ApplicationFlags::default() };
    let app = adw::Application::builder().application_id(APP_ID).flags(flags).build();
    app.set_accels_for_action(presets::OPEN, &["<Primary>o"]);
    app.set_accels_for_action(presets::SAVE, &["<Primary>s"]);
    let quit = gtk::gio::SimpleAction::new("quit", None);
    let weak = app.downgrade();
    quit.connect_activate(move |_, _| {
        if let Some(app) = weak.upgrade() {
            app.quit();
        }
    });
    app.add_action(&quit);
    let reopen = Rc::new(Cell::new(false));
    let after_welcome = reopen.clone();
    app.connect_activate(move |app| {
        if let Some(window) = app.active_window() {
            window.present();
        } else if first_launch {
            welcome(app, after_welcome.clone());
        } else {
            build(app, demo, writes_forced);
        }
    });
    // `--demo` is ours; GApplication would reject it as unknown.
    let args: Vec<String> = std::env::args().filter(|a| a != "--demo").collect();
    let exit = app.run_with_args(&args);
    if reopen.get() {
        // After releasing the GApplication name, replace the process. The new main sets the
        // environment before GTK creates threads, and no read-only device session ever starts.
        let error = match std::env::current_exe() {
            Ok(path) => std::process::Command::new(path).args(std::env::args_os().skip(1)).exec(),
            Err(error) => error,
        };
        eprintln!("idmix: could not reopen automatically: {error}. Reopen to allow changes.");
        return glib::ExitCode::FAILURE;
    }
    exit
}

