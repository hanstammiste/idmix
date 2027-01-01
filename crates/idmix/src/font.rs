/// idmix's typeface, Onest (SIL OFL 1.1, `fonts/OFL.txt`), shipped inside the binary.
const FONT: &[u8] = include_bytes!("../fonts/Onest-wght.ttf");

#[cfg(target_os = "macos")]
#[path = "../../../platform/macos/font.rs"]
mod macos;

#[cfg(not(target_os = "macos"))]
#[link(name = "fontconfig")]
unsafe extern "C" {
    fn FcConfigAppFontAddFile(config: *mut std::ffi::c_void, file: *const std::ffi::c_char) -> std::ffi::c_int;
}

/// Register the cached copy of the bundled font before GTK creates its font map.
pub(crate) fn register_font() {
    #[cfg(target_os = "macos")]
    let dir = std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join("Library/Caches/idmix"));
    #[cfg(not(target_os = "macos"))]
    let dir = std::env::var_os("XDG_CACHE_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".cache")))
        .map(|c| c.join("idmix"));
    let Some(dir) = dir else { return };
    let path = dir.join("Onest-wght.ttf");
    let stale = std::fs::metadata(&path).map(|m| m.len()).ok() != Some(FONT.len() as u64);
    if stale && let Err(e) = std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&path, FONT)) {
        eprintln!("idmix: couldn't install the font: {e}");
        return;
    }
    #[cfg(target_os = "macos")]
    if !macos::register_font(&path) {
        eprintln!("idmix: Core Text didn't accept {}", path.display());
    }
    #[cfg(not(target_os = "macos"))]
    register_with_fontconfig(&path);
}

#[cfg(not(target_os = "macos"))]
fn register_with_fontconfig(path: &std::path::Path) {
    let Ok(c) = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()) else { return };
    // SAFETY: a null config means the current default; the path is a valid C string for the call.
    if unsafe { FcConfigAppFontAddFile(std::ptr::null_mut(), c.as_ptr()) } == 0 {
        eprintln!("idmix: fontconfig didn't accept {}", path.display());
    }
}
