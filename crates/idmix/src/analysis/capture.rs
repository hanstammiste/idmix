#[cfg(target_os = "linux")]
mod linux {
    use std::{
        ffi::{CStr, c_char, c_int, c_void},
        ptr::{self, NonNull},
        slice,
    };

    unsafe extern "C" {
        fn idmix_capture_open(first: u32, rate: u32, error: *mut c_char, size: usize) -> *mut c_void;
        fn idmix_capture_poll(capture: *mut c_void, error: *mut c_char, size: usize) -> c_int;
        fn idmix_capture_peek(
            capture: *const c_void,
            left: *mut *const f32,
            right: *mut *const f32,
            missed: *mut u64,
            unknown: *mut bool,
        ) -> usize;
        fn idmix_capture_release(capture: *mut c_void);
        fn idmix_capture_close(capture: *mut c_void);
    }

    pub(in super::super) struct Capture(NonNull<c_void>);

    impl Capture {
        pub(in super::super) fn open(first: usize, rate: u32) -> Result<Self, String> {
            let first = u32::try_from(first).map_err(|_| "Invalid iD2 input pair".to_owned())?;
            let mut error = [0; 256];
            // The native capture owns the PipeWire loop on this worker thread.
            let raw = unsafe { idmix_capture_open(first, rate, error.as_mut_ptr(), error.len()) };
            NonNull::new(raw).map(Self).ok_or_else(|| message(&error))
        }

        pub(in super::super) fn poll(
            &mut self,
            mut consume: impl FnMut(&[f32], &[f32], u64, bool),
        ) -> Result<(), String> {
            let mut error = [0; 256];
            let raw = self.0.as_ptr();
            let count = unsafe { idmix_capture_poll(raw, error.as_mut_ptr(), error.len()) };
            if count < 0 {
                return Err(message(&error));
            }
            for _ in 0..count {
                let (mut left, mut right) = (ptr::null(), ptr::null());
                let (mut missed, mut unknown) = (0, false);
                // The data loop cannot overwrite this block until release.
                unsafe {
                    let len =
                        idmix_capture_peek(raw, &mut left, &mut right, &mut missed, &mut unknown);
                    consume(
                        slice::from_raw_parts(left, len),
                        slice::from_raw_parts(right, len),
                        missed,
                        unknown,
                    );
                    idmix_capture_release(raw);
                }
            }
            Ok(())
        }
    }

    impl Drop for Capture {
        fn drop(&mut self) {
            unsafe { idmix_capture_close(self.0.as_ptr()) }
        }
    }

    fn message(error: &[c_char]) -> String {
        // Both native entry points NUL-terminate the error buffer on failure.
        unsafe { CStr::from_ptr(error.as_ptr()) }
            .to_string_lossy()
            .into_owned()
    }
}

#[cfg(target_os = "linux")]
pub(super) use linux::Capture;

#[cfg(not(target_os = "linux"))]
pub(super) struct Capture;

#[cfg(not(target_os = "linux"))]
impl Capture {
    pub(super) fn open(_: usize, _: u32) -> Result<Self, String> {
        Err("Live analysis on GTK requires Linux and PipeWire".into())
    }

    pub(super) fn poll(&mut self, _: impl FnMut(&[f32], &[f32], u64, bool)) -> Result<(), String> {
        Err("Live analysis on GTK requires Linux and PipeWire".into())
    }
}
