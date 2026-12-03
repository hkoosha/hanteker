//! TODO not all types need to be float, some should actually be u32, e.g. AWG Amplitude.

use std::collections::HashMap;
use std::fmt::{Display, Formatter};
use std::time::Duration;

#[cfg(feature = "cli")]
use clap::ValueEnum;
use strum::IntoEnumIterator;
use strum_macros::{Display, EnumIter, EnumString, VariantNames};

#[derive(Debug, Clone, PartialEq)]
pub struct Adjustment {
    pub upper: f32,
    pub lower: f32,
}

impl Adjustment {
    pub const ZERO: Adjustment = Adjustment {
        lower: 0.0,
        upper: 0.0,
    };

    pub fn new(mut upper: f32, mut lower: f32) -> Self {
        // -0.0 to 0.0.
        if upper == 0.0 {
            upper = 0.0;
        }
        if lower == 0.0 {
            lower = 0.0;
        }

        if upper < lower {
            panic!(
                "upper is less than or equal to lower, upper={} lower={}, upper_repr={}, lower_repr={}",
                upper,
                lower,
                upper.to_bits(),
                upper.to_bits(),
            );
        }

        Self {
            lower: if lower < upper { lower } else { upper },
            upper: if lower < upper { upper } else { lower },
        }
    }

    pub fn are_limits_sane(&self) -> bool {
        self.upper.is_finite()
            && !self.upper.is_nan()
            && self.lower.is_finite()
            && !self.lower.is_nan()
    }

    pub fn limits_are_zero(&self) -> bool {
        self.upper == 0.0 && self.lower == 0.0
    }

    pub fn same(&self, other: &Self) -> bool {
        (self.upper == other.upper && self.lower == other.lower)
            || (self.upper.to_bits() == other.upper.to_bits()
                && self.lower.to_bits() == other.lower.to_bits())
    }
}

#[derive(Display, Debug, Clone, EnumString, EnumIter, VariantNames, PartialEq, Eq)]
#[cfg_attr(feature = "cli", derive(ValueEnum))]
pub enum DeviceFunction {
    Scope,
    AWG,
    DMM,
}

impl DeviceFunction {
    pub fn my_iter() -> impl Iterator<Item = DeviceFunction> {
        Self::iter()
    }

    pub fn my_options() -> Vec<(String, Self)> {
        Self::my_iter()
            .map(|it| {
                let as_string = it.my_to_string().to_string();
                (as_string, it)
            })
            .collect()
    }

    // Because CLion doesn't like the Display implemented by strum.
    pub fn my_to_string(&self) -> impl std::fmt::Display + '_ {
        self
    }
}

#[derive(Display, Debug, Clone, EnumString, EnumIter, VariantNames, PartialEq, Eq)]
#[cfg_attr(feature = "cli", derive(ValueEnum))]
pub enum RunningStatus {
    Start,
    Stop,
}

impl RunningStatus {
    pub fn my_iter() -> impl Iterator<Item = RunningStatus> {
        Self::iter()
    }

    pub fn my_options() -> Vec<(String, Self)> {
        Self::my_iter()
            .map(|it| {
                let as_string = it.my_to_string().to_string();
                (as_string, it)
            })
            .collect()
    }

    // Because CLion doesn't like the Display implemented by strum.
    pub fn my_to_string(&self) -> impl std::fmt::Display + '_ {
        self
    }

    pub fn is_start(&self) -> bool {
        *self == Self::Start
    }

    pub fn is_stop(&self) -> bool {
        *self == Self::Stop
    }
}

#[derive(Display, Debug, Clone, EnumString, EnumIter, VariantNames, PartialEq, Eq)]
#[cfg_attr(feature = "cli", derive(ValueEnum))]
pub enum Coupling {
    AC,
    DC,
    GND,
}

impl Coupling {
    pub fn my_iter() -> impl Iterator<Item = Coupling> {
        Self::iter()
    }

    pub fn my_options() -> Vec<(String, Self)> {
        Self::my_iter()
            .map(|it| {
                let as_string = it.my_to_string().to_string();
                (as_string, it)
            })
            .collect()
    }

    // Because CLion doesn't like the Display implemented by strum.
    pub fn my_to_string(&self) -> impl std::fmt::Display + '_ {
        self
    }
}

#[derive(Display, Debug, Clone, EnumString, EnumIter, VariantNames, PartialEq, Eq)]
#[cfg_attr(feature = "cli", derive(ValueEnum))]
pub enum Probe {
    X1,
    X10,
    X100,
    X1000,
}

impl Probe {
    pub fn my_iter() -> impl Iterator<Item = Probe> {
        Self::iter()
    }

    pub fn my_options() -> Vec<(String, Self)> {
        Self::my_iter()
            .map(|it| {
                let as_string = it.my_to_string().to_string();
                (as_string, it)
            })
            .collect()
    }

    // Because CLion doesn't like the Display implemented by strum.
    pub fn my_to_string(&self) -> impl std::fmt::Display + '_ {
        self
    }
}

