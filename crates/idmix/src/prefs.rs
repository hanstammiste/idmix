//! App preferences in `~/.config/idmix/prefs` (`key=value` lines).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fs;

use idmix_core::state::config_dir;

/// What to do when the saved settings differ from the iD2's on connect.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SyncPref {
    Ask,
    KeepDevice,
    RestoreSaved,
}

impl SyncPref {
    pub const ALL: [(SyncPref, &'static str, &'static str); 3] = [
        (SyncPref::Ask, "ask", "Ask"),
        (SyncPref::KeepDevice, "device", "Keep iD2 settings"),
        (SyncPref::RestoreSaved, "saved", "Restore saved settings"),
    ];

    fn key(self) -> &'static str {
        Self::ALL.iter().find(|e| e.0 == self).map_or("ask", |e| e.1)
    }
}

thread_local! {
    static DEMO: Cell<bool> = const { Cell::new(false) };
    static DEMO_PREFS: RefCell<HashMap<String, String>> = RefCell::default();
}

pub fn set_demo(demo: bool) {
    if DEMO.replace(demo) != demo {
        DEMO_PREFS.with_borrow_mut(HashMap::clear);
        FADER_WHEEL.set(load_fader_wheel());
        PEAK_AVERAGE.set(load_peak_average());
    }
}

pub(crate) fn get(key: &str) -> Option<String> {
    if DEMO.get() {
        return DEMO_PREFS.with_borrow(|prefs| prefs.get(key).cloned());
    }
    let text = fs::read_to_string(config_dir()?.join("prefs")).ok()?;
    text.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('=')).map(|v| v.trim().to_owned())
}

pub(crate) fn set(key: &str, value: &str) {
    let _ = save(key, value);
}

/// Sets one `key=value` line, keeping the others.
fn save(key: &str, value: &str) -> bool {
    if DEMO.get() {
        DEMO_PREFS.with_borrow_mut(|prefs| prefs.insert(key.to_owned(), value.to_owned()));
        return true;
    }
    let Some(dir) = config_dir() else { return false };
    let path = dir.join("prefs");
    let old = fs::read_to_string(&path).unwrap_or_default();
    let mut text: String = old
        .lines()
        .filter(|l| l.split_once('=').is_none_or(|(k, _)| k != key))
        .map(|l| format!("{l}\n"))
        .collect();
    text += &format!("{key}={value}\n");
    if let Err(e) = fs::create_dir_all(&dir).and_then(|()| fs::write(&path, text)) {
        eprintln!("idmix: saving preferences failed: {e}");
        return false;
    }
    true
}

pub(crate) fn allow_changes() -> Option<bool> {
    if DEMO.get() { return None }
    match get("allow_changes").as_deref() {
        Some("true") => Some(true),
        Some("false") => Some(false),
        _ => None,
    }
}

pub(crate) fn set_allow_changes(allow: bool) -> bool {
    !DEMO.get() && save("allow_changes", if allow { "true" } else { "false" })
}

pub fn sync() -> SyncPref {
    let value = get("sync").unwrap_or_default();
    SyncPref::ALL.iter().find(|e| e.1 == value).map_or(SyncPref::Ask, |e| e.0)
}

pub fn set_sync(p: SyncPref) {
    set("sync", p.key());
}

pub(crate) fn appearance() -> u32 {
    match get("appearance").as_deref() {
        Some("light") => 1,
        Some("dark") => 2,
        _ => 0,
    }
}

pub(crate) fn set_appearance(choice: u32) {
    if let Some(key) = ["system", "light", "dark"].get(choice as usize) {
        set("appearance", key);
        apply_appearance(choice);
    }
}

pub(crate) fn apply_appearance(choice: u32) {
    adw::StyleManager::default().set_color_scheme(match choice {
        1 => adw::ColorScheme::ForceLight,
        2 => adw::ColorScheme::ForceDark,
        _ => adw::ColorScheme::Default,
    });
}

pub(crate) fn nav_text() -> bool {
    get("nav_text").is_some_and(|v| v == "true")
}

pub(crate) fn set_nav_text(text: bool) {
    set("nav_text", if text { "true" } else { "false" });
}

pub(crate) fn show_history() -> bool {
    get("show_history").is_none_or(|v| v != "false")
}

pub(crate) fn set_show_history(show: bool) {
    set("show_history", if show { "true" } else { "false" });
}

fn load_peak_average() -> f64 {
    get("peak_average").and_then(|v| v.parse::<f64>().ok())
        .filter(|v| (0.0..=5.0).contains(v)).unwrap_or(1.0)
}

thread_local! {
    static PEAK_AVERAGE: Cell<f64> = Cell::new(load_peak_average());
}

pub(crate) fn peak_average() -> f64 {
    PEAK_AVERAGE.get()
}

pub(crate) fn set_peak_average(seconds: f64) {
    PEAK_AVERAGE.set(seconds);
    set("peak_average", &format!("{seconds:.1}"));
}

pub fn history_source() -> crate::level_history::Source {
    let saved = get("history_source");
    crate::level_history::Source::ALL.iter()
        .find(|(_, key, _)| Some(*key) == saved.as_deref())
        .map_or(crate::level_history::Source::default(), |(source, _, _)| *source)
}

