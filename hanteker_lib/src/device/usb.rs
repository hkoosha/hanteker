//! The device on the USB. Which USB library this is done with stays in
//! here: nothing of it is in the API of the crate, so that it can be changed
//! for another one without the users of the crate noticing.

use std::fmt;
use std::time::Duration;

use log::{debug, trace};
use rusb::{DeviceHandle, GlobalContext, UsbContext};
use thiserror::Error;

/// What went wrong on the USB.
#[derive(Error, Clone, PartialEq, Eq, Debug)]
pub enum UsbError {
    #[error("no device {vid:04x}:{pid:04x} found")]
    NotFound { vid: u16, pid: u16 },

    #[error("{count} devices {vid:04x}:{pid:04x} found, only one can be used")]
    TooMany { vid: u16, pid: u16, count: usize },

    #[error("timed out")]
    Timeout,

    #[error("the device is gone")]
    Disconnected,

    #[error("input/output error")]
    Io,

    /// Also what macOS answers when another program has the device.
    #[error("access denied: the device is not for this user, or another program has it")]
    Access,

    #[error("the device is busy, another program has it")]
    Busy,

    #[error("{0}")]
    Other(String),
}

impl From<rusb::Error> for UsbError {
    fn from(error: rusb::Error) -> Self {
        match error {
            rusb::Error::Timeout => Self::Timeout,
            rusb::Error::NoDevice => Self::Disconnected,
            rusb::Error::Io => Self::Io,
            rusb::Error::Access => Self::Access,
            rusb::Error::Busy => Self::Busy,
            error => Self::Other(error.to_string()),
        }
    }
}

/// How fast the device is connected.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Speed {
    Low,
    Full,
    High,
    Super,
    SuperPlus,
}

impl fmt::Display for Speed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Low => "Low (1.5 Mbit/s)",
            Self::Full => "Full (12 Mbit/s)",
            Self::High => "High (480 Mbit/s)",
            Self::Super => "Super (5 Gbit/s)",
            Self::SuperPlus => "SuperPlus (10 Gbit/s)",
        })
    }
}

/// Where the device is on the USB and what it calls itself there.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct DeviceInfo {
    pub vendor_id: u16,
    pub product_id: u16,
    pub bus: u8,
    pub address: u8,
    pub speed: Option<Speed>,
    pub manufacturer: Option<String>,
    pub product: Option<String>,
}

impl fmt::Display for DeviceInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let unknown = "unknown";
        write!(
            f,
            "USB Bus={:03} Device={:03} ID={:04X}:{:04X} Speed={}\n\
            manufacturer={}\n\
            product={}",
            self.bus,
            self.address,
            self.vendor_id,
            self.product_id,
            self.speed.map_or(unknown.to_string(), |s| s.to_string()),
            self.manufacturer.as_deref().unwrap_or(unknown),
            self.product.as_deref().unwrap_or(unknown),
        )
    }
}

/// The device opened, with an interface of it claimed from opening until
/// [`UsbDevice::release`] or the drop.
pub(crate) struct UsbDevice {
    handle: DeviceHandle<GlobalContext>,
    timeout: Duration,
    claimed_interface: Option<u8>,
    info: DeviceInfo,
}

