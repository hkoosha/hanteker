//! The device on the USB. Which USB library this is done with stays in
//! here: nothing of it is in the API of the crate, so that it can be changed
//! for another one without the users of the crate noticing.

use std::fmt;
use std::time::{Duration, Instant};

use log::{debug, trace};
use nusb::transfer::{Buffer, Bulk, Completion, In, Out, TransferError};
use nusb::{Device, DeviceId, Endpoint, ErrorKind, Interface, MaybeFuture};
use thiserror::Error;

/// How long after a failed transfer the device may still be in the list of
/// the system although it is unplugged: macOS has it there for a while.
const GONE_WAIT: Duration = Duration::from_millis(250);

/// How long a device that was reset is waited for to be there again.
#[cfg(not(windows))]
const RESET_COMEBACK: Duration = Duration::from_secs(3);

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

    #[error("access denied, the device is not for this user")]
    Access,

    #[error("the device is busy, another program has it")]
    Busy,

    #[error("{0}")]
    Other(String),
}

impl From<nusb::Error> for UsbError {
    fn from(error: nusb::Error) -> Self {
        match error.kind() {
            ErrorKind::Disconnected => Self::Disconnected,
            ErrorKind::Busy => Self::Busy,
            ErrorKind::PermissionDenied => Self::Access,
            _ => Self::Other(error.to_string()),
        }
    }
}