#[allow(non_camel_case_types)]
#[derive(Display, Debug, Clone, EnumString, EnumIter, VariantNames, PartialEq, Eq)]
#[cfg_attr(feature = "cli", derive(ValueEnum))]
pub enum Scale {
    mv10,
    mv20,
    mv50,
    mv100,
    mv200,
    mv500,
    v1,
    v2,
    v5,
    v10,
    // v20,
    // v50,
    // v100,
}

impl Scale {
    pub fn my_iter() -> impl Iterator<Item = Scale> {
        Self::iter()
    }

    pub fn my_options() -> Vec<(String, Self)> {
        Self::my_iter()
            .map(|it| {
                let as_string = it.my_to_string().to_string();
                (as_string, it)
            })
            .collect()
    }

    // Because CLion doesn't like the Display implemented by strum.
    pub fn my_to_string(&self) -> impl std::fmt::Display + '_ {
        self
    }

    pub fn raw_value(&self) -> f32 {
        match self {
            Self::mv10 => 0.01,
            Self::mv20 => 0.02,
            Self::mv50 => 0.05,
            Self::mv100 => 0.1,
            Self::mv200 => 0.2,
            Self::mv500 => 0.5,
            Self::v1 => 1.0,
            Self::v2 => 2.0,
            Self::v5 => 5.0,
            Self::v10 => 10.0,
            // Self::V20 => ?,
            // Self::V50 => ?,
            // Self::V100 => ?,
        }
    }
}

#[allow(non_camel_case_types)]
#[derive(Display, Debug, Clone, EnumString, EnumIter, VariantNames, PartialEq, Eq)]
#[cfg_attr(feature = "cli", derive(ValueEnum))]
pub enum TimeScale {
    ns5,
    ns10,
    ns20,
    ns50,
    ns100,
    ns200,
    ns500,
    us1,
    us2,
    us5,
    us10,
    us20,
    us50,
    us100,
    us200,
    us500,
    ms1,
    ms2,
    ms5,
    ms10,
    ms20,
    ms50,
    ms100,
    ms200,
    ms500,
    s1,
    s2,
    s5,
    s10,
    s20,
    s50,
    s100,
    s200,
    s500,
}

impl TimeScale {
    pub fn my_iter() -> impl Iterator<Item = TimeScale> {
        Self::iter()
    }

    pub fn my_options() -> Vec<(String, Self)> {
        Self::my_iter()
            .map(|it| {
                let as_string = it.my_to_string().to_string();
                (as_string, it)
            })
            .collect()
    }

    // Because CLion doesn't like the Display implemented by strum.
    pub fn my_to_string(&self) -> impl std::fmt::Display + '_ {
        self
    }
}

#[allow(non_camel_case_types)]
#[derive(Display, Debug, Clone, EnumString, EnumIter, VariantNames, PartialEq, Eq)]
#[cfg_attr(feature = "cli", derive(ValueEnum))]
pub enum TriggerSlope {
    Rising,
    Falling,
    Both,
}

impl TriggerSlope {
    pub fn my_iter() -> impl Iterator<Item = TriggerSlope> {
        Self::iter()
    }

    pub fn my_options() -> Vec<(String, Self)> {
        Self::my_iter()
            .map(|it| {
                let as_string = it.my_to_string().to_string();
                (as_string, it)
            })
            .collect()
    }

    // Because CLion doesn't like the Display implemented by strum.
    pub fn my_to_string(&self) -> impl std::fmt::Display + '_ {
        self
    }
}

#[allow(non_camel_case_types)]
#[derive(Display, Debug, Clone, EnumString, EnumIter, VariantNames, PartialEq, Eq)]
#[cfg_attr(feature = "cli", derive(ValueEnum))]
pub enum TriggerMode {
    Auto,
    Normal,
    Single,
}

impl TriggerMode {
    pub fn my_iter() -> impl Iterator<Item = TriggerMode> {
        Self::iter()
    }

    pub fn my_options() -> Vec<(String, Self)> {
        Self::my_iter()
            .map(|it| {
                let as_string = it.my_to_string().to_string();
                (as_string, it)
            })
            .collect()
    }

    // Because CLion doesn't like the Display implemented by strum.
    pub fn my_to_string(&self) -> impl std::fmt::Display + '_ {
        self
    }
}

#[allow(non_camel_case_types)]
#[derive(Display, Debug, Clone, EnumString, EnumIter, VariantNames, PartialEq, Eq)]
#[cfg_attr(feature = "cli", derive(ValueEnum))]
pub enum AwgType {
    Square,
    Ramp,
    Sin,
    Trap,
    Arb1,
    Arb2,
    Arb3,
    Arb4,
}

impl AwgType {
    /// The highest frequency in Hz the device lets choose for this waveform.
    /// The lowest is 1 Hz for all of them.
    pub fn max_frequency(&self) -> u32 {
        match self {
            AwgType::Square => 10_000_000,
            AwgType::Ramp => 1_000_000,
            AwgType::Trap => 5_000_000,
            _ => 25_000_000,
        }
    }

