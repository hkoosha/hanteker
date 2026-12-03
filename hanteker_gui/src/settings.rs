//! UI-side copy of the device settings.
//!
//! The device protocol is write-only: settings can not be read back. So the
//! GUI keeps the desired state here, pushes all of it on connect and pushes
//! differences afterwards.

use std::fmt::Display;

use hanteker_lib::device::cfg::{
    AwgType, Coupling, DeviceFunction, Probe, Scale, TimeScale, TriggerMode, TriggerSlope,
};
use hanteker_lib::models::hantek2d42::{
    AWG_MAX_LEVEL, AwgReadback, Hantek2D42, Hantek2D42Error, RawScopeSettings,
};

pub const NUM_CHANNELS: usize = 2;

/// Vertical divisions on screen, and device units per division.
pub const V_DIVS: f32 = 8.0;
/// Horizontal divisions on the screen of the device.
pub const H_DIVS: f32 = 12.0;
/// Captured samples per horizontal division, down to the time base at which
/// the device samples as fast as it can: see [`samples_per_div`].
pub const SAMPLES_PER_DIV: usize = 100;
/// The time between two samples at the time bases too fast for
/// [`SAMPLES_PER_DIV`], in seconds: 250 million samples per second.
const FASTEST_SAMPLE_SECS: f64 = 4e-9;
/// The slowest of these time bases is below this many seconds per division.
const FASTEST_SAMPLED_SECS: f64 = 500e-9;
/// Device units per division, for offsets and trigger level.
pub const UNITS_PER_DIV: f32 = 25.0;

pub type Action = Box<dyn FnOnce(&mut Hantek2D42) -> Result<(), Hantek2D42Error> + Send>;

#[derive(Clone, PartialEq)]
pub struct ChannelSettings {
    pub enabled: bool,
    pub coupling: Coupling,
    pub probe: Probe,
    pub scale: Scale,
    /// Vertical position, in divisions from screen centre.
    pub offset_div: f32,
    pub bw_limit: bool,
}

#[derive(Clone, PartialEq)]
pub struct Settings {
    pub function: DeviceFunction,
    pub channels: [ChannelSettings; NUM_CHANNELS],
    pub time_scale: TimeScale,
    /// Horizontal position, in divisions from screen centre.
    pub time_offset_div: f32,
    /// 1-based channel number.
    pub trigger_source: usize,
    pub trigger_slope: TriggerSlope,
    pub trigger_mode: TriggerMode,
    /// Trigger level, in divisions from screen centre.
    pub trigger_level_div: f32,
}

impl Default for Settings {
    fn default() -> Self {
        let channel = |enabled| ChannelSettings {
            enabled,
            coupling: Coupling::DC,
            probe: Probe::X1,
            scale: Scale::v1,
            offset_div: 0.0,
            bw_limit: false,
        };
        Self {
            function: DeviceFunction::Scope,
            channels: [channel(true), channel(false)],
            time_scale: TimeScale::ms1,
            time_offset_div: 0.0,
            trigger_source: 1,
            trigger_slope: TriggerSlope::Rising,
            trigger_mode: TriggerMode::Auto,
            trigger_level_div: 0.0,
        }
    }
}

fn div_to_units(div: f32, half_span_divs: f32) -> f32 {
    ((div + half_span_divs) * UNITS_PER_DIV)
        .round()
        .clamp(0.0, 2.0 * half_span_divs * UNITS_PER_DIV)
}

fn units_to_div(units: u8, half_span_divs: f32) -> f32 {
    units as f32 / UNITS_PER_DIV - half_span_divs
}

/// Takes over a position the device reports, unless it is the one known
/// here already: the controls round a little differently, and a value that
/// changes by that would be sent to the device again, over and over.
fn take_units(div: &mut f32, units: u8, half_span_divs: f32) {
    if div_to_units(*div, half_span_divs) != units as f32 {
        *div = units_to_div(units, half_span_divs);
    }
}

