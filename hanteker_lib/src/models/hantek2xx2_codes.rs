#![allow(non_upper_case_globals)]

pub(crate) const VENDOR_ID__2D42: u16 = 0x0483;
pub(crate) const PRODUCT_ID__2D42: u16 = 0x2d42;

pub(crate) const FUNC_SCOPE_SETTING: u16 = 0x0000;
/// Commands under this function make the device send a reply.
pub(crate) const FUNC_SCOPE_READ: u16 = 0x0100;
/// The commands under this function are the multimeter modes.
pub(crate) const FUNC_DMM_SETTING: u16 = 0x0001;
/// Makes the device send the multimeter reading, whatever the command.
pub(crate) const FUNC_DMM_READ: u16 = 0x0101;
pub(crate) const FUNC_AWG_SETTING: u16 = 0x0002;
/// The commands under this function are those of `FUNC_AWG_SETTING` up to
/// `AWG_TRAP_DUTY`: the device replies with what the setting is.
pub(crate) const FUNC_AWG_READ: u16 = 0x0102;
pub(crate) const FUNC_SCREEN_SETTING: u16 = 0x0003;
/// Command 0 under this function makes the device tell which of its
/// functions it is in, as a `SCREEN_VAL_`.
pub(crate) const FUNC_SCREEN_READ: u16 = 0x0103;

pub(crate) const SCOPE_ENABLE_CH1: u8 = 0x00;
pub(crate) const SCOPE_COUPLING_CH1: u8 = 0x01;
pub(crate) const SCOPE_PROBE_X_CH1: u8 = 0x02;
pub(crate) const SCOPE_BW_LIMIT_CH1: u8 = 0x03;
pub(crate) const SCOPE_SCALE_CH1: u8 = 0x04;
pub(crate) const SCOPE_OFFSET_CH1: u8 = 0x05;

pub(crate) const SCOPE_ENABLE_CH2: u8 = 0x06;
pub(crate) const SCOPE_COUPLING_CH2: u8 = 0x07;
pub(crate) const SCOPE_PROBE_X_CH2: u8 = 0x08;
pub(crate) const SCOPE_BW_LIMIT_CH2: u8 = 0x09;
pub(crate) const SCOPE_SCALE_CH2: u8 = 0x0A;
pub(crate) const SCOPE_OFFSET_CH2: u8 = 0x0B;

pub(crate) const SCOPE_START_STOP: u8 = 0x0C;

pub(crate) const SCOPE_SCALE_TIME: u8 = 0x0E;
pub(crate) const SCOPE_OFFSET_TIME: u8 = 0x0F;

pub(crate) const SCOPE_TRIGGER_SOURCE: u8 = 0x10;
pub(crate) const SCOPE_TRIGGER_SLOPE: u8 = 0x11;
pub(crate) const SCOPE_TRIGGER_MODE: u8 = 0x12;
/// The level is a position on the screen, 100 being its middle, 25 units
/// per division: where the signal of the source channel has to cross. The
/// device triggers once the signal has been 10 units beyond it on the one
/// side and gets to the other.
pub(crate) const SCOPE_TRIGGER_LEVEL: u8 = 0x14;

// Setting command 0x18 is the trigger level as 0x14, with the two bytes that
// follow it telling how many units below and above the level the signal has
// to have been, in place of the 10. Read from the firmware, never tried.

/// Setting command, without a value: what the Auto key of the device does.
/// The device does not answer until it is done.
pub(crate) const SCOPE_AUTO_SETTING: u8 = 0x13;

// Setting command 0x17 is the self-calibration of the device, the one in its
// menu. It is not to be sent by a program that does not mean exactly that,
// so it has no name here.

/// Read command: all of the scope settings.
pub(crate) const SCOPE_READ_SETTINGS: u8 = 0x15;
/// Read command: next packet of capture data.
///
/// The device keeps the position it is at and puts it back to the start
/// when it has sent the last packet. It is never to be asked for fewer
/// bytes than the position is at, nor for none: it then copies up to 255
/// bytes to its reply buffer of 64 and so over its own settings, the limits
/// of the trigger and cursor menus among them, and saves them like that.
/// Nor for more than 6144, which is what its buffer for the capture holds.
pub(crate) const SCOPE_START_RECV: u8 = 0x16;
/// Read command: all of the sample memory, about 3072 samples a channel at
/// 1 us per division, one channel after the other, in packets of 64 bytes
/// that the device sends without being asked for each.
///
/// Not used, because it does not arrive. The device puts the next packet in
/// its buffer without waiting for the host to take the one before: about
/// every second packet is lost, and many of the others have their end
/// overwritten with later samples. A host can not ask any faster than a
/// single large read does. In remote control the memory stays as it is, so
/// the pieces of many such reads can be put together, but nothing in them
/// tells where a piece belongs.
///
/// That is the firmware's doing: its loop fills and sends the packets one
/// right after the other. `firmware/README.md` has the details, the depth of
/// the memory, 3072 or 6144 samples a channel, and a patch of the firmware
/// with which the read arrives.
///
/// Only with [`FUNC_SCOPE_READ`]: with [`FUNC_SCOPE_SETTING`] the same number
/// is the self-calibration, which is never to be sent.
#[allow(dead_code)]
pub(crate) const SCOPE_READ_MEMORY: u8 = 0x17;

