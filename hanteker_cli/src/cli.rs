use clap::builder::{PossibleValuesParser, TypedValueParser};
use clap::{ArgAction, Args, CommandFactory, Parser, Subcommand};
use clap_complete::Shell;

use hanteker_lib::device::cfg::{
    AwgType, Coupling, DeviceFunction, Probe, Scale, TimeScale, TriggerMode, TriggerSlope,
};

/// The number of a channel, one of those there are.
fn channel_number() -> impl TypedValueParser<Value = usize> {
    PossibleValuesParser::new(["1", "2"]).map(|number| number.parse::<usize>().unwrap())
}

/// A cli tool to interface with Hantek oscilloscope
#[derive(Parser, Debug)]
#[command(author, version, about, long_about = None)]
pub(crate) struct Cli {
    #[command(subcommand)]
    pub(crate) sub_commands: Commands,

    /// USB timeout in milliseconds
    #[arg(long, default_value_t = 1000)]
    pub(crate) timeout: u64,

    /// Specify multiple time to increase log level from info
    #[arg(short, long, action = ArgAction::Count)]
    pub(crate) verbose: u8,

    /// Specify multiple times to decrease log level from info, takes precedence over --verbose
    #[arg(short, long, action = ArgAction::Count)]
    pub(crate) silent: u8,

    #[arg(long)]
    /// Suppress warnings about UI quirks
    pub(crate) no_quirks: bool,
}

#[derive(Subcommand, Debug)]
pub(crate) enum Commands {
    /// Operate on the device itself
    Device(DeviceCli),

    /// Operate on a scope function of the device
    Scope(ScopeCli),

    /// Operate on a scope channel
    Channel(ChannelCli),

    /// Capture scope channels
    Capture(CaptureCli),

    /// Operate on AWG function of the device
    Awg(AwgCli),

    /// Print device info
    Print(PrintCli),

    /// Generate shell completion script.
    Shell(ShellCli),
}

#[derive(Args, Debug)]
pub(crate) struct DeviceCli {
    #[arg(long)]
    pub(crate) start: bool,

    #[arg(long)]
    pub(crate) stop: bool,

    #[arg(short, long, value_enum)]
    pub(crate) mode: Option<DeviceFunction>,
}

#[derive(Args, Debug)]
pub(crate) struct ScopeCli {
    /// Set device to scope mode before running any other command
    #[arg(short, long)]
    pub(crate) force_mode: bool,

    #[arg(long, value_enum)]
    pub(crate) time_scale: Option<TimeScale>,

    /// Seconds from the middle of the screen to the trigger point, to the
    /// right; at the time scale the device has after --time-scale
    #[arg(long, allow_hyphen_values = true)]
    pub(crate) time_offset: Option<f32>,

    #[arg(long, value_name = "CHANNEL", value_parser = channel_number())]
    pub(crate) trigger_source: Option<usize>,

    #[arg(long, value_enum)]
    pub(crate) trigger_slope: Option<TriggerSlope>,

    #[arg(long, value_enum)]
    pub(crate) trigger_mode: Option<TriggerMode>,

    #[arg(long)]
    pub(crate) trigger_level: Option<f32>,
}

#[derive(Args, Debug)]
pub(crate) struct ChannelCli {
    /// Set device to scope mode before running any other command
    #[arg(short, long)]
    pub(crate) force_mode: bool,

    #[arg(short, long, value_parser = channel_number())]
    pub(crate) channel: usize,

    #[arg(long, group = "channel-status")]
    pub(crate) enable: bool,

    #[arg(long, group = "channel-status")]
    pub(crate) disable: bool,

    #[arg(long, value_enum)]
    pub(crate) coupling: Option<Coupling>,

    #[arg(long, value_enum)]
    pub(crate) probe: Option<Probe>,

    #[arg(long, value_enum)]
    pub(crate) scale: Option<Scale>,

    /// Volts from the middle of the screen up to the zero of the channel; at
    /// the scale and probe the channel has after --scale and --probe
    #[arg(long, allow_hyphen_values = true)]
    pub(crate) offset: Option<f32>,

    #[arg(long, group = "bandwidth-limit-status")]
    pub(crate) enable_bandwidth_limit: bool,

    #[arg(long, group = "bandwidth-limit-status")]
    pub(crate) disable_bandwidth_limit: bool,
}

#[derive(Args, Debug)]
pub(crate) struct CaptureCli {
    /// Set device to scope mode before running any other command
    #[arg(short, long)]
    pub(crate) force_mode: bool,

    #[arg(short, long, value_parser = channel_number())]
    pub(crate) channel: Vec<usize>,

    #[arg(long, default_value_t = 1000)]
    pub(crate) capture_chunk: usize,

    /// Defaults to infinity
    #[arg(short, long)]
    pub(crate) num_captures: Option<usize>,
}

#[derive(Args, Debug)]
pub(crate) struct PrintCli {}

#[derive(Args, Debug)]
pub(crate) struct ShellCli {
    #[arg(short, long)]
    pub(crate) name_override: Option<String>,

    #[arg(short, long, value_enum)]
    pub(crate) shell: Shell,
}

#[derive(Args, Debug)]
pub(crate) struct AwgCli {
    /// Set device to AWG mode before running any other command
    #[arg(short, long)]
    pub(crate) force_mode: bool,

    #[arg(short, long, value_enum)]
    pub(crate) r#type: Option<AwgType>,

    #[arg(long)]
    pub(crate) frequency: Option<u32>,

    #[arg(short, long)]
    pub(crate) amplitude: Option<f32>,

    #[arg(short, long)]
    pub(crate) offset: Option<f32>,

    #[arg(long)]
    pub(crate) duty_square: Option<f32>,

    #[arg(long)]
    pub(crate) duty_ramp: Option<f32>,

    #[arg(long)]
    pub(crate) duty_trap_rise: Option<f32>,

    #[arg(long)]
    pub(crate) duty_trap_high: Option<f32>,

    #[arg(long)]
    pub(crate) duty_trap_low: Option<f32>,

    #[arg(long)]
    pub(crate) stop: bool,

    #[arg(long)]
    pub(crate) start: bool,
}

pub(crate) fn cli_command() -> clap::Command {
    Cli::command()
}

pub(crate) fn cli_parse() -> Cli {
    Cli::parse()
}
