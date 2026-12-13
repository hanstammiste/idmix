/// idmix's typeface, Onest (SIL OFL 1.1, `fonts/OFL.txt`), shipped inside the binary.
const FONT: &[u8] = include_bytes!("../fonts/Onest-wght.ttf");

#[link(name = "fontconfig")]
unsafe extern "C" {
    fn FcConfigAppFontAddFile(config: *mut std::ffi::c_void, file: *const std::ffi::c_char) -> std::ffi::c_int;
}

/// Makes Onest available to this process only: fontconfig needs a file, so the embedded font is
/// written to the cache directory once. Must run before GTK starts. Without it idmix falls back
/// to the next family in the stylesheet.
pub(crate) fn register_font() {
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
    let Ok(c) = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()) else { return };
    // SAFETY: a null config means the current default; the path is a valid C string for the call.
    if unsafe { FcConfigAppFontAddFile(std::ptr::null_mut(), c.as_ptr()) } == 0 {
        eprintln!("idmix: fontconfig didn't accept {}", path.display());
    }
}
