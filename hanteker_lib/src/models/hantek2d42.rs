use std::time::{Duration, Instant};

use log::debug;
use rusb::Context;
use thiserror::Error;

use crate::device::cfg::{
    Adjustment, AwgType, Coupling, DeviceFunction, DmmMode, HantekConfig, Probe, RunningStatus,
    Scale, TimeScale, TrapDuty, TriggerMode, TriggerSlope,
};
use crate::device::cmd::{HantekCommandBuilder, RawCommand};
use crate::device::usb::{HantekUsbDevice, HantekUsbError};
use crate::models::hantek2d42_codes::*;

const IDX: u8 = 0x00;
const BOH: u8 = 0x0A;
const NUM_CHANNELS: usize = 2;

const WRITE_ENDPOINT: u8 = 2;
const READ_ENDPOINT: u8 = 0x80 | 1;

/// Size of the packets capture data comes in.
const CAPTURE_PACKET: usize = 64;
/// Sent instead of data when there is nothing captured yet.
const CAPTURE_NOT_READY: [u8; 12] = [0, 0, 0xff, 0xff, 0, 0, 0xff, 0xff, 0, 0, 0xff, 0xff];
const CAPTURE_RETRY_DELAY: Duration = Duration::from_millis(20);
const USB_RESET_DELAY: Duration = Duration::from_millis(500);
/// How long to wait for the device to say something while resynchronising.
const RESYNC_TIMEOUT: Duration = Duration::from_millis(150);

/// First byte of replies to read commands.
/// How long to wait for the device to tell its function after it was told
/// to switch: it is busy for a while if it shows a warning instead.
const FUNCTION_SWITCH_TIMEOUT: Duration = Duration::from_millis(3000);
const FUNCTION_SWITCH_RETRY_DELAY: Duration = Duration::from_millis(100);
/// The longest the device is given to find its settings by itself.
const AUTO_SET_TIMEOUT: Duration = Duration::from_millis(30000);
const REPLY_MARKER: u8 = 0x55;
const SETTINGS_REPLY_LEN: usize = 25;
const AWG_REPLY_LEN: usize = 10;

/// The generator puts out no more than this many volts to either side of
/// zero: amplitude and offset together have to stay within.
pub const AWG_MAX_LEVEL: f32 = 2.5;
const DMM_REPLY_LEN: usize = 14;

#[derive(Error, Debug)]
pub enum Hantek2D42Error {
    #[error("error with usb device: {error}")]
    HantekUsbError {
        error: HantekUsbError,
        failed_action: &'static str,
    },

    #[error("missing or bad channel adjustment")]
    ChannelAdjustmentError,

    #[error("missing or bad time offset adjustment")]
    TimeOffsetAdjustmentError,

    #[error("missing or bad trigger level adjustment")]
    TriggerLevelAdjustmentError,

    #[error("device has no captured data to send yet")]
    CaptureNotReady,

    #[error("the device does not have this function: {function}")]
    FunctionNotAvailable { function: DeviceFunction },

    #[error("unexpected reply from device while {failed_action}")]
    UnexpectedReply { failed_action: &'static str },
}

/// Scope settings as reported by the device, in device units.
///
/// Enumerated values use the same numbering as the corresponding commands,
/// which is also the order of the variants of the enums in
/// [`crate::device::cfg`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawChannelSettings {
    pub enabled: bool,
    pub coupling: u8,
    pub probe: u8,
    pub bandwidth_limit: bool,
    pub scale: u8,
    /// 0 to 200, 100 is the middle of the screen, 25 units per division.
    pub offset: u8,
}

/// See [`RawChannelSettings`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawScopeSettings {
    pub channels: [RawChannelSettings; NUM_CHANNELS],
    pub running: bool,
    pub time_scale: u8,
    /// Only the low byte of the time offset is reported by the device.
    pub time_offset: u8,
    /// 0 for channel 1.
    pub trigger_source: u8,
    pub trigger_slope: u8,
    pub trigger_mode: u8,
    pub trigger_level: u8,
}

/// The generator settings, as read from the device. Whether its output is
/// on the device does not tell.
#[derive(Debug, Clone, PartialEq)]
pub struct AwgReadback {
    pub awg_type: AwgType,
    /// In Hz.
    pub frequency: u32,
    /// In volts.
    pub amplitude: f32,
    /// In volts.
    pub offset: f32,
    /// The part of a period the square wave is high, 0 to 1.
    pub duty_square: f32,
    /// The part of a period the ramp rises, 0 to 1.
    pub duty_ramp: f32,
    /// The parts of a period the trapezoid rises, is high and is low. It
    /// falls for the rest. The device only works the low part out when the
    /// trapezoid is set with its own keys: after
    /// [`Hantek2D42::set_awg_duty_trap`] it is not right.
    pub trap_rise: f32,
    pub trap_high: f32,
    pub trap_low: f32,
}

impl Hantek2D42Error {
    // Because CLion doesn't like the Display implemented by thiserror.
    pub fn my_to_string(&self) -> impl std::fmt::Display + '_ {
        self
    }
}

/// One position of the multimeter display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DmmDigit {
    Digit(u8),
    /// The `L` of the overload indication, `0L`.
    Overload,
    Blank,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DmmPrefix {
    Nano,
    Micro,
    Milli,
    None,
    Kilo,
    Mega,
}

impl DmmPrefix {
    pub fn factor(&self) -> f64 {
        match self {
            Self::Nano => 1e-9,
            Self::Micro => 1e-6,
            Self::Milli => 1e-3,
            Self::None => 1.0,
            Self::Kilo => 1e3,
            Self::Mega => 1e6,
        }
    }

    pub fn symbol(&self) -> &'static str {
        match self {
            Self::Nano => "n",
            Self::Micro => "µ",
            Self::Milli => "m",
            Self::None => "",
            Self::Kilo => "k",
            Self::Mega => "M",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DmmUnit {
    Ampere,
    Volt,
    Ohm,
    Farad,
    None,
}

impl DmmUnit {
    pub fn symbol(&self) -> &'static str {
        match self {
            Self::Ampere => "A",
            Self::Volt => "V",
            Self::Ohm => "Ω",
            Self::Farad => "F",
            Self::None => "",
        }
    }
}

/// What the multimeter shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DmmReading {
    /// `None` if the device reports a mode this library does not know.
    pub mode: Option<DmmMode>,
    /// `Some(true)` for AC, `Some(false)` for DC.
    pub ac: Option<bool>,
    pub negative: bool,
    /// Number of digits after the decimal point.
    pub decimals: u8,
    pub digits: [DmmDigit; 4],
    pub prefix: DmmPrefix,
    pub unit: DmmUnit,
}

impl DmmReading {
    pub fn is_overload(&self) -> bool {
        self.digits.contains(&DmmDigit::Overload)
    }