impl Settings {
    /// Takes over what the device reports now, after `apply_raw` has been
    /// used once.
    ///
    /// But for whether the channels are on if the scope is stopped: it then
    /// reports the channels of the capture it holds. A channel turned on or
    /// off meanwhile, here or with its keys, it does not tell before it is
    /// started. What is known here is the better guess then.
    pub fn follow_raw(&mut self, raw: &RawScopeSettings) {
        let enabled: Vec<bool> = self.channels.iter().map(|c| c.enabled).collect();
        self.apply_raw(raw);
        if !raw.running {
            for (channel, enabled) in self.channels.iter_mut().zip(enabled) {
                channel.enabled = enabled;
            }
        }
    }

    /// Takes over what the device reports. Values this program does not know
    /// are left as they are; they get sent to the device with the next sync.
    pub fn apply_raw(&mut self, raw: &RawScopeSettings) {
        for (channel, raw) in self.channels.iter_mut().zip(&raw.channels) {
            channel.enabled = raw.enabled;
            channel.bw_limit = raw.bandwidth_limit;
            take_units(&mut channel.offset_div, raw.offset, V_DIVS / 2.0);
            if let Some(v) = Coupling::my_iter().nth(raw.coupling as usize) {
                channel.coupling = v;
            }
            if let Some(v) = Probe::my_iter().nth(raw.probe as usize) {
                channel.probe = v;
            }
            if let Some(v) = Scale::my_iter().nth(raw.scale as usize) {
                channel.scale = v;
            }
        }
        if let Some(v) = TimeScale::my_iter().nth(raw.time_scale as usize) {
            self.time_scale = v;
        }
        // The device can have its trigger point beyond the edges of the
        // screen, the controls here can not.
        let limit = (H_DIVS * UNITS_PER_DIV) as i16;
        let reported = raw.time_offset.clamp(0, limit) as f32;
        if div_to_units(self.time_offset_div, H_DIVS / 2.0) != reported {
            self.time_offset_div = reported / UNITS_PER_DIV - H_DIVS / 2.0;
        }
        if (raw.trigger_source as usize) < NUM_CHANNELS {
            self.trigger_source = raw.trigger_source as usize + 1;
        }
        if let Some(v) = TriggerSlope::my_iter().nth(raw.trigger_slope as usize) {
            self.trigger_slope = v;
        }
        if let Some(v) = TriggerMode::my_iter().nth(raw.trigger_mode as usize) {
            self.trigger_mode = v;
        }
        take_units(&mut self.trigger_level_div, raw.trigger_level, V_DIVS / 2.0);
    }

    pub fn enabled_channels(&self) -> Vec<usize> {
        (1..=NUM_CHANNELS)
            .filter(|ch| self.channels[ch - 1].enabled)
            .collect()
    }

