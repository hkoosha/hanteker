use std::time::{Duration, Instant};

use log::debug;
use thiserror::Error;

use crate::device::cfg::{
    AwgType, Coupling, DeviceFunction, DmmMode, Probe, Scale, TimeScale, TriggerMode, TriggerSlope,
};
use crate::device::cmd::{HantekCommandBuilder, RawCommand};
use crate::device::{DeviceInfo, UsbDevice, UsbError};
use crate::models::hantek2xx2_codes::*;

const IDX: u8 = 0x00;
const BOH: u8 = 0x0A;
const NUM_CHANNELS: usize = 2;

const WRITE_ENDPOINT: u8 = 2;
const READ_ENDPOINT: u8 = 0x80 | 1;

/// Size of the packets capture data comes in.
const CAPTURE_PACKET: usize = 64;
/// Sent instead of data when there is nothing captured yet.
const CAPTURE_NOT_READY: [u8; 12] = [0, 0, 0xff, 0xff, 0, 0, 0xff, 0xff, 0, 0, 0xff, 0xff];
/// The most bytes of a capture the device can be asked for: what its buffer
/// for them holds. It fetches as many as are asked for and does not look
/// whether they fit, and its settings are in the memory behind.
pub const CAPTURE_MAX: usize = 6144;
/// What is asked for to get the device to the end of a capture that was
/// left half read: not less than any position such a read can be at, which
/// is a multiple of the packet size below [`CAPTURE_MAX`], and no multiple
/// itself, so that the last packet is a short one and tells that it is the
/// last. Not 12 bytes short either, the length of [`CAPTURE_NOT_READY`].
const RESYNC_TOTAL: usize = CAPTURE_MAX - CAPTURE_PACKET / 2;
const _: () = {
    let last_position = (CAPTURE_MAX - 1) / CAPTURE_PACKET * CAPTURE_PACKET;
    let tail = RESYNC_TOTAL % CAPTURE_PACKET;
    assert!(RESYNC_TOTAL <= CAPTURE_MAX && RESYNC_TOTAL >= last_position);
    assert!(tail != 0 && tail != CAPTURE_NOT_READY.len());
};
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
/// The length of the serial number in the reply that tells it.
const SERIAL_LEN: usize = 32;

/// The generator puts out no more than this many volts to either side of
/// zero: amplitude and offset together have to stay within.
pub const AWG_MAX_LEVEL: f32 = 2.5;
const DMM_REPLY_LEN: usize = 14;

#[derive(Error, Debug)]
pub enum Hantek2xx2Error {
    #[error("{failed_action}: {error}")]
    Usb {
        error: UsbError,
        failed_action: &'static str,
    },

    #[error("channel offset out of range: it has to be on the screen of the device")]
    ChannelAdjustmentError,

    #[error("time offset out of range: it has to be on the screen of the device")]
    TimeOffsetAdjustmentError,

    #[error("trigger level out of range: it has to be on the screen of the device")]
    TriggerLevelAdjustmentError,

    #[error("device has no captured data to send yet")]
    CaptureNotReady,

    #[error("the device does not have this function: {function}")]
    FunctionNotAvailable { function: DeviceFunction },

    #[error("unexpected reply from device while {failed_action}")]
    UnexpectedReply { failed_action: &'static str },

    #[error("invalid argument: {0}")]
    InvalidArgument(String),

    #[error("the firmware of the device can not do this without the patch: {failed_action}")]
    NeedsFirmwarePatch { failed_action: &'static str },
}

/// What a device can do beyond the stock firmware, with the patch of
/// `firmware/` in this repository.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FirmwarePatch {
    pub version: u8,
    /// A capture comes whole for one request, not a packet for each.
    pub capture_in_one: bool,
    /// The read of the whole sample memory works.
    pub memory_read: bool,
    /// [`Hantek2xx2::set_restart_timing`] works.
    pub restart_timing: bool,
    /// The device does not send the captures that are all 255 any more,
    /// which the stock firmware does once in two hundred.
    pub reread: bool,
}

impl FirmwarePatch {
    fn from_reply(reply: &[u8]) -> Option<Self> {
        match reply {
            &[REPLY_MARKER, 6, 3, SCREEN_READ_PATCH, version, features] => Some(Self {
                version,
                capture_in_one: features & PATCH_CAPTURE_IN_ONE != 0,
                memory_read: features & PATCH_MEMORY_READ != 0,
                restart_timing: features & PATCH_RESTART_TIMING != 0,
                reread: features & PATCH_REREAD != 0,
            }),
            _ => None,
        }
    }
}

/// How the device pulses the relays of its inputs when it starts the scope
/// again, which it does after every capture that is read.
///
/// The stock firmware takes 100 ms for each channel, which keeps it at four
/// or five captures in a second. Without the pulse the relay moves and the
/// channel is as if AC coupled, but the pulse can be far shorter: down to
/// 1 ms and 1 ms was seen to do on a 2C72.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct RestartTiming {
    /// How long the coil is driven, in ms. Not 0.
    pub pulse_ms: u8,
    /// How long the device waits after that, in ms. Not 0: without any
    /// waiting the captures are wrong.
    pub settle_ms: u8,
    /// No pulse for a channel that is off.
    pub skip_off: bool,
}

impl RestartTiming {
    /// What the stock firmware does, and the patched one until it is told
    /// otherwise.
    pub const STOCK: Self = Self {
        pulse_ms: 50,
        settle_ms: 50,
        skip_off: false,
    };

    fn from_reply(reply: &[u8]) -> Option<Self> {
        match reply {
            &[
                REPLY_MARKER,
                7,
                3,
                SCREEN_READ_RESTART,
                pulse_ms,
                settle_ms,
                flags,
            ] => Some(Self {
                pulse_ms,
                settle_ms,
                skip_off: flags & RESTART_SKIP_OFF != 0,
            }),
            _ => None,
        }
    }
}

/// Scope settings as reported by the device, in device units.
///
/// Enumerated values use the same numbering as the corresponding commands,
/// which is also the order of the variants of the enums in
/// [`crate::device::cfg`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawChannelSettings {
    /// While the scope runs, whether the channel is on. While it is stopped,
    /// whether the channel is in the capture it holds: turning a channel on
    /// or off then shows only once the scope is started.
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
    /// Where the trigger point is, from the left edge of the screen, 25
    /// units per division: 150 is its middle. Less than zero and more than
    /// 300 are beyond its edges.
    pub time_offset: i16,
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
    /// [`Hantek2xx2::set_awg_duty_trap`] it is not right.
    pub trap_rise: f32,
    pub trap_high: f32,
    pub trap_low: f32,
}

/// Sample values, and positions on the screen, per vertical division.
const UNITS_PER_DIV: f32 = 25.0;
/// The highest position on the screen: its top. The middle is 100.
const POSITION_MAX: f32 = 200.0;
/// The right edge of the screen as a time offset, 12 divisions from its
/// left edge. The middle is 150.
const TIME_POSITION_MAX: f32 = 300.0;

/// Volts per division on the screen of the device for a channel, or `None`
/// if its settings are none that are known.
fn volts_per_div(channel: &RawChannelSettings) -> Option<f32> {
    let scale = Scale::my_iter().nth(channel.scale as usize)?.raw_value();
    let probe = match channel.probe {
        SCOPE_VAL_PROBE_X1 => 1.0,
        SCOPE_VAL_PROBE_X10 => 10.0,
        SCOPE_VAL_PROBE_X100 => 100.0,
        SCOPE_VAL_PROBE_X1000 => 1000.0,
        _ => return None,
    };
    Some(scale * probe)
}

/// The position on the screen of a trigger level of `volts` on `channel`:
/// `Some(None)` if it is not on the screen, `None` if the settings of the
/// channel are none that are known.
fn trigger_level_position(channel: &RawChannelSettings, volts: f32) -> Option<Option<u8>> {
    let volts_per_unit = volts_per_div(channel)? / UNITS_PER_DIV;
    let position = (channel.offset as f32 + volts / volts_per_unit).round();
    Some(
        (0.0..=POSITION_MAX)
            .contains(&position)
            .then_some(position as u8),
    )
}

/// The position on the screen, 0 to 200, at which `channel` has its zero
/// for it to be `volts` above the middle of the screen; `None` if that is
/// not on the screen, or the settings of the channel are none that are known.
fn channel_offset_position(channel: &RawChannelSettings, volts: f32) -> Option<u8> {
    let volts_per_unit = volts_per_div(channel)? / UNITS_PER_DIV;
    let position = (POSITION_MAX / 2.0 + volts / volts_per_unit).round();
    (0.0..=POSITION_MAX)
        .contains(&position)
        .then_some(position as u8)
}

