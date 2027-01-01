use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;

use crate::Ui;

pub(crate) fn header(ui: &Rc<Ui>, stack: &adw::ViewStack, switcher: &gtk::Box) -> adw::HeaderBar {
    let header = adw::HeaderBar::new();
    header.add_css_class("band");
    header.set_show_title(false);
    header.pack_start(&gtk::Label::builder().label("idmix").css_classes(["logo"]).build());
    header.pack_start(switcher);
    let status_button = gtk::Button::builder().child(&ui.band_status)
        .tooltip_text("Open device Settings").css_classes(["flat"]).build();
    let st = stack.clone();
    status_button.connect_clicked(move |_| st.set_visible_child_name("settings"));
    header.pack_end(&status_button);
    let smartgain = ui.sg_panel.open.clone();
    let u = ui.clone();
    smartgain.connect_clicked(move |_| u.sg_panel.show_settings());
    header.pack_end(&smartgain);
    let menu_content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6)
        .margin_top(6).margin_bottom(6).margin_start(6).margin_end(6).build();
    let menu = gtk::Popover::builder().child(&menu_content).build();
    for (label, action) in [
        ("Open Mixer Preset…", crate::presets::OPEN),
        ("Save Mixer Preset…", crate::presets::SAVE),
    ] {
        let button = gtk::Button::builder().label(label).action_name(action).build();
        let pop = menu.clone();
        button.connect_clicked(move |_| pop.popdown());
        menu_content.append(&button);
    }
    menu_content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    let about = gtk::Button::with_label("About idmix");
    let pop = menu.clone();
    about.connect_clicked(move |button| {
        let parent = button.root().and_downcast::<gtk::Window>();
        pop.popdown();
        adw::AboutDialog::builder().application_name("idmix")
            .version(env!("CARGO_PKG_VERSION")).developer_name("hanstammiste")
            .license_type(gtk::License::Gpl30)
            .comments("Unofficial control panel for Audient iD2 MK3. Not affiliated with Audient. Other models are untested.")
            .build().present(parent.as_ref());
    });
    menu_content.append(&about);
    let updates = gtk::Button::with_label("Check for Updates…");
    let pop = menu.clone();
    updates.connect_clicked(move |button| {
        pop.popdown();
        crate::updates::check(button.root().and_downcast::<gtk::Window>());
    });
    menu_content.append(&updates);
    let quit = gtk::Button::with_label("Quit");
    quit.set_action_name(Some("app.quit"));
    menu_content.append(&quit);
    header.pack_end(&gtk::MenuButton::builder().icon_name("open-menu-symbolic")
        .tooltip_text("Application menu").popover(&menu).build());
    tab_buttons(stack, switcher, &header, &ui.nav_text);
    header
}

/// Theme-independent symbolic navigation, drawn at the output's native scale.
pub(crate) fn navigation_icon(name: &str) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::builder().content_width(16).content_height(16)
        .halign(gtk::Align::Center).valign(gtk::Align::Center).can_target(false).build();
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
fn tab_buttons(stack: &adw::ViewStack, bar: &gtk::Box, header: &adw::HeaderBar, show_text: &adw::SwitchRow) {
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
        content.append(&nav_label(&name, &title, show_text));
        let b = gtk::ToggleButton::builder().child(&content).tooltip_text(title.as_str()).build();
        b.update_property(&[gtk::accessible::Property::Label(title.as_str())]);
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
    let settings = gtk::ToggleButton::builder().child(&nav_label("settings", "Settings", show_text))
        .tooltip_text("Settings").css_classes(["flat", "settings-button"]).build();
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

fn nav_label(name: &str, title: &str, show_text: &adw::SwitchRow) -> gtk::Box {
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    let icon = navigation_icon(name);
    let text = gtk::Label::new(Some(title));
    show_text.bind_property("active", &icon, "visible").sync_create().invert_boolean().build();
    show_text.bind_property("active", &text, "visible").sync_create().build();
    content.append(&icon);
    content.append(&text);
    content
}

