//! TODO not all types need to be float, some should actually be u32, e.g. AWG Amplitude.

#[cfg(feature = "cli")]
use clap::ValueEnum;
use strum::IntoEnumIterator;
use strum_macros::{Display, EnumIter, EnumString, VariantNames};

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

    /// Seconds per horizontal division.
    pub fn secs_per_div(&self) -> f64 {
        // The names are the unit followed by the number: `us20`.
        let raw = self.to_string();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_scales() {
        let close = |scale: TimeScale, secs: f64| (scale.secs_per_div() / secs - 1.0).abs() < 1e-9;
        assert!(close(TimeScale::ns5, 5e-9));
        assert!(close(TimeScale::us20, 20e-6));
        assert!(close(TimeScale::ms1, 1e-3));
        assert!(close(TimeScale::s500, 500.0));
    }
}