    /// Device commands needed to get from `old` to `self`. With `old == None`
    /// everything is sent.
    pub fn diff(&self, old: Option<&Settings>) -> Vec<Action> {
        let mut actions: Vec<Action> = Vec::new();

        macro_rules! changed {
            ($($field:tt)+) => {
                old.map_or(true, |old| old.$($field)+ != self.$($field)+)
            };
        }

        // Positions count as changed only if the device would see it: the
        // controls round what the device reported a little differently.
        macro_rules! moved {
            ($span:expr, $($field:tt)+) => {
                old.map_or(true, |old| {
                    div_to_units(old.$($field)+, $span) != div_to_units(self.$($field)+, $span)
                })
            };
        }

        if changed!(function) {
            let v = self.function.clone();
            actions.push(Box::new(move |d| d.set_device_function(v)));
        }

        for idx in 0..NUM_CHANNELS {
            let ch = idx + 1;
            if changed!(channels[idx].coupling) {
                let v = self.channels[idx].coupling.clone();
                actions.push(Box::new(move |d| d.set_channel_coupling(ch, v)));
            }
            if changed!(channels[idx].probe) {
                let v = self.channels[idx].probe.clone();
                actions.push(Box::new(move |d| d.set_channel_probe(ch, v)));
            }
            if changed!(channels[idx].scale) {
                let v = self.channels[idx].scale.clone();
                actions.push(Box::new(move |d| d.set_channel_scale(ch, v)));
            }
            if moved!(V_DIVS / 2.0, channels[idx].offset_div) {
                let v = div_to_units(self.channels[idx].offset_div, V_DIVS / 2.0) as u8;
                actions.push(Box::new(move |d| d.set_channel_offset(ch, v)));
            }
            if changed!(channels[idx].bw_limit) {
                let v = self.channels[idx].bw_limit;
                actions.push(Box::new(move |d| match v {
                    true => d.channel_enable_bandwidth_limit(ch),
                    false => d.channel_disable_bandwidth_limit(ch),
                }));
            }
            if changed!(channels[idx].enabled) {
                let v = self.channels[idx].enabled;
                actions.push(Box::new(move |d| match v {
                    true => d.enable_channel(ch),
                    false => d.disable_channel(ch),
                }));
            }
        }

        if changed!(time_scale) {
            let v = self.time_scale.clone();
            actions.push(Box::new(move |d| d.set_time_scale(v)));
        }
        if moved!(H_DIVS / 2.0, time_offset_div) {
            let v = div_to_units(self.time_offset_div, H_DIVS / 2.0) as u32;
            actions.push(Box::new(move |d| d.set_time_offset(v)));
        }
        if changed!(trigger_source) {
            let v = self.trigger_source;
            actions.push(Box::new(move |d| d.set_trigger_source(v)));
        }
        if changed!(trigger_slope) {
            let v = self.trigger_slope.clone();
            actions.push(Box::new(move |d| d.set_trigger_slope(v)));
        }
        if changed!(trigger_mode) {
            let v = self.trigger_mode.clone();
            actions.push(Box::new(move |d| d.set_trigger_mode(v)));
        }
        if moved!(V_DIVS / 2.0, trigger_level_div) {
            let v = div_to_units(self.trigger_level_div, V_DIVS / 2.0) as u8;
            actions.push(Box::new(move |d| d.set_trigger_level(v)));
        }

        actions
    }
}

/// Signal generator settings. Unlike [`Settings`] these are never pushed as
/// a whole: they are taken from the device when it is switched to the
/// generator, and changes are sent from then on.
#[derive(Clone, PartialEq, Debug)]
pub struct AwgSettings {
    pub waveform: AwgType,
    pub frequency_hz: u32,
    pub amplitude_v: f32,
    pub offset_v: f32,
    /// The part of a period the square wave is high, in percent: the device
    /// takes whole percents, here and below.
    pub duty_square: u8,
    /// The part of a period the ramp rises.
    pub duty_ramp: u8,
    /// The parts of a period the trapezoid rises, is high and falls. It is
    /// low for the rest.
    pub trap_rise: u8,
    pub trap_high: u8,
    pub trap_fall: u8,
}

impl Default for AwgSettings {
    fn default() -> Self {
        Self {
            waveform: AwgType::Sin,
            frequency_hz: 1000,
            amplitude_v: 1.0,
            offset_v: 0.0,
            duty_square: 50,
            duty_ramp: 50,
            trap_rise: 25,
            trap_high: 25,
            trap_fall: 25,
        }
    }
}

fn percent(part: f32) -> u8 {
    (part * 100.0).round().clamp(0.0, 100.0) as u8
}

fn millivolts(volts: f32) -> f32 {
    (volts * 1000.0).round() / 1000.0
}

impl AwgSettings {
    /// What the device reports.
    pub fn from_readback(read: &AwgReadback) -> Self {
        let rise = percent(read.trap_rise);
        let high = percent(read.trap_high);
        let low = percent(read.trap_low);
        let mut settings = Self {
            waveform: read.awg_type.clone(),
            frequency_hz: read.frequency,
            amplitude_v: read.amplitude,
            offset_v: read.offset,
            duty_square: percent(read.duty_square),
            duty_ramp: percent(read.duty_ramp),
            trap_rise: rise,
            trap_high: high,
            trap_fall: 100u8
                .saturating_sub(rise)
                .saturating_sub(high)
                .saturating_sub(low),
        };
        settings.limit();
        settings
    }