impl UsbDevice {
    /// Opens the one device of this vendor and product there is, and
    /// claims an interface of it.
    pub(crate) fn open(timeout: Duration, (vid, pid): (u16, u16)) -> Result<Self, UsbError> {
        let mut found = vec![];
        for device in GlobalContext::default().devices()?.iter() {
            let descriptor = match device.device_descriptor() {
                Ok(descriptor) => descriptor,
                Err(error) => {
                    debug!(
                        "can not read the device descriptor, bus={} address={}: {}",
                        device.bus_number(),
                        device.address(),
                        error
                    );
                    continue;
                }
            };
            if descriptor.vendor_id() == vid && descriptor.product_id() == pid {
                found.push((device, descriptor));
            } else {
                trace!(
                    "skipping device {:04x}:{:04x}",
                    descriptor.vendor_id(),
                    descriptor.product_id()
                );
            }
        }
        let (device, descriptor) = match found.len() {
            0 => return Err(UsbError::NotFound { vid, pid }),
            1 => found.pop().unwrap(),
            count => return Err(UsbError::TooMany { vid, pid, count }),
        };

        let handle = device.open()?;

        // Only for telling the user which device it is: none of it is
        // needed to talk to the device.
        let (manufacturer, product) = match handle.read_languages(timeout) {
            Ok(languages) => match languages.first() {
                Some(&language) => (
                    handle
                        .read_manufacturer_string(language, &descriptor, timeout)
                        .inspect_err(|error| debug!("can not read the manufacturer: {}", error))
                        .ok(),
                    handle
                        .read_product_string(language, &descriptor, timeout)
                        .inspect_err(|error| debug!("can not read the product: {}", error))
                        .ok(),
                ),
                None => (None, None),
            },
            Err(error) => {
                debug!("can not read the languages of the device: {}", error);
                (None, None)
            }
        };
        let speed = match device.speed() {
            rusb::Speed::Low => Some(Speed::Low),
            rusb::Speed::Full => Some(Speed::Full),
            rusb::Speed::High => Some(Speed::High),
            rusb::Speed::Super => Some(Speed::Super),
            rusb::Speed::SuperPlus => Some(Speed::SuperPlus),
            _ => None,
        };
        let info = DeviceInfo {
            vendor_id: vid,
            product_id: pid,
            bus: device.bus_number(),
            address: device.address(),
            speed,
            manufacturer,
            product,
        };

        let config = device.config_descriptor(0)?;
        let mut first_error = None;
        let mut claimed_interface = None;
        for interface in config.interfaces() {
            match handle.claim_interface(interface.number()) {
                Ok(()) => {
                    claimed_interface = Some(interface.number());
                    break;
                }
                Err(error) => {
                    debug!(
                        "can not claim the interface {}: {}",
                        interface.number(),
                        error
                    );
                    first_error.get_or_insert(error);
                }
            }
        }
        if claimed_interface.is_none() {
            return Err(first_error.map_or(UsbError::Other("no interface".to_string()), Into::into));
        }

        Ok(Self {
            handle,
            timeout,
            claimed_interface,
            info,
        })
    }

    pub(crate) fn info(&self) -> &DeviceInfo {
        &self.info
    }

    pub(crate) fn write(&mut self, endpoint: u8, buf: &[u8]) -> Result<usize, UsbError> {
        self.handle
            .write_bulk(endpoint, buf, self.timeout)
            .map_err(|error| self.transfer_error(error))
    }

    pub(crate) fn read(&mut self, endpoint: u8, buf: &mut [u8]) -> Result<usize, UsbError> {
        self.read_timeout(endpoint, buf, self.timeout)
    }

    pub(crate) fn read_timeout(
        &mut self,
        endpoint: u8,
        buf: &mut [u8],
        timeout: Duration,
    ) -> Result<usize, UsbError> {
        self.handle
            .read_bulk(endpoint, buf, timeout)
            .map_err(|error| self.transfer_error(error))
    }

    /// macOS tells of a device unplugged in the middle of a transfer with
    /// an I/O error, not with the error that the device is gone, as Linux
    /// does: it is looked whether it is still there.
    fn transfer_error(&self, error: rusb::Error) -> UsbError {
        if error == rusb::Error::Io && !self.is_present() {
            return UsbError::Disconnected;
        }
        error.into()
    }

    /// Whether the device is still on the bus where it was opened. Taken
    /// for so if that can not be found out.
    fn is_present(&self) -> bool {
        let Ok(devices) = GlobalContext::default().devices() else {
            return true;
        };
        devices.iter().any(|device| {
            device.bus_number() == self.info.bus
                && device.address() == self.info.address
                && device.device_descriptor().is_ok_and(|descriptor| {
                    descriptor.vendor_id() == self.info.vendor_id
                        && descriptor.product_id() == self.info.product_id
                })
        })
    }

    pub(crate) fn reset(&mut self) -> Result<(), UsbError> {
        Ok(self.handle.reset()?)
    }

    pub(crate) fn release(&mut self) -> Result<(), UsbError> {
        if let Some(interface) = self.claimed_interface.take() {
            self.handle.release_interface(interface)?;
        }
        Ok(())
    }
}

impl Drop for UsbDevice {
    fn drop(&mut self) {
        if let Err(error) = self.release() {
            debug!("can not release the device: {}", error);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_info() {
        let info = DeviceInfo {
            vendor_id: 0x0483,
            product_id: 0x2d42,
            bus: 1,
            address: 12,
            speed: Some(Speed::Full),
            manufacturer: Some("Hantek".to_string()),
            product: None,
        };
        assert_eq!(
            info.to_string(),
            "USB Bus=001 Device=012 ID=0483:2D42 Speed=Full (12 Mbit/s)\n\
            manufacturer=Hantek\n\
            product=unknown"
        );
    }
}