/// The time offset, 0 to 300, that has the trigger point `secs` to the right
/// of the middle of the screen at the time scale of the code `time_scale`;
/// `None` if that is not on the screen, or the time scale is not known.
fn time_offset_position(time_scale: u8, secs: f32) -> Option<u16> {
    // The codes of the time scales are in their order, from 5 ns up.
    let secs_per_div = TimeScale::my_iter()
        .nth(time_scale as usize)?
        .secs_per_div();
    let position = (TIME_POSITION_MAX as f64 / 2.0
        + secs as f64 / secs_per_div * UNITS_PER_DIV as f64)
        .round();
    (0.0..=TIME_POSITION_MAX as f64)
        .contains(&position)
        .then_some(position as u16)
}

// The codes the device has for what can be set. For each of these the codes
// are in the order of the variants, which reading back relies on.

fn coupling_code(coupling: &Coupling) -> u8 {
    match coupling {
        Coupling::AC => SCOPE_VAL_COUPLING_AC,
        Coupling::DC => SCOPE_VAL_COUPLING_DC,
        Coupling::GND => SCOPE_VAL_COUPLING_GND,
    }
}

fn probe_code(probe: &Probe) -> u8 {
    match probe {
        Probe::X1 => SCOPE_VAL_PROBE_X1,
        Probe::X10 => SCOPE_VAL_PROBE_X10,
        Probe::X100 => SCOPE_VAL_PROBE_X100,
        Probe::X1000 => SCOPE_VAL_PROBE_X1000,
    }
}

fn scale_code(scale: &Scale) -> u8 {
    match scale {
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
    }
}

fn time_scale_code(time_scale: &TimeScale) -> u8 {
    match time_scale {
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
    }
}

fn trigger_slope_code(trigger_slope: &TriggerSlope) -> u8 {
    match trigger_slope {
        TriggerSlope::Rising => SCOPE_VAL_TRIGGER_SLOPE_RISING,
        TriggerSlope::Falling => SCOPE_VAL_TRIGGER_SLOPE_FALLING,
        TriggerSlope::Both => SCOPE_VAL_TRIGGER_SLOPE_BOTH,
    }
}

fn trigger_mode_code(trigger_mode: &TriggerMode) -> u8 {
    match trigger_mode {
        TriggerMode::Auto => SCOPE_VAL_TRIGGER_MODE_AUTO,
        TriggerMode::Normal => SCOPE_VAL_TRIGGER_MODE_NORMAL,
        TriggerMode::Single => SCOPE_VAL_TRIGGER_MODE_SINGLE,
    }
}

fn awg_type_code(awg_type: &AwgType) -> u8 {
    match awg_type {
        AwgType::Square => AWG_VAL_TYPE_SQUARE,
        AwgType::Ramp => AWG_VAL_TYPE_RAMP,
        AwgType::Sin => AWG_VAL_TYPE_SIN,
        AwgType::Trap => AWG_VAL_TYPE_TRAP,
        AwgType::Arb1 => AWG_VAL_TYPE_ARB1,
        AwgType::Arb2 => AWG_VAL_TYPE_ARB2,
        AwgType::Arb3 => AWG_VAL_TYPE_ARB3,
        AwgType::Arb4 => AWG_VAL_TYPE_ARB4,
    }
}

/// A level of the generator as the device takes it: millivolts, and 1 for
/// a negative one.
fn awg_level_value(volts: f32) -> (u16, u16) {
    let millivolts = (volts.abs() * 1000.0).round() as u16;
    (millivolts, volts.is_sign_negative() as u16)
}

/// A level of the generator as the device tells it: millivolts in the first
/// two bytes, the third 1 for a negative one.
fn awg_level_volts(raw: [u8; 4]) -> f32 {
    let volts = u16::from_le_bytes([raw[0], raw[1]]) as f32 / 1000.0;
    if raw[2] == 1 { -volts } else { volts }
}

/// A level of the generator, to either side of zero.
fn check_level(what: &str, volts: f32) -> Result<(), Hantek2xx2Error> {
    if (-AWG_MAX_LEVEL..=AWG_MAX_LEVEL).contains(&volts) {
        Ok(())
    } else {
        Err(Hantek2xx2Error::InvalidArgument(format!(
            "an {what} of {volts} V, the generator has {AWG_MAX_LEVEL} V to either side"
        )))
    }
}

/// A part of the period of the generator.
fn check_duty(what: &str, duty: f32) -> Result<(), Hantek2xx2Error> {
    if (0.0..=1.0).contains(&duty) {
        Ok(())
    } else {
        Err(Hantek2xx2Error::InvalidArgument(format!(
            "a {what} of {duty}, it is 0 to 1"
        )))
    }
}

/// The reading in the reply to the multimeter read, of which the length and
/// the markers have been checked.
fn parse_dmm(reply: &[u8]) -> DmmReading {
    let digit = |raw: u8| match raw {
        0..=9 => DmmDigit::Digit(raw),
        b'L' => DmmDigit::Overload,
        _ => DmmDigit::Blank,
    };
    DmmReading {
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
    }
}

/// The settings in the reply to `SCOPE_READ_SETTINGS`, of which the length
/// and the head have been checked.
fn parse_scope_settings(reply: &[u8]) -> RawScopeSettings {
    let channel = |at: usize| RawChannelSettings {
        enabled: reply[at] != 0,
        coupling: reply[at + 1],
        probe: reply[at + 2],
        bandwidth_limit: reply[at + 3] != 0,
        scale: reply[at + 4],
        offset: reply[at + 5],
    };
    RawScopeSettings {
        channels: [channel(4), channel(10)],
        running: reply[16] != 0,
        time_scale: reply[18],
        time_offset: i16::from_le_bytes([reply[19], reply[20]]),
        trigger_source: reply[21],
        trigger_slope: reply[22],
        trigger_mode: reply[23],
        trigger_level: reply[24],
    }
}