pub(crate) const SCOPE_VAL_COUPLING_AC: u8 = 0x00;
pub(crate) const SCOPE_VAL_COUPLING_DC: u8 = 0x01;
pub(crate) const SCOPE_VAL_COUPLING_GND: u8 = 0x02;

pub(crate) const SCOPE_VAL_PROBE_X1: u8 = 0x00;
pub(crate) const SCOPE_VAL_PROBE_X10: u8 = 0x01;
pub(crate) const SCOPE_VAL_PROBE_X100: u8 = 0x02;
pub(crate) const SCOPE_VAL_PROBE_X1000: u8 = 0x03;

pub(crate) const SCOPE_VAL_SCALE_10mV: u8 = 0x00;
pub(crate) const SCOPE_VAL_SCALE_20mV: u8 = 0x01;
pub(crate) const SCOPE_VAL_SCALE_50mV: u8 = 0x02;
pub(crate) const SCOPE_VAL_SCALE_100mV: u8 = 0x03;
pub(crate) const SCOPE_VAL_SCALE_200mV: u8 = 0x04;
pub(crate) const SCOPE_VAL_SCALE_500mV: u8 = 0x05;
pub(crate) const SCOPE_VAL_SCALE_1V: u8 = 0x06;
pub(crate) const SCOPE_VAL_SCALE_2V: u8 = 0x07;
pub(crate) const SCOPE_VAL_SCALE_5V: u8 = 0x08;
pub(crate) const SCOPE_VAL_SCALE_10V: u8 = 0x09;

pub(crate) const SCOPE_VAL_SCALE_TIME_5ns: u8 = 0x00;
pub(crate) const SCOPE_VAL_SCALE_TIME_10ns: u8 = 0x01;
pub(crate) const SCOPE_VAL_SCALE_TIME_20ns: u8 = 0x02;
pub(crate) const SCOPE_VAL_SCALE_TIME_50ns: u8 = 0x03;
pub(crate) const SCOPE_VAL_SCALE_TIME_100ns: u8 = 0x04;
pub(crate) const SCOPE_VAL_SCALE_TIME_200ns: u8 = 0x05;
pub(crate) const SCOPE_VAL_SCALE_TIME_500ns: u8 = 0x06;
pub(crate) const SCOPE_VAL_SCALE_TIME_1us: u8 = 0x07;
pub(crate) const SCOPE_VAL_SCALE_TIME_2us: u8 = 0x08;
pub(crate) const SCOPE_VAL_SCALE_TIME_5us: u8 = 0x09;
pub(crate) const SCOPE_VAL_SCALE_TIME_10us: u8 = 0x0a;
pub(crate) const SCOPE_VAL_SCALE_TIME_20us: u8 = 0x0b;
pub(crate) const SCOPE_VAL_SCALE_TIME_50us: u8 = 0x0c;
pub(crate) const SCOPE_VAL_SCALE_TIME_100us: u8 = 0x0d;
pub(crate) const SCOPE_VAL_SCALE_TIME_200us: u8 = 0x0e;
pub(crate) const SCOPE_VAL_SCALE_TIME_500us: u8 = 0x0f;
pub(crate) const SCOPE_VAL_SCALE_TIME_1ms: u8 = 0x10;
pub(crate) const SCOPE_VAL_SCALE_TIME_2ms: u8 = 0x11;
pub(crate) const SCOPE_VAL_SCALE_TIME_5ms: u8 = 0x12;
pub(crate) const SCOPE_VAL_SCALE_TIME_10ms: u8 = 0x13;
pub(crate) const SCOPE_VAL_SCALE_TIME_20ms: u8 = 0x14;
pub(crate) const SCOPE_VAL_SCALE_TIME_50ms: u8 = 0x15;
pub(crate) const SCOPE_VAL_SCALE_TIME_100ms: u8 = 0x16;
pub(crate) const SCOPE_VAL_SCALE_TIME_200ms: u8 = 0x17;
pub(crate) const SCOPE_VAL_SCALE_TIME_500ms: u8 = 0x18;
pub(crate) const SCOPE_VAL_SCALE_TIME_1s: u8 = 0x19;
pub(crate) const SCOPE_VAL_SCALE_TIME_2s: u8 = 0x1a;
pub(crate) const SCOPE_VAL_SCALE_TIME_5s: u8 = 0x1b;
pub(crate) const SCOPE_VAL_SCALE_TIME_10s: u8 = 0x1c;
pub(crate) const SCOPE_VAL_SCALE_TIME_20s: u8 = 0x1d;
pub(crate) const SCOPE_VAL_SCALE_TIME_50s: u8 = 0x1e;
pub(crate) const SCOPE_VAL_SCALE_TIME_100s: u8 = 0x1f;
pub(crate) const SCOPE_VAL_SCALE_TIME_200s: u8 = 0x20;
pub(crate) const SCOPE_VAL_SCALE_TIME_500s: u8 = 0x21;