    pub fn my_iter() -> impl Iterator<Item = AwgType> {
        Self::iter()
    }

    pub fn my_options() -> Vec<(String, Self)> {
        Self::my_iter()
            .map(|it| {
                let as_string = it.my_to_string().to_string();
                (as_string, it)
            })
            .collect()
    }

    // Because CLion doesn't like the Display implemented by strum.
    pub fn my_to_string(&self) -> impl std::fmt::Display + '_ {
        self
    }
}

/// What the multimeter measures. The order is the numbering of the device.
#[derive(Display, Debug, Clone, Copy, EnumString, EnumIter, VariantNames, PartialEq, Eq)]
#[cfg_attr(feature = "cli", derive(ValueEnum))]
pub enum DmmMode {
    AcA,
    DcA,
    AcMa,
    DcMa,
    DcMv,
    DcV,
    AcV,
    Capacitance,
    Resistance,
    Continuity,
    Diode,
}

impl DmmMode {
    pub fn my_iter() -> impl Iterator<Item = DmmMode> {
        Self::iter()
    }

    pub fn my_options() -> Vec<(String, Self)> {
        Self::my_iter()
            .map(|it| {
                let as_string = it.my_to_string().to_string();
                (as_string, it)
            })
            .collect()
    }

    // Because CLion doesn't like the Display implemented by strum.
    pub fn my_to_string(&self) -> impl std::fmt::Display + '_ {
        self
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TrapDuty {
    pub high: f32,
    pub low: f32,
    pub rise: f32,
}

impl TrapDuty {
    pub const ZERO: TrapDuty = TrapDuty {
        high: 0.0,
        low: 0.0,
        rise: 0.0,
    };

    pub fn same(&self, other: &Self) -> bool {
        (self.high == other.high && self.low == other.low && self.rise == other.rise)
            || (self.high.to_bits() == other.high.to_bits()
                && self.low.to_bits() == other.low.to_bits()
                && self.rise.to_bits() == other.rise.to_bits())
    }
}

impl Display for TrapDuty {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "TrapDuty{{high: {}, low: {}, rise: {}}}",
            self.high, self.low, self.rise
        )
    }
}

#[derive(Debug, Clone)]
pub struct HantekConfig {
    pub timeout: Option<Duration>,

    pub device_function: Option<DeviceFunction>,

    pub enabled_channels: HashMap<usize, Option<bool>>,
    pub channel_coupling: HashMap<usize, Option<Coupling>>,
    pub channel_probe: HashMap<usize, Option<Probe>>,
    pub channel_scale: HashMap<usize, Option<Scale>>,
    pub channel_offset: HashMap<usize, Option<f32>>,
    pub channel_bandwidth_limit: HashMap<usize, Option<bool>>,
    pub channel_offset_adjustment: HashMap<usize, Option<Adjustment>>,

    pub time_scale: Option<TimeScale>,
    pub time_offset: Option<f32>,
    pub time_offset_adjustment: Option<Adjustment>,

    pub running_status: Option<RunningStatus>,
    pub trigger_source_channel: Option<usize>,
    pub trigger_slope: Option<TriggerSlope>,
    pub trigger_mode: Option<TriggerMode>,
    pub trigger_level_adjustment: Option<Adjustment>,
    pub trigger_level: Option<f32>,

    pub awg_type: Option<AwgType>,
    pub awg_frequency: Option<f32>,
    pub awg_amplitude: Option<f32>,
    pub awg_offset: Option<f32>,
    pub awg_duty_square: Option<f32>,
    pub awg_duty_ramp: Option<f32>,
    pub awg_duty_trap: Option<TrapDuty>,
    pub awg_running_status: Option<RunningStatus>,
}

impl HantekConfig {
    pub fn new(num_channels: usize) -> Self {
        Self {
            timeout: None,

            device_function: None,

            enabled_channels: (1..=num_channels).map(|idx| (idx, None)).collect(),
            channel_coupling: (1..=num_channels).map(|idx| (idx, None)).collect(),
            channel_probe: (1..=num_channels).map(|idx| (idx, None)).collect(),
            channel_scale: (1..=num_channels).map(|idx| (idx, None)).collect(),
            channel_offset: (1..=num_channels).map(|idx| (idx, None)).collect(),
            channel_bandwidth_limit: (1..=num_channels).map(|idx| (idx, None)).collect(),
            channel_offset_adjustment: (1..=num_channels).map(|idx| (idx, None)).collect(),

            time_scale: None,
            time_offset: None,
            time_offset_adjustment: None,

            running_status: None,
            trigger_source_channel: None,
            trigger_slope: None,
            trigger_mode: None,
            trigger_level_adjustment: None,
            trigger_level: None,

            awg_type: None,
            awg_frequency: None,
            awg_amplitude: None,
            awg_offset: None,
            awg_duty_square: None,
            awg_duty_ramp: None,
            awg_duty_trap: None,
            awg_running_status: None,
        }
    }
}
