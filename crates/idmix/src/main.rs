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

mod chrome;
mod console;
mod font;
mod settings;
mod smartgain_ui;
mod ui;
mod widgets;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use idmix_core::controls;
use idmix_core::session::{self, Cmd};

use ui::{Binding, MeterGroup, Ui};
use widgets::slider;

const APP_ID: &str = "io.github.idmix";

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
        serial_reveal: gtk::ToggleButton::builder().child(&chrome::navigation_icon("serial"))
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
    ui::sync_page(&ui);
    stack.add_titled_with_icon(&console::console_page(&ui), Some("console"), "Console", "audio-speakers-symbolic");
    stack.add_titled_with_icon(&signalmap::page(&ui, &stack), Some("map"), "Signal map", "network-workgroup-symbolic");
    stack.add_titled_with_icon(widgets::widen(&settings::settings_page(&ui), 1000), Some("settings"), "Settings", "preferences-system-symbolic");
    let serial_reveal = ui.serial_reveal.clone();
    stack.connect_visible_child_name_notify(move |stack| {
        if stack.visible_child_name().as_deref() != Some("settings") {
            serial_reveal.set_active(false);
        }
    });

    let header = chrome::header(&ui, &stack, &switcher);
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
    // Added, not set: setting css-classes would drop GTK's own window classes (background).
    window.add_css_class("idmix");
    #[cfg(target_os = "macos")]
    chrome::macos_close_shortcut(&window);
    window.present();

    glib::spawn_future_local(async move {
        while let Ok(e) = erx.recv().await {
            ui.apply(e);
        }
    });
}


fn main() -> glib::ExitCode {
    font::register_font();
    // The simulated device runs as its own copy, next to the real app or another demo.
    let flags = if std::env::args().any(|a| a == "--demo") { gtk::gio::ApplicationFlags::NON_UNIQUE } else { gtk::gio::ApplicationFlags::default() };
    let app = adw::Application::builder().application_id(APP_ID).flags(flags).build();
    let quit = gtk::gio::SimpleAction::new("quit", None);
    let weak = app.downgrade();
    quit.connect_activate(move |_, _| {
        if let Some(app) = weak.upgrade() {
            app.quit();
        }
    });
    app.add_action(&quit);
    #[cfg(target_os = "macos")]
    app.set_accels_for_action("app.quit", &["<Meta>q"]);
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