impl From<TransferError> for UsbError {
    fn from(error: TransferError) -> Self {
        match error {
            // Transfers are only cancelled here when they take too long.
            TransferError::Cancelled => Self::Timeout,
            TransferError::Disconnected => Self::Disconnected,
            TransferError::Fault | TransferError::Unknown(_) => Self::Io,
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
    /// What the system calls the bus: a number on Linux, not so everywhere.
    pub bus: String,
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
            "USB Bus={} Device={:03} ID={:04X}:{:04X} Speed={}\n\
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

/// The device opened, with an interface claimed.
struct Claimed {
    // Dropped in this order: the endpoints hold the interface.
    ep_out: Endpoint<Bulk, Out>,
    ep_in: Endpoint<Bulk, In>,
    interface: Interface,
    #[cfg_attr(windows, allow(dead_code))]
    device: Device,
    id: DeviceId,
}

/// The device opened, with an interface of it claimed from opening until
/// [`UsbDevice::release`] or the drop.
pub(crate) struct UsbDevice {
    claimed: Option<Claimed>,
    timeout: Duration,
    #[cfg_attr(windows, allow(dead_code))]
    ids: (u16, u16),
    #[cfg_attr(windows, allow(dead_code))]
    endpoints: (u8, u8),
    info: DeviceInfo,
}

impl UsbDevice {
    /// Opens the one device of this vendor and product there is, claims an
    /// interface of it, and takes the bulk endpoints `endpoints`, out and
    /// in, to talk to it.
    pub(crate) fn open(
        timeout: Duration,
        ids: (u16, u16),
        endpoints: (u8, u8),
    ) -> Result<Self, UsbError> {
        let (claimed, info) = Self::claim(ids, endpoints, None)?;
        Ok(Self {
            claimed: Some(claimed),
            timeout,
            ids,
            endpoints,
            info,
        })
    }

    /// Finds the device, not the one known to the system as `not` if that
    /// is given, opens and claims it.
    fn claim(
        (vid, pid): (u16, u16),
        (out, r#in): (u8, u8),
        not: Option<DeviceId>,
    ) -> Result<(Claimed, DeviceInfo), UsbError> {
        let mut found: Vec<_> = nusb::list_devices()
            .wait()?
            .filter(|device| {
                let ours = device.vendor_id() == vid
                    && device.product_id() == pid
                    && Some(device.id()) != not;
                if !ours {
                    trace!(
                        "skipping device {:04x}:{:04x}",
                        device.vendor_id(),
                        device.product_id()
                    );
                }
                ours
            })
            .collect();
        let found = match found.len() {
            0 => return Err(UsbError::NotFound { vid, pid }),
            1 => found.pop().unwrap(),
            count => return Err(UsbError::TooMany { vid, pid, count }),
        };

        // What the system has read of the device when it came: nothing is
        // asked of the device for it.
        let info = DeviceInfo {
            vendor_id: vid,
            product_id: pid,
            bus: found.bus_id().to_string(),
            address: found.device_address(),
            speed: found.speed().and_then(|speed| match speed {
                nusb::Speed::Low => Some(Speed::Low),
                nusb::Speed::Full => Some(Speed::Full),
                nusb::Speed::High => Some(Speed::High),
                nusb::Speed::Super => Some(Speed::Super),
                nusb::Speed::SuperPlus => Some(Speed::SuperPlus),
                _ => None,
            }),
            manufacturer: found.manufacturer_string().map(str::to_string),
            product: found.product_string().map(str::to_string),
        };

        let device = found.open().wait()?;
        // macOS chooses a configuration only for a device some driver of its
        // own takes, and none takes this one: until one is set it has no
        // interface to claim. The device has one configuration.
        if device.active_configuration().is_err()
            && let Some(value) = device
                .configurations()
                .next()
                .map(|c| c.configuration_value())
        {
            device.set_configuration(value).wait()?;
        }
        let numbers: Vec<u8> = device
            .active_configuration()
            .map_err(|error| UsbError::Other(error.to_string()))?
            .interfaces()
            .map(|it| it.interface_number())
            .collect();
        let mut first_error = None;
        let mut interface = None;
        for number in numbers {
            match device.detach_and_claim_interface(number).wait() {
                Ok(claimed) => {
                    interface = Some(claimed);
                    break;
                }
                Err(error) => {
                    debug!("can not claim the interface {}: {}", number, error);
                    first_error.get_or_insert(error);
                }
            }
        }
        let Some(interface) = interface else {
            return Err(first_error.map_or(UsbError::Other("no interface".to_string()), Into::into));
        };
        let ep_out = interface.endpoint::<Bulk, Out>(out)?;
        let ep_in = interface.endpoint::<Bulk, In>(r#in)?;

        Ok((
            Claimed {
                ep_out,
                ep_in,
                interface,
                device,
                id: found.id(),
            },
            info,
        ))
    }

    pub(crate) fn info(&self) -> &DeviceInfo {
        &self.info
    }

    fn claimed(&mut self) -> Result<&mut Claimed, UsbError> {
        self.claimed
            .as_mut()
            .ok_or_else(|| UsbError::Other("the device is not open".to_string()))
    }

    pub(crate) fn write(&mut self, buf: &[u8]) -> Result<usize, UsbError> {
        let timeout = self.timeout;
        let completion = self
            .claimed()?
            .ep_out
            .transfer_blocking(Buffer::from(buf), timeout);
        self.finish(completion)
            .map(|completion| completion.actual_len)
    }

    pub(crate) fn read(&mut self, buf: &mut [u8]) -> Result<usize, UsbError> {
        self.read_timeout(buf, self.timeout)
    }

    pub(crate) fn read_timeout(
        &mut self,
        buf: &mut [u8],
        timeout: Duration,
    ) -> Result<usize, UsbError> {
        let ep_in = &mut self.claimed()?.ep_in;
        // In whole packets only: a packet does not come in part.
        let asked = buf.len().next_multiple_of(ep_in.max_packet_size());
        let completion = ep_in.transfer_blocking(Buffer::new(asked), timeout);
        let completion = self.finish(completion)?;
        let data = &completion.buffer[..completion.actual_len];
        let Some(buf_part) = buf.get_mut(..data.len()) else {
            return Err(UsbError::Other(format!(
                "the device sent {} bytes, {} were asked for",
                data.len(),
                buf.len()
            )));
        };
        buf_part.copy_from_slice(data);
        Ok(data.len())
    }

    /// The completion of a transfer, or what went wrong with it.
    fn finish(&self, completion: Completion) -> Result<Completion, UsbError> {
        match completion.status {
            Ok(()) => Ok(completion),
            // The device may have been unplugged in the middle of the
            // transfer, the system need not say so: macOS tells of it with
            // codes of its own. It is looked, as long as the system may take
            // to have the device leave its list.
            Err(error) => {
                debug!("transfer failed: {:?}", error);
                match UsbError::from(error) {
                    UsbError::Io if self.leaves() => Err(UsbError::Disconnected),
                    error => Err(error),
                }
            }
        }
    }

    /// Whether the device is gone, or goes within [`GONE_WAIT`].
    fn leaves(&self) -> bool {
        let since = Instant::now();
        loop {
            if !self.is_present() {
                return true;
            }
            if since.elapsed() >= GONE_WAIT {
                return false;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    /// Whether the device is still there as it was opened. Taken for so if
    /// that can not be found out.
    fn is_present(&self) -> bool {
        let Some(claimed) = &self.claimed else {
            return false;
        };
        nusb::list_devices()
            .wait()
            .map_or(true, |mut devices| devices.any(|it| it.id() == claimed.id))
    }

    /// Resets the device on the USB, and opens and claims it again: what
    /// was opened is of no use after a reset. Opened again also when the
    /// reset fails, which is told then.
    #[cfg(not(windows))]
    pub(crate) fn reset(&mut self) -> Result<(), UsbError> {
        let Claimed {
            ep_out,
            ep_in,
            interface,
            device,
            id,
        } = self.claimed.take().ok_or(UsbError::Disconnected)?;
        // macOS does not reset a device while an interface of it is claimed.
        drop((ep_out, ep_in));
        if let Err(error) = interface.release().wait() {
            debug!("can not release the device for the reset: {}", error);
        }
        let reset = device.reset().wait();
        drop(device);

        // macOS has the device leave the bus and come again, as another
        // device to it: the one that is leaving is not to be taken for it.
        // On Linux it stays the same device.
        let not = match reset {
            Ok(()) if cfg!(target_os = "macos") => Some(id),
            _ => None,
        };
        let since = Instant::now();
        loop {
            match Self::claim(self.ids, self.endpoints, not) {
                Ok((claimed, info)) => {
                    self.claimed = Some(claimed);
                    self.info = info;
                    return reset.map_err(Into::into);
                }
                Err(error) if since.elapsed() > RESET_COMEBACK => return Err(error),
                Err(error) => trace!("waiting for the device after the reset: {}", error),
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// WinUSB can not reset a device: its endpoints are reset instead, as
    /// libusb does there.
    #[cfg(windows)]
    pub(crate) fn reset(&mut self) -> Result<(), UsbError> {
        let claimed = self.claimed()?;
        claimed.ep_out.cancel_all();
        claimed.ep_in.cancel_all();
        claimed.ep_out.clear_halt().wait()?;
        claimed.ep_in.clear_halt().wait()?;
        Ok(())
    }

    pub(crate) fn release(&mut self) -> Result<(), UsbError> {
        if let Some(Claimed {
            ep_out,
            ep_in,
            interface,
            ..
        }) = self.claimed.take()
        {
            // The interface can only be let go once nothing holds it.
            drop((ep_out, ep_in));
            interface.release().wait()?;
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
            bus: "1".to_string(),
            address: 12,
            speed: Some(Speed::Full),
            manufacturer: Some("Hantek".to_string()),
            product: None,
        };
        assert_eq!(
            info.to_string(),
            "USB Bus=1 Device=012 ID=0483:2D42 Speed=Full (12 Mbit/s)\n\
            manufacturer=Hantek\n\
            product=unknown"
        );
    }
}
