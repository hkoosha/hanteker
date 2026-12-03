//! UI-side copy of the device settings.
//!
//! The device protocol is write-only: settings can not be read back. So the
//! GUI keeps the desired state here, pushes all of it on connect and pushes
//! differences afterwards.

use std::fmt::Display;

use hanteker_lib::device::cfg::{
    AwgType, Coupling, DeviceFunction, Probe, Scale, TimeScale, TriggerMode, TriggerSlope,
};
use hanteker_lib::models::hantek2d42::{Hantek2D42, Hantek2D42Error, RawScopeSettings};

pub const NUM_CHANNELS: usize = 2;

/// Vertical divisions on screen, and device units per division.
pub const V_DIVS: f32 = 8.0;
/// Horizontal divisions on the screen of the device.
pub const H_DIVS: f32 = 12.0;
/// Captured samples per horizontal division, whatever the time base.
pub const SAMPLES_PER_DIV: usize = 100;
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
        // The device reports only the low byte of the time offset, which
        // goes up to 300. If that fits what is known here, keep it.
        let known = div_to_units(self.time_offset_div, H_DIVS / 2.0) as u32;
        if (known & 0xff) as u8 != raw.time_offset {
            self.time_offset_div = units_to_div(raw.time_offset, H_DIVS / 2.0);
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

/// Signal generator settings. Unlike [`Settings`], these are not pushed on
/// connect: not every model has a generator.
#[derive(Clone, PartialEq)]
pub struct AwgSettings {
    pub waveform: AwgType,
    pub frequency_hz: f32,
    pub amplitude_v: f32,
    pub offset_v: f32,
    pub duty_square: f32,
    pub duty_ramp: f32,
    pub trap_high: f32,
    pub trap_low: f32,
    pub trap_rise: f32,
}

impl Default for AwgSettings {
    fn default() -> Self {
        Self {
            waveform: AwgType::Sin,
            frequency_hz: 1000.0,
            amplitude_v: 1.0,
            offset_v: 0.0,
            duty_square: 0.5,
            duty_ramp: 0.5,
            trap_high: 0.2,
            trap_low: 0.2,
            trap_rise: 0.3,
        }
    }
}

impl AwgSettings {
    pub fn actions(&self) -> Vec<Action> {
        let s = self.clone();
        let mut actions: Vec<Action> = Vec::new();
        let waveform = s.waveform.clone();
        actions.push(Box::new(move |d| d.set_awg_type(waveform)));
        actions.push(Box::new(move |d| d.set_awg_frequency(s.frequency_hz)));
        actions.push(Box::new(move |d| d.set_awg_amplitude(s.amplitude_v)));
        actions.push(Box::new(move |d| d.set_awg_offset(s.offset_v)));
        match s.waveform {
            AwgType::Square => {
                actions.push(Box::new(move |d| d.set_awg_duty_square(s.duty_square)));
            }
            AwgType::Ramp => {
                actions.push(Box::new(move |d| d.set_awg_duty_ramp(s.duty_ramp)));
            }
            AwgType::Trap => {
                actions.push(Box::new(move |d| {
                    d.set_awg_duty_trap(s.trap_high, s.trap_low, s.trap_rise)
                }));
            }
            _ => {}
        }
        actions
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

    #[test]
    fn time_scales() {
        let close = |scale, secs: f64| (time_scale_secs(&scale) / secs - 1.0).abs() < 1e-9;
        assert!(close(TimeScale::ns5, 5e-9));
        assert!(close(TimeScale::us20, 20e-6));
        assert!(close(TimeScale::ms1, 1e-3));
        assert!(close(TimeScale::s500, 500.0));
    }
}