    /// Takes over what was changed on the device since these settings were
    /// sent to it.
    ///
    /// The device cuts the numbers off when reporting, so a value just below
    /// the one sent is the one sent. And it only works out the low part of
    /// the trapezoid when that is set with its own keys: as long as the other
    /// parts are those sent, the falling part is taken to be as well.
    pub fn follow(&mut self, read: &AwgReadback) {
        let read = Self::from_readback(read);
        let near = |a: u8, b: u8| a.abs_diff(b) <= 1;

        self.waveform = read.waveform;
        // Above 16 MHz the frequency goes over the wire in steps of 2 Hz.
        if self.frequency_hz.abs_diff(read.frequency_hz) > 1 {
            self.frequency_hz = read.frequency_hz;
        }
        if (self.amplitude_v - read.amplitude_v).abs() > 0.0015 {
            self.amplitude_v = read.amplitude_v;
        }
        if (self.offset_v - read.offset_v).abs() > 0.0015 {
            self.offset_v = read.offset_v;
        }
        if !near(self.duty_square, read.duty_square) {
            self.duty_square = read.duty_square;
        }
        if !near(self.duty_ramp, read.duty_ramp) {
            self.duty_ramp = read.duty_ramp;
        }
        if !near(self.trap_rise, read.trap_rise) || !near(self.trap_high, read.trap_high) {
            self.trap_rise = read.trap_rise;
            self.trap_high = read.trap_high;
            self.trap_fall = read.trap_fall;
        }
        self.limit();
    }

    /// Brings the settings within what the device lets choose with its own
    /// keys. It checks nothing of what it is sent.
    pub fn limit(&mut self) {
        let max = self.waveform.max_frequency();
        // The library sends the frequency as a float.
        self.frequency_hz = (self.frequency_hz.clamp(1, max) as f32) as u32;
        self.amplitude_v = millivolts(self.amplitude_v.clamp(0.0, AWG_MAX_LEVEL));
        let room = AWG_MAX_LEVEL - self.amplitude_v;
        self.offset_v = millivolts(self.offset_v.clamp(-room, room));
        self.duty_square = self.duty_square.min(100);
        self.duty_ramp = self.duty_ramp.min(100);
        self.trap_rise = self.trap_rise.min(100);
        self.trap_high = self.trap_high.min(100 - self.trap_rise);
        self.trap_fall = self.trap_fall.min(100 - self.trap_rise - self.trap_high);
    }

    /// The part of a period the trapezoid is low.
    pub fn trap_low(&self) -> u8 {
        100u8
            .saturating_sub(self.trap_rise)
            .saturating_sub(self.trap_high)
            .saturating_sub(self.trap_fall)
    }

    /// Device actions that bring the device from `applied` to `self`; all of
    /// the settings if `applied` is `None`.
    pub fn diff(&self, applied: Option<&Self>) -> Vec<Action> {
        let mut actions: Vec<Action> = Vec::new();
        let changed = |get: fn(&Self) -> f64| applied.is_none_or(|a| get(a) != get(self));

        if applied.is_none_or(|a| a.waveform != self.waveform) {
            let waveform = self.waveform.clone();
            actions.push(Box::new(move |d| d.set_awg_type(waveform)));
        }
        if changed(|s| s.frequency_hz as f64) {
            let frequency = self.frequency_hz as f32;
            actions.push(Box::new(move |d| d.set_awg_frequency(frequency)));
        }
        if changed(|s| s.amplitude_v as f64) {
            let amplitude = self.amplitude_v;
            actions.push(Box::new(move |d| d.set_awg_amplitude(amplitude)));
        }
        if changed(|s| s.offset_v as f64) {
            let offset = self.offset_v;
            actions.push(Box::new(move |d| d.set_awg_offset(offset)));
        }
        if changed(|s| s.duty_square as f64) {
            let duty = self.duty_square as f32 / 100.0;
            actions.push(Box::new(move |d| d.set_awg_duty_square(duty)));
        }
        if changed(|s| s.duty_ramp as f64) {
            let duty = self.duty_ramp as f32 / 100.0;
            actions.push(Box::new(move |d| d.set_awg_duty_ramp(duty)));
        }
        if changed(|s| s.trap_rise as f64)
            || changed(|s| s.trap_high as f64)
            || changed(|s| s.trap_fall as f64)
        {
            let rise = self.trap_rise as f32 / 100.0;
            let high = self.trap_high as f32 / 100.0;
            let fall = self.trap_fall as f32 / 100.0;
            // What the library calls low is the falling part.
            actions.push(Box::new(move |d| d.set_awg_duty_trap(high, fall, rise)));
        }
        actions
    }