    /// The reading in the base unit (volts, amperes, ohms or farads), or
    /// `None` on overload and when the display is blank.
    pub fn value(&self) -> Option<f64> {
        if self.is_overload() || self.digits.iter().all(|d| *d == DmmDigit::Blank) {
            return None;
        }
        let number = self.digits.iter().fold(0u32, |acc, digit| {
            acc * 10
                + match digit {
                    DmmDigit::Digit(d) => *d as u32,
                    _ => 0,
                }
        });
        let value = number as f64 / 10f64.powi(self.decimals as i32) * self.prefix.factor();
        Some(if self.negative { -value } else { value })
    }

    /// The digits as displayed, with sign and decimal point: `-12.34`, `0L.`.
    pub fn digits_string(&self) -> String {
        let mut out = String::new();
        if self.negative {
            out.push('-');
        }
        for (idx, digit) in self.digits.iter().enumerate() {
            if self.decimals > 0 && idx == self.digits.len() - self.decimals as usize {
                out.push('.');
            }
            match digit {
                DmmDigit::Digit(d) => out.push((b'0' + d) as char),
                DmmDigit::Overload => out.push('L'),
                DmmDigit::Blank => {}
            }
        }
        out
    }

    /// Prefix and unit: `mV`, `kΩ`.
    pub fn unit_string(&self) -> String {
        format!("{}{}", self.prefix.symbol(), self.unit.symbol())
    }
}

impl std::fmt::Display for DmmReading {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.digits_string(), self.unit_string())?;
        match self.ac {
            Some(true) => write!(f, " AC"),
            Some(false) => write!(f, " DC"),
            None => Ok(()),
        }
    }
}

pub struct Hantek2D42 {
    pub usb: HantekUsbDevice,
    config: HantekConfig,
    /// Whether the device's position in the capture data is known to be at
    /// the start, see [`Hantek2D42::reset_capture_state`].
    capture_synced: bool,
}

impl Hantek2D42 {
    pub fn new(usb: HantekUsbDevice, config: HantekConfig) -> Self {
        Self {
            usb,
            config,
            capture_synced: false,
        }
    }

    pub fn open(context: &Context, timeout: Duration) -> Result<Self, Hantek2D42Error> {
        let usb = HantekUsbDevice::open(context, timeout, (VENDOR_ID__2D42, PRODUCT_ID__2D42))
            .map_err(|error| Hantek2D42Error::HantekUsbError {
                error,
                failed_action: "device open",
            })?;
        let mut config = HantekConfig::new(NUM_CHANNELS);
        config.timeout = Some(timeout);
        Ok(Self::new(usb, config))
    }

    /// ================================================================= DEVICE

    pub fn get_config(&self) -> &HantekConfig {
        &self.config
    }