pub(crate) const SCOPE_VAL_TRIGGER_SLOPE_RISING: u8 = 0x00;
pub(crate) const SCOPE_VAL_TRIGGER_SLOPE_FALLING: u8 = 0x01;
pub(crate) const SCOPE_VAL_TRIGGER_SLOPE_BOTH: u8 = 0x02;

pub(crate) const SCOPE_VAL_TRIGGER_MODE_AUTO: u8 = 0x00;
pub(crate) const SCOPE_VAL_TRIGGER_MODE_NORMAL: u8 = 0x01;
pub(crate) const SCOPE_VAL_TRIGGER_MODE_SINGLE: u8 = 0x02;

pub(crate) const AWG_TYPE: u8 = 0x00;
pub(crate) const AWG_FREQ: u8 = 0x01;
pub(crate) const AWG_AMPLITUDE: u8 = 0x02;
pub(crate) const AWG_OFFSET: u8 = 0x03;
pub(crate) const AWG_SQUARE_DUTY: u8 = 0x04;
pub(crate) const AWG_RAMP_DUTY: u8 = 0x05;
pub(crate) const AWG_TRAP_DUTY: u8 = 0x06;
pub(crate) const AWG_START_STOP: u8 = 0x08;

pub(crate) const AWG_VAL_TYPE_SQUARE: u8 = 0x00;
pub(crate) const AWG_VAL_TYPE_RAMP: u8 = 0x01;
pub(crate) const AWG_VAL_TYPE_SIN: u8 = 0x02;
pub(crate) const AWG_VAL_TYPE_TRAP: u8 = 0x03;
pub(crate) const AWG_VAL_TYPE_ARB1: u8 = 0x04;
pub(crate) const AWG_VAL_TYPE_ARB2: u8 = 0x05;
pub(crate) const AWG_VAL_TYPE_ARB3: u8 = 0x06;
pub(crate) const AWG_VAL_TYPE_ARB4: u8 = 0x07;

/// Setting command: remote control. While it is on the device does not act
/// on its keys and does not update its screen, but queues the keys.
pub(crate) const SCREEN_REMOTE: u8 = 0x05;
/// Read command: the keys pressed since the last time, in remote control.
pub(crate) const SCREEN_READ_KEYS: u8 = 0x06;
/// Read command: whether the device has a generator, 1 or 0. The device
/// finds that out from its hardware when it is switched on. The reply names
/// its command 3, not 7.
pub(crate) const SCREEN_READ_HAS_AWG: u8 = 0x07;
pub(crate) const SCREEN_REPLY_HAS_AWG: u8 = 0x03;
/// Read command: the serial number, 32 bytes of text filled up with zeros,
/// and a few bytes after them that mean nothing.
pub(crate) const SCREEN_READ_SERIAL: u8 = 0x09;

// What follows is not of Hantek's firmware but of the patch for it that is
// in `firmware/` of this repository: `firmware/README.md` tells all of it.

/// Read command of the patch: its version and a bit for each thing it can
/// do. The stock firmware does not know the command and sends its last
/// reply once more.
pub(crate) const SCREEN_READ_PATCH: u8 = 0x50;
/// The patch sends a whole capture for one request that has
/// [`SCOPE_CAPTURE_IN_ONE`] as its last byte.
pub(crate) const PATCH_CAPTURE_IN_ONE: u8 = 0x01;
/// With the patch the read of the sample memory works.
pub(crate) const PATCH_MEMORY_READ: u8 = 0x02;
/// The patch knows [`SCREEN_READ_RESTART`].
pub(crate) const PATCH_RESTART_TIMING: u8 = 0x04;
/// The patch asks the FPGA of the device again where it did not answer: a
/// capture that is all 255, one in two hundred, is not sent any more.
pub(crate) const PATCH_REREAD: u8 = 0x08;
/// Read command of the patch: how the device pulses the relays of its
/// inputs when it starts the scope again after a capture was read. The
/// reply has the length of the pulse and of the waiting after it, in ms,
/// and flags. With [`RESTART_SET`] as the fourth value the first three are
/// taken over before: pulse, waiting, flags. A pulse or a waiting of 0 gives
/// the timing of the stock firmware.
pub(crate) const SCREEN_READ_RESTART: u8 = 0x51;
pub(crate) const RESTART_SET: u8 = 0x5a;
/// Flag of the timing: no pulse for a channel that is off.
pub(crate) const RESTART_SKIP_OFF: u8 = 0x01;
/// The last byte of the command that reads a capture, for the patch.
pub(crate) const SCOPE_CAPTURE_IN_ONE: u8 = 0x01;

pub(crate) const SCREEN_VAL_SCOPE: u8 = 0x00;
pub(crate) const SCREEN_VAL_DMM: u8 = 0x01;
pub(crate) const SCREEN_VAL_AWG: u8 = 0x02;