    /// The shape of the waveform: its level, -1 to 1, at `phase`, 0 to 1 of a
    /// period. This is how the device computes it. `None` for the arbitrary
    /// waveforms, which only the device knows.
    pub fn shape(&self, phase: f32) -> Option<f32> {
        // From -1 to 1 over `length`, at `at` of it.
        let slope = |at: f32, length: f32| {
            if length > 0.0 {
                -1.0 + 2.0 * at / length
            } else {
                1.0
            }
        };
        match self.waveform {
            AwgType::Square => Some(if phase < self.duty_square as f32 / 100.0 {
                1.0
            } else {
                -1.0
            }),
            AwgType::Ramp => {
                let rise = self.duty_ramp as f32 / 100.0;
                Some(if phase < rise {
                    slope(phase, rise)
                } else {
                    -slope(phase - rise, 1.0 - rise)
                })
            }
            AwgType::Sin => Some((phase * std::f32::consts::TAU).sin()),
            AwgType::Trap => {
                let rise = self.trap_rise as f32 / 100.0;
                let high = self.trap_high as f32 / 100.0;
                let fall = self.trap_fall as f32 / 100.0;
                Some(if phase < rise {
                    slope(phase, rise)
                } else if phase < rise + high {
                    1.0
                } else if phase < rise + high + fall {
                    -slope(phase - rise - high, fall)
                } else {
                    -1.0
                })
            }
            _ => None,
        }
    }
}

/// Volts per division for a scale setting.
pub fn scale_volts(scale: &Scale) -> f32 {
    scale.raw_value()
}

pub fn probe_factor(probe: &Probe) -> f32 {
    match probe {
        Probe::X1 => 1.0,
        Probe::X10 => 10.0,
        Probe::X100 => 100.0,
        Probe::X1000 => 1000.0,
    }
}

/// Turns the library's identifier-like names (`mv500`, `us20`) into `500 mV`,
/// `20 µs`.
/// Seconds per horizontal division.
pub fn time_scale_secs(scale: &TimeScale) -> f64 {
    // The names are the unit followed by the number: `us20`.
    let raw = scale.to_string();
    let split = raw.find(|c: char| c.is_ascii_digit()).unwrap_or(raw.len());
    let (unit, number) = raw.split_at(split);
    let factor = match unit {
        "ns" => 1e-9,
        "us" => 1e-6,
        "ms" => 1e-3,
        _ => 1.0,
    };
    number.parse::<f64>().unwrap_or(1.0) * factor
}

/// Captured samples per horizontal division at a time base.
///
/// Below 500 ns per division the device can not sample any faster. It still
/// sends as many samples, around the centre of the screen, of which fewer and
/// fewer are on the screen: one and a quarter per division at 5 ns.
pub fn samples_per_div(scale: &TimeScale) -> f32 {
    let secs = time_scale_secs(scale);
    if secs < FASTEST_SAMPLED_SECS {
        (secs / FASTEST_SAMPLE_SECS) as f32
    } else {
        SAMPLES_PER_DIV as f32
    }
}

/// Samples the device takes for a capture: more than the screen shows.
const MEMORY_SAMPLES: f64 = 3072.0;

/// What a capture takes the device on top of the sampling.
const CAPTURE_OVERHEAD_SECS: f64 = 0.25;

/// How long the device takes for a capture at a time base, as measured from
/// 1 ms to 500 ms per division. It fills all of its memory before it hands
/// out anything, two and a half screens of it, and nothing of a capture can
/// be had before it is complete.
pub fn capture_secs(scale: &TimeScale) -> f64 {
    let secs_per_sample = time_scale_secs(scale) / samples_per_div(scale) as f64;
    MEMORY_SAMPLES * secs_per_sample + CAPTURE_OVERHEAD_SECS
}

/// A time to wait, the way one says it: "15 s", "5 min 07 s", "4 h 16 min".
pub fn format_wait(secs: f64) -> String {
    let secs = secs.max(0.0).round() as u64;
    if secs < 60 {
        format!("{} s", secs)
    } else if secs < 3600 {
        format!("{} min {:02} s", secs / 60, secs % 60)
    } else {
        format!("{} h {:02} min", secs / 3600, secs % 3600 / 60)
    }
}

