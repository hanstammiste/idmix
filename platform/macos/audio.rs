//! macOS side of the settings the audio stack owns: clock source and sample rate (CoreAudio).
//! `platform/linux/audio.rs` offers the same two functions.

use std::ffi::{CStr, c_char, c_void};
use std::ptr::{from_mut, from_ref, null};
use std::sync::{Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

const SYSTEM_OBJECT: u32 = 1;
const DEVICES: Property = Property::global(*b"dev#");
const MODEL_UID: Property = Property::global(*b"muid");
const NOMINAL_RATE: Property = Property::global(*b"nsrt");
const AVAILABLE_RATES: Property = Property::global(*b"nsr#");
const CLOCK_SOURCE: Property = Property::global(*b"csrc");
const CLOCK_SOURCES: Property = Property::global(*b"csc#");
const CLOCK_SOURCE_NAME: Property = Property::global(*b"lcsn");

pub(crate) fn set_clock_source(source: i32) -> Result<(), String> {
    with_hal("Changing the clock source", move |device, deadline| {
        let (label, name): (&str, &[u8]) = match source {
            0 => ("internal", b"Audient Internal Clock"),
            1 => ("optical", b"Audient Optical1 Clock"),
            _ => return Err(format!("Unknown iD2 clock source: {source}")),
        };
        for id in clock_sources(device)? {
            if clock_source_name(device, id, |value| value.to_bytes() == name)? {
                return CLOCK_SOURCE.set(device, &id, deadline);
            }
        }
        Err(format!("CoreAudio does not expose the iD2's {label} clock source"))
    })
}

pub(crate) fn set_sample_rate(rate: i32) -> Result<(), String> {
    with_hal("Changing the sample rate", move |device, deadline| {
        let hz = f64::from(rate);
        // HAL returns one AudioValueRange per supported interval.
        let rates = unsafe { AVAILABLE_RATES.list::<RateRange>(device) }?;
        if !rates.iter().any(|r| r.min <= hz && hz <= r.max) {
            return Err(format!("The iD2 does not support {rate} Hz in its current configuration"));
        }
        NOMINAL_RATE.set(device, &hz, deadline)
    })
}

fn with_hal(
    action: &str,
    change: impl FnOnce(u32, Instant) -> Result<(), String> + Send + 'static,
) -> Result<(), String> {
    static HAL: Mutex<()> = Mutex::new(());
    let deadline = Instant::now() + Duration::from_secs(3);
    let (tx, rx) = mpsc::channel();
    // A stalled HAL call must not keep the device worker alive or let later requests pile up.
    let result = thread::Builder::new()
        .spawn(move || {
            let result = match HAL.try_lock() {
                Ok(_guard) => find_device().and_then(|device| change(device, deadline)),
                Err(_) => Err("A previous CoreAudio request is still in progress".into()),
            };
            let _ = tx.send(result);
        })
        .map_err(|e| format!("Could not start the CoreAudio request: {e}"))
        .and_then(|_| match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(result) => result,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                Err("CoreAudio did not respond in time; check the device setting before retrying".into())
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => Err("The CoreAudio request stopped unexpectedly".into()),
        });
    result.map_err(|e| format!("{action} failed: {e}"))
}

fn find_device() -> Result<u32, String> {
    let ids = unsafe { DEVICES.list::<u32>(SYSTEM_OBJECT) }?;
    let mut matching = ids.into_iter().filter(|&id| {
        let mut string: CFString = null();
        // Model UID describes the USB model without recording the device UID or serial.
        unsafe { MODEL_UID.read_one(id, &mut string) }.is_ok()
            && cf_string(string, |s| s.to_bytes() == b"iD2:2708:0015").unwrap_or(false)
    });
    let device = matching.next().ok_or("CoreAudio could not find the Audient iD2 MK3")?;
    if matching.next().is_some() {
        return Err("CoreAudio found more than one Audient iD2 MK3; no device was changed".into());
    }
    Ok(device)
}

fn clock_sources(device: u32) -> Result<Vec<u32>, String> {
    if !unsafe { AudioObjectHasProperty(device, &CLOCK_SOURCE) != 0
        && AudioObjectHasProperty(device, &CLOCK_SOURCES) != 0 }
    {
        return Err("CoreAudio does not expose clock sources for the Audient iD2".into());
    }
    unsafe { CLOCK_SOURCES.list(device) }
}

fn clock_source_name<T>(device: u32, mut id: u32, f: impl FnOnce(&CStr) -> T) -> Result<T, String> {
    let mut string: CFString = null();
    let mut translation = ValueTranslation {
        input: from_mut(&mut id).cast(),
        input_size: size_of::<u32>() as u32,
        output: from_mut(&mut string).cast(),
        output_size: size_of::<CFString>() as u32,
    };
    unsafe { CLOCK_SOURCE_NAME.read_one(device, &mut translation) }?;
    cf_string(string, f).ok_or_else(|| format!("CoreAudio did not provide a name for clock source {id}"))
}

type CFString = *const c_void;