impl Hantek2xx2Error {
    // Because CLion doesn't like the Display implemented by thiserror.
    pub fn my_to_string(&self) -> impl std::fmt::Display + '_ {
        self
    }

    /// Whether the device did not answer in time: it may still, a capture
    /// at a slow time base for one.
    pub fn is_timeout(&self) -> bool {
        matches!(
            self,
            Self::Usb {
                error: UsbError::Timeout,
                ..
            }
        )
    }

    /// Whether the device seems to be gone, unplugged. An I/O error is taken
    /// for that too, though the device may still be there.
    pub fn is_device_gone(&self) -> bool {
        matches!(
            self,
            Self::Usb {
                error: UsbError::Disconnected | UsbError::Io,
                ..
            }
        )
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

pub struct Hantek2xx2 {
    usb: UsbDevice,
    /// How long a capture is waited for.
    timeout: Duration,
    /// Whether the device's position in the capture data is known to be at
    /// the start, see [`Hantek2xx2::reset_capture_state`].
    capture_synced: bool,
    /// What the firmware said of the patch when it was last asked: `None`
    /// before that, `Some(None)` for the stock firmware. A firmware is only
    /// written in DFU mode, as another USB device: it does not change under
    /// an open one.
    patch: Option<Option<FirmwarePatch>>,
}

impl Hantek2xx2 {
    /// Opens the device and claims it, until [`Self::close`] or the drop.
    /// `timeout` is how long a reply is waited for.
    pub fn open(timeout: Duration) -> Result<Self, Hantek2xx2Error> {
        let usb =
            UsbDevice::open(timeout, (VENDOR_ID__2D42, PRODUCT_ID__2D42)).map_err(|error| {
                Hantek2xx2Error::Usb {
                    error,
                    failed_action: "device open",
                }
            })?;
        Ok(Self {
            usb,
            timeout,
            capture_synced: false,
            patch: None,
        })
    }

    /// Lets the device go, as the drop does, and tells whether that failed.
    pub fn close(mut self) -> Result<(), Hantek2xx2Error> {
        self.usb.release().map_err(|error| Hantek2xx2Error::Usb {
            error,
            failed_action: "device release",
        })
    }

    /// Where the device is on the USB and what it calls itself there.
    pub fn device_info(&self) -> &DeviceInfo {
        self.usb.info()
    }

    // ================================================================= DEVICE

    pub fn start(&mut self) -> Result<(), Hantek2xx2Error> {
        let cmd: RawCommand = Self::cmd(FUNC_SCOPE_SETTING)
            .set_cmd(SCOPE_START_STOP)
            .set_val0(1)
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2xx2Error::Usb {
                error,
                failed_action: "sending Start command to device",
            })
            .map(|_| ())
    }

    pub fn stop(&mut self) -> Result<(), Hantek2xx2Error> {
        let cmd: RawCommand = Self::cmd(FUNC_SCOPE_SETTING)
            .set_cmd(SCOPE_START_STOP)
            .set_val0(0)
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2xx2Error::Usb {
                error,
                failed_action: "sending Stop command to device",
            })
            .map(|_| ())
    }

    /// Switches the device to one of its functions.
    ///
    /// Fails with [`Hantek2xx2Error::FunctionNotAvailable`] if the device
    /// does not go there: the 2C42 and 2C72 have no generator. They show a
    /// warning instead, and do not answer for about a second meanwhile.
    pub fn set_device_function(&mut self, function: DeviceFunction) -> Result<(), Hantek2xx2Error> {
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
            .map_err(|error| Hantek2xx2Error::Usb {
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
                Err(Hantek2xx2Error::FunctionNotAvailable { function })
            }
            _ => Ok(()),
        }
    }

    /// Makes the device find settings that show the signal, as its Auto key
    /// does: channels, their scales and positions, time base and trigger.
    ///
    /// The device does not answer while it looks, a few seconds. This returns
    /// when it does again; read the settings back then to learn what it
    /// chose.
    pub fn auto_set(&mut self) -> Result<(), Hantek2xx2Error> {
        const FAILED_ACTION: &str = "auto setting";

        let cmd: RawCommand = Self::cmd(FUNC_SCOPE_SETTING)
            .set_cmd(SCOPE_AUTO_SETTING)
            .set_val0(0)
            .into();
        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2xx2Error::Usb {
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
    pub fn set_remote_control(&mut self, on: bool) -> Result<(), Hantek2xx2Error> {
        let cmd: RawCommand = Self::cmd(FUNC_SCREEN_SETTING)
            .set_cmd(SCREEN_REMOTE)
            .set_val0(on as u8)
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2xx2Error::Usb {
                error,
                failed_action: "setting remote control",
            })?;
        Ok(())
    }

    /// The codes of the keys pressed on the device since the last call. Keys
    /// are only queued in remote control, see [`Self::set_remote_control`].
    pub fn read_keys(&mut self) -> Result<Vec<u8>, Hantek2xx2Error> {
        const FAILED_ACTION: &str = "reading keys";

        let cmd: RawCommand = Self::cmd(FUNC_SCREEN_READ)
            .set_cmd(SCREEN_READ_KEYS)
            .set_val0(0)
            .into();
        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2xx2Error::Usb {
                error,
                failed_action: FAILED_ACTION,
            })?;

        let mut reply = [0u8; CAPTURE_PACKET];
        let len =
            self.usb
                .read(READ_ENDPOINT, &mut reply)
                .map_err(|error| Hantek2xx2Error::Usb {
                    error,
                    failed_action: FAILED_ACTION,
                })?;
        // A whole packet, of which the device only sets the fourth byte, the
        // keys after it and a zero after these. The rest is left over from
        // earlier replies.
        if len != CAPTURE_PACKET || reply[3] != 2 {
            return Err(Hantek2xx2Error::UnexpectedReply {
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
    pub fn read_device_function(&mut self) -> Result<DeviceFunction, Hantek2xx2Error> {
        const FAILED_ACTION: &str = "reading device function";

        let cmd: RawCommand = Self::cmd(FUNC_SCREEN_READ).set_cmd(0).set_val0(0).into();
        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2xx2Error::Usb {
                error,
                failed_action: FAILED_ACTION,
            })?;

        let mut reply = [0u8; CAPTURE_PACKET];
        let len =
            self.usb
                .read(READ_ENDPOINT, &mut reply)
                .map_err(|error| Hantek2xx2Error::Usb {
                    error,
                    failed_action: FAILED_ACTION,
                })?;
        // The device sets the function group, the command and the value: the
        // first two bytes are left from what it sent before, samples after
        // a capture, and are no marker to go by.
        if len != 5 || reply[2] != 3 || reply[3] != 0 {
            return Err(Hantek2xx2Error::UnexpectedReply {
                failed_action: FAILED_ACTION,
            });
        }
        match reply[4] {
            SCREEN_VAL_SCOPE => Ok(DeviceFunction::Scope),
            SCREEN_VAL_DMM => Ok(DeviceFunction::DMM),
            SCREEN_VAL_AWG => Ok(DeviceFunction::AWG),
            _ => Err(Hantek2xx2Error::UnexpectedReply {
                failed_action: FAILED_ACTION,
            }),
        }
    }

    /// Asks the device whether it has a generator: the 2D42 and 2D72 do, the
    /// 2C42 and 2C72 do not.
    ///
    /// The models without one still put a square out where the generator
    /// would be, 1 kHz when switched on, and take
    /// [`Self::set_awg_frequency`] and [`Self::set_awg_duty_square`] for it.
    pub fn read_has_generator(&mut self) -> Result<bool, Hantek2xx2Error> {
        const FAILED_ACTION: &str = "reading whether there is a generator";

        let cmd: RawCommand = Self::cmd(FUNC_SCREEN_READ)
            .set_cmd(SCREEN_READ_HAS_AWG)
            .set_val0(0)
            .into();
        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2xx2Error::Usb {
                error,
                failed_action: FAILED_ACTION,
            })?;

        let mut reply = [0u8; CAPTURE_PACKET];
        let len =
            self.usb
                .read(READ_ENDPOINT, &mut reply)
                .map_err(|error| Hantek2xx2Error::Usb {
                    error,
                    failed_action: FAILED_ACTION,
                })?;
        // The device sets the function group, the command and the value: the
        // first two bytes are left from what it sent before, samples after
        // a capture, and are no marker to go by.
        if len != 5 || reply[2] != 3 || reply[3] != SCREEN_REPLY_HAS_AWG || reply[4] > 1 {
            return Err(Hantek2xx2Error::UnexpectedReply {
                failed_action: FAILED_ACTION,
            });
        }
        Ok(reply[4] == 1)
    }

    /// Asks the device whether its firmware has the patch of this
    /// repository, and what of it. `None` with the stock firmware.
    ///
    /// Once the device was asked, here or by [`Self::reset_capture_state`],
    /// and has a patch that sends captures in one go, [`Self::try_capture`]
    /// reads them so.
    pub fn read_firmware_patch(&mut self) -> Result<Option<FirmwarePatch>, Hantek2xx2Error> {
        self.ask_firmware_patch()
    }

    /// Whether the device was found to send a capture whole for one request.
    fn capture_in_one(&self) -> bool {
        self.patch
            .flatten()
            .is_some_and(|patch| patch.capture_in_one)
    }

    fn ask_firmware_patch(&mut self) -> Result<Option<FirmwarePatch>, Hantek2xx2Error> {
        const FAILED_ACTION: &str = "asking for the firmware patch";

        let cmd: RawCommand = Self::cmd(FUNC_SCREEN_READ)
            .set_cmd(SCREEN_READ_PATCH)
            .set_val0(0)
            .into();
        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2xx2Error::Usb {
                error,
                failed_action: FAILED_ACTION,
            })?;

        // The stock firmware sends whatever it sent last, as long as that
        // was: nothing at all if it has not sent anything yet.
        let mut reply = [0u8; CAPTURE_PACKET];
        let patch = match self.usb.read(READ_ENDPOINT, &mut reply) {
            Ok(len) => FirmwarePatch::from_reply(&reply[..len]),
            Err(UsbError::Timeout) => None,
            Err(error) => {
                return Err(Hantek2xx2Error::Usb {
                    error,
                    failed_action: FAILED_ACTION,
                });
            }
        };
        self.patch = Some(patch);
        Ok(patch)
    }

    /// Reads how the device pulses its relays when it starts the scope
    /// again. Only with a firmware patch that has
    /// [`FirmwarePatch::restart_timing`]: with another firmware this fails
    /// with [`Hantek2xx2Error::NeedsFirmwarePatch`] and sends nothing of it.
    pub fn read_restart_timing(&mut self) -> Result<RestartTiming, Hantek2xx2Error> {
        self.restart_timing(None, "reading the timing of the restart")
    }

    /// Sets how the device pulses its relays when it starts the scope again,
    /// and returns what it took. Only with a firmware patch that has
    /// [`FirmwarePatch::restart_timing`]: with another firmware this fails
    /// with [`Hantek2xx2Error::NeedsFirmwarePatch`] and sends nothing of it.
    ///
    /// The device keeps this until it is turned off, also when the program
    /// is gone. It takes a pulse or a waiting of 0 for
    /// [`RestartTiming::STOCK`].
    pub fn set_restart_timing(
        &mut self,
        timing: RestartTiming,
    ) -> Result<RestartTiming, Hantek2xx2Error> {
        self.restart_timing(Some(timing), "setting the timing of the restart")
    }

    fn restart_timing(
        &mut self,
        set: Option<RestartTiming>,
        failed_action: &'static str,
    ) -> Result<RestartTiming, Hantek2xx2Error> {
        // The stock firmware is not to be sent what only the patch knows.
        let patch = match self.patch {
            Some(patch) => patch,
            None => self.ask_firmware_patch()?,
        };
        if !patch.is_some_and(|patch| patch.restart_timing) {
            return Err(Hantek2xx2Error::NeedsFirmwarePatch { failed_action });
        }
        let builder = Self::cmd(FUNC_SCREEN_READ).set_cmd(SCREEN_READ_RESTART);
        let cmd: RawCommand = match set {
            Some(timing) => builder.set_val_u8(
                timing.pulse_ms,
                timing.settle_ms,
                if timing.skip_off { RESTART_SKIP_OFF } else { 0 },
                RESTART_SET,
            ),
            None => builder.set_val0(0),
        }
        .into();
        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2xx2Error::Usb {
                error,
                failed_action,
            })?;

        let mut reply = [0u8; CAPTURE_PACKET];
        let len =
            self.usb
                .read(READ_ENDPOINT, &mut reply)
                .map_err(|error| Hantek2xx2Error::Usb {
                    error,
                    failed_action,
                })?;
        RestartTiming::from_reply(&reply[..len])
            .ok_or(Hantek2xx2Error::UnexpectedReply { failed_action })
    }

    /// Reads the serial number of the device, like `CN19010072001598-70`.
    /// `None` if it has none.
    pub fn read_serial_number(&mut self) -> Result<Option<String>, Hantek2xx2Error> {
        const FAILED_ACTION: &str = "reading the serial number";

        let cmd: RawCommand = Self::cmd(FUNC_SCREEN_READ)
            .set_cmd(SCREEN_READ_SERIAL)
            .set_val0(0)
            .into();
        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2xx2Error::Usb {
                error,
                failed_action: FAILED_ACTION,
            })?;

        let mut reply = [0u8; CAPTURE_PACKET];
        let len =
            self.usb
                .read(READ_ENDPOINT, &mut reply)
                .map_err(|error| Hantek2xx2Error::Usb {
                    error,
                    failed_action: FAILED_ACTION,
                })?;
        // The device sets the function group, the command and the text: the
        // first two bytes are left from what it sent before.
        if len < 4 + SERIAL_LEN || reply[2] != 3 || reply[3] != SCREEN_READ_SERIAL {
            return Err(Hantek2xx2Error::UnexpectedReply {
                failed_action: FAILED_ACTION,
            });
        }
        Ok(parse_serial(&reply[4..4 + SERIAL_LEN]))
    }

    /// Reads which of the models the device is: see [`model_name`].
    pub fn read_model(&mut self) -> Result<String, Hantek2xx2Error> {
        let has_generator = self.read_has_generator()?;
        let serial = self.read_serial_number()?;
        Ok(model_name(has_generator, serial.as_deref()))
    }

    // ================================================================ CHANNEL

    pub fn enable_channel(&mut self, channel_no: usize) -> Result<(), Hantek2xx2Error> {
        Self::check_channel_no(channel_no)?;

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
            .map_err(|error| Hantek2xx2Error::Usb {
                error,
                failed_action: "enabling channel",
            })
            .map(|_| ())
    }

    pub fn disable_channel(&mut self, channel_no: usize) -> Result<(), Hantek2xx2Error> {
        Self::check_channel_no(channel_no)?;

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
            .map_err(|error| Hantek2xx2Error::Usb {
                error,
                failed_action: "disabling channel",
            })
            .map(|_| ())
    }

    pub fn set_channel_coupling(
        &mut self,
        channel_no: usize,
        coupling: Coupling,
    ) -> Result<(), Hantek2xx2Error> {
        Self::check_channel_no(channel_no)?;

        let cmd: RawCommand = Self::cmd(FUNC_SCOPE_SETTING)
            .set_cmd(match channel_no {
                1 => SCOPE_COUPLING_CH1,
                2 => SCOPE_COUPLING_CH2,
                _ => unreachable!(),
            })
            .set_val0(coupling_code(&coupling))
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2xx2Error::Usb {
                error,
                failed_action: "setting channel coupling",
            })
            .map(|_| ())
    }

    pub fn set_channel_probe(
        &mut self,
        channel_no: usize,
        probe: Probe,
    ) -> Result<(), Hantek2xx2Error> {
        Self::check_channel_no(channel_no)?;

        let cmd: RawCommand = Self::cmd(FUNC_SCOPE_SETTING)
            .set_cmd(match channel_no {
                1 => SCOPE_PROBE_X_CH1,
                2 => SCOPE_PROBE_X_CH2,
                _ => unreachable!(),
            })
            .set_val0(probe_code(&probe))
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2xx2Error::Usb {
                error,
                failed_action: "setting chanel probe",
            })
            .map(|_| ())
    }

    pub fn set_channel_scale(
        &mut self,
        channel_no: usize,
        scale: Scale,
    ) -> Result<(), Hantek2xx2Error> {
        Self::check_channel_no(channel_no)?;

        let cmd: RawCommand = Self::cmd(FUNC_SCOPE_SETTING)
            .set_cmd(match channel_no {
                1 => SCOPE_SCALE_CH1,
                2 => SCOPE_SCALE_CH2,
                _ => unreachable!(),
            })
            .set_val0(scale_code(&scale))
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2xx2Error::Usb {
                error,
                failed_action: "setting channel scale",
            })
            .map(|_| ())
    }

    /// Moves the zero of a channel to `volts` above the middle of the screen,
    /// at the scale and the probe the channel has on the device now.
    pub fn set_channel_offset_with_auto_adjustment(
        &mut self,
        channel_no: usize,
        volts: f32,
    ) -> Result<(), Hantek2xx2Error> {
        Self::check_channel_no(channel_no)?;
        if !volts.is_finite() {
            return Err(Hantek2xx2Error::ChannelAdjustmentError);
        }
        let settings = self.read_scope_settings()?;
        let position = channel_offset_position(&settings.channels[channel_no - 1], volts)
            .ok_or(Hantek2xx2Error::ChannelAdjustmentError)?;
        self.set_channel_offset(channel_no, position)
    }

    /// Sets the position of the zero of a channel as the device keeps it: 0
    /// to 200, 100 being the middle of the screen, 25 units per division.
    pub fn set_channel_offset(
        &mut self,
        channel_no: usize,
        offset: u8,
    ) -> Result<(), Hantek2xx2Error> {
        Self::check_channel_no(channel_no)?;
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
            .map_err(|error| Hantek2xx2Error::Usb {
                error,
                failed_action: "setting channel offset",
            })
            .map(|_| ())
    }

    pub fn channel_enable_bandwidth_limit(
        &mut self,
        channel_no: usize,
    ) -> Result<(), Hantek2xx2Error> {
        Self::check_channel_no(channel_no)?;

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
            .map_err(|error| Hantek2xx2Error::Usb {
                error,
                failed_action: "enabling channel bandwidth limit",
            })
            .map(|_| ())
    }

    pub fn channel_disable_bandwidth_limit(
        &mut self,
        channel_no: usize,
    ) -> Result<(), Hantek2xx2Error> {
        Self::check_channel_no(channel_no)?;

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
            .map_err(|error| Hantek2xx2Error::Usb {
                error,
                failed_action: "disabling channel bandwidth limit",
            })
            .map(|_| ())
    }

    /// Captures `num_samples` samples for each of `channels`.
    ///
    /// The device sends the samples of whatever channels are enabled on it:
    /// interleaved (channel 1 first) if both are, so `channels` should be the
    /// enabled channels. The samples are taken from around the centre of the
    /// screen: around the trigger point, unless the time offset moves that.
    ///
    /// Waits for the device to have data, for as long as the USB timeout.
    /// At least 64 samples, and no more than [`CAPTURE_MAX`] bytes for all
    /// the channels together.
    pub fn capture(
        &mut self,
        channels: &[usize],
        num_samples: usize,
    ) -> Result<Vec<u8>, Hantek2xx2Error> {
        if num_samples < 64 {
            return Err(Hantek2xx2Error::InvalidArgument(format!(
                "{num_samples} samples, at least 64 are captured"
            )));
        }

        for channel_no in channels {
            Self::check_channel_no(*channel_no)?;
        }

        let num_channels = {
            let ch1 = if channels.contains(&1) { 1 } else { 0 };
            let ch2 = if channels.contains(&2) { 1 } else { 0 };
            ch1 + ch2
        };

        if num_channels == 0 {
            return Err(Hantek2xx2Error::InvalidArgument(
                "no channel to capture".to_string(),
            ));
        }

        let deadline = Instant::now() + self.timeout;
        loop {
            match self.try_capture(num_samples * num_channels)? {
                Some(data) => return Ok(data),
                None if Instant::now() < deadline => std::thread::sleep(CAPTURE_RETRY_DELAY),
                None => return Err(Hantek2xx2Error::CaptureNotReady),
            }
        }
    }

    /// Reads `total` bytes of sample data, [`CAPTURE_MAX`] at most, or `None`
    /// if the device has nothing captured yet (for example while it waits
    /// for a trigger).
    ///
    /// The device hands out the data in packets of 64 bytes, one per request,
    /// and keeps track of the position itself. With the firmware patch, once
    /// [`Self::read_firmware_patch`] has found it, all of them come for one
    /// request.
    pub fn try_capture(&mut self, total: usize) -> Result<Option<Vec<u8>>, Hantek2xx2Error> {
        if !(1..=CAPTURE_MAX).contains(&total) {
            return Err(Hantek2xx2Error::InvalidArgument(format!(
                "a capture of {total} bytes, the device has 1 to {CAPTURE_MAX}"
            )));
        }

        if !self.capture_synced {
            self.reset_capture_state()?;
        }

        // The device adds the two values up.
        let cmd: RawCommand = Self::cmd(FUNC_SCOPE_READ)
            .set_cmd(SCOPE_START_RECV)
            .set_val_u16((total / 2) as u16, (total - total / 2) as u16)
            .set_last(if self.capture_in_one() {
                SCOPE_CAPTURE_IN_ONE
            } else {
                0
            })
            .into();

        // From here on, until all of the data is read, the device's position
        // is somewhere in the middle of it.
        self.capture_synced = false;

        if self.capture_in_one() {
            self.usb
                .write(WRITE_ENDPOINT, &cmd)
                .map_err(|error| Hantek2xx2Error::Usb {
                    error,
                    failed_action: "capture write command",
                })?;
            // The packets come one after the other and the last one, full
            // or not, ends the read. Room for whole packets: the answer
            // that there is no capture may be longer than what was asked
            // for.
            let mut buffer = vec![0u8; total.next_multiple_of(CAPTURE_PACKET)];
            let len = self.usb.read(READ_ENDPOINT, &mut buffer).map_err(|error| {
                Hantek2xx2Error::Usb {
                    error,
                    failed_action: "capture read",
                }
            })?;
            if buffer[..len] == CAPTURE_NOT_READY {
                self.capture_synced = true;
                return Ok(None);
            }
            // Less than was asked for: the device gave up on a host that
            // did not read, or it is not the firmware it was taken for.
            if len != total {
                return Err(Hantek2xx2Error::UnexpectedReply {
                    failed_action: "capture read",
                });
            }
            buffer.truncate(total);
            self.capture_synced = true;
            return Ok(Some(buffer));
        }

        let mut buffer = Vec::with_capacity(total);
        let mut packet = [0u8; CAPTURE_PACKET];
        while buffer.len() < total {
            self.usb
                .write(WRITE_ENDPOINT, &cmd)
                .map_err(|error| Hantek2xx2Error::Usb {
                    error,
                    failed_action: "capture write command",
                })?;
            let len = self.usb.read(READ_ENDPOINT, &mut packet).map_err(|error| {
                Hantek2xx2Error::Usb {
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
                return Err(Hantek2xx2Error::UnexpectedReply {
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
    /// nothing reports it. Only reading to the end puts it back to the start,
    /// which is what this does: up to [`CAPTURE_MAX`] bytes, a packet for
    /// each request, seconds with the screen of the device on. A patched
    /// firmware is told to go to the start instead.
    ///
    /// The stock firmware is never to be asked for fewer bytes than its
    /// position is at, as little as it is to be asked for none. It takes
    /// the difference, which is negative then, for the number of bytes to
    /// send, the low byte of it: up to 255 bytes go to its reply buffer of
    /// 64, and over the settings of the generator, the cursors and the
    /// trigger behind it, with the limits of each. The device saves those,
    /// and its menus are wrong from then on, until its defaults are
    /// recalled.
    pub fn reset_capture_state(&mut self) -> Result<(), Hantek2xx2Error> {
        // The second round checks that the device is fine after a USB reset.
        let mut round = 0;
        loop {
            let error = match self.try_reset_capture_state() {
                Ok(()) => {
                    self.capture_synced = true;
                    return Ok(());
                }
                Err(error) => error,
            };
            round += 1;
            if round == 2 {
                return Err(error);
            }
            debug!("resetting usb device after: {}", error);
            self.usb.reset().map_err(|error| Hantek2xx2Error::Usb {
                error,
                failed_action: "usb reset",
            })?;
            std::thread::sleep(USB_RESET_DELAY);
        }
    }

    fn try_reset_capture_state(&mut self) -> Result<(), Hantek2xx2Error> {
        const FAILED_ACTION: &str = "capture reset";
        let usb_error = |error| Hantek2xx2Error::Usb {
            error,
            failed_action: FAILED_ACTION,
        };

        // Whatever an earlier program asked for and did not read.
        self.drain().map_err(usb_error)?;

        // Asked every time, not taken from what is known: the stock firmware
        // writes samples over its settings and saves them when asked for no
        // bytes in the middle of a capture, which is what the patch is sent.
        let in_one = self
            .ask_firmware_patch()?
            .is_some_and(|patch| patch.capture_in_one);
        let mut packet = [0u8; CAPTURE_PACKET];

        if in_one {
            // The patch puts the position to the start for every request of
            // its own kind, and answers one for no bytes with an empty
            // packet.
            let cmd: RawCommand = Self::cmd(FUNC_SCOPE_READ)
                .set_cmd(SCOPE_START_RECV)
                .set_val_u16(0, 0)
                .set_last(SCOPE_CAPTURE_IN_ONE)
                .into();
            self.usb.write(WRITE_ENDPOINT, &cmd).map_err(usb_error)?;
            return match self
                .usb
                .read(READ_ENDPOINT, &mut packet)
                .map_err(usb_error)?
            {
                0 => Ok(()),
                _ => Err(Hantek2xx2Error::UnexpectedReply {
                    failed_action: FAILED_ACTION,
                }),
            };
        }

        let cmd: RawCommand = Self::cmd(FUNC_SCOPE_READ)
            .set_cmd(SCOPE_START_RECV)
            .set_val_u16(
                (RESYNC_TOTAL / 2) as u16,
                (RESYNC_TOTAL - RESYNC_TOTAL / 2) as u16,
            )
            .into();
        // Full packets up to the last one, which is short and after which
        // the device is at the start again. So it is after telling that it
        // has no capture, which it only does at the start.
        for _ in 0..=RESYNC_TOTAL / CAPTURE_PACKET {
            self.usb.write(WRITE_ENDPOINT, &cmd).map_err(usb_error)?;
            let len = self
                .usb
                .read(READ_ENDPOINT, &mut packet)
                .map_err(usb_error)?;
            if len < CAPTURE_PACKET {
                return Ok(());
            }
        }
        Err(Hantek2xx2Error::UnexpectedReply {
            failed_action: FAILED_ACTION,
        })
    }

    /// Reads and drops whatever the device has to send, until it is quiet.
    fn drain(&mut self) -> Result<(), UsbError> {
        let mut packet = [0u8; CAPTURE_PACKET];
        loop {
            match self
                .usb
                .read_timeout(READ_ENDPOINT, &mut packet, RESYNC_TIMEOUT)
            {
                Ok(_) => {}
                Err(UsbError::Timeout) => return Ok(()),
                Err(error) => return Err(error),
            }
        }
    }

    /// Reads the scope settings back from the device.
    pub fn read_scope_settings(&mut self) -> Result<RawScopeSettings, Hantek2xx2Error> {
        const FAILED_ACTION: &str = "reading scope settings";

        let cmd: RawCommand = Self::cmd(FUNC_SCOPE_READ)
            .set_cmd(SCOPE_READ_SETTINGS)
            .set_val0(0)
            .into();
        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2xx2Error::Usb {
                error,
                failed_action: FAILED_ACTION,
            })?;

        let mut reply = [0u8; CAPTURE_PACKET];
        let len =
            self.usb
                .read(READ_ENDPOINT, &mut reply)
                .map_err(|error| Hantek2xx2Error::Usb {
                    error,
                    failed_action: FAILED_ACTION,
                })?;
        if len != SETTINGS_REPLY_LEN
            || reply[0] != REPLY_MARKER
            || reply[1] as usize != SETTINGS_REPLY_LEN
            || reply[3] != SCOPE_READ_SETTINGS
        {
            return Err(Hantek2xx2Error::UnexpectedReply {
                failed_action: FAILED_ACTION,
            });
        }

        Ok(parse_scope_settings(&reply))
    }

    // ================================================================== SCOPE

    pub fn set_time_scale(&mut self, time_scale: TimeScale) -> Result<(), Hantek2xx2Error> {
        let raw = time_scale_code(&time_scale);

        let cmd: RawCommand = Self::cmd(FUNC_SCOPE_SETTING)
            .set_cmd(SCOPE_SCALE_TIME)
            .set_val0(raw)
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2xx2Error::Usb {
                error,
                failed_action: "setting time scale",
            })
            .map(|_| ())
    }

    /// Puts the trigger point `secs` to the right of the middle of the
    /// screen, at the time scale the device has now.
    pub fn set_time_offset_with_auto_adjustment(
        &mut self,
        secs: f32,
    ) -> Result<(), Hantek2xx2Error> {
        if !secs.is_finite() {
            return Err(Hantek2xx2Error::TimeOffsetAdjustmentError);
        }
        let settings = self.read_scope_settings()?;
        let position = time_offset_position(settings.time_scale, secs)
            .ok_or(Hantek2xx2Error::TimeOffsetAdjustmentError)?;
        self.set_time_offset(position as u32)
    }

    /// Sets where the trigger point is as the device keeps it: from the left
    /// edge of the screen, 0 to 300, 150 being its middle, 25 units per
    /// division.
    pub fn set_time_offset(&mut self, time_offset: u32) -> Result<(), Hantek2xx2Error> {
        let cmd: RawCommand = Self::cmd(FUNC_SCOPE_SETTING)
            .set_cmd(SCOPE_OFFSET_TIME)
            .set_val_u32(time_offset)
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2xx2Error::Usb {
                error,
                failed_action: "setting time offset",
            })
            .map(|_| ())
    }

    /// Makes the device trigger on a channel. The trigger level stays where
    /// it is on the screen, which is another voltage if the channels differ
    /// in scale, probe or position.
    pub fn set_trigger_source(&mut self, channel_no: usize) -> Result<(), Hantek2xx2Error> {
        Self::check_channel_no(channel_no)?;

        let cmd: RawCommand = Self::cmd(FUNC_SCOPE_SETTING)
            .set_cmd(SCOPE_TRIGGER_SOURCE)
            .set_val0((channel_no - 1) as u8)
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2xx2Error::Usb {
                error,
                failed_action: "setting trigger source",
            })
            .map(|_| ())
    }

    pub fn set_trigger_slope(
        &mut self,
        trigger_slope: TriggerSlope,
    ) -> Result<(), Hantek2xx2Error> {
        let cmd: RawCommand = Self::cmd(FUNC_SCOPE_SETTING)
            .set_cmd(SCOPE_TRIGGER_SLOPE)
            .set_val0(trigger_slope_code(&trigger_slope))
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2xx2Error::Usb {
                error,
                failed_action: "setting trigger slope",
            })
            .map(|_| ())
    }

    pub fn set_trigger_mode(&mut self, trigger_mode: TriggerMode) -> Result<(), Hantek2xx2Error> {
        let cmd: RawCommand = Self::cmd(FUNC_SCOPE_SETTING)
            .set_cmd(SCOPE_TRIGGER_MODE)
            .set_val0(trigger_mode_code(&trigger_mode))
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2xx2Error::Usb {
                error,
                failed_action: "setting trigger mode",
            })
            .map(|_| ())
    }

    /// Sets the trigger level in volts, as the screen of the device reads
    /// them: of the channel that is the trigger source, with its probe
    /// setting.
    ///
    /// The device keeps the level as a position on its screen, see
    /// [`Hantek2xx2::set_trigger_level`]. What that is in volts depends on
    /// the scale, the probe setting and the position of the channel: they
    /// are read from the device. A level that is not on the screen is an
    /// error.
    pub fn set_trigger_level_with_auto_adjustment(
        &mut self,
        trigger_level: f32,
    ) -> Result<(), Hantek2xx2Error> {
        if !trigger_level.is_finite() {
            return Err(Hantek2xx2Error::TriggerLevelAdjustmentError);
        }

        let settings = self.read_scope_settings()?;
        let channel = settings
            .channels
            .get(settings.trigger_source as usize)
            .ok_or(Hantek2xx2Error::TriggerLevelAdjustmentError)?;
        let position = trigger_level_position(channel, trigger_level)
            .ok_or(Hantek2xx2Error::TriggerLevelAdjustmentError)?;
        self.set_trigger_level(position.ok_or(Hantek2xx2Error::TriggerLevelAdjustmentError)?)
    }

    /// Sets the trigger level as the device keeps it: a position on the
    /// screen, 0 to 200, 100 being its middle, 25 units per division.
    ///
    /// The device triggers where the signal of the source channel crosses
    /// that position, so the level in volts is counted from the position of
    /// the channel. Moving the channel moves the level along.
    pub fn set_trigger_level(&mut self, trigger_level: u8) -> Result<(), Hantek2xx2Error> {
        let cmd: RawCommand = Self::cmd(FUNC_SCOPE_SETTING)
            .set_cmd(SCOPE_TRIGGER_LEVEL)
            .set_val0(trigger_level)
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2xx2Error::Usb {
                error,
                failed_action: "setting trigger level",
            })
            .map(|_| ())
    }

    // ==================================================================== DMM

    /// Selects what the multimeter measures. The device has to be switched to
    /// the multimeter with [`Hantek2xx2::set_device_function`] for it to
    /// measure anything.
    pub fn set_dmm_mode(&mut self, mode: DmmMode) -> Result<(), Hantek2xx2Error> {
        let cmd: RawCommand = Self::cmd(FUNC_DMM_SETTING)
            .set_cmd(mode as u8)
            .set_val0(0)
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map(|_| ())
            .map_err(|error| Hantek2xx2Error::Usb {
                error,
                failed_action: "setting multimeter mode",
            })
    }

    /// Reads what the multimeter shows.
    pub fn read_dmm(&mut self) -> Result<DmmReading, Hantek2xx2Error> {
        const FAILED_ACTION: &str = "reading multimeter";

        let cmd: RawCommand = Self::cmd(FUNC_DMM_READ).set_cmd(0).set_val0(0).into();
        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2xx2Error::Usb {
                error,
                failed_action: FAILED_ACTION,
            })?;

        let mut reply = [0u8; CAPTURE_PACKET];
        let len =
            self.usb
                .read(READ_ENDPOINT, &mut reply)
                .map_err(|error| Hantek2xx2Error::Usb {
                    error,
                    failed_action: FAILED_ACTION,
                })?;
        if len != DMM_REPLY_LEN
            || reply[0] != REPLY_MARKER
            || reply[1] as usize != DMM_REPLY_LEN - 3
            || reply[DMM_REPLY_LEN - 1] != REPLY_MARKER
        {
            return Err(Hantek2xx2Error::UnexpectedReply {
                failed_action: FAILED_ACTION,
            });
        }

        Ok(parse_dmm(&reply[..DMM_REPLY_LEN]))
    }

    // =================================================================== AWG

    pub fn set_awg_type(&mut self, awg_type: AwgType) -> Result<(), Hantek2xx2Error> {
        let cmd: RawCommand = Self::cmd(FUNC_AWG_SETTING)
            .set_cmd(AWG_TYPE)
            .set_val0(awg_type_code(&awg_type))
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2xx2Error::Usb {
                error,
                failed_action: "setting awg mode",
            })
            .map(|_| ())
    }

    /// Sets the frequency of the generator in Hz. The device takes it in any
    /// of its functions, and the models without a generator take it for the
    /// square they put out instead.
    pub fn set_awg_frequency(&mut self, frequency_hz: u32) -> Result<(), Hantek2xx2Error> {
        if frequency_hz == 0 {
            return Err(Hantek2xx2Error::InvalidArgument(
                "a frequency of 0 Hz".to_string(),
            ));
        }
        let cmd: RawCommand = Self::cmd(FUNC_AWG_SETTING)
            .set_cmd(AWG_FREQ)
            .set_val_u32(frequency_hz)
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2xx2Error::Usb {
                error,
                failed_action: "setting awg frequency",
            })
            .map(|_| ())
    }

    pub fn set_awg_amplitude(&mut self, amplitude: f32) -> Result<(), Hantek2xx2Error> {
        check_level("amplitude", amplitude)?;
        let (raw, sign) = awg_level_value(amplitude);
        let cmd: RawCommand = Self::cmd(FUNC_AWG_SETTING)
            .set_cmd(AWG_AMPLITUDE)
            .set_val_u16(raw, sign)
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2xx2Error::Usb {
                error,
                failed_action: "setting awg amplitude",
            })
            .map(|_| ())
    }

    pub fn set_awg_offset(&mut self, offset: f32) -> Result<(), Hantek2xx2Error> {
        check_level("offset", offset)?;
        let (raw, sign) = awg_level_value(offset);
        let cmd: RawCommand = Self::cmd(FUNC_AWG_SETTING)
            .set_cmd(AWG_OFFSET)
            .set_val_u16(raw, sign)
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2xx2Error::Usb {
                error,
                failed_action: "setting awg offset",
            })
            .map(|_| ())
    }

    /// Sets the part of the period that the square is high, 0 to 1. As with
    /// [`Self::set_awg_frequency`], the device takes it in any of its
    /// functions, the models without a generator too.
    pub fn set_awg_duty_square(&mut self, duty: f32) -> Result<(), Hantek2xx2Error> {
        check_duty("square duty", duty)?;
        let raw = (duty * 100.0).round() as u16;
        let cmd: RawCommand = Self::cmd(FUNC_AWG_SETTING)
            .set_cmd(AWG_SQUARE_DUTY)
            .set_val_u16(raw, 0)
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2xx2Error::Usb {
                error,
                failed_action: "setting awg square duty",
            })
            .map(|_| ())
    }

    pub fn set_awg_duty_ramp(&mut self, duty: f32) -> Result<(), Hantek2xx2Error> {
        check_duty("ramp duty", duty)?;
        let raw = (duty * 100.0).round() as u16;

        let cmd: RawCommand = Self::cmd(FUNC_AWG_SETTING)
            .set_cmd(AWG_RAMP_DUTY)
            .set_val_u16(raw, 0)
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2xx2Error::Usb {
                error,
                failed_action: "setting awg ramp duty",
            })
            .map(|_| ())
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
    ) -> Result<(), Hantek2xx2Error> {
        check_duty("trapezoid high", high)?;
        check_duty("trapezoid fall", low)?;
        check_duty("trapezoid rise", rise)?;
        // A little room for the sum of three values that are each rounded.
        if high + low + rise > 1.0 + 1e-6 {
            return Err(Hantek2xx2Error::InvalidArgument(format!(
                "trapezoid parts of {} together, at most 1",
                high + low + rise
            )));
        }
        let raw_high = (high * 100.0).round() as u8;
        let raw_low = (low * 100.0).round() as u8;
        let raw_rise = (rise * 100.0).round() as u8;

        let cmd: RawCommand = Self::cmd(FUNC_AWG_SETTING)
            .set_cmd(AWG_TRAP_DUTY)
            .set_val_u8(raw_rise, raw_high, raw_low, 0)
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2xx2Error::Usb {
                error,
                failed_action: "setting awg trapezoid duty",
            })
            .map(|_| ())
    }

    pub fn awg_start(&mut self) -> Result<(), Hantek2xx2Error> {
        let cmd: RawCommand = Self::cmd(FUNC_AWG_SETTING)
            .set_cmd(AWG_START_STOP)
            .set_val0(1)
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2xx2Error::Usb {
                error,
                failed_action: "awg start",
            })
            .map(|_| ())
    }

    pub fn awg_stop(&mut self) -> Result<(), Hantek2xx2Error> {
        let cmd: RawCommand = Self::cmd(FUNC_AWG_SETTING)
            .set_cmd(AWG_START_STOP)
            .set_val0(0)
            .into();

        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2xx2Error::Usb {
                error,
                failed_action: "awg stop",
            })
            .map(|_| ())
    }

    /// Asks the device for one of the generator settings: the bytes of its
    /// value.
    fn read_awg(&mut self, setting: u8) -> Result<[u8; 4], Hantek2xx2Error> {
        const FAILED_ACTION: &str = "reading generator settings";

        let cmd: RawCommand = Self::cmd(FUNC_AWG_READ).set_cmd(setting).set_val0(0).into();
        self.usb
            .write(WRITE_ENDPOINT, &cmd)
            .map_err(|error| Hantek2xx2Error::Usb {
                error,
                failed_action: FAILED_ACTION,
            })?;

        let mut reply = [0u8; CAPTURE_PACKET];
        let len =
            self.usb
                .read(READ_ENDPOINT, &mut reply)
                .map_err(|error| Hantek2xx2Error::Usb {
                    error,
                    failed_action: FAILED_ACTION,
                })?;
        // Marker, length, function group, command, value, marker.
        if len != AWG_REPLY_LEN || reply[0] != REPLY_MARKER || reply[2] != 2 || reply[3] != setting
        {
            return Err(Hantek2xx2Error::UnexpectedReply {
                failed_action: FAILED_ACTION,
            });
        }
        Ok([reply[4], reply[5], reply[6], reply[7]])
    }

    /// Reads the frequency the generator is set to, in Hz. On models without
    /// a generator that is the frequency of the square they put out.
    pub fn read_awg_frequency(&mut self) -> Result<u32, Hantek2xx2Error> {
        Ok(u32::from_le_bytes(self.read_awg(AWG_FREQ)?))
    }

    /// Reads the part of the period that the square of the generator is
    /// high, 0 to 1. On models without a generator that is of the square
    /// they put out.
    pub fn read_awg_duty_square(&mut self) -> Result<f32, Hantek2xx2Error> {
        Ok(self.read_awg(AWG_SQUARE_DUTY)?[0] as f32 / 100.0)
    }

    /// Reads the generator settings from the device. It answers on models
    /// without a generator as well.
    pub fn read_awg_settings(&mut self) -> Result<AwgReadback, Hantek2xx2Error> {
        let code = self.read_awg(AWG_TYPE)?[0];
        let awg_type = AwgType::my_iter()
            .find(|awg_type| awg_type_code(awg_type) == code)
            .ok_or(Hantek2xx2Error::UnexpectedReply {
                failed_action: "reading generator settings",
            })?;
        let frequency = u32::from_le_bytes(self.read_awg(AWG_FREQ)?);
        let amplitude = awg_level_volts(self.read_awg(AWG_AMPLITUDE)?);
        let offset = awg_level_volts(self.read_awg(AWG_OFFSET)?);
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

    // =============================================================== INTERNAL

    fn cmd(func: u16) -> HantekCommandBuilder {
        HantekCommandBuilder::new()
            .set_idx(IDX)
            .set_boh(BOH)
            .set_func(func)
            .set_last(0)
    }

    fn check_channel_no(channel_no: usize) -> Result<(), Hantek2xx2Error> {
        match channel_no {
            1 | 2 => Ok(()),
            _ => Err(Hantek2xx2Error::InvalidArgument(format!(
                "channel {channel_no}, there are channels 1 and 2"
            ))),
        }
    }
}

