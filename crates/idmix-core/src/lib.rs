//! Device access for Audient iD MK3 interfaces.

pub mod analysis;
pub mod controls;
pub mod demo;
pub mod dsp;
pub mod eq;
pub mod mixer;
// Everything OS-specific lives in `platform/<os>/`; the folder of the other OS can be deleted.
#[cfg_attr(target_os = "macos", path = "../../../platform/macos/audio.rs")]
#[cfg_attr(not(target_os = "macos"), path = "../../../platform/linux/audio.rs")]
mod platform;
pub mod session;
pub mod state;
pub mod usb;