fn cf_string<T>(string: CFString, f: impl FnOnce(&CStr) -> T) -> Option<T> {
    if string.is_null() {
        return None;
    }
    let mut buffer = [0; 128];
    // The HAL transfers ownership of these CFStrings even if UTF-8 conversion fails.
    let ok = unsafe {
        let ok = CFStringGetCString(string, buffer.as_mut_ptr().cast(), buffer.len() as isize, 0x0800_0100);
        CFRelease(string);
        ok != 0
    };
    if !ok {
        return None;
    }
    CStr::from_bytes_until_nul(&buffer).ok().map(f)
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct RateRange {
    min: f64,
    max: f64,
}

#[repr(C)]
struct ValueTranslation {
    input: *mut c_void,
    input_size: u32,
    output: *mut c_void,
    output_size: u32,
}

#[repr(C)]
struct Property {
    selector: u32,
    scope: u32,
    element: u32,
}

impl Property {
    const fn global(selector: [u8; 4]) -> Self {
        Self { selector: u32::from_be_bytes(selector), scope: u32::from_be_bytes(*b"glob"), element: 0 }
    }

    // The caller supplies the SDK type of this property's value.
    unsafe fn read_one<T>(&self, device: u32, value: &mut T) -> Result<(), String> {
        if unsafe { self.read(device, std::slice::from_mut(value)) }? == 1 {
            Ok(())
        } else {
            Err("CoreAudio returned an empty property".into())
        }
    }

    unsafe fn list<T: Clone + Default>(&self, device: u32) -> Result<Vec<T>, String> {
        let mut bytes = 0;
        hal_status(unsafe { AudioObjectGetPropertyDataSize(device, self, 0, null(), &mut bytes) })?;
        let mut items = vec![T::default(); bytes as usize / size_of::<T>()];
        if !items.is_empty() {
            let count = unsafe { self.read(device, &mut items) }?;
            items.truncate(count);
        }
        Ok(items)
    }

    unsafe fn read<T>(&self, device: u32, values: &mut [T]) -> Result<usize, String> {
        let capacity = size_of_val(values);
        let mut bytes = capacity as u32;
        hal_status(unsafe {
            AudioObjectGetPropertyData(device, self, 0, null(), &mut bytes, values.as_mut_ptr().cast())
        })?;
        let bytes = bytes as usize;
        if bytes > capacity || !bytes.is_multiple_of(size_of::<T>()) {
            return Err("CoreAudio returned an unexpected property size".into());
        }
        Ok(bytes / size_of::<T>())
    }

    fn set<T>(&self, device: u32, value: &T, deadline: Instant) -> Result<(), String> {
        let mut settable = 0;
        hal_status(unsafe { AudioObjectIsPropertySettable(device, self, &mut settable) })?;
        if settable == 0 {
            return Err("CoreAudio reports that this iD2 setting is read-only".into());
        }
        if Instant::now() >= deadline {
            return Err("CoreAudio took too long to prepare the request; no change was submitted".into());
        }
        // HAL applies these changes asynchronously; the device worker re-reads the setting.
        hal_status(unsafe {
            AudioObjectSetPropertyData(device, self, 0, null(), size_of::<T>() as u32, from_ref(value).cast())
        })
    }
}

fn hal_status(status: i32) -> Result<(), String> {
    let code = status.to_be_bytes();
    let reason = match &code {
        [0, 0, 0, 0] => return Ok(()),
        b"!dev" | b"!obj" => "the audio device is no longer available",
        b"!hog" => "another process or the driver prevents this change",
        b"nope" | b"unop" => "the driver rejected this operation",
        b"who?" => "the driver does not expose this setting",
        b"!dat" => "the driver does not support this format",
        b"nrdy" => "the driver is not ready",
        _ => return Err(format!("CoreAudio reported an error (OSStatus {status})")),
    };
    Err(format!("CoreAudio: {reason}"))
}

#[link(name = "CoreAudio", kind = "framework")]
unsafe extern "C" {
    fn AudioObjectHasProperty(device: u32, property: *const Property) -> u8;
    fn AudioObjectIsPropertySettable(device: u32, property: *const Property, settable: *mut u8) -> i32;
    fn AudioObjectGetPropertyDataSize(
        device: u32, property: *const Property, qualifier_size: u32, qualifier: *const c_void,
        size: *mut u32,
    ) -> i32;
    fn AudioObjectGetPropertyData(
        device: u32, property: *const Property, qualifier_size: u32, qualifier: *const c_void,
        size: *mut u32, data: *mut c_void,
    ) -> i32;
    fn AudioObjectSetPropertyData(
        device: u32, property: *const Property, qualifier_size: u32, qualifier: *const c_void,
        size: u32, data: *const c_void,
    ) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringGetCString(string: CFString, buffer: *mut c_char, size: isize, encoding: u32) -> u8;
    fn CFRelease(object: *const c_void);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires a connected Audient iD2 MK3; read-only"]
    fn audient_hal_properties() {
        let device = find_device().unwrap();
        let mut rate = 0.0;
        unsafe { NOMINAL_RATE.read_one(device, &mut rate) }.unwrap();
        let rates = unsafe { AVAILABLE_RATES.list::<RateRange>(device) }.unwrap();
        println!("Audient iD2 nominal rate: {rate} Hz");
        for range in &rates {
            println!("Available rate range: {}–{} Hz", range.min, range.max);
        }
        assert!(rates.iter().any(|r| r.min <= rate && rate <= r.max));

        let current = unsafe { CLOCK_SOURCE.list::<u32>(device) }.unwrap();
        println!("Current clock source IDs: {current:?}");
        let mut names = Vec::new();
        for id in clock_sources(device).unwrap() {
            let name = clock_source_name(device, id, |s| s.to_string_lossy().into_owned()).unwrap();
            println!("Available clock source: {id} = {name}");
            names.push(name);
        }
        assert!(names.iter().any(|name| name == "Audient Internal Clock"));
        assert!(names.iter().any(|name| name == "Audient Optical1 Clock"));
    }
}