/// The text of a serial number as the device sends it. A device that was
/// never given one sends what its empty flash holds.
fn parse_serial(raw: &[u8]) -> Option<String> {
    let text: Vec<u8> = raw.iter().copied().take_while(|&byte| byte != 0).collect();
    if text.is_empty() || !text.iter().all(u8::is_ascii_graphic) {
        return None;
    }
    String::from_utf8(text).ok()
}

/// The name of the model, like `2C72`, the way the device puts it together
/// for its own screen: C or D by whether it has a generator, 42 or 72 by
/// what follows the dash of its serial number, 40 or 70. Where the serial
/// number does not tell, the name is `2Cx2` or `2Dx2`.
pub fn model_name(has_generator: bool, serial: Option<&str>) -> String {
    let letter = if has_generator { 'D' } else { 'C' };
    let bandwidth = serial.and_then(|serial| serial.split_once('-'));
    let digits = match bandwidth {
        Some((_, rest)) if rest.starts_with("70") => "72",
        Some((_, rest)) if rest.starts_with("40") => "42",
        _ => "x2",
    };
    format!("2{letter}{digits}")
}

/// Up to what frequency the inputs of a channel let a signal through with
/// the bandwidth limit on, in Hz, whatever the model.
pub const BANDWIDTH_LIMITED_HZ: f64 = 20e6;

