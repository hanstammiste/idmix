//! Vendor control transport for Audient iD MK3 interfaces.
//!
//! Every request is a vendor-type control transfer addressed to the AudioControl
//! interface. Linux usbfs does not require claiming an interface for vendor requests,
//! so this runs alongside snd-usb-audio without interrupting audio.

use std::time::Duration;

use nusb::MaybeFuture;
use nusb::transfer::{ControlIn, ControlOut, ControlType, Recipient};

pub const AUDIENT_VID: u16 = 0x2708;
/// iD2 MK3. Other MK3 models share the protocol but are untested.
pub const ID2_MK3_PID: u16 = 0x0015;

/// Interface the vendor requests are addressed to (the device has no 0xFF/0xFF interface).
const IFACE: u16 = 0;
const TIMEOUT: Duration = Duration::from_millis(500);

const REQ_PARAM: u8 = 1;
const REQ_PENDING_CHANGE: u8 = 3;
const REQ_METERS: u8 = 4;
/// DSP coefficient upload (filter banks). Not a flash write.
const REQ_DSP_COEFFS: u8 = 7;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("meter count exceeds the control transfer limit")]
    InvalidMeterCount,
    #[error("USB meter response was incomplete")]
    ShortMeterRead,
    #[error("no supported Audient device found")]
    NotFound,
    #[cfg_attr(target_os = "linux", error("cannot open the device (is the udev rule installed?): {0}"))]
    #[cfg_attr(not(target_os = "linux"), error("cannot open the device: {0}"))]
    Open(#[from] nusb::Error),
    #[error("USB transfer failed: {0}")]
    Transfer(#[from] nusb::transfer::TransferError),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Parameter and meter transport shared by USB and the in-memory demo.
pub trait Transport {
    fn get(&self, p: Param, len: u16) -> Result<Vec<u8>>;
    fn set(&self, p: Param, data: &[u8]) -> Result<()>;
    fn upload_coeffs(&self, p: Param, payload: &[u8; 32]) -> Result<()>;
    fn pending_changes(&self, len: u16) -> Result<Vec<u8>>;
    fn meters(&self, group: u16, levels: &mut [u16]) -> Result<()>;
    fn serial(&self) -> Option<&str>;
    fn version(&self) -> u16;
}

/// Address of one device parameter: UAC-style entity (unit), channel and control selector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Param {
    pub unit: u8,
    pub ch: u8,
    pub cs: u8,
}

impl Param {
    pub const fn new(unit: u8, ch: u8, cs: u8) -> Self {
        Self { unit, ch, cs }
    }
    fn value(self) -> u16 {
        u16::from(self.cs) << 8 | u16::from(self.ch)
    }
    fn index(self) -> u16 {
        u16::from(self.unit) << 8 | IFACE
    }
}

pub struct Device {
    dev: nusb::Device,
    pub pid: u16,
    pub serial: Option<String>,
    /// bcdDevice, e.g. 0x0101 = firmware 1.01.
    pub version: u16,
}

impl Device {
    /// Opens the first connected iD2 MK3.
    pub fn open() -> Result<Self> {
        let info = nusb::list_devices()
            .wait()?
            .find(|d| d.vendor_id() == AUDIENT_VID && d.product_id() == ID2_MK3_PID)
            .ok_or(Error::NotFound)?;
        Ok(Self {
            pid: info.product_id(),
            serial: info.serial_number().map(str::to_owned),
            version: info.device_version(),
            dev: info.open().wait()?,
        })
    }

    fn control_in(&self, request: u8, value: u16, index: u16, length: u16) -> Result<Vec<u8>> {
        let req = ControlIn {
            control_type: ControlType::Vendor,
            recipient: Recipient::Interface,
            request,
            value,
            index,
            length,
        };
        Ok(self.dev.control_in(req, TIMEOUT).wait()?)
    }

    /// Reads up to `len` bytes of a parameter value.
    pub fn get(&self, p: Param, len: u16) -> Result<Vec<u8>> {
        self.control_in(REQ_PARAM, p.value(), p.index(), len)
    }

    /// Writes a parameter value.
    pub fn set(&self, p: Param, data: &[u8]) -> Result<()> {
        let req = ControlOut {
            control_type: ControlType::Vendor,
            recipient: Recipient::Interface,
            request: REQ_PARAM,
            value: p.value(),
            index: p.index(),
            data,
        };
        Ok(self.dev.control_out(req, TIMEOUT).wait()?)
    }

    /// Uploads one 32-byte filter coefficient bank (see [`crate::dsp::payload`]).
    pub fn upload_coeffs(&self, p: Param, payload: &[u8; 32]) -> Result<()> {
        let req = ControlOut {
            control_type: ControlType::Vendor,
            recipient: Recipient::Interface,
            request: REQ_DSP_COEFFS,
            value: p.value(),
            index: p.index(),
            data: payload,
        };
        Ok(self.dev.control_out(req, TIMEOUT).wait()?)
    }

    /// Raw list of parameters the device changed since the last call (front-panel knobs etc.).
    pub fn pending_changes(&self, len: u16) -> Result<Vec<u8>> {
        self.control_in(REQ_PENDING_CHANGE, 0, IFACE, len)
    }

    /// Meter levels of one meter group.
    pub fn meters(&self, group: u16, levels: &mut [u16]) -> Result<()> {
        let length = levels.len().checked_mul(2).and_then(|n| u16::try_from(n).ok())
            .ok_or(Error::InvalidMeterCount)?;
        // nusb's control_in owns its byte buffer; decode directly into the caller's storage.
        let raw = self.control_in(REQ_METERS, group, IFACE, length)?;
        if raw.len() != usize::from(length) { return Err(Error::ShortMeterRead); }
        for (level, bytes) in levels.iter_mut().zip(raw.as_chunks::<2>().0) {
            *level = u16::from_le_bytes(*bytes);
        }
        Ok(())
    }
}

impl Transport for Device {
    fn get(&self, p: Param, len: u16) -> Result<Vec<u8>> {
        Device::get(self, p, len)
    }

    fn set(&self, p: Param, data: &[u8]) -> Result<()> {
        Device::set(self, p, data)
    }

    fn upload_coeffs(&self, p: Param, payload: &[u8; 32]) -> Result<()> {
        Device::upload_coeffs(self, p, payload)
    }

    fn pending_changes(&self, len: u16) -> Result<Vec<u8>> {
        Device::pending_changes(self, len)
    }

    fn meters(&self, group: u16, levels: &mut [u16]) -> Result<()> {
        Device::meters(self, group, levels)
    }

    fn serial(&self) -> Option<&str> {
        self.serial.as_deref()
    }

    fn version(&self) -> u16 {
        self.version
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_fields_match_vendor_layout() {
        // wValue = cs<<8 | ch, wIndex = unit<<8 | interface
        let p = Param::new(0x12, 0x03, 0x45);
        assert_eq!(p.value(), 0x4503);
        assert_eq!(p.index(), 0x1200);
    }
}