pub fn pretty_unit(value: &impl Display) -> String {
    let raw = value.to_string();
    let split = raw.find(|c: char| c.is_ascii_digit()).unwrap_or(raw.len());
    let (unit, number) = raw.split_at(split);
    let unit = match unit {
        "mv" => "mV",
        "v" => "V",
        "ns" => "ns",
        "us" => "µs",
        "ms" => "ms",
        "s" => "s",
        _ => return raw,
    };
    format!("{} {}", number, unit)
}

/// What a division of a channel is worth with its probe, the way the device
/// shows it: `10 V` for 1 V with a x10 probe.
pub fn format_scale(scale: &Scale, probe: &Probe) -> String {
    let millivolts = (scale_volts(scale) * probe_factor(probe) * 1000.0).round() as u64;
    match millivolts {
        0..1_000 => format!("{} mV", millivolts),
        1_000..1_000_000 => format!("{} V", millivolts / 1_000),
        _ => format!("{} kV", millivolts / 1_000_000),
    }
}

pub fn format_volts(volts: f32) -> String {
    let abs = volts.abs();
    if abs < 1.0 {
        format!("{:.0} mV", volts * 1000.0)
    } else if abs < 10.0 {
        format!("{:.2} V", volts)
    } else {
        format!("{:.1} V", volts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hanteker_lib::models::hantek2d42::RawChannelSettings;

    fn readback(settings: &AwgSettings) -> AwgReadback {
        AwgReadback {
            awg_type: settings.waveform.clone(),
            frequency: settings.frequency_hz,
            amplitude: settings.amplitude_v,
            offset: settings.offset_v,
            duty_square: settings.duty_square as f32 / 100.0,
            duty_ramp: settings.duty_ramp as f32 / 100.0,
            trap_rise: settings.trap_rise as f32 / 100.0,
            trap_high: settings.trap_high as f32 / 100.0,
            trap_low: settings.trap_low() as f32 / 100.0,
        }
    }

    #[test]
    fn scales_with_probes() {
        assert_eq!(format_scale(&Scale::mv10, &Probe::X1), "10 mV");
        assert_eq!(format_scale(&Scale::mv100, &Probe::X10), "1 V");
        assert_eq!(format_scale(&Scale::v1, &Probe::X10), "10 V");
        assert_eq!(format_scale(&Scale::mv500, &Probe::X100), "50 V");
        assert_eq!(format_scale(&Scale::v1, &Probe::X1000), "1 kV");
        assert_eq!(format_scale(&Scale::v10, &Probe::X1000), "10 kV");
    }

    #[test]
    fn awg_limits() {
        let mut awg = AwgSettings {
            waveform: AwgType::Ramp,
            frequency_hz: 30_000_000,
            amplitude_v: 2.0,
            offset_v: -1.0,
            trap_rise: 60,
            trap_high: 30,
            trap_fall: 30,
            ..AwgSettings::default()
        };
        awg.limit();
        assert_eq!(awg.frequency_hz, 1_000_000);
        assert_eq!(awg.amplitude_v, 2.0);
        assert_eq!(awg.offset_v, -0.5);
        assert_eq!((awg.trap_rise, awg.trap_high, awg.trap_fall), (60, 30, 10));
        assert_eq!(awg.trap_low(), 0);
    }

    #[test]
    fn awg_diff() {
        let awg = AwgSettings::default();
        assert_eq!(awg.diff(None).len(), 7);
        assert!(awg.diff(Some(&awg)).is_empty());
        let mut other = awg.clone();
        other.trap_fall = 10;
        other.frequency_hz = 50;
        assert_eq!(other.diff(Some(&awg)).len(), 2);
    }

    #[test]
    fn awg_readback() {
        let mut awg = AwgSettings::default();
        assert_eq!(AwgSettings::from_readback(&readback(&awg)), awg);

        // Cut off by the device: still what was sent.
        let mut read = readback(&awg);
        read.amplitude = 0.999;
        read.duty_square = 0.49;
        let sent = awg.clone();
        awg.follow(&read);
        assert_eq!(awg, sent);

        // The low part is stale, the other parts are as sent.
        read.trap_low = 0.9;
        awg.follow(&read);
        assert_eq!(awg, sent);

        // Changed with the keys of the device.
        read.trap_rise = 0.1;
        read.trap_high = 0.2;
        read.trap_low = 0.3;
        read.frequency = 440;
        read.awg_type = AwgType::Trap;
        awg.follow(&read);
        assert_eq!((awg.trap_rise, awg.trap_high, awg.trap_fall), (10, 20, 40));
        assert_eq!(awg.frequency_hz, 440);
        assert_eq!(awg.waveform, AwgType::Trap);
    }

    #[test]
    fn awg_shapes() {
        let mut awg = AwgSettings {
            waveform: AwgType::Square,
            duty_square: 25,
            ..AwgSettings::default()
        };
        assert_eq!(awg.shape(0.1), Some(1.0));
        assert_eq!(awg.shape(0.5), Some(-1.0));
        awg.waveform = AwgType::Ramp;
        assert_eq!(awg.shape(0.0), Some(-1.0));
        assert_eq!(awg.shape(0.5), Some(1.0));
        assert_eq!(awg.shape(0.75), Some(0.0));
        awg.waveform = AwgType::Trap;
        assert_eq!(awg.shape(0.125), Some(0.0));
        assert_eq!(awg.shape(0.3), Some(1.0));
        assert_eq!(awg.shape(0.625), Some(0.0));
        assert_eq!(awg.shape(0.9), Some(-1.0));
        awg.waveform = AwgType::Arb2;
        assert_eq!(awg.shape(0.5), None);
    }

    #[test]
    fn capture_times() {
        // Measured: 1.8 s, 3.3 s and 15.4 s.
        assert!((capture_secs(&TimeScale::ms50) - 1.786).abs() < 1e-3);
        assert!((capture_secs(&TimeScale::ms100) - 3.322).abs() < 1e-3);
        assert!((capture_secs(&TimeScale::ms500) - 15.61).abs() < 1e-3);

        assert_eq!(format_wait(15.4), "15 s");
        assert_eq!(format_wait(307.2), "5 min 07 s");
        assert_eq!(format_wait(15360.25), "4 h 16 min");
    }

    #[test]
    fn follow_stopped() {
        let channel = RawChannelSettings {
            enabled: true,
            coupling: 1,
            probe: 0,
            bandwidth_limit: false,
            scale: 6,
            offset: 100,
        };
        let mut raw = RawScopeSettings {
            channels: [channel.clone(), channel],
            running: false,
            time_scale: 0x10,
            time_offset: 150,
            trigger_source: 0,
            trigger_slope: 0,
            trigger_mode: 0,
            trigger_level: 100,
        };
        let mut settings = Settings::default();
        settings.apply_raw(&raw);
        assert!(settings.channels[1].enabled);

        // Turned off here while stopped: the device goes on reporting it.
        settings.channels[1].enabled = false;
        raw.channels[0].scale = 7;
        settings.follow_raw(&raw);
        assert!(!settings.channels[1].enabled);
        assert_eq!(settings.channels[0].scale, Scale::v2);

        // Once it runs it tells.
        raw.running = true;
        settings.follow_raw(&raw);
        assert!(settings.channels[1].enabled);
    }

    #[test]
    fn sample_rates() {
        assert_eq!(samples_per_div(&TimeScale::s1), 100.0);
        assert_eq!(samples_per_div(&TimeScale::ns500), 100.0);
        assert_eq!(samples_per_div(&TimeScale::ns200), 50.0);
        assert_eq!(samples_per_div(&TimeScale::ns50), 12.5);
        assert_eq!(samples_per_div(&TimeScale::ns5), 1.25);
    }

    #[test]
    fn time_scales() {
        let close = |scale, secs: f64| (time_scale_secs(&scale) / secs - 1.0).abs() < 1e-9;
        assert!(close(TimeScale::ns5, 5e-9));
        assert!(close(TimeScale::us20, 20e-6));
        assert!(close(TimeScale::ms1, 1e-3));
        assert!(close(TimeScale::s500, 500.0));
    }
}