pub fn set_history_source(source: crate::level_history::Source) {
    if let Some((_, key, _)) = crate::level_history::Source::ALL.iter().find(|(value, _, _)| *value == source) {
        set("history_source", key);
    }
}

/// Seconds the 48V button must be held to switch phantom power on; 0 = a plain click.
pub fn phantom_hold() -> f64 {
    get("phantom_hold").and_then(|v| v.parse::<f64>().ok()).filter(|v| v.is_finite()).map_or(2.0, |v| v.clamp(0.0, 10.0))
}

pub fn set_phantom_hold(secs: f64) {
    set("phantom_hold", &format!("{secs:.1}"));
}

#[derive(Clone, Copy)]
pub struct FaderWheel {
    pub targets: u32,
    pub require_key: bool,
    pub key: u32,
    pub step: u32,
}

fn load_fader_wheel() -> FaderWheel {
    FaderWheel {
        targets: get("wheel_targets").and_then(|v| v.parse().ok()).filter(|v| *v < 4).unwrap_or(0),
        require_key: get("fader_wheel_key_required").is_some_and(|v| v == "true"),
        key: get("fader_wheel_key").and_then(|v| v.parse().ok()).filter(|v| *v < 4).unwrap_or(0),
        step: get("fader_wheel_step").and_then(|v| v.parse().ok()).filter(|v| *v < 3).unwrap_or(1),
    }
}

thread_local! {
    static FADER_WHEEL: Cell<FaderWheel> = Cell::new(load_fader_wheel());
}

pub fn fader_wheel() -> FaderWheel {
    FADER_WHEEL.get()
}

pub fn set_fader_wheel(prefs: FaderWheel) {
    FADER_WHEEL.set(prefs);
    set("wheel_targets", &prefs.targets.to_string());
    set("fader_wheel_key_required", if prefs.require_key { "true" } else { "false" });
    set("fader_wheel_key", &prefs.key.to_string());
    set("fader_wheel_step", &prefs.step.to_string());
}

pub fn fader_jump() -> bool {
    get("fader_jump").is_some_and(|v| v == "true")
}

pub fn set_fader_jump(on: bool) {
    set("fader_jump", if on { "true" } else { "false" });
    apply_fader_jump(on);
}

pub fn apply_fader_jump(on: bool) {
    use gtk::prelude::*;
    if let Some(settings) = gtk::Settings::default() {
        settings.set_property("gtk-primary-button-warps-slider", on);
    }
}

/// Meter zones: yellow and red thresholds (dBFS) and the three colours.
pub fn meter_zones() -> crate::meter::Zones {
    let num = |k: &str, d: f64| get(k).and_then(|v| v.parse::<f64>().ok()).filter(|v| v.is_finite()).unwrap_or(d);
    let colour = |k: &str, d: &str| {
        get(k).and_then(|v| gtk::gdk::RGBA::parse(v.as_str()).ok()).unwrap_or_else(|| gtk::gdk::RGBA::parse(d).expect("valid default colour"))
    };
    let yellow = num("meter_yellow", -18.0);
    let red = num("meter_red", -6.0);
    let (yellow, red) = if (-60.0..=0.0).contains(&yellow) && (yellow..=0.0).contains(&red) {
        (yellow, red)
    } else {
        (-18.0, -6.0)
    };
    crate::meter::Zones {
        yellow,
        red,
        colours: [colour("meter_green", "#2fb344"), colour("meter_yellow_colour", "#f5c400"), colour("meter_red_colour", "#e2231a")],
    }
}

pub fn set_meter_zones(z: &crate::meter::Zones) {
    set("meter_yellow", &format!("{:.1}", z.yellow));
    set("meter_red", &format!("{:.1}", z.red));
    for (k, c) in ["meter_green", "meter_yellow_colour", "meter_red_colour"].iter().zip(z.colours) {
        set(k, &c.to_str());
    }
}

pub fn compressor_mix(input: u8) -> f64 {
    get(&format!("compressor_mix_{input}")).and_then(|v| v.parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v > 0.0 && *v <= 1.0).unwrap_or(1.0)
}

pub fn set_compressor_mix(input: u8, mix: f64) {
    set(&format!("compressor_mix_{input}"), &mix.to_string());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_preferences_stay_in_memory_and_reset_between_sessions() {
        set_demo(true);
        assert_eq!(get("sync"), None);
        set_sync(SyncPref::RestoreSaved);
        assert!(sync() == SyncPref::RestoreSaved);
        set_fader_wheel(FaderWheel { targets: 3, require_key: true, key: 2, step: 0 });
        assert_eq!(fader_wheel().targets, 3);
        set_show_history(false);
        set_peak_average(4.0);
        set_nav_text(true);
        assert!(!show_history());
        assert_eq!(peak_average(), 4.0);
        assert!(nav_text());
        // Reset the isolated store without ever reading the real preferences.
        DEMO.set(false);
        set_demo(true);
        assert_eq!(get("sync"), None);
        assert_eq!(fader_wheel().targets, 0);
        assert!(show_history());
        assert_eq!(peak_average(), 1.0);
        assert!(!nav_text());
        DEMO.set(false);
    }
}