/// Up to what frequency the inputs of a model let a signal through, in Hz:
/// the model as [`model_name`] names it. That of the wider one if the name
/// does not tell.
///
/// The device does not filter beyond that. For a slower time base it takes
/// every so-manieth sample and leaves the others out, it does not take
/// their mean: whatever the signal has above half of the sample rate is in
/// the capture, as something of a lower frequency.
pub fn model_bandwidth_hz(model: &str) -> f64 {
    if model.ends_with("42") { 40e6 } else { 70e6 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usb_errors() {
        let usb = |error| Hantek2xx2Error::Usb {
            error,
            failed_action: "capture read",
        };
        assert!(usb(UsbError::Timeout).is_timeout());
        assert!(!usb(UsbError::Timeout).is_device_gone());
        assert!(usb(UsbError::Disconnected).is_device_gone());
        assert!(usb(UsbError::Io).is_device_gone());
        assert!(!usb(UsbError::Busy).is_device_gone());
        assert!(!Hantek2xx2Error::CaptureNotReady.is_timeout());
        assert_eq!(
            usb(UsbError::Timeout).to_string(),
            "capture read: timed out"
        );
    }

    #[test]
    fn patch_replies() {
        assert_eq!(
            FirmwarePatch::from_reply(&[0x55, 6, 3, 0x50, 1, 0x05]),
            Some(FirmwarePatch {
                version: 1,
                capture_in_one: true,
                memory_read: false,
                restart_timing: true,
                reread: false,
            })
        );
        // What a stock firmware may send: an earlier reply once more.
        assert_eq!(FirmwarePatch::from_reply(&[0x55, 5, 3, 3, 0]), None);
        assert_eq!(FirmwarePatch::from_reply(&[]), None);
        assert_eq!(FirmwarePatch::from_reply(&[0; CAPTURE_PACKET]), None);

        assert_eq!(
            RestartTiming::from_reply(&[0x55, 7, 3, 0x51, 50, 50, 0]),
            Some(RestartTiming::STOCK)
        );
        assert_eq!(
            RestartTiming::from_reply(&[0x55, 7, 3, 0x51, 5, 10, 1]),
            Some(RestartTiming {
                pulse_ms: 5,
                settle_ms: 10,
                skip_off: true,
            })
        );
        assert_eq!(RestartTiming::from_reply(&[0x55, 6, 3, 0x50, 1, 7]), None);
    }

    #[test]
    fn model_names() {
        assert_eq!(model_name(true, Some("CN19010072001598-70")), "2D72");
        assert_eq!(model_name(false, Some("CN19010072001598-70")), "2C72");
        assert_eq!(model_name(false, Some("CN19010040001598-40")), "2C42");
        assert_eq!(model_name(true, Some("CN19010072001598")), "2Dx2");
        assert_eq!(model_bandwidth_hz("2C42"), 40e6);
        assert_eq!(model_bandwidth_hz("2D72"), 70e6);
        assert_eq!(model_bandwidth_hz("2Dx2"), 70e6);
        assert_eq!(model_name(false, Some("CN1901-7")), "2Cx2");
        assert_eq!(model_name(false, None), "2Cx2");
    }

    #[test]
    fn serial_numbers() {
        let mut raw = [0u8; SERIAL_LEN];
        assert_eq!(parse_serial(&raw), None);
        raw[..19].copy_from_slice(b"CN19010072001598-70");
        assert_eq!(parse_serial(&raw).as_deref(), Some("CN19010072001598-70"));
        assert_eq!(parse_serial(&[0xff; SERIAL_LEN]), None);
    }

    #[test]
    fn scope_settings_reply() {
        // As a 2C72 sent it, but for the time offset, which was 50.
        let reply = [
            0x55, 0x19, 0x00, 0x15, 0x01, 0x01, 0x00, 0x01, 0x06, 0x64, 0x01, 0x01, 0x00, 0x00,
            0x06, 0x31, 0x01, 0x00, 0x10, 0x16, 0xff, 0x01, 0x02, 0x01, 0x6c,
        ];
        let settings = parse_scope_settings(&reply);
        assert_eq!(
            settings.channels[1],
            RawChannelSettings {
                enabled: true,
                coupling: 1,
                probe: 0,
                bandwidth_limit: false,
                scale: 6,
                offset: 0x31,
            }
        );
        assert!(settings.running);
        assert_eq!(settings.time_scale, 0x10);
        assert_eq!(settings.time_offset, -234);
        assert_eq!(settings.trigger_source, 1);
        assert_eq!(settings.trigger_slope, 2);
        assert_eq!(settings.trigger_mode, 1);
        assert_eq!(settings.trigger_level, 108);
    }

    #[test]
    fn trigger_level_in_volts() {
        // 500 mV per division, x10 probe: 5 V per division, 0.2 V a unit.
        // The channel is a division below the middle of the screen.
        let channel = RawChannelSettings {
            enabled: true,
            coupling: SCOPE_VAL_COUPLING_DC,
            probe: SCOPE_VAL_PROBE_X10,
            bandwidth_limit: false,
            scale: SCOPE_VAL_SCALE_500mV,
            offset: 75,
        };
        let position = |volts| trigger_level_position(&channel, volts).unwrap();
        assert_eq!(position(0.0), Some(75));
        assert_eq!(position(5.0), Some(100));
        assert_eq!(position(-3.0), Some(60));
        assert_eq!(position(25.0), Some(200));
        assert_eq!(position(-15.0), Some(0));
        assert_eq!(position(25.2), None);
        assert_eq!(position(-15.2), None);

        let unknown = RawChannelSettings {
            scale: 0x55,
            ..channel
        };
        assert!(trigger_level_position(&unknown, 0.0).is_none());
    }

    #[test]
    fn channel_offset_in_volts() {
        // 500 mV per division, x10 probe: 5 V per division, 0.2 V a unit.
        let channel = RawChannelSettings {
            enabled: true,
            coupling: SCOPE_VAL_COUPLING_DC,
            probe: SCOPE_VAL_PROBE_X10,
            bandwidth_limit: false,
            scale: SCOPE_VAL_SCALE_500mV,
            offset: 75,
        };
        let position = |volts| channel_offset_position(&channel, volts);
        assert_eq!(position(0.0), Some(100));
        assert_eq!(position(5.0), Some(125));
        assert_eq!(position(-3.0), Some(85));
        // Rounded, not cut off.
        assert_eq!(position(-3.15), Some(84));
        assert_eq!(position(20.0), Some(200));
        assert_eq!(position(-20.0), Some(0));
        assert_eq!(position(20.2), None);
        assert_eq!(position(-20.2), None);

        let unknown = RawChannelSettings {
            probe: 0x55,
            ..channel
        };
        assert_eq!(channel_offset_position(&unknown, 0.0), None);
    }

    #[test]
    fn codes_in_order() {
        // Reading back takes the code for the place among the variants.
        let in_order = |codes: Vec<u8>| codes.iter().enumerate().all(|(i, &c)| c as usize == i);
        assert!(in_order(
            Coupling::my_iter().map(|v| coupling_code(&v)).collect()
        ));
        assert!(in_order(Probe::my_iter().map(|v| probe_code(&v)).collect()));
        assert!(in_order(Scale::my_iter().map(|v| scale_code(&v)).collect()));
        assert!(in_order(
            TimeScale::my_iter().map(|v| time_scale_code(&v)).collect()
        ));
        assert!(in_order(
            TriggerSlope::my_iter()
                .map(|v| trigger_slope_code(&v))
                .collect()
        ));
        assert!(in_order(
            TriggerMode::my_iter()
                .map(|v| trigger_mode_code(&v))
                .collect()
        ));
        assert!(in_order(
            AwgType::my_iter().map(|v| awg_type_code(&v)).collect()
        ));
        assert!(in_order(DmmMode::my_iter().map(|v| v as u8).collect()));
    }

    #[test]
    fn dmm_readings() {
        // DC volts, -12.34 V.
        let reply = [0x55, 11, 1, 5, 1, 1, 2, 1, 2, 3, 4, 0xff, 1, 0x55];
        let reading = parse_dmm(&reply);
        assert_eq!(reading.mode, Some(DmmMode::DcV));
        assert_eq!(reading.ac, Some(false));
        assert_eq!(reading.digits_string(), "-12.34");
        assert_eq!(reading.value(), Some(-12.34));
        assert_eq!(reading.unit, DmmUnit::Volt);

        // 1.5 kOhm.
        let reply = [0x55, 11, 1, 8, 0, 0, 3, 1, 5, 0, 0, 3, 2, 0x55];
        let reading = parse_dmm(&reply);
        assert_eq!(reading.digits_string(), "1.500");
        assert_eq!(reading.value(), Some(1500.0));

        // Overload has no value.
        let reply = [0x55, 11, 1, 8, 0, 0, 1, b' ', 0, b'L', 0, 3, 2, 0x55];
        let reading = parse_dmm(&reply);
        assert!(reading.is_overload());
        assert_eq!(reading.value(), None);
    }

    #[test]
    fn awg_levels() {
        assert_eq!(awg_level_value(1.234), (1234, 0));
        assert_eq!(awg_level_value(-0.5), (500, 1));
        // What is sent comes back the same, as the device keeps it.
        for volts in [0.0, 2.5, -2.5, -0.001, 1.234] {
            let (millivolts, sign) = awg_level_value(volts);
            let [low, high] = millivolts.to_le_bytes();
            assert_eq!(awg_level_volts([low, high, sign as u8, 0]), volts);
        }
    }

    #[test]
    fn time_offset_in_seconds() {
        let at = |scale, secs| time_offset_position(scale, secs);
        assert_eq!(at(SCOPE_VAL_SCALE_TIME_1ms, 0.0), Some(150));
        assert_eq!(at(SCOPE_VAL_SCALE_TIME_1ms, 1e-3), Some(175));
        assert_eq!(at(SCOPE_VAL_SCALE_TIME_1ms, -6e-3), Some(0));
        assert_eq!(at(SCOPE_VAL_SCALE_TIME_1ms, 6e-3), Some(300));
        assert_eq!(at(SCOPE_VAL_SCALE_TIME_1ms, 6.1e-3), None);
        // At the fastest time scale too, which counts as 0.
        assert_eq!(at(SCOPE_VAL_SCALE_TIME_5ns, -10e-9), Some(100));
        assert_eq!(at(SCOPE_VAL_SCALE_TIME_500s, 1000.0), Some(200));
        assert_eq!(at(0x55, 0.0), None);
    }
}
