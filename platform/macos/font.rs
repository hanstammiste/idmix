use std::ffi::c_void;
use std::path::Path;
use std::ptr::{null, null_mut};

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFURLCreateFromFileSystemRepresentation(
        allocator: *const c_void, bytes: *const u8, len: isize, is_directory: bool,
    ) -> *const c_void;
    fn CFRelease(value: *const c_void);
}

#[link(name = "CoreText", kind = "framework")]
unsafe extern "C" {
    fn CTFontManagerRegisterFontsForURL(url: *const c_void, scope: u32, error: *mut *const c_void) -> bool;
}

pub(super) fn register_font(path: &Path) -> bool {
    const PROCESS_SCOPE: u32 = 1;
    let bytes = path.as_os_str().as_encoded_bytes();
    // Pango's Core Text font map enumerates available fonts, which includes process-scoped URL registrations.
    // SAFETY: bytes is a live filesystem path; release the created URL after the synchronous registration.
    unsafe {
        let url = CFURLCreateFromFileSystemRepresentation(null(), bytes.as_ptr(), bytes.len() as isize, false);
        if url.is_null() {
            return false;
        }
        let registered = CTFontManagerRegisterFontsForURL(url, PROCESS_SCOPE, null_mut());
        CFRelease(url);
        registered
    }
}