    pub fn start(&mut self) -> Result<(), Hantek2D42Error> {
        let cmd: RawCommand = Self::cmd(FUNC_SCOPE_SETTING)
            .set_cmd(SCOPE_START_STOP)
            .set_val0(1)
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2D42Error::HantekUsbError {
                error,
                failed_action: "sending Start command to device",
            })
            .map(|_| {
                self.config.running_status = Some(RunningStatus::Start);
            })
    }

    pub fn stop(&mut self) -> Result<(), Hantek2D42Error> {
        let cmd: RawCommand = Self::cmd(FUNC_SCOPE_SETTING)
            .set_cmd(SCOPE_START_STOP)
            .set_val0(0)
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2D42Error::HantekUsbError {
                error,
                failed_action: "sending Stop command to device",
            })
            .map(|_| {
                self.config.running_status = Some(RunningStatus::Stop);
            })
    }

    /// Switches the device to one of its functions.
    ///
    /// Fails with [`Hantek2D42Error::FunctionNotAvailable`] if the device
    /// does not go there: the 2C42 and 2C72 have no generator. They show a
    /// warning instead, and do not answer for about a second meanwhile.
    pub fn set_device_function(&mut self, function: DeviceFunction) -> Result<(), Hantek2D42Error> {
        let cmd: RawCommand = Self::cmd(FUNC_SCREEN_SETTING)
            .set_cmd(0)
            .set_val0(match function {
                DeviceFunction::Scope => SCREEN_VAL_SCOPE,
                DeviceFunction::AWG => SCREEN_VAL_AWG,
                DeviceFunction::DMM => SCREEN_VAL_DMM,
            })
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2D42Error::HantekUsbError {
                error,
                failed_action: "setting device function",
            })?;

        let deadline = Instant::now() + FUNCTION_SWITCH_TIMEOUT;
        let mut retried = false;
        let actual = loop {
            match self.read_device_function() {
                Ok(actual) => break Some(actual),
                Err(error) if Instant::now() < deadline => {
                    debug!("device function not read yet: {}", error);
                    retried = true;
                    std::thread::sleep(FUNCTION_SWITCH_RETRY_DELAY);
                }
                // Not known. Old firmware may not have the command.
                Err(_) => break None,
            }
        };
        if retried {
            // A request that seemed to fail may be answered after all.
            let _ = self.drain();
        }

        match actual {
            Some(actual) if actual != function => {
                self.config.device_function = Some(actual);
                Err(Hantek2D42Error::FunctionNotAvailable { function })
            }
            _ => {
                self.config.device_function = Some(function);
                Ok(())
            }
        }
    }

    /// Makes the device find settings that show the signal, as its Auto key
    /// does: channels, their scales and positions, time base and trigger.
    ///
    /// The device does not answer while it looks, a few seconds. This returns
    /// when it does again; read the settings back then to learn what it
    /// chose.
    pub fn auto_set(&mut self) -> Result<(), Hantek2D42Error> {
        const FAILED_ACTION: &str = "auto setting";

        let cmd: RawCommand = Self::cmd(FUNC_SCOPE_SETTING)
            .set_cmd(SCOPE_AUTO_SETTING)
            .set_val0(0)
            .into();
        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2D42Error::HantekUsbError {
                error,
                failed_action: FAILED_ACTION,
            })?;

        let deadline = Instant::now() + AUTO_SET_TIMEOUT;
        let mut retried = false;
        let result = loop {
            match self.read_scope_settings() {
                Ok(_) => break Ok(()),
                Err(error) if Instant::now() < deadline => {
                    debug!("device still auto setting: {}", error);
                    retried = true;
                    std::thread::sleep(FUNCTION_SWITCH_RETRY_DELAY);
                }
                Err(error) => break Err(error),
            }
        };
        if retried {
            // A request that seemed to fail may be answered after all.
            let _ = self.drain();
        }
        result
    }

    /// Turns remote control on or off.
    ///
    /// In remote control the device leaves its keys and its screen alone:
    /// nothing can be changed on it behind the back of the program, and it
    /// answers much faster, a capture comes about a hundred times as fast.
    /// It stays that way until this is turned off or the device is switched
    /// off, so turn it off when done. The keys pressed meanwhile are queued
    /// in a small buffer; take them out with [`Self::read_keys`] from time
    /// to time.
    pub fn set_remote_control(&mut self, on: bool) -> Result<(), Hantek2D42Error> {
        let cmd: RawCommand = Self::cmd(FUNC_SCREEN_SETTING)
            .set_cmd(SCREEN_REMOTE)
            .set_val0(on as u8)
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2D42Error::HantekUsbError {
                error,
                failed_action: "setting remote control",
            })?;
        Ok(())
    }

    /// The codes of the keys pressed on the device since the last call. Keys
    /// are only queued in remote control, see [`Self::set_remote_control`].
    pub fn read_keys(&mut self) -> Result<Vec<u8>, Hantek2D42Error> {
        const FAILED_ACTION: &str = "reading keys";

        let cmd: RawCommand = Self::cmd(FUNC_SCREEN_READ)
            .set_cmd(SCREEN_READ_KEYS)
            .set_val0(0)
            .into();
        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2D42Error::HantekUsbError {
                error,
                failed_action: FAILED_ACTION,
            })?;

        let mut reply = [0u8; CAPTURE_PACKET];
        let len = self.usb.read(READ_ENDPOINT, &mut reply).map_err(|error| {
            Hantek2D42Error::HantekUsbError {
                error,
                failed_action: FAILED_ACTION,
            }
        })?;
        // A whole packet, of which the device only sets the fourth byte, the
        // keys after it and a zero after these. The rest is left over from
        // earlier replies.
        if len != CAPTURE_PACKET || reply[3] != 2 {
            return Err(Hantek2D42Error::UnexpectedReply {
                failed_action: FAILED_ACTION,
            });
        }
        Ok(reply[4..len]
            .iter()
            .copied()
            .take_while(|&key| key != 0)
            .collect())
    }

    /// Asks the device which of its functions it is in.
    pub fn read_device_function(&mut self) -> Result<DeviceFunction, Hantek2D42Error> {
        const FAILED_ACTION: &str = "reading device function";

        let cmd: RawCommand = Self::cmd(FUNC_SCREEN_READ).set_cmd(0).set_val0(0).into();
        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2D42Error::HantekUsbError {
                error,
                failed_action: FAILED_ACTION,
            })?;

        let mut reply = [0u8; CAPTURE_PACKET];
        let len = self.usb.read(READ_ENDPOINT, &mut reply).map_err(|error| {
            Hantek2D42Error::HantekUsbError {
                error,
                failed_action: FAILED_ACTION,
            }
        })?;
        // Marker, length, function group, command, value.
        if len != 5 || reply[2] != 3 || reply[3] != 0 {
            return Err(Hantek2D42Error::UnexpectedReply {
                failed_action: FAILED_ACTION,
            });
        }
        match reply[4] {
            SCREEN_VAL_SCOPE => Ok(DeviceFunction::Scope),
            SCREEN_VAL_DMM => Ok(DeviceFunction::DMM),
            SCREEN_VAL_AWG => Ok(DeviceFunction::AWG),
            _ => Err(Hantek2D42Error::UnexpectedReply {
                failed_action: FAILED_ACTION,
            }),
        }
    }

    /// ================================================================ CHANNEL

    pub fn enable_channel(&mut self, channel_no: usize) -> Result<(), Hantek2D42Error> {
        self.assert_channel_no(channel_no);

        let cmd: RawCommand = Self::cmd(FUNC_SCOPE_SETTING)
            .set_cmd(match channel_no {
                1 => SCOPE_ENABLE_CH1,
                2 => SCOPE_ENABLE_CH2,
                _ => unreachable!(),
            })
            .set_val0(1)
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2D42Error::HantekUsbError {
                error,
                failed_action: "enabling channel",
            })
            .map(|_| {
                self.config.enabled_channels.insert(channel_no, Some(true));
            })
    }

    pub fn disable_channel(&mut self, channel_no: usize) -> Result<(), Hantek2D42Error> {
        self.assert_channel_no(channel_no);

        let cmd: RawCommand = Self::cmd(FUNC_SCOPE_SETTING)
            .set_cmd(match channel_no {
                1 => SCOPE_ENABLE_CH1,
                2 => SCOPE_ENABLE_CH2,
                _ => unreachable!(),
            })
            .set_val0(0)
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2D42Error::HantekUsbError {
                error,
                failed_action: "disabling channel",
            })
            .map(|_| {
                self.config.enabled_channels.insert(channel_no, Some(false));
            })
    }

    pub fn set_channel_coupling(
        &mut self,
        channel_no: usize,
        coupling: Coupling,
    ) -> Result<(), Hantek2D42Error> {
        self.assert_channel_no(channel_no);

        let cmd: RawCommand = Self::cmd(FUNC_SCOPE_SETTING)
            .set_cmd(match channel_no {
                1 => SCOPE_COUPLING_CH1,
                2 => SCOPE_COUPLING_CH2,
                _ => unreachable!(),
            })
            .set_val0(match coupling {
                Coupling::AC => SCOPE_VAL_COUPLING_AC,
                Coupling::DC => SCOPE_VAL_COUPLING_DC,
                Coupling::GND => SCOPE_VAL_COUPLING_GND,
            })
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2D42Error::HantekUsbError {
                error,
                failed_action: "setting channel coupling",
            })
            .map(|_| {
                self.config
                    .channel_coupling
                    .insert(channel_no, Some(coupling));
            })
    }

    pub fn set_channel_probe(
        &mut self,
        channel_no: usize,
        probe: Probe,
    ) -> Result<(), Hantek2D42Error> {
        self.assert_channel_no(channel_no);

        let cmd: RawCommand = Self::cmd(FUNC_SCOPE_SETTING)
            .set_cmd(match channel_no {
                1 => SCOPE_PROBE_X_CH1,
                2 => SCOPE_PROBE_X_CH2,
                _ => unreachable!(),
            })
            .set_val0(match probe {
                Probe::X1 => SCOPE_VAL_PROBE_X1,
                Probe::X10 => SCOPE_VAL_PROBE_X10,
                Probe::X100 => SCOPE_VAL_PROBE_X100,
                Probe::X1000 => SCOPE_VAL_PROBE_X1000,
            })
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2D42Error::HantekUsbError {
                error,
                failed_action: "setting chanel probe",
            })
            .map(|_| {
                self.config.channel_probe.insert(channel_no, Some(probe));
            })
    }

    pub fn set_channel_scale(
        &mut self,
        channel_no: usize,
        scale: Scale,
    ) -> Result<(), Hantek2D42Error> {
        self.assert_channel_no(channel_no);

        let cmd: RawCommand = Self::cmd(FUNC_SCOPE_SETTING)
            .set_cmd(match channel_no {
                1 => SCOPE_SCALE_CH1,
                2 => SCOPE_SCALE_CH2,
                _ => unreachable!(),
            })
            .set_val0(match scale {
                Scale::mv10 => SCOPE_VAL_SCALE_10mV,
                Scale::mv20 => SCOPE_VAL_SCALE_20mV,
                Scale::mv50 => SCOPE_VAL_SCALE_50mV,
                Scale::mv100 => SCOPE_VAL_SCALE_100mV,
                Scale::mv200 => SCOPE_VAL_SCALE_200mV,
                Scale::mv500 => SCOPE_VAL_SCALE_500mV,
                Scale::v1 => SCOPE_VAL_SCALE_1V,
                Scale::v2 => SCOPE_VAL_SCALE_2V,
                Scale::v5 => SCOPE_VAL_SCALE_5V,
                Scale::v10 => SCOPE_VAL_SCALE_10V,
            })
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2D42Error::HantekUsbError {
                error,
                failed_action: "setting channel scale",
            })
            .map(|_| {
                self.config.channel_offset_adjustment.insert(
                    channel_no,
                    Some(Adjustment::new(
                        4.0 * scale.raw_value(),
                        -4.0 * scale.raw_value(),
                    )),
                );
                self.config.channel_scale.insert(channel_no, Some(scale));
            })
    }

    pub fn set_channel_offset_with_auto_adjustment(
        &mut self,
        channel_no: usize,
        offset: f32,
    ) -> Result<(), Hantek2D42Error> {
        if offset.is_nan() || offset.is_infinite() {
            panic!(
                "invalid value for channel offset, channel_no={}, offset={}",
                channel_no, offset
            );
        }
        // TODO sanitize offset value range.

        let adjustment = self.config.channel_offset_adjustment[&channel_no].as_ref();
        if adjustment.is_none() {
            return Err(Hantek2D42Error::ChannelAdjustmentError);
        }
        let adjustment = adjustment.unwrap();
        if !adjustment.are_limits_sane() || adjustment.limits_are_zero() {
            return Err(Hantek2D42Error::ChannelAdjustmentError);
        }

        let dev_offset = {
            let mut dev_offset = offset - adjustment.lower;
            dev_offset *= 200.0;
            dev_offset /= adjustment.upper - adjustment.lower;
            dev_offset
        };

        self.set_channel_offset(channel_no, dev_offset as u8)
    }

    pub fn set_channel_offset(
        &mut self,
        channel_no: usize,
        offset: u8,
    ) -> Result<(), Hantek2D42Error> {
        self.assert_channel_no(channel_no);
        // TODO sanitize offset value range.

        let cmd: RawCommand = Self::cmd(FUNC_SCOPE_SETTING)
            .set_cmd(match channel_no {
                1 => SCOPE_OFFSET_CH1,
                2 => SCOPE_OFFSET_CH2,
                _ => unreachable!(),
            })
            .set_val0(offset)
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2D42Error::HantekUsbError {
                error,
                failed_action: "setting channel offset",
            })
            .map(|_| {
                self.config
                    .channel_offset
                    .insert(channel_no, Some(offset as f32));
            })
    }

    pub fn channel_enable_bandwidth_limit(
        &mut self,
        channel_no: usize,
    ) -> Result<(), Hantek2D42Error> {
        self.assert_channel_no(channel_no);

        let cmd: RawCommand = Self::cmd(FUNC_SCOPE_SETTING)
            .set_cmd(match channel_no {
                1 => SCOPE_BW_LIMIT_CH1,
                2 => SCOPE_BW_LIMIT_CH2,
                _ => unreachable!(),
            })
            .set_val0(1)
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2D42Error::HantekUsbError {
                error,
                failed_action: "enabling channel bandwidth limit",
            })
            .map(|_| {
                self.config
                    .channel_bandwidth_limit
                    .insert(channel_no, Some(true));
            })
    }

    pub fn channel_disable_bandwidth_limit(
        &mut self,
        channel_no: usize,
    ) -> Result<(), Hantek2D42Error> {
        self.assert_channel_no(channel_no);

        let cmd: RawCommand = Self::cmd(FUNC_SCOPE_SETTING)
            .set_cmd(match channel_no {
                1 => SCOPE_BW_LIMIT_CH1,
                2 => SCOPE_BW_LIMIT_CH2,
                _ => unreachable!(),
            })
            .set_val0(0)
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2D42Error::HantekUsbError {
                error,
                failed_action: "disabling channel bandwidth limit",
            })
            .map(|_| {
                self.config
                    .channel_bandwidth_limit
                    .insert(channel_no, Some(false));
            })
    }

    /// Captures `num_samples` samples for each of `channels`.
    ///
    /// The device sends the samples of whatever channels are enabled on it:
    /// interleaved (channel 1 first) if both are, so `channels` should be the
    /// enabled channels. The samples are taken from around the centre of the
    /// screen: around the trigger point, unless the time offset moves that.
    ///
    /// Waits for the device to have data, for as long as the USB timeout.
    pub fn capture(
        &mut self,
        channels: &[usize],
        num_samples: usize,
    ) -> Result<Vec<u8>, Hantek2D42Error> {
        if num_samples < 64 {
            panic!("minimum number of samples is 64, asked for={}", num_samples);
        }

        for channel_no in channels {
            self.assert_channel_no(*channel_no);
        }

        let num_channels = {
            let ch1 = if channels.contains(&1) { 1 } else { 0 };
            let ch2 = if channels.contains(&2) { 1 } else { 0 };
            ch1 + ch2
        };

        if num_channels == 0 {
            panic!("no channel selected for capture");
        }

        let deadline = Instant::now() + self.config.timeout.unwrap_or(Duration::from_secs(1));
        loop {
            match self.try_capture(num_samples * num_channels)? {
                Some(data) => return Ok(data),
                None if Instant::now() < deadline => std::thread::sleep(CAPTURE_RETRY_DELAY),
                None => return Err(Hantek2D42Error::CaptureNotReady),
            }
        }
    }

    /// Reads `total` bytes of sample data, or `None` if the device has
    /// nothing captured yet (for example while it waits for a trigger).
    ///
    /// The device hands out the data in packets of 64 bytes, one per request,
    /// and keeps track of the position itself.
    pub fn try_capture(&mut self, total: usize) -> Result<Option<Vec<u8>>, Hantek2D42Error> {
        assert!(
            (1..=u16::MAX as usize).contains(&total),
            "bad capture size: {}",
            total
        );

        if !self.capture_synced {
            self.reset_capture_state()?;
        }

        // The device adds the two values up.
        let cmd: RawCommand = Self::cmd(FUNC_SCOPE_READ)
            .set_cmd(SCOPE_START_RECV)
            .set_val_u16((total / 2) as u16, (total - total / 2) as u16)
            .into();

        // From here on, until all of the data is read, the device's position
        // is somewhere in the middle of it.
        self.capture_synced = false;

        let mut buffer = Vec::with_capacity(total);
        let mut packet = [0u8; CAPTURE_PACKET];
        while buffer.len() < total {
            self.usb.write(WRITE_ENDPOINT, &cmd).map_err(|error| {
                Hantek2D42Error::HantekUsbError {
                    error,
                    failed_action: "capture write command",
                }
            })?;
            let len = self.usb.read(READ_ENDPOINT, &mut packet).map_err(|error| {
                Hantek2D42Error::HantekUsbError {
                    error,
                    failed_action: "capture read",
                }
            })?;

            if buffer.is_empty() && packet[..len] == CAPTURE_NOT_READY {
                // The device stays at the start in this case.
                self.capture_synced = true;
                return Ok(None);
            }
            if len == 0 || len > total - buffer.len() {
                return Err(Hantek2D42Error::UnexpectedReply {
                    failed_action: "capture read",
                });
            }
            buffer.extend_from_slice(&packet[..len]);
        }

        self.capture_synced = true;
        Ok(Some(buffer))
    }

    /// Makes the device forget about a capture that was not read to its end,
    /// by this or by an earlier program.
    ///
    /// The device keeps its position in the capture data across requests, and
    /// nothing reports it. A request for zero bytes always resets it, but
    /// depending on the position the device may answer that with an oversized
    /// packet, which fails the transfer and takes a USB reset to recover from.
    pub fn reset_capture_state(&mut self) -> Result<(), Hantek2D42Error> {
        let cmd: RawCommand = Self::cmd(FUNC_SCOPE_READ)
            .set_cmd(SCOPE_START_RECV)
            .set_val_u16(0, 0)
            .into();

        // The second round checks that the device is fine after a USB reset.
        let mut last_error = rusb::Error::Other;
        for _ in 0..2 {
            let result = self
                .usb
                .handle
                .write_bulk(WRITE_ENDPOINT, &cmd, RESYNC_TIMEOUT)
                .and_then(|_| self.drain());
            match result {
                Ok(()) => {
                    self.capture_synced = true;
                    return Ok(());
                }
                Err(error) => {
                    debug!("resetting usb device after: {}", error);
                    last_error = error;
                    self.usb
                        .handle
                        .reset()
                        .map_err(|error| Hantek2D42Error::HantekUsbError {
                            error: HantekUsbError::ReadError { error },
                            failed_action: "usb reset",
                        })?;
                    std::thread::sleep(USB_RESET_DELAY);
                    let _ = self.drain();
                }
            }
        }

        Err(Hantek2D42Error::HantekUsbError {
            error: HantekUsbError::ReadError { error: last_error },
            failed_action: "capture reset",
        })
    }

    /// Reads and drops whatever the device has to send, until it is quiet.
    fn drain(&mut self) -> Result<(), rusb::Error> {
        let mut packet = [0u8; CAPTURE_PACKET];
        loop {
            match self
                .usb
                .handle
                .read_bulk(READ_ENDPOINT, &mut packet, RESYNC_TIMEOUT)
            {
                Ok(_) => {}
                Err(rusb::Error::Timeout) => return Ok(()),
                Err(error) => return Err(error),
            }
        }
    }

    /// Reads the scope settings back from the device.
    pub fn read_scope_settings(&mut self) -> Result<RawScopeSettings, Hantek2D42Error> {
        const FAILED_ACTION: &str = "reading scope settings";

        let cmd: RawCommand = Self::cmd(FUNC_SCOPE_READ)
            .set_cmd(SCOPE_READ_SETTINGS)
            .set_val0(0)
            .into();
        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2D42Error::HantekUsbError {
                error,
                failed_action: FAILED_ACTION,
            })?;

        let mut reply = [0u8; CAPTURE_PACKET];
        let len = self.usb.read(READ_ENDPOINT, &mut reply).map_err(|error| {
            Hantek2D42Error::HantekUsbError {
                error,
                failed_action: FAILED_ACTION,
            }
        })?;
        if len != SETTINGS_REPLY_LEN
            || reply[0] != REPLY_MARKER
            || reply[1] as usize != SETTINGS_REPLY_LEN
            || reply[3] != SCOPE_READ_SETTINGS
        {
            return Err(Hantek2D42Error::UnexpectedReply {
                failed_action: FAILED_ACTION,
            });
        }

        let channel = |at: usize| RawChannelSettings {
            enabled: reply[at] != 0,
            coupling: reply[at + 1],
            probe: reply[at + 2],
            bandwidth_limit: reply[at + 3] != 0,
            scale: reply[at + 4],
            offset: reply[at + 5],
        };
        Ok(RawScopeSettings {
            channels: [channel(4), channel(10)],
            running: reply[16] != 0,
            time_scale: reply[18],
            time_offset: reply[19],
            trigger_source: reply[20],
            trigger_slope: reply[21],
            trigger_mode: reply[22],
            trigger_level: reply[24],
        })
    }

    /// ================================================================== SCOPE

    pub fn set_time_scale(&mut self, time_scale: TimeScale) -> Result<(), Hantek2D42Error> {
        let raw = match time_scale {
            TimeScale::ns5 => SCOPE_VAL_SCALE_TIME_5ns,
            TimeScale::ns10 => SCOPE_VAL_SCALE_TIME_10ns,
            TimeScale::ns20 => SCOPE_VAL_SCALE_TIME_20ns,
            TimeScale::ns50 => SCOPE_VAL_SCALE_TIME_50ns,
            TimeScale::ns100 => SCOPE_VAL_SCALE_TIME_100ns,
            TimeScale::ns200 => SCOPE_VAL_SCALE_TIME_200ns,
            TimeScale::ns500 => SCOPE_VAL_SCALE_TIME_500ns,
            TimeScale::us1 => SCOPE_VAL_SCALE_TIME_1us,
            TimeScale::us2 => SCOPE_VAL_SCALE_TIME_2us,
            TimeScale::us5 => SCOPE_VAL_SCALE_TIME_5us,
            TimeScale::us10 => SCOPE_VAL_SCALE_TIME_10us,
            TimeScale::us20 => SCOPE_VAL_SCALE_TIME_20us,
            TimeScale::us50 => SCOPE_VAL_SCALE_TIME_50us,
            TimeScale::us100 => SCOPE_VAL_SCALE_TIME_100us,
            TimeScale::us200 => SCOPE_VAL_SCALE_TIME_200us,
            TimeScale::us500 => SCOPE_VAL_SCALE_TIME_500us,
            TimeScale::ms1 => SCOPE_VAL_SCALE_TIME_1ms,
            TimeScale::ms2 => SCOPE_VAL_SCALE_TIME_2ms,
            TimeScale::ms5 => SCOPE_VAL_SCALE_TIME_5ms,
            TimeScale::ms10 => SCOPE_VAL_SCALE_TIME_10ms,
            TimeScale::ms20 => SCOPE_VAL_SCALE_TIME_20ms,
            TimeScale::ms50 => SCOPE_VAL_SCALE_TIME_50ms,
            TimeScale::ms100 => SCOPE_VAL_SCALE_TIME_100ms,
            TimeScale::ms200 => SCOPE_VAL_SCALE_TIME_200ms,
            TimeScale::ms500 => SCOPE_VAL_SCALE_TIME_500ms,
            TimeScale::s1 => SCOPE_VAL_SCALE_TIME_1s,
            TimeScale::s2 => SCOPE_VAL_SCALE_TIME_2s,
            TimeScale::s5 => SCOPE_VAL_SCALE_TIME_5s,
            TimeScale::s10 => SCOPE_VAL_SCALE_TIME_10s,
            TimeScale::s20 => SCOPE_VAL_SCALE_TIME_20s,
            TimeScale::s50 => SCOPE_VAL_SCALE_TIME_50s,
            TimeScale::s100 => SCOPE_VAL_SCALE_TIME_100s,
            TimeScale::s200 => SCOPE_VAL_SCALE_TIME_200s,
            TimeScale::s500 => SCOPE_VAL_SCALE_TIME_500s,
        };

        let cmd: RawCommand = Self::cmd(FUNC_SCOPE_SETTING)
            .set_cmd(SCOPE_SCALE_TIME)
            .set_val0(raw)
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2D42Error::HantekUsbError {
                error,
                failed_action: "setting time scale",
            })
            .map(|_| {
                self.config.time_offset_adjustment =
                    Some(Adjustment::new(15.0 * (raw as f32), -15.0 * (raw as f32)));
                self.config.time_scale = Some(time_scale);
            })
    }

    pub fn set_time_offset_with_auto_adjustment(
        &mut self,
        time_offset: f32,
    ) -> Result<(), Hantek2D42Error> {
        if time_offset.is_nan() || time_offset.is_infinite() {
            panic!("bad value for time_offset={}", time_offset);
        }

        let adjustment = self.config.time_offset_adjustment.as_ref();
        if adjustment.is_none() {
            return Err(Hantek2D42Error::TimeOffsetAdjustmentError);
        }
        let adjustment = adjustment.unwrap();
        if !adjustment.are_limits_sane() || adjustment.limits_are_zero() {
            return Err(Hantek2D42Error::TimeOffsetAdjustmentError);
        }

        // TODO somehow set upper 2 bytes to zero.
        let dev_time_offset = {
            let mut dev_time_offset = time_offset - adjustment.lower / 15.0 * 6.0;
            dev_time_offset *= 15.0 * 2.0 * 25.0;
            dev_time_offset /= adjustment.upper - adjustment.lower;
            dev_time_offset = dev_time_offset.round();
            dev_time_offset
        };

        self.set_time_offset(dev_time_offset as u32)
    }

    pub fn set_time_offset(&mut self, time_offset: u32) -> Result<(), Hantek2D42Error> {
        let cmd: RawCommand = Self::cmd(FUNC_SCOPE_SETTING)
            .set_cmd(SCOPE_OFFSET_TIME)
            .set_val_u32(time_offset)
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2D42Error::HantekUsbError {
                error,
                failed_action: "setting time offset",
            })
            .map(|_| {
                self.config.time_offset = Some(time_offset as f32);
            })
    }

    pub fn set_trigger_source(&mut self, channel_no: usize) -> Result<(), Hantek2D42Error> {
        self.assert_channel_no(channel_no);

        let scale = self.config.channel_scale[&channel_no]
            .as_ref()
            .map(|it| it.raw_value());
        if scale.is_none() {
            return Err(Hantek2D42Error::TriggerLevelAdjustmentError);
        }
        let scale = scale.unwrap();

        let cmd: RawCommand = Self::cmd(FUNC_SCOPE_SETTING)
            .set_cmd(SCOPE_TRIGGER_SOURCE)
            .set_val0((channel_no - 1) as u8)
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2D42Error::HantekUsbError {
                error,
                failed_action: "setting trigger source",
            })
            .map(|_| {
                self.config.trigger_source_channel = Some(channel_no);
                self.config.trigger_level_adjustment =
                    Some(Adjustment::new(4.0 * scale, -4.0 * scale));
            })
    }

    pub fn set_trigger_slope(
        &mut self,
        trigger_slope: TriggerSlope,
    ) -> Result<(), Hantek2D42Error> {
        let cmd: RawCommand = Self::cmd(FUNC_SCOPE_SETTING)
            .set_cmd(SCOPE_TRIGGER_SLOPE)
            .set_val0(match trigger_slope {
                TriggerSlope::Rising => SCOPE_VAL_TRIGGER_SLOPE_RISING,
                TriggerSlope::Falling => SCOPE_VAL_TRIGGER_SLOPE_FALLING,
                TriggerSlope::Both => SCOPE_VAL_TRIGGER_SLOPE_BOTH,
            })
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2D42Error::HantekUsbError {
                error,
                failed_action: "setting trigger slope",
            })
            .map(|_| {
                self.config.trigger_slope = Some(trigger_slope);
            })
    }

    pub fn set_trigger_mode(&mut self, trigger_mode: TriggerMode) -> Result<(), Hantek2D42Error> {
        let cmd: RawCommand = Self::cmd(FUNC_SCOPE_SETTING)
            .set_cmd(SCOPE_TRIGGER_MODE)
            .set_val0(match trigger_mode {
                TriggerMode::Auto => SCOPE_VAL_TRIGGER_MODE_AUTO,
                TriggerMode::Normal => SCOPE_VAL_TRIGGER_MODE_NORMAL,
                TriggerMode::Single => SCOPE_VAL_TRIGGER_MODE_SINGLE,
            })
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2D42Error::HantekUsbError {
                error,
                failed_action: "setting trigger mode",
            })
            .map(|_| {
                self.config.trigger_mode = Some(trigger_mode);
            })
    }

    pub fn set_trigger_level_with_auto_adjustment(
        &mut self,
        trigger_level: f32,
    ) -> Result<(), Hantek2D42Error> {
        if trigger_level.is_nan() || trigger_level.is_infinite() {
            panic!(
                "invalid value for trigger level, trigger_level={}",
                trigger_level
            );
        }

        let adjustment = self.config.trigger_level_adjustment.as_ref();
        if adjustment.is_none() {
            return Err(Hantek2D42Error::TriggerLevelAdjustmentError);
        }
        let adjustment = adjustment.unwrap();
        if !adjustment.are_limits_sane() || adjustment.limits_are_zero() {
            return Err(Hantek2D42Error::TriggerLevelAdjustmentError);
        }

        let dev_trigger_level = {
            let mut dev_trigger_level = trigger_level - adjustment.lower;
            dev_trigger_level *= 200.0;
            dev_trigger_level /= adjustment.upper - adjustment.lower;
            dev_trigger_level
        };

        self.set_trigger_level(dev_trigger_level as u8)
    }

    pub fn set_trigger_level(&mut self, trigger_level: u8) -> Result<(), Hantek2D42Error> {
        let cmd: RawCommand = Self::cmd(FUNC_SCOPE_SETTING)
            .set_cmd(SCOPE_TRIGGER_LEVEL)
            .set_val0(trigger_level)
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2D42Error::HantekUsbError {
                error,
                failed_action: "setting trigger level",
            })
            .map(|_| self.config.trigger_level = Some(trigger_level as f32))
    }

    /// ==================================================================== DMM

    /// Selects what the multimeter measures. The device has to be switched to
    /// the multimeter with [`Hantek2D42::set_device_function`] for it to
    /// measure anything.
    pub fn set_dmm_mode(&mut self, mode: DmmMode) -> Result<(), Hantek2D42Error> {
        let cmd: RawCommand = Self::cmd(FUNC_DMM_SETTING)
            .set_cmd(mode as u8)
            .set_val0(0)
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map(|_| ())
            .map_err(|error| Hantek2D42Error::HantekUsbError {
                error,
                failed_action: "setting multimeter mode",
            })
    }

    /// Reads what the multimeter shows.
    pub fn read_dmm(&mut self) -> Result<DmmReading, Hantek2D42Error> {
        const FAILED_ACTION: &str = "reading multimeter";

        let cmd: RawCommand = Self::cmd(FUNC_DMM_READ).set_cmd(0).set_val0(0).into();
        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2D42Error::HantekUsbError {
                error,
                failed_action: FAILED_ACTION,
            })?;

        let mut reply = [0u8; CAPTURE_PACKET];
        let len = self.usb.read(READ_ENDPOINT, &mut reply).map_err(|error| {
            Hantek2D42Error::HantekUsbError {
                error,
                failed_action: FAILED_ACTION,
            }
        })?;
        if len != DMM_REPLY_LEN
            || reply[0] != REPLY_MARKER
            || reply[1] as usize != DMM_REPLY_LEN - 3
            || reply[DMM_REPLY_LEN - 1] != REPLY_MARKER
        {
            return Err(Hantek2D42Error::UnexpectedReply {
                failed_action: FAILED_ACTION,
            });
        }

        let digit = |raw: u8| match raw {
            0..=9 => DmmDigit::Digit(raw),
            b'L' => DmmDigit::Overload,
            _ => DmmDigit::Blank,
        };
        Ok(DmmReading {
            mode: DmmMode::my_iter().nth(reply[3] as usize),
            ac: match reply[4] {
                1 => Some(false),
                2 => Some(true),
                _ => None,
            },
            negative: reply[5] != 0,
            decimals: reply[6].min(3),
            digits: [
                digit(reply[7]),
                digit(reply[8]),
                digit(reply[9]),
                digit(reply[10]),
            ],
            prefix: match reply[11] {
                0 => DmmPrefix::Nano,
                1 => DmmPrefix::Micro,
                2 => DmmPrefix::Milli,
                3 => DmmPrefix::Kilo,
                4 => DmmPrefix::Mega,
                _ => DmmPrefix::None,
            },
            unit: match reply[12] {
                0 => DmmUnit::Ampere,
                1 => DmmUnit::Volt,
                2 => DmmUnit::Ohm,
                3 => DmmUnit::Farad,
                _ => DmmUnit::None,
            },
        })
    }

    ///=================================================================== AWG

    pub fn set_awg_type(&mut self, awg_type: AwgType) -> Result<(), Hantek2D42Error> {
        let cmd: RawCommand = Self::cmd(FUNC_AWG_SETTING)
            .set_cmd(AWG_TYPE)
            .set_val0(match awg_type {
                AwgType::Square => AWG_VAL_TYPE_SQUARE,
                AwgType::Ramp => AWG_VAL_TYPE_RAMP,
                AwgType::Sin => AWG_VAL_TYPE_SIN,
                AwgType::Trap => AWG_VAL_TYPE_TRAP,
                AwgType::Arb1 => AWG_VAL_TYPE_ARB1,
                AwgType::Arb2 => AWG_VAL_TYPE_ARB2,
                AwgType::Arb3 => AWG_VAL_TYPE_ARB3,
                AwgType::Arb4 => AWG_VAL_TYPE_ARB4,
            })
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2D42Error::HantekUsbError {
                error,
                failed_action: "setting awg mode",
            })
            .map(|_| {
                self.config.awg_type = Some(awg_type);
            })
    }

    pub fn set_awg_frequency(&mut self, frequency: f32) -> Result<(), Hantek2D42Error> {
        // TODO sanitize frequency?

        let cmd: RawCommand = Self::cmd(FUNC_AWG_SETTING)
            .set_cmd(AWG_FREQ)
            .set_val_u32(frequency as u32)
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2D42Error::HantekUsbError {
                error,
                failed_action: "setting awg frequency",
            })
            .map(|_| {
                self.config.awg_frequency = Some(frequency);
            })
    }

    pub fn set_awg_amplitude(&mut self, amplitude: f32) -> Result<(), Hantek2D42Error> {
        // TODO sanitize amplitude?

        let raw = (amplitude.abs() * 1000.0).round() as u16;
        let sign = if amplitude.is_sign_negative() {
            1u16
        } else {
            0u16
        };
        let cmd: RawCommand = Self::cmd(FUNC_AWG_SETTING)
            .set_cmd(AWG_AMPLITUDE)
            .set_val_u16(raw, sign)
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2D42Error::HantekUsbError {
                error,
                failed_action: "setting awg amplitude",
            })
            .map(|_| {
                self.config.awg_amplitude = Some(amplitude);
            })
    }

    pub fn set_awg_offset(&mut self, offset: f32) -> Result<(), Hantek2D42Error> {
        // TODO sanitize offset?

        let raw = (offset.abs() * 1000.0).round() as u16;
        let sign = if offset.is_sign_negative() {
            1u16
        } else {
            0u16
        };
        let cmd: RawCommand = Self::cmd(FUNC_AWG_SETTING)
            .set_cmd(AWG_OFFSET)
            .set_val_u16(raw, sign)
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2D42Error::HantekUsbError {
                error,
                failed_action: "setting awg offset",
            })
            .map(|_| {
                self.config.awg_offset = Some(offset);
            })
    }

    pub fn set_awg_duty_square(&mut self, duty: f32) -> Result<(), Hantek2D42Error> {
        // TODO sanitize duty?

        let raw = (duty * 100.0).round() as u16;
        let cmd: RawCommand = Self::cmd(FUNC_AWG_SETTING)
            .set_cmd(AWG_SQUARE_DUTY)
            .set_val_u16(raw, 0)
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2D42Error::HantekUsbError {
                error,
                failed_action: "setting awg square duty",
            })
            .map(|_| {
                self.config.awg_duty_square = Some(duty);
            })
    }

    pub fn set_awg_duty_ramp(&mut self, duty: f32) -> Result<(), Hantek2D42Error> {
        // TODO sanitize duty?

        let raw = (duty * 100.0).round() as u16;

        let cmd: RawCommand = Self::cmd(FUNC_AWG_SETTING)
            .set_cmd(AWG_RAMP_DUTY)
            .set_val_u16(raw, 0)
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2D42Error::HantekUsbError {
                error,
                failed_action: "setting awg ramp duty",
            })
            .map(|_| {
                self.config.awg_duty_ramp = Some(duty);
            })
    }

    /// Sets the parts of a period the trapezoid rises, is high and falls,
    /// each 0 to 1 and no more than 1 together. It is low for the rest.
    ///
    /// What is called `low` here is the falling part: that is what the
    /// device makes of it.
    pub fn set_awg_duty_trap(
        &mut self,
        high: f32,
        low: f32,
        rise: f32,
    ) -> Result<(), Hantek2D42Error> {
        // TODO sanitize high, low, rise?

        let raw_high = (high * 100.0).round() as u8;
        let raw_low = (low * 100.0).round() as u8;
        let raw_rise = (rise * 100.0).round() as u8;

        let cmd: RawCommand = Self::cmd(FUNC_AWG_SETTING)
            .set_cmd(AWG_TRAP_DUTY)
            .set_val_u8(raw_rise, raw_high, raw_low, 0)
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2D42Error::HantekUsbError {
                error,
                failed_action: "setting awg ramp duty",
            })
            .map(|_| {
                self.config.awg_duty_trap = Some(TrapDuty { high, low, rise });
            })
    }

    pub fn awg_start(&mut self) -> Result<(), Hantek2D42Error> {
        let cmd: RawCommand = Self::cmd(FUNC_AWG_SETTING)
            .set_cmd(AWG_START_STOP)
            .set_val0(1)
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2D42Error::HantekUsbError {
                error,
                failed_action: "awg start",
            })
            .map(|_| {
                self.config.awg_running_status = Some(RunningStatus::Start);
            })
    }

    pub fn awg_stop(&mut self) -> Result<(), Hantek2D42Error> {
        let cmd: RawCommand = Self::cmd(FUNC_AWG_SETTING)
            .set_cmd(AWG_START_STOP)
            .set_val0(0)
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2D42Error::HantekUsbError {
                error,
                failed_action: "awg stop",
            })
            .map(|_| {
                self.config.awg_running_status = Some(RunningStatus::Stop);
            })
    }

    /// Asks the device for one of the generator settings: the bytes of its
    /// value.
    fn read_awg(&mut self, setting: u8) -> Result<[u8; 4], Hantek2D42Error> {
        const FAILED_ACTION: &str = "reading generator settings";

        let cmd: RawCommand = Self::cmd(FUNC_AWG_READ).set_cmd(setting).set_val0(0).into();
        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2D42Error::HantekUsbError {
                error,
                failed_action: FAILED_ACTION,
            })?;

        let mut reply = [0u8; CAPTURE_PACKET];
        let len = self.usb.read(READ_ENDPOINT, &mut reply).map_err(|error| {
            Hantek2D42Error::HantekUsbError {
                error,
                failed_action: FAILED_ACTION,
            }
        })?;
        // Marker, length, function group, command, value, marker.
        if len != AWG_REPLY_LEN || reply[0] != REPLY_MARKER || reply[2] != 2 || reply[3] != setting
        {
            return Err(Hantek2D42Error::UnexpectedReply {
                failed_action: FAILED_ACTION,
            });
        }
        Ok([reply[4], reply[5], reply[6], reply[7]])
    }

    /// Reads the generator settings from the device. It answers on models
    /// without a generator as well.
    pub fn read_awg_settings(&mut self) -> Result<AwgReadback, Hantek2D42Error> {
        let awg_type = match self.read_awg(AWG_TYPE)?[0] {
            AWG_VAL_TYPE_SQUARE => AwgType::Square,
            AWG_VAL_TYPE_RAMP => AwgType::Ramp,
            AWG_VAL_TYPE_SIN => AwgType::Sin,
            AWG_VAL_TYPE_TRAP => AwgType::Trap,
            AWG_VAL_TYPE_ARB1 => AwgType::Arb1,
            AWG_VAL_TYPE_ARB2 => AwgType::Arb2,
            AWG_VAL_TYPE_ARB3 => AwgType::Arb3,
            AWG_VAL_TYPE_ARB4 => AwgType::Arb4,
            _ => {
                return Err(Hantek2D42Error::UnexpectedReply {
                    failed_action: "reading generator settings",
                })
            }
        };
        let frequency = u32::from_le_bytes(self.read_awg(AWG_FREQ)?);
        let millivolts = |raw: [u8; 4]| u16::from_le_bytes([raw[0], raw[1]]) as f32 / 1000.0;
        let amplitude = millivolts(self.read_awg(AWG_AMPLITUDE)?);
        let raw = self.read_awg(AWG_OFFSET)?;
        // The third byte tells a negative offset.
        let offset = if raw[2] == 1 {
            -millivolts(raw)
        } else {
            millivolts(raw)
        };
        let percent = |raw: u8| raw as f32 / 100.0;
        let duty_square = percent(self.read_awg(AWG_SQUARE_DUTY)?[0]);
        let duty_ramp = percent(self.read_awg(AWG_RAMP_DUTY)?[0]);
        let trap = self.read_awg(AWG_TRAP_DUTY)?;

        Ok(AwgReadback {
            awg_type,
            frequency,
            amplitude,
            offset,
            duty_square,
            duty_ramp,
            trap_rise: percent(trap[0]),
            trap_high: percent(trap[1]),
            trap_low: percent(trap[2]),
        })
    }

    ///=============================================================== INTERNAL

    fn cmd(func: u16) -> HantekCommandBuilder {
        HantekCommandBuilder::new()
            .set_idx(IDX)
            .set_boh(BOH)
            .set_func(func)
            .set_last(0)
    }

    fn assert_channel_no(&self, channel_no: usize) {
        if channel_no != 1 && channel_no != 2 {
            panic!(
                "channel_no out of bound, expected 1 or 2, got: {}",
                channel_no
            );
        }
    }
}
