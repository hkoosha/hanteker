use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, RichText};
use hanteker_lib::device::cfg::{
    AwgType, Coupling, DeviceFunction, DmmMode, Probe, Scale, TimeScale, TriggerMode, TriggerSlope,
};
use hanteker_lib::models::hantek2xx2::{
    AWG_MAX_LEVEL, BANDWIDTH_LIMITED_HZ, DmmReading, FirmwarePatch, model_bandwidth_hz,
};

use crate::analysis::{self, Math, MathOp, Spectrum, SpectrumAverage, Volts};
use crate::device::{
    Acquire, AcquireMode, Applied, CaptureRate, Command, DeviceHandle, Event, TestSignal,
};
use crate::export::{self, Saved};
use crate::measure;
use crate::retain::{self, Retain, Retained};
use crate::screen::{
    self, CHANNEL_COLORS, Graph, GraphLine, MATH_CHANNEL, Marker, ScreenInfo, Trace, Waveform,
};
use crate::settings::{
    Action, AwgSettings, H_DIVS, NUM_CHANNELS, SAMPLES_PER_DIV, Settings, V_DIVS, capture_secs,
    format_scale, format_volts, format_wait, pretty_unit, probe_factor, samples_per_div,
};
use crate::state::State;

const OK_COLOR: Color32 = Color32::from_rgb(0x4c, 0xc3, 0x6a);
const WARN_COLOR: Color32 = Color32::from_rgb(0xe0, 0xa0, 0x30);
const ERROR_COLOR: Color32 = Color32::from_rgb(0xe0, 0x5a, 0x4f);
const IDLE_COLOR: Color32 = Color32::from_rgb(0x90, 0x98, 0xa0);

/// After the multimeter mode is changed here, readings keep reporting the
/// old mode or its values for a moment. Only later a different mode means it
/// was changed on the device, and only later readings count for statistics.
const DMM_MODE_SETTLE: Duration = Duration::from_millis(1500);

/// A capture that takes the device this long or longer gets its progress
/// shown.
const SLOW_CAPTURE_SECS: f64 = 1.0;

/// A slow capture this much late is taken to wait for its trigger.
const OVERDUE_SECS: f64 = 1.5;

/// How long the window gets to close by itself when the program is told to
/// end with a signal.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

/// What the scope screen shows of a capture.
#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    /// Volts over time.
    Time,
    /// Channel 2 over channel 1.
    Xy,
    /// Levels over frequency.
    Spectrum,
}

/// Minimum, maximum and average of the multimeter readings.
#[derive(Default)]
struct DmmStats {
    min: f64,
    max: f64,
    sum: f64,
    count: u32,
}

impl DmmStats {
    fn add(&mut self, value: f64) {
        if self.count == 0 {
            self.min = value;
            self.max = value;
        }
        self.min = self.min.min(value);
        self.max = self.max.max(value);
        self.sum += value;
        self.count += 1;
    }
}

#[derive(PartialEq)]
enum Link {
    Disconnected,
    Connecting,
    Connected(String),
}

/// What is shown may be of a signal too fast for the sample rate.
struct Aliasing {
    /// Half of the sample rate.
    nyquist_hz: f64,
    /// What the input lets through.
    bandwidth_hz: f64,
    /// One of the last captures looked like it: see
    /// [`analysis::looks_aliased`].
    likely: bool,
}

/// For how many captures after one that looked aliased the screen goes on
/// saying so. Not every capture of such a signal looks like it, and what
/// the screen says is not to change with each.
const ALIASED_CAPTURES: u8 = 16;

pub struct HantekerApp {
    device: DeviceHandle,
    link: Link,

    settings: Settings,
    /// What the device has been told so far.
    applied: Option<Settings>,
    awg: AwgSettings,
    /// What the device has been told so far, once it has told what it is set
    /// to: nothing is sent before.
    awg_applied: Option<AwgSettings>,
    /// Whether the generator was turned on or off here. The device does not
    /// tell.
    awg_output: Option<bool>,
    /// Whether the device has a generator, if it tells. One that has none
    /// puts out a square instead, the test signal.
    has_generator: Option<bool>,
    /// How many captures more are taken for aliased: see
    /// [`ALIASED_CAPTURES`].
    aliased_lately: u8,
    /// What the firmware of the device can do beyond the stock one.
    patch: Option<FirmwarePatch>,
    capture_rate: CaptureRate,
    /// What the worker was told of it.
    sent_capture_rate: Option<CaptureRate>,
    test_signal: TestSignal,
    /// What the device has been told so far, once it has told what it is set
    /// to: nothing is sent before.
    test_signal_applied: Option<TestSignal>,

    /// The device is finding its settings by itself and answers nothing
    /// meanwhile.
    auto_setting: bool,

    mode: AcquireMode,
    sent_acquire: Option<Acquire>,
    waiting: bool,
    /// Since when the device is at the capture that comes next, and at
    /// which time base, as far as known here: it does not tell.
    capture_since: Instant,
    capture_scale: TimeScale,

    traces: Vec<Trace>,
    /// The measurements below the screen, and the capture, settings and
    /// math they were last added of: other settings start them anew.
    readout: measure::Readout,
    readout_of: Option<(u64, Settings, MathOp)>,
    /// The same for the highest peak of the spectrum, and what the spectrum
    /// was of: the channel, its volts to the division, the math and of how
    /// many captures it is the mean.
    peak_readout: measure::Readout,
    peak_readout_of: Option<(u64, Settings, SpectrumOf, usize)>,
    error: Option<String>,
    /// What went well, for the status bar.
    notice: Option<String>,

    /// Where the scope screen was in the last frame, to cut it out of a
    /// picture of the window.
    screen_rect: Option<egui::Rect>,
    /// Pictures of the window that were asked for arrive here.
    shots: (
        Sender<Arc<egui::ColorImage>>,
        Receiver<Arc<egui::ColorImage>>,
    ),
    /// How saving a file ended arrives here.
    saves: (Sender<Saved>, Receiver<Saved>),
    /// The user is being asked where to save a file.
    saving: bool,
    /// Where the last file was saved: the next is offered to go there, too.
    export_dir: Option<PathBuf>,

    /// What is remembered for the next run, as it was last written, and
    /// when to write it again.
    saved: State,
    save_at: Option<Instant>,
    /// The same as it is now.
    current: State,

    /// Cursors on the scope screen, in divisions from its centre. They are
    /// of this program alone, the device knows nothing of them.
    cursors_time_on: bool,
    cursors_time: [f32; 2],
    cursors_level_on: bool,
    cursors_level: [f32; 2],
    /// Draw a curve through the samples where they are far apart.
    smooth: bool,
    /// How long the traces of past captures stay on the screen.
    retain: Retain,
    /// The retained traces in colours for how often they pass a place, not
    /// in those of their channels.
    retain_graded: bool,
    retained: Retained,
    /// How often the place passed most was passed, for the legend of the
    /// graded picture: as of when the picture was made.
    retained_most: f32,
    /// What the retained traces are of: the settings they were captured at,
    /// and how they were drawn. Captures of anything else do not belong
    /// next to them.
    retained_of: Option<(Settings, bool, MathOp)>,
    /// The retained traces as the screen draws them, and whether they
    /// changed since that was made.
    retained_texture: Option<egui::TextureHandle>,
    retained_changed: bool,
    view: View,
    math: MathOp,
    /// The channel the spectrum is of, or `MATH_CHANNEL`.
    spectrum_of: usize,
    /// Of how many captures the spectrum shown is the mean: 1 for the last
    /// one alone.
    spectrum_captures: usize,
    spectrum_average: SpectrumAverage,
    /// The capture the last spectrum in the mean is of, by `captures`, and
    /// what it was made of: the channel, its volts to the division, and the
    /// math trace if it was that.
    spectrum_averaged: Option<(u64, SpectrumOf)>,
    /// The spectrum of one capture, kept for as long as it is drawn: the
    /// capture by `captures`, what it was made of, the seconds per division
    /// as bits.
    spectrum_single: Option<((u64, SpectrumOf, u64), Spectrum)>,
    /// How many captures have come.
    captures: u64,
    /// The last change of a time base, a scale or a probe, as the count of
    /// changes sent with it: a capture asked for before is in other units
    /// than the settings shown, to be neither drawn nor measured.
    rescaled_at: Applied,
    /// The changes the device had carried out before the capture shown.
    traces_applied: Applied,

    dmm_mode: DmmMode,
    /// The mode was chosen here and the device has not been told yet.
    dmm_mode_pending: bool,
    /// Whether the device was told to keep reading the multimeter.
    sent_dmm_read: Option<bool>,
    /// The function `mode` was chosen for: a change of function stops.
    run_function: DeviceFunction,
    /// Whether the window had the focus and the pointer in the last frame.
    attention: (bool, bool),
    dmm_mode_changed: Instant,
    dmm_reading: Option<DmmReading>,
    dmm_stats: DmmStats,

    /// Functions the connected device turned out not to have.
    unavailable: Vec<DeviceFunction>,

    rate_since: Instant,
    rate_count: u32,
    rate: f32,
}

impl HantekerApp {
    pub fn new(cc: &eframe::CreationContext<'_>, state: State) -> Self {
        let device = DeviceHandle::spawn(cc.egui_ctx.clone());

        // Asked to end from outside, with a signal or by a closing terminal:
        // the device is not to stay locked. Closing the window does all
        // that is needed and ends the program before this gets any further.
        // A window that is not shown may not get to it, though: then the
        // device is left in order from here, and the program ended the hard
        // way, which the rest of it may not take well.
        let quit = device.quitter();
        let ctx = cc.egui_ctx.clone();
        let handler = ctrlc::set_handler(move || {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            ctx.request_repaint();
            quit();
            std::thread::sleep(CLOSE_TIMEOUT);
            std::process::exit(0);
        });
        if let Err(error) = handler {
            log::warn!("can not catch signals: {}", error);
        }

        Self {
            device,
            saved: state.clone(),
            save_at: None,
            current: state.clone(),
            link: Link::Disconnected,
            settings: Settings::default(),
            applied: None,
            awg: AwgSettings::default(),
            awg_applied: None,
            awg_output: None,
            has_generator: None,
            aliased_lately: 0,
            patch: None,
            capture_rate: state.capture_rate,
            sent_capture_rate: None,
            test_signal: TestSignal {
                frequency_hz: 1000,
                duty: 50,
            },
            test_signal_applied: None,
            auto_setting: false,
            mode: AcquireMode::Stop,
            sent_acquire: None,
            waiting: false,
            capture_since: Instant::now(),
            capture_scale: TimeScale::ms1,
            traces: Vec::new(),
            readout: measure::Readout::default(),
            readout_of: None,
            peak_readout: measure::Readout::default(),
            peak_readout_of: None,
            cursors_time_on: state.cursors_time_on,
            cursors_time: state.cursors_time,
            cursors_level_on: state.cursors_level_on,
            cursors_level: state.cursors_level,
            smooth: true,
            retain: state.retain,
            retain_graded: state.retain_graded,
            retained: Retained::default(),
            retained_most: 0.0,
            retained_of: None,
            retained_texture: None,
            retained_changed: false,
            view: View::Time,
            math: MathOp::Off,
            spectrum_of: 1,
            spectrum_captures: 1,
            spectrum_average: SpectrumAverage::default(),
            spectrum_averaged: None,
            spectrum_single: None,
            rescaled_at: 0,
            traces_applied: 0,
            captures: 0,
            error: None,
            notice: None,
            screen_rect: None,
            shots: channel(),
            saves: channel(),
            saving: false,
            export_dir: state.export_dir,
            dmm_mode: DmmMode::DcV,
            dmm_mode_pending: false,
            sent_dmm_read: None,
            run_function: DeviceFunction::Scope,
            attention: (false, false),
            dmm_mode_changed: Instant::now(),
            dmm_reading: None,
            dmm_stats: DmmStats::default(),
            unavailable: Vec::new(),
            rate_since: Instant::now(),
            rate_count: 0,
            rate: 0.0,
        }
    }

    fn connected(&self) -> bool {
        matches!(self.link, Link::Connected(_))
    }

    fn connect(&mut self) {
        self.error = None;
        self.link = Link::Connecting;
        self.sent_acquire = None;
        self.sent_dmm_read = None;
        self.device.send(Command::Connect);
    }

    fn disconnect(&mut self) {
        self.device.send(Command::Disconnect);
    }

    fn handle_events(&mut self) {
        let events: Vec<Event> = self.device.poll().collect();
        for event in events {
            match event {
                Event::Connected(info, raw, has_generator) => {
                    self.link = Link::Connected(info);
                    // Show what the device is set to. If that is not known,
                    // make the device match what is shown instead.
                    self.unavailable.clear();
                    self.has_generator = has_generator;
                    self.test_signal_applied = None;
                    if has_generator == Some(false) {
                        self.unavailable.push(DeviceFunction::AWG);
                    }
                    self.awg_applied = None;
                    self.awg_output = None;
                    // Connecting switches the device to the scope.
                    self.settings.function = DeviceFunction::Scope;
                    self.applied = raw.map(|raw| {
                        self.settings.apply_raw(&raw);
                        self.settings.clone()
                    });
                    self.traces.clear();
                    self.clear_retained();
                }
                Event::Firmware(patch) => self.patch = patch,
                Event::Disconnected => {
                    self.link = Link::Disconnected;
                    // What this device did not have the next one may.
                    self.unavailable.clear();
                    self.has_generator = None;
                    self.patch = None;
                    self.auto_setting = false;
                    self.mode = AcquireMode::Stop;
                    self.sent_acquire = None;
                    self.sent_dmm_read = None;
                    self.dmm_reading = None;
                    self.waiting = false;
                }
                Event::Dmm(reading) => {
                    // Follow a change of mode made on the device.
                    if let Some(mode) = reading.mode
                        && mode != self.dmm_mode
                        && !self.dmm_mode_pending
                        && self.dmm_mode_changed.elapsed() > DMM_MODE_SETTLE
                    {
                        self.dmm_mode = mode;
                        self.dmm_stats = DmmStats::default();
                    }
                    // Right after a change of mode the readings are still
                    // those of the old one.
                    if reading.mode == Some(self.dmm_mode)
                        && self.dmm_mode_changed.elapsed() > DMM_MODE_SETTLE
                        && let Some(value) = reading.value()
                    {
                        self.dmm_stats.add(value);
                    }
                    self.dmm_reading = Some(reading);
                }
                Event::Function(function, applied) => {
                    // As with the settings: not while a change is on its way.
                    if self.device.is_current(applied) {
                        self.settings.function = function;
                        self.applied = Some(self.settings.clone());
                    }
                }
                Event::Awg(read, applied) => match (read, &self.awg_applied) {
                    (Some(read), None) => {
                        self.awg = AwgSettings::from_readback(&read);
                        self.awg_applied = Some(self.awg.clone());
                    }
                    // Not while a change made here is still on its way.
                    (Some(read), Some(_)) if self.device.is_current(applied) => {
                        self.awg.follow(&read);
                        self.awg_applied = Some(self.awg.clone());
                    }
                    // The device does not tell: make it match what is shown.
                    (None, None) => {
                        self.device.send(Command::Apply(self.awg.diff(None)));
                        self.awg_applied = Some(self.awg.clone());
                    }
                    _ => {}
                },
                // Not while a change made here is still on its way.
                Event::TestSignal(read, applied) => {
                    if self.test_signal_applied.is_none() || self.device.is_current(applied) {
                        self.test_signal = read;
                        self.test_signal_applied = Some(read);
                    }
                }
                Event::FunctionUnavailable(function) => {
                    self.unavailable.push(function.clone());
                    self.error = Some(format!(
                        "This device has no {}.",
                        function_name(&function).to_lowercase()
                    ));
                }
                Event::Settings(raw, applied) => {
                    // Follow what was changed on the device itself, with its
                    // controls or as a consequence of a change made here:
                    // moving a channel moves its trigger level along. Not
                    // while a change made here is still on its way, though.
                    if self.device.is_current(applied) {
                        self.settings.follow_raw(&raw);
                        self.applied = Some(self.settings.clone());
                    }
                }
                Event::Capture(capture) => {
                    if capture.applied < self.rescaled_at {
                        continue;
                    }
                    self.traces_applied = capture.applied;
                    self.traces =
                        screen::decode(&capture, samples_per_div(&self.settings.time_scale));
                    self.captures += 1;
                    self.aliased_lately = if self
                        .traces
                        .iter()
                        .any(|trace| analysis::looks_aliased(&trace.whole))
                    {
                        ALIASED_CAPTURES
                    } else {
                        self.aliased_lately.saturating_sub(1)
                    };
                    if self.retain != Retain::Off {
                        self.keep_retained();
                        let math = self.math_trace();
                        self.retained.add(
                            self.traces
                                .iter()
                                .chain(math.as_ref().map(|math| &math.trace)),
                            self.smooth,
                            self.retain,
                            Instant::now(),
                        );
                        self.retained_changed = true;
                    }
                    self.waiting = false;
                    self.capture_since = Instant::now();
                    self.rate_count += 1;
                }
                Event::Waiting => self.waiting = true,
                Event::AutoSetDone => self.auto_setting = false,
                Event::AcquireStopped => {
                    self.mode = AcquireMode::Stop;
                    self.waiting = false;
                    if let Some(sent) = &mut self.sent_acquire {
                        sent.mode = AcquireMode::Stop;
                    }
                }
                Event::Error(message) => {
                    if self.link == Link::Connecting {
                        self.link = Link::Disconnected;
                    }
                    self.error = Some(message);
                }
            }
        }

        let elapsed = self.rate_since.elapsed().as_secs_f32();
        if elapsed >= 1.0 {
            self.rate = self.rate_count as f32 / elapsed;
            self.rate_count = 0;
            self.rate_since = Instant::now();
        }
    }

    /// Reads the device back when the user turns to the window: it may have
    /// been changed with its own controls meanwhile. That is not done all
    /// the time because the device throws away the first key pressed on it
    /// after every command it gets.
    fn sync_on_attention(&mut self, ctx: &egui::Context) {
        let attention = ctx.input(|input| (input.focused, input.pointer.has_pointer()));
        let turned_to = (attention.0 && !self.attention.0) || (attention.1 && !self.attention.1);
        self.attention = attention;
        if turned_to && self.connected() {
            self.device.send(Command::Sync);
        }
    }

    /// Sends whatever changed in the UI to the device.
    fn sync(&mut self) {
        if !self.connected() {
            return;
        }

        let actions = self.settings.diff(self.applied.as_ref());
        if !actions.is_empty() {
            let rescales =
                self.applied.as_ref().is_some_and(|applied| {
                    applied.time_scale != self.settings.time_scale
                        || applied.channels.iter().zip(&self.settings.channels).any(
                            |(applied, now)| {
                                applied.scale != now.scale || applied.probe != now.probe
                            },
                        )
                });
            self.device.send(Command::Apply(actions));
            if rescales {
                self.rescaled_at = self.device.applies();
            }
        }
        if self.applied.as_ref() != Some(&self.settings) {
            self.applied = Some(self.settings.clone());
        }

        if self.settings.function == DeviceFunction::AWG
            && let Some(applied) = &self.awg_applied
        {
            let actions = self.awg.diff(Some(applied));
            if !actions.is_empty() {
                self.device.send(Command::Apply(actions));
                self.awg_applied = Some(self.awg.clone());
            }
        }

        if let Some(applied) = self.test_signal_applied
            && applied != self.test_signal
        {
            let signal = self.test_signal;
            let mut actions: Vec<Action> = Vec::new();
            if signal.frequency_hz != applied.frequency_hz {
                actions.push(Box::new(move |d| d.set_awg_frequency(signal.frequency_hz)));
            }
            if signal.duty != applied.duty {
                actions.push(Box::new(move |d| {
                    d.set_awg_duty_square(signal.duty as f32 / 100.0)
                }));
            }
            self.device.send(Command::Apply(actions));
            self.test_signal_applied = Some(signal);
        }

        // Run is for the function it was pressed in.
        if self.settings.function != self.run_function {
            self.run_function = self.settings.function.clone();
            self.mode = AcquireMode::Stop;
        }
        let dmm = self.settings.function == DeviceFunction::DMM;

        if dmm && self.dmm_mode_pending {
            let mode = self.dmm_mode;
            self.device.send(Command::Apply(vec![Box::new(move |d| {
                d.set_dmm_mode(mode)
            })]));
            self.dmm_mode_pending = false;
            self.dmm_mode_changed = Instant::now();
            self.dmm_stats = DmmStats::default();
        }
        let dmm_read = dmm && self.mode == AcquireMode::Run;
        if self.sent_dmm_read != Some(dmm_read) {
            self.device.send(Command::Dmm(dmm_read));
            self.sent_dmm_read = Some(dmm_read);
            self.dmm_stats = DmmStats::default();
            self.dmm_reading = None;
        }

        // With the trigger mode Single the device stops after a capture, but
        // reading that capture starts it again: left to itself, Run would
        // go on and on. It is to end after the one capture then.
        if self.sent_capture_rate != Some(self.capture_rate) {
            self.device.send(Command::Rate(self.capture_rate));
            self.sent_capture_rate = Some(self.capture_rate);
        }

        let single = self.settings.trigger_mode == TriggerMode::Single;
        let acquire = Acquire {
            mode: match self.mode {
                _ if dmm => AcquireMode::Stop,
                AcquireMode::Run if single => AcquireMode::Single,
                mode => mode,
            },
            channels: self.settings.enabled_channels(),
            // The whole screen of the device.
            samples: H_DIVS as usize * SAMPLES_PER_DIV,
        };
        if self.sent_acquire.as_ref() != Some(&acquire) {
            self.device.send(Command::Acquire(acquire.clone()));
            self.sent_acquire = Some(acquire);
            self.capture_since = Instant::now();
        }
    }

    // ------------------------------------------------------------------ UI

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            match &self.link {
                Link::Disconnected => {
                    if ui.button("Connect").clicked() {
                        self.connect();
                    }
                    ui.colored_label(IDLE_COLOR, "Not connected");
                }
                Link::Connecting => {
                    ui.add_enabled(false, egui::Button::new("Connect"));
                    ui.spinner();
                }
                Link::Connected(info) => {
                    let info = info.clone();
                    if ui.button("Disconnect").clicked() {
                        self.disconnect();
                    }
                    ui.colored_label(OK_COLOR, info);
                }
            }

            ui.separator();

            for function in [
                DeviceFunction::Scope,
                DeviceFunction::DMM,
                DeviceFunction::AWG,
            ] {
                let label = function_name(&function);
                // Known only once the device has refused it.
                let available = !self.unavailable.contains(&function);
                ui.add_enabled_ui(available, |ui| {
                    ui.selectable_value(&mut self.settings.function, function, label)
                        .on_disabled_hover_text("This device does not have it.");
                });
            }

            ui.separator();

            // Run captures with the scope and reads the multimeter.
            let scope = self.settings.function == DeviceFunction::Scope;
            ui.add_enabled_ui(self.can_acquire(), |ui| {
                // Also while a single capture is waited for: it can take
                // minutes at the slow time bases.
                let running = self.mode != AcquireMode::Stop;
                let label = if running { "Stop" } else { "Run" };
                if ui
                    .add(
                        egui::Button::new(label)
                            .selected(running)
                            .min_size(egui::vec2(64.0, 0.0)),
                    )
                    .on_hover_text("Space")
                    .clicked()
                {
                    self.toggle_run();
                }
                if ui
                    .add_enabled(self.can_single(), egui::Button::new("Single"))
                    .on_hover_text("One capture, then stop. S")
                    .clicked()
                {
                    self.single();
                }
                if ui
                    .add_enabled(self.can_auto(), egui::Button::new("Auto"))
                    .on_hover_text(
                        "Lets the device find settings that show the signal, as its Auto key \
                         does. It takes about a quarter of a minute. Not while it runs. A",
                    )
                    .clicked()
                {
                    self.auto_set();
                }
            });
            if self.auto_setting {
                ui.spinner();
                ui.label("The device is finding its settings…");
            }

            if scope {
                ui.separator();
                ui.add_enabled_ui(self.can_export(), |ui| {
                    if ui
                        .button("CSV")
                        .on_hover_text(
                            "Saves the samples on the screen: the time from the trigger \
                             point and the volts of each channel. Ctrl+S",
                        )
                        .clicked()
                    {
                        self.export_csv(ui.ctx());
                    }
                    if ui
                        .button("PNG")
                        .on_hover_text("Saves a picture of the screen. Ctrl+P")
                        .clicked()
                    {
                        self.export_png(ui.ctx());
                    }
                });
            }

            if self.mode == AcquireMode::Run {
                ui.separator();
                ui.label(format!("{:.1} captures/s", self.rate));
            }
        });
    }

    /// Whether Run, Single and Auto are to be had.
    fn can_acquire(&self) -> bool {
        self.connected()
            && !self.auto_setting
            && match self.settings.function {
                DeviceFunction::Scope => !self.settings.enabled_channels().is_empty(),
                DeviceFunction::DMM => true,
                DeviceFunction::AWG => false,
            }
    }

    fn can_single(&self) -> bool {
        self.can_acquire()
            && self.mode == AcquireMode::Stop
            && self.settings.function == DeviceFunction::Scope
    }

    /// Not while capturing: it is not known what the device does with Auto
    /// while it is locked.
    fn can_auto(&self) -> bool {
        self.can_acquire()
            && self.mode == AcquireMode::Stop
            && self.settings.function == DeviceFunction::Scope
    }

    fn can_export(&self) -> bool {
        self.settings.function == DeviceFunction::Scope
            && !self.traces.is_empty()
            && !self.traces_stale()
            && !self.saving
    }

    /// Whether the capture shown was taken at another time base, scale or
    /// probe than the settings are now.
    fn traces_stale(&self) -> bool {
        self.traces_applied < self.rescaled_at
    }

    fn toggle_run(&mut self) {
        self.mode = if self.mode != AcquireMode::Stop {
            AcquireMode::Stop
        } else {
            AcquireMode::Run
        };
    }

    fn single(&mut self) {
        // Make sure the request is seen as a new one.
        self.sent_acquire = None;
        self.mode = AcquireMode::Single;
    }

    fn auto_set(&mut self) {
        self.auto_setting = true;
        self.device.send(Command::AutoSet);
    }

    fn export_csv(&mut self, ctx: &egui::Context) {
        let math = self.math_trace();
        let text = export::csv(&self.traces, &self.settings, math.as_ref());
        self.save(ctx, text.into_bytes(), "csv");
    }

    fn export_png(&mut self, ctx: &egui::Context) {
        // The picture is taken of the next frame. Where it goes is asked
        // once it is there, so it shows the moment it was asked for.
        self.saving = true;
        let shots = self.shots.0.clone();
        let repaint = ctx.clone();
        ctx.request_screenshot(move |shot| {
            let _ = shots.send(shot);
            repaint.request_repaint();
        });
    }

    /// What is to be remembered for the next run, as it is now.
    fn state(&self, ctx: &egui::Context) -> State {
        // The size the window has when it is not made as large as the
        // screen: that is not a size to start with.
        let window = ctx.input(|input| {
            let viewport = input.viewport();
            let plain = viewport.maximized != Some(true)
                && viewport.fullscreen != Some(true)
                && viewport.minimized != Some(true);
            viewport
                .inner_rect
                .filter(|_| plain)
                .map(|rect| [rect.width(), rect.height()])
        });
        State {
            window: window.or(self.saved.window),
            cursors_time_on: self.cursors_time_on,
            cursors_time: self.cursors_time,
            cursors_level_on: self.cursors_level_on,
            cursors_level: self.cursors_level,
            export_dir: self.export_dir.clone(),
            capture_rate: self.capture_rate,
            retain: self.retain,
            retain_graded: self.retain_graded,
        }
    }

    /// Writes what is to be remembered once it has changed and then stayed
    /// for a moment: not for every step of a window being resized.
    fn remember(&mut self, ctx: &egui::Context) {
        const SETTLE: Duration = Duration::from_secs(1);
        self.current = self.state(ctx);
        if self.current == self.saved {
            self.save_at = None;
            return;
        }
        match self.save_at {
            Some(at) if Instant::now() >= at => {
                self.current.save();
                self.saved = self.current.clone();
                self.save_at = None;
            }
            Some(_) => {}
            None => self.save_at = Some(Instant::now() + SETTLE),
        }
        ctx.request_repaint_after(SETTLE);
    }

    /// The keys that do what the buttons do. Not while something is being
    /// typed in.
    fn shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        let pressed = |modifiers: egui::Modifiers, key: egui::Key| {
            ctx.input_mut(|input| input.consume_key(modifiers, key))
        };
        let plain = egui::Modifiers::NONE;
        let command = egui::Modifiers::COMMAND;
        let scope = self.settings.function == DeviceFunction::Scope;

        if pressed(command, egui::Key::S) && self.can_export() {
            self.export_csv(ctx);
        }
        if pressed(command, egui::Key::P) && self.can_export() {
            self.export_png(ctx);
        }
        if pressed(plain, egui::Key::Space) && self.can_acquire() {
            self.toggle_run();
        }
        if pressed(plain, egui::Key::S) && self.can_single() {
            self.single();
        }
        if pressed(plain, egui::Key::A) && self.can_auto() {
            self.auto_set();
        }
        if !scope || self.auto_setting {
            return;
        }

        // The time bases are in order, the fastest first.
        let scales: Vec<TimeScale> = TimeScale::my_iter().collect();
        if let Some(at) = scales.iter().position(|s| *s == self.settings.time_scale) {
            if pressed(plain, egui::Key::ArrowRight) && at > 0 {
                self.settings.time_scale = scales[at - 1].clone();
            }
            if pressed(plain, egui::Key::ArrowLeft) && at + 1 < scales.len() {
                self.settings.time_scale = scales[at + 1].clone();
            }
        }
        for (key, channel) in [egui::Key::Num1, egui::Key::Num2].into_iter().zip(0..) {
            if pressed(plain, key) {
                let enabled = &mut self.settings.channels[channel].enabled;
                *enabled = !*enabled;
            }
        }
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| match (&self.error, &self.notice) {
            (Some(message), _) => {
                ui.colored_label(ERROR_COLOR, format!("Error: {}", message));
                if ui.small_button("Dismiss").clicked() {
                    self.error = None;
                }
            }
            (None, notice) => {
                self.state_hint(ui);
                if let Some(notice) = notice {
                    ui.separator();
                    ui.label(notice);
                }
            }
        });
    }

    /// What state the program is in and what to do about it.
    fn state_hint(&self, ui: &mut egui::Ui) {
        if !self.connected() {
            ui.weak("Connect a Hantek 2xx2 handheld oscilloscope over USB and press Connect");
            return;
        }
        let run = match self.settings.function {
            DeviceFunction::Scope => "capture",
            DeviceFunction::DMM => "read the multimeter",
            DeviceFunction::AWG => {
                ui.weak("Ready");
                return;
            }
        };
        if self.mode == AcquireMode::Stop {
            ui.label(RichText::new("Stopped.").strong().color(WARN_COLOR));
            ui.weak(format!(
                "The device is free to use by its own keys. Press Run to {run} here: that \
                 locks its keys and its screen until Stop."
            ));
        } else {
            ui.weak("Running. The keys and the screen of the device are locked until Stop.");
        }
    }

    /// Asks the user where to save `contents` and saves them there.
    fn save(&mut self, ctx: &egui::Context, contents: Vec<u8>, extension: &'static str) {
        self.saving = true;
        self.notice = None;
        export::save(
            contents,
            extension,
            self.export_dir.clone(),
            self.saves.0.clone(),
            ctx.clone(),
        );
    }

    /// Takes what the export was waiting for: a picture of the window to
    /// save, or word of a file being saved.
    fn handle_export(&mut self, ctx: &egui::Context) {
        while let Ok(shot) = self.shots.1.try_recv() {
            self.saving = false;
            let png = match self.screen_rect {
                Some(rect) => export::png(&shot, rect, ctx.pixels_per_point()),
                None => Err("the screen is not shown".to_owned()),
            };
            match png {
                Ok(file) => self.save(ctx, file, "png"),
                Err(message) => self.error = Some(format!("no picture: {message}")),
            }
        }
        while let Ok(saved) = self.saves.1.try_recv() {
            self.saving = false;
            match saved {
                Ok(Some(path)) => {
                    self.notice = Some(format!("Saved {}", path.display()));
                    self.export_dir = path.parent().map(PathBuf::from);
                }
                Ok(None) => {}
                Err(message) => self.error = Some(format!("not saved: {message}")),
            }
        }
    }

    fn controls(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical().show(ui, |ui| {
            for idx in 0..NUM_CHANNELS {
                self.channel_controls(ui, idx);
            }
            self.horizontal_controls(ui);
            self.trigger_controls(ui);
            if self.connected() && self.has_generator == Some(false) {
                self.test_signal_controls(ui);
            }
        });
    }

    /// The square that a device without a generator puts out instead.
    fn test_signal_controls(&mut self, ui: &mut egui::Ui) {
        // Until the device has told its frequency there is nothing to change.
        let known = self.test_signal_applied.is_some();
        let max = AwgType::Square.max_frequency();
        let signal = &mut self.test_signal;
        section(ui, "Test signal", None, |ui| {
            ui.add_enabled_ui(known, |ui| {
                grid(ui, "test_signal", |ui| {
                    ui.label("Frequency");
                    frequency_control(ui, &mut signal.frequency_hz, max);
                    ui.end_row();

                    ui.label("High");
                    ui.add(egui::Slider::new(&mut signal.duty, 0..=100).suffix(" %"));
                    ui.end_row();
                });
            });
        });
        signal.frequency_hz = signal.frequency_hz.clamp(1, max);
        signal.duty = signal.duty.min(100);
    }

    fn channel_controls(&mut self, ui: &mut egui::Ui, idx: usize) {
        let color = CHANNEL_COLORS[idx];
        let channel = &mut self.settings.channels[idx];
        // The scale is told with the probe in it, as on the device.
        let probe = channel.probe.clone();
        section(ui, &format!("Channel {}", idx + 1), Some(color), |ui| {
            ui.checkbox(&mut channel.enabled, "Enabled");
            ui.add_enabled_ui(channel.enabled, |ui| {
                grid(ui, ("channel", idx), |ui| {
                    ui.label("Scale");
                    stepper(
                        ui,
                        ("scale", idx),
                        &mut channel.scale,
                        Scale::my_iter(),
                        |v| format!("{}/div", format_scale(v, &probe)),
                    );
                    ui.end_row();

                    ui.label("Position");
                    ui.add(
                        egui::Slider::new(&mut channel.offset_div, -V_DIVS / 2.0..=V_DIVS / 2.0)
                            .step_by(0.04)
                            .fixed_decimals(2)
                            .suffix(" div"),
                    );
                    ui.end_row();

                    ui.label("Coupling");
                    ui.horizontal(|ui| {
                        for option in Coupling::my_iter() {
                            let text = option.to_string();
                            ui.selectable_value(&mut channel.coupling, option, text);
                        }
                    });
                    ui.end_row();

                    ui.label("Probe");
                    ui.horizontal(|ui| {
                        for option in Probe::my_iter() {
                            let text = option.to_string().to_lowercase();
                            ui.selectable_value(&mut channel.probe, option, text);
                        }
                    });
                    ui.end_row();

                    ui.label("Bandwidth");
                    ui.checkbox(&mut channel.bw_limit, "Limit");
                    ui.end_row();
                });
            });
        });
    }

    fn horizontal_controls(&mut self, ui: &mut egui::Ui) {
        // Only a patched firmware lets it be chosen.
        let can_set_rate = self.connected() && self.patch.is_some_and(|patch| patch.restart_timing);
        let capture_rate = &mut self.capture_rate;
        let settings = &mut self.settings;
        section(ui, "Horizontal", None, |ui| {
            grid(ui, "horizontal", |ui| {
                ui.label("Time base");
                stepper(
                    ui,
                    "time_scale",
                    &mut settings.time_scale,
                    TimeScale::my_iter(),
                    |v| format!("{}/div", pretty_unit(v)),
                );
                ui.end_row();

                ui.label("Position");
                ui.add(
                    egui::Slider::new(&mut settings.time_offset_div, -H_DIVS / 2.0..=H_DIVS / 2.0)
                        .step_by(0.04)
                        .fixed_decimals(2)
                        .suffix(" div"),
                );
                ui.end_row();

                if can_set_rate {
                    ui.label("Capture rate").on_hover_text(CAPTURE_RATE_HINT);
                    egui::ComboBox::from_id_salt("capture_rate")
                        .width(110.0)
                        .selected_text(capture_rate_label(*capture_rate))
                        .show_ui(ui, |ui| {
                            for rate in CaptureRate::ALL {
                                ui.selectable_value(capture_rate, rate, capture_rate_label(rate));
                            }
                        })
                        .response
                        .on_hover_text(CAPTURE_RATE_HINT);
                    ui.end_row();
                }
            });
        });
    }

    fn trigger_controls(&mut self, ui: &mut egui::Ui) {
        let settings = &mut self.settings;
        section(ui, "Trigger", None, |ui| {
            grid(ui, "trigger", |ui| {
                ui.label("Source");
                ui.horizontal(|ui| {
                    for ch in 1..=NUM_CHANNELS {
                        let text = RichText::new(format!("CH{}", ch)).color(CHANNEL_COLORS[ch - 1]);
                        ui.selectable_value(&mut settings.trigger_source, ch, text);
                    }
                });
                ui.end_row();

                ui.label("Mode");
                ui.horizontal(|ui| {
                    for option in TriggerMode::my_iter() {
                        let text = option.to_string();
                        ui.selectable_value(&mut settings.trigger_mode, option, text);
                    }
                });
                ui.end_row();

                ui.label("Slope");
                ui.horizontal(|ui| {
                    for option in TriggerSlope::my_iter() {
                        let text = option.to_string();
                        ui.selectable_value(&mut settings.trigger_slope, option, text);
                    }
                });
                ui.end_row();

                ui.label("Level");
                ui.add(
                    egui::Slider::new(
                        &mut settings.trigger_level_div,
                        -V_DIVS / 2.0..=V_DIVS / 2.0,
                    )
                    .step_by(0.04)
                    .fixed_decimals(2)
                    .suffix(" div"),
                );
                ui.end_row();
            });
        });
    }

    fn awg_controls(&mut self, ui: &mut egui::Ui) {
        let connected = self.connected();
        // Until the device has told its settings there is nothing to change.
        let known = !connected || self.awg_applied.is_some();
        let mut output = None;

        section(ui, "Output", None, |ui| {
            ui.add_enabled_ui(connected, |ui| {
                ui.horizontal(|ui| {
                    for (on, label) in [(true, "On"), (false, "Off")] {
                        let selected = self.awg_output == Some(on);
                        if ui
                            .add(
                                egui::Button::new(label)
                                    .selected(selected)
                                    .min_size(egui::vec2(64.0, 0.0)),
                            )
                            .clicked()
                        {
                            output = Some(on);
                        }
                    }
                });
            });
            if connected && self.awg_output.is_none() {
                ui.weak("The device does not tell whether it is on.");
            }
        });

        let awg = &mut self.awg;
        section(ui, "Waveform", None, |ui| {
            ui.add_enabled_ui(known, |ui| {
                grid(ui, "awg", |ui| {
                    ui.label("Shape");
                    egui::ComboBox::from_id_salt("awg_type")
                        .width(150.0)
                        .selected_text(awg_type_label(&awg.waveform))
                        .show_ui(ui, |ui| {
                            for option in AwgType::my_iter() {
                                let text = awg_type_label(&option);
                                ui.selectable_value(&mut awg.waveform, option, text);
                            }
                        });
                    ui.end_row();

                    let max = awg.waveform.max_frequency();
                    ui.label("Frequency");
                    frequency_control(ui, &mut awg.frequency_hz, max);
                    ui.end_row();

                    ui.label("");
                    ui.weak(format!(
                        "{}, up to {}",
                        format_si(awg.frequency_hz as f64, "Hz"),
                        format_si(max as f64, "Hz"),
                    ));
                    ui.end_row();

                    // Amplitude and offset share what the output can do.
                    let room = AWG_MAX_LEVEL - awg.offset_v.abs();
                    ui.label("Amplitude");
                    ui.add(
                        egui::DragValue::new(&mut awg.amplitude_v)
                            .range(0.0..=room)
                            .speed(0.01)
                            .fixed_decimals(3)
                            .suffix(" V"),
                    );
                    ui.end_row();

                    let room = AWG_MAX_LEVEL - awg.amplitude_v;
                    ui.label("Offset");
                    ui.add(
                        egui::DragValue::new(&mut awg.offset_v)
                            .range(-room..=room)
                            .speed(0.01)
                            .fixed_decimals(3)
                            .suffix(" V"),
                    );
                    ui.end_row();

                    fn part(value: &mut u8, max: u8) -> egui::Slider<'_> {
                        egui::Slider::new(value, 0..=max).suffix(" %")
                    }
                    match awg.waveform {
                        AwgType::Square => {
                            ui.label("High");
                            ui.add(part(&mut awg.duty_square, 100));
                            ui.end_row();
                        }
                        AwgType::Ramp => {
                            ui.label("Rise");
                            ui.add(part(&mut awg.duty_ramp, 100));
                            ui.end_row();
                        }
                        AwgType::Trap => {
                            // The parts make up a period.
                            let (rise, high, fall) = (awg.trap_rise, awg.trap_high, awg.trap_fall);
                            ui.label("Rise");
                            ui.add(part(&mut awg.trap_rise, 100 - high - fall));
                            ui.end_row();
                            ui.label("High");
                            ui.add(part(&mut awg.trap_high, 100 - rise - fall));
                            ui.end_row();
                            ui.label("Fall");
                            ui.add(part(&mut awg.trap_fall, 100 - rise - high));
                            ui.end_row();
                            ui.label("Low");
                            ui.label(format!("{} %", awg.trap_low()));
                            ui.end_row();
                        }
                        _ => {}
                    }
                });
            });
            ui.add_space(4.0);
            ui.weak(format!(
                "The output stays within ±{} V: amplitude and offset share that.",
                AWG_MAX_LEVEL
            ));
        });
        awg.limit();

        if let Some(on) = output {
            self.awg_output = Some(on);
            self.device.send(Command::Apply(vec![Box::new(move |d| {
                if on { d.awg_start() } else { d.awg_stop() }
            })]));
        }
    }

    /// What the generator is set to put out.
    fn awg_view(&mut self, ui: &mut egui::Ui) {
        let awg = &self.awg;
        let period = 1.0 / awg.frequency_hz.max(1) as f64;
        let caption = format!(
            "{}    {}    {} … {}",
            awg_type_label(&awg.waveform),
            format_si(awg.frequency_hz as f64, "Hz"),
            format_volts(awg.offset_v - awg.amplitude_v),
            format_volts(awg.offset_v + awg.amplitude_v),
        );
        let (state, state_color) = match (&self.link, self.awg_output) {
            (Link::Connected(_), Some(true)) => ("ON", OK_COLOR),
            (Link::Connected(_), Some(false)) => ("OFF", ERROR_COLOR),
            (Link::Connected(_), None) => ("", IDLE_COLOR),
            _ => ("OFFLINE", IDLE_COLOR),
        };
        let times = [
            "0".to_string(),
            format_si(period, "s"),
            format_si(2.0 * period, "s"),
        ];
        screen::show_waveform(
            ui,
            ui.available_size(),
            &Waveform {
                shape: &|phase| awg.shape(phase),
                amplitude: awg.amplitude_v,
                offset: awg.offset_v,
                limit: AWG_MAX_LEVEL,
                times: &times,
                unknown: "This waveform is stored on the device and not known here.",
                caption: &caption,
                state,
                state_color,
            },
        );
    }

    fn clear_retained(&mut self) {
        if self.retained.captures() > 0 {
            self.retained.clear();
            self.retained_changed = true;
        }
        // The texture is written only where the new traces pass: one kept
        // would show the old ones elsewhere, if a capture is added before
        // the screen is next drawn.
        self.retained_texture = None;
    }

    /// Keeps the retained traces only as long as they are of what is
    /// captured now: at other settings the traces are elsewhere on the
    /// screen, and mean something else.
    fn keep_retained(&mut self) {
        let same = self.retain != Retain::Off
            && self
                .retained_of
                .as_ref()
                .is_some_and(|(settings, smooth, math)| {
                    *settings == self.settings && *smooth == self.smooth && *math == self.math
                });
        if !same {
            self.clear_retained();
            self.retained_of = (self.retain != Retain::Off)
                .then(|| (self.settings.clone(), self.smooth, self.math));
        }
    }

    /// The retained traces for the screen, made anew only if there is
    /// another capture in them.
    fn retained_texture(&mut self, ctx: &egui::Context) -> Option<egui::TextureId> {
        if self.retained.captures() == 0 {
            self.retained_texture = None;
            self.retained_changed = false;
            return None;
        }
        let options = egui::TextureOptions::LINEAR;
        if self.retained_changed || self.retained_texture.is_none() {
            // Once: it goes over the whole picture.
            let picture = self.retained.image(self.retain_graded);
            self.retained_most = picture.most.unwrap_or(0.0);
            let texture = self.retained_texture.get_or_insert_with(|| {
                let clear = egui::ColorImage::filled(retain::SIZE, Color32::TRANSPARENT);
                ctx.load_texture("retained", clear, options)
            });
            // Only the rows traces passed: the rest stays clear until the
            // picture is cleared, and that drops the texture.
            if !picture.rows.is_empty() {
                texture.set_partial([0, picture.rows.start], picture.image, options);
            }
        }
        self.retained_changed = false;
        self.retained_texture.as_ref().map(|texture| texture.id())
    }

    fn scope(&mut self, ui: &mut egui::Ui) {
        self.keep_retained();
        let retained = if self.view == View::Time {
            self.retained_texture(ui.ctx())
        } else {
            None
        };

        let settings = &self.settings;

        let mut caption = String::new();
        for (idx, channel) in settings.channels.iter().enumerate() {
            if channel.enabled {
                let scale = format_scale(&channel.scale, &channel.probe);
                caption += &format!("CH{} {}/div    ", idx + 1, scale);
            }
        }
        caption += &format!("H {}/div", pretty_unit(&settings.time_scale));
        if self.retain != Retain::Off && self.view == View::Time {
            caption += &format!("    {} retained", self.retained.captures());
        }

        // A change of the time base makes the device start over.
        if self.capture_scale != settings.time_scale {
            self.capture_scale = settings.time_scale.clone();
            self.aliased_lately = 0;
            self.capture_since = Instant::now();
        }
        let (state, state_color) = match (&self.link, self.mode, self.waiting) {
            (Link::Connected(_), AcquireMode::Stop, _) => ("STOP".to_owned(), ERROR_COLOR),
            (Link::Connected(_), _, waiting) => {
                // At the slow time bases the device has nothing to give for
                // a long time, trigger or not: tell how far it is.
                let takes = capture_secs(&settings.time_scale);
                let elapsed = self.capture_since.elapsed().as_secs_f64();
                if takes >= SLOW_CAPTURE_SECS && elapsed < takes + OVERDUE_SECS {
                    ui.ctx().request_repaint_after(Duration::from_millis(250));
                    let state = format!(
                        "RUN    {} of {}",
                        format_wait(elapsed.min(takes)),
                        format_wait(takes)
                    );
                    (state, OK_COLOR)
                } else if waiting {
                    ("WAIT".to_owned(), WARN_COLOR)
                } else {
                    ("RUN".to_owned(), OK_COLOR)
                }
            }
            _ => ("OFFLINE".to_owned(), IDLE_COLOR),
        };

        let offsets: Vec<Marker> = settings
            .channels
            .iter()
            .enumerate()
            .filter(|(_, channel)| channel.enabled)
            .map(|(idx, channel)| Marker {
                channel: idx + 1,
                div: channel.offset_div,
            })
            .collect();

        let math = self.math_trace();
        if let Some(math) = &math {
            caption += &format!("    M {}/div", format_math(math.per_div, math.unit));
        }

        // The measurements of each trace, the two rows of cursors and the
        // row of the views.
        let rows = self.traces.len().max(1) + math.is_some() as usize + 3;
        let readout_height = 24.0 * rows as f32;
        let mut size = ui.available_size();
        size.y = (size.y - readout_height).max(100.0);

        self.screen_rect = Some(egui::Rect::from_min_size(ui.cursor().min, size));
        let mut peak = None;
        match self.view {
            View::Xy => self.xy_view(ui, size, &state, state_color),
            View::Spectrum => {
                peak = self.spectrum_view(ui, size, math.as_ref(), &state, state_color);
            }
            View::Time => {
                let action = screen::show(
                    ui,
                    size,
                    &ScreenInfo {
                        traces: &self.traces,
                        math: math.as_ref().map(|math| &math.trace),
                        h_divs: H_DIVS as usize,
                        offsets: &offsets,
                        trigger: Some(Marker {
                            channel: settings.trigger_source,
                            div: settings.trigger_level_div,
                        }),
                        time_div: settings.time_offset_div,
                        cursors_time: self.cursors_time_on.then_some(self.cursors_time),
                        cursors_level: self.cursors_level_on.then_some(self.cursors_level),
                        smooth: self.smooth,
                        retained,
                        retained_alone: self.retain_graded,
                        caption: &caption,
                        state: &state,
                        state_color,
                    },
                );

                // What was dragged on the screen. The sync that follows every frame
                // sends it to the device.
                if let Some((channel, div)) = action.channel_offset {
                    self.settings.channels[channel - 1].offset_div = div;
                }
                if let Some(div) = action.trigger_level {
                    self.settings.trigger_level_div = div;
                }
                if let Some(div) = action.time_div {
                    self.settings.time_offset_div = div;
                }

                if let Some((idx, div)) = action.cursor_time {
                    self.cursors_time[idx] = div;
                }
                if let Some((idx, div)) = action.cursor_level {
                    self.cursors_level[idx] = div;
                }
            }
        }

        if let Some(outer) = self.screen_rect {
            self.aliasing_badge(ui, outer, &state);
            if retained.is_some() && self.retain_graded {
                self.graded_legend(ui, outer, &caption);
            }
        }

        self.measure(ui.ctx(), math.as_ref());
        self.readout(ui, math.as_ref());
        self.cursor_readout(ui);
        self.analysis_row(ui, peak);
    }

    /// Whether what is shown may be of a signal too fast for the rate it
    /// was sampled at, which the device does not keep out: see
    /// [`model_bandwidth_hz`].
    fn aliasing(&self) -> Option<Aliasing> {
        let model_hz = match &self.link {
            Link::Connected(info) => model_bandwidth_hz(info),
            _ => model_bandwidth_hz(""),
        };
        let time_scale = self.settings.time_scale.secs_per_div();
        let mut found: Option<Aliasing> = None;
        for trace in &self.traces {
            let Some(channel) = self.settings.channels.get(trace.channel.wrapping_sub(1)) else {
                continue;
            };
            let aliasing = Aliasing {
                nyquist_hz: trace.per_div as f64 / time_scale / 2.0,
                bandwidth_hz: if channel.bw_limit {
                    BANDWIDTH_LIMITED_HZ
                } else {
                    model_hz
                },
                likely: self.aliased_lately > 0,
            };
            if aliasing.nyquist_hz >= aliasing.bandwidth_hz {
                continue;
            }
            // Of the channels shown, the one that lets the most through.
            let worse = found
                .as_ref()
                .is_none_or(|found| aliasing.bandwidth_hz > found.bandwidth_hz);
            if worse {
                found = Some(aliasing);
            }
        }
        found
    }

    /// What the colours of the graded picture stand for, in the header of
    /// the screen after its caption: so it is in a PNG of the screen too.
    fn graded_legend(&self, ui: &mut egui::Ui, outer: egui::Rect, caption: &str) {
        const BAR: egui::Vec2 = egui::vec2(72.0, 8.0);
        const STEPS: usize = 24;

        let font = egui::FontId::proportional(12.0);
        let painter = ui.painter();
        let width = |text: &str| {
            painter
                .layout_no_wrap(text.to_owned(), font.clone(), IDLE_COLOR)
                .size()
                .x
        };
        // The caption begins at the left edge of the graticule, 18 from
        // that of the screen.
        let mut x = outer.left() + 18.0 + width(caption) + 16.0;
        let top = outer.top() + 5.0;
        let start = x;
        x = painter
            .text(
                egui::pos2(x, top),
                egui::Align2::LEFT_TOP,
                "1",
                font.clone(),
                IDLE_COLOR,
            )
            .right()
            + 5.0;
        let step = BAR.x / STEPS as f32;
        for idx in 0..STEPS {
            painter.rect_filled(
                egui::Rect::from_min_size(
                    egui::pos2(x + idx as f32 * step, top + 4.0),
                    egui::vec2(step + 0.5, BAR.y),
                ),
                0.0,
                retain::grade(idx as f32 / (STEPS - 1) as f32),
            );
        }
        x += BAR.x + 5.0;
        let most = retain::graded_most(self.retained_most);
        let end = painter.text(
            egui::pos2(x, top),
            egui::Align2::LEFT_TOP,
            format!("{most:.0}"),
            font,
            IDLE_COLOR,
        );
        let rect = egui::Rect::from_min_max(egui::pos2(start, top), end.max);
        ui.interact(rect, ui.scope_id().with("graded"), egui::Sense::hover())
            .on_hover_text(
                "How many of the retained traces passed a place of the screen, from one \
                 to the most that passed any. Each step of colour is as many times more: \
                 what is rare shows next to what is not.",
            );
    }

    /// Says in the header of the screen, left of the state, at what rate
    /// the device samples, dim, and as a warning instead that what is shown
    /// is aliased if a capture looks like it. That it only can be is so at
    /// most time bases and is no news: pointing at the rate tells it.
    fn aliasing_badge(&self, ui: &mut egui::Ui, outer: egui::Rect, state: &str) {
        // A screen less wide has no room for all of it beside the caption.
        const WIDE: f32 = 900.0;

        let Some(trace) = self.traces.first() else {
            return;
        };
        let rate_hz = trace.per_div as f64 / self.settings.time_scale.secs_per_div();
        let rate = format_si(rate_hz, "Sa/s");
        let aliasing = self.aliasing();
        let (text, color) = match &aliasing {
            Some(aliasing) if aliasing.likely => {
                let text = if outer.width() >= WIDE {
                    format!(
                        "Aliasing likely: Fs/2 {} < {} input",
                        format_si(aliasing.nyquist_hz, "Hz"),
                        format_si(aliasing.bandwidth_hz, "Hz")
                    )
                } else {
                    "Aliasing likely".to_owned()
                };
                (text, WARN_COLOR)
            }
            _ => (rate.clone(), IDLE_COLOR),
        };
        let font = egui::FontId::proportional(12.0);
        let painter = ui.painter();
        // Room for the widest of the states, so that this does not move
        // when the state goes from RUN to WAIT and back.
        let state_width = [state, "OFFLINE", "STOP", "WAIT", "RUN"]
            .into_iter()
            .map(|state| {
                painter
                    .layout_no_wrap(state.to_owned(), font.clone(), color)
                    .size()
                    .x
            })
            .fold(0.0, f32::max);
        // The state is at the right end of the header, 18 from the edge.
        let at = egui::pos2(outer.right() - 18.0 - state_width - 16.0, outer.top() + 5.0);
        let rect = painter.text(at, egui::Align2::RIGHT_TOP, text, font, color);
        let hover = match &aliasing {
            Some(aliasing) => {
                let nyquist = format_si(aliasing.nyquist_hz, "Hz");
                let seen = if aliasing.likely {
                    "The samples of a capture had little to do with each other: it looks \
                     like a signal at or above that frequency."
                } else {
                    "The last captures do not look like it."
                };
                format!(
                    "The device samples at {rate} at this time base and does not \
                     filter before: what the signal has above half of that, {nyquist}, \
                     would show as something slower, in the trace and in the spectrum. \
                     The input lets through up to {}.\n\n{seen}\n\nA faster time base \
                     samples faster. With `Bandwidth Limit` the input ends at {}. For \
                     what is far below, like the audio in a stream of bits, a low-pass \
                     filter before the probe is what helps.",
                    format_si(aliasing.bandwidth_hz, "Hz"),
                    format_si(BANDWIDTH_LIMITED_HZ, "Hz"),
                )
            }
            None => format!(
                "The device samples at {rate} at this time base. Half of that, {}, is \
                 not below what the input lets through: nothing can be aliased.",
                format_si(rate_hz / 2.0, "Hz"),
            ),
        };
        ui.interact(rect, ui.scope_id().with("aliasing"), egui::Sense::hover())
            .on_hover_text(hover);
    }

    /// How the samples of a channel, 1 or 2, become volts.
    fn volts_of(&self, channel: usize) -> Volts {
        let settings = &self.settings.channels[channel - 1];
        Volts {
            offset_div: settings.offset_div,
            per_div: settings.scale.raw_value() * probe_factor(&settings.probe),
        }
    }

    fn trace_of(&self, channel: usize) -> Option<&Trace> {
        self.traces.iter().find(|trace| trace.channel == channel)
    }

    /// The math trace, if it is on and both channels are captured.
    fn math_trace(&self) -> Option<Math> {
        analysis::math(
            self.math,
            [
                (self.trace_of(1)?, self.volts_of(1)),
                (self.trace_of(2)?, self.volts_of(2)),
            ],
        )
    }

    /// Channel 2 over channel 1.
    fn xy_view(&mut self, ui: &mut egui::Ui, size: egui::Vec2, state: &str, state_color: Color32) {
        // What a sample can be reaches a little beyond the eight divisions
        // of the screen: ten take all of it.
        const DIVS: usize = 10;
        let mut lines = Vec::new();
        if let (Some(x), Some(y)) = (self.trace_of(1), self.trace_of(2)) {
            let (x, y) = if self.smooth && !x.curve.is_empty() && x.curve.len() == y.curve.len() {
                (&x.curve, &y.curve)
            } else {
                (&x.divs, &y.divs)
            };
            lines.push(GraphLine {
                color: CHANNEL_COLORS[1],
                points: x
                    .iter()
                    .zip(y)
                    .map(|(x, y)| [x + DIVS as f32 / 2.0, y + V_DIVS / 2.0])
                    .collect(),
            });
        }
        let scale = |idx: usize| {
            let channel = &self.settings.channels[idx];
            format_scale(&channel.scale, &channel.probe)
        };
        let caption = format!("X CH1 {}/div    Y CH2 {}/div", scale(0), scale(1));
        screen::show_graph(
            ui,
            size,
            &Graph {
                h_divs: DIVS,
                v_divs: V_DIVS as usize,
                square: true,
                axes: true,
                lines: &lines,
                mark: None,
                x_labels: &[],
                y_labels: &[],
                message: lines
                    .is_empty()
                    .then_some("XY takes a capture of both channels."),
                caption: &caption,
                state,
                state_color,
            },
        );
    }

    /// The spectrum of one of the traces. Returns what to tell of its
    /// highest peak.
    fn spectrum_view(
        &mut self,
        ui: &mut egui::Ui,
        size: egui::Vec2,
        math: Option<&Math>,
        state: &str,
        state_color: Color32,
    ) -> Option<String> {
        const DB_PER_DIV: f32 = 10.0;

        // Out of `self` while `source` has the traces of it.
        let mut average = std::mem::take(&mut self.spectrum_average);
        let mut averaged = self.spectrum_averaged;
        let mut single = self.spectrum_single.take();

        // Of what there is, if what was chosen is not there.
        let source = if self.spectrum_of == MATH_CHANNEL {
            math.map(|math| (&math.trace, math.per_div, math.unit))
        } else {
            None
        }
        .or_else(|| {
            let trace = self
                .trace_of(self.spectrum_of)
                .or_else(|| self.traces.first())?;
            Some((trace, self.volts_of(trace.channel).per_div, "V"))
        });
        let time_scale = self.settings.time_scale.secs_per_div();
        let of_capture = |(trace, per_div, _): (&Trace, f32, &str)| {
            let values: Vec<f32> = trace.whole.iter().map(|div| div * per_div).collect();
            analysis::spectrum(&values, trace.per_div as f64 / time_scale)
        };
        let spectrum = if self.spectrum_captures <= 1 {
            average.clear();
            averaged = None;
            // Worked out once for a capture, not each time it is drawn.
            source.and_then(|source| {
                let made_of = (source.0.channel, source.1.to_bits(), self.math);
                let key = (self.captures, made_of, time_scale.to_bits());
                if let Some((kept, spectrum)) = &single
                    && *kept == key
                {
                    return Some(spectrum.clone());
                }
                let spectrum = of_capture(source)?;
                single = Some((key, spectrum.clone()));
                Some(spectrum)
            })
        } else if let Some(source) = source {
            // Each capture goes into the mean once, however often it is
            // drawn. The mean is of one thing and of captures that followed
            // each other: not of what was before another view was shown.
            let made_of = (source.0.channel, source.1.to_bits(), self.math);
            let (last, last_made_of) = averaged.unzip();
            let new = last != Some(self.captures);
            let other = last_made_of != Some(made_of);
            if other || (new && last.is_none_or(|last| self.captures != last + 1)) {
                average.clear();
            }
            if (new || other)
                && let Some(spectrum) = of_capture(source)
            {
                average.add(&spectrum, self.spectrum_captures);
            }
            averaged = Some((self.captures, made_of));
            average.spectrum()
        } else {
            None
        };
        let average_count = average.count();

        let mut lines = Vec::new();
        let mut mark = None;
        let mut x_labels = Vec::new();
        let mut y_labels = Vec::new();
        let mut caption = "Spectrum".to_owned();
        // The unit of the levels, what the spectrum is of and its peak.
        let mut peak = None;
        if let (Some((trace, per_div, unit)), Some(spectrum)) = (source, &spectrum) {
            let name = if trace.channel == MATH_CHANNEL {
                "Math".to_owned()
            } else {
                format!("CH{}", trace.channel)
            };
            // dB of one volt RMS only if it is volts.
            let db = if unit == "V" { "dBV" } else { "dB" };
            // The largest sine the screen takes, four divisions of
            // amplitude, is to stay below the top.
            let full = 20.0 * (V_DIVS / 2.0 * per_div * std::f32::consts::FRAC_1_SQRT_2).log10();
            let top = (full / DB_PER_DIV).ceil() * DB_PER_DIV;
            let bottom = top - V_DIVS * DB_PER_DIV;
            let span = spectrum.step * (spectrum.db.len() - 1) as f64;
            let x_of = |frequency: f64| (frequency / span) as f32 * H_DIVS;
            let y_of = |level: f32| (level - bottom) / DB_PER_DIV;

            lines.push(GraphLine {
                color: screen::color_of(trace.channel),
                points: spectrum
                    .db
                    .iter()
                    .enumerate()
                    .map(|(bin, &level)| [x_of(bin as f64 * spectrum.step), y_of(level).max(0.0)])
                    .collect(),
            });
            for div in (0..=H_DIVS as usize).step_by(2) {
                let frequency = span * div as f64 / H_DIVS as f64;
                let label = if div == 0 {
                    "0 Hz".to_owned()
                } else {
                    format_si(frequency, "Hz")
                };
                x_labels.push((div as f32, label));
            }
            for div in 0..=V_DIVS as usize {
                let level = bottom + div as f32 * DB_PER_DIV;
                y_labels.push((div as f32, format!("{:.0}", level)));
            }
            caption = format!(
                "Spectrum of {}    {} dB/div, in {}    {}",
                name,
                DB_PER_DIV,
                db,
                format_si(
                    spectrum.step * spectrum.db.len().saturating_sub(1) as f64 * 2.0,
                    "Sa/s"
                ),
            );
            if self.spectrum_captures > 1 {
                caption += &format!(
                    "    mean of {} of {}",
                    average_count, self.spectrum_captures
                );
            }
            if let Some((frequency, level)) = spectrum.peak {
                mark = Some([x_of(frequency), y_of(level)]);
            }
            let made_of = (trace.channel, per_div.to_bits(), self.math);
            peak = Some((db, made_of, spectrum.peak));
        }

        self.spectrum_average = average;
        self.spectrum_averaged = averaged;
        self.spectrum_single = single;

        // Told as the measurements are, three times a second: the mark on
        // the graph stays with the line drawn.
        let told =
            peak.and_then(|(db, made_of, peak)| {
                let of = (
                    self.captures,
                    self.settings.clone(),
                    made_of,
                    self.spectrum_captures,
                );
                if self.peak_readout_of.as_ref() != Some(&of) {
                    if self.peak_readout_of.as_ref().is_none_or(
                        |(_, settings, made_of, captures)| {
                            (settings, made_of, captures) != (&of.1, &of.2, &of.3)
                        },
                    ) {
                        self.peak_readout.clear();
                    }
                    let values = match peak {
                        Some((frequency, level)) => vec![Some(frequency), Some(level as f64)],
                        None => vec![None, None],
                    };
                    self.peak_readout.add(vec![(made_of.0, values)]);
                    self.peak_readout_of = Some(of);
                }
                if let Some(due) = self.peak_readout.update(Instant::now()) {
                    ui.ctx().request_repaint_after(due);
                }
                let values = self.peak_readout.row(made_of.0)?;
                Some(format!(
                    "Peak {}   {:.1} {}",
                    format_si(values[0]?, "Hz"),
                    values[1]?,
                    db
                ))
            });

        screen::show_graph(
            ui,
            size,
            &Graph {
                h_divs: H_DIVS as usize,
                v_divs: V_DIVS as usize,
                square: false,
                axes: false,
                lines: &lines,
                mark,
                x_labels: &x_labels,
                y_labels: &y_labels,
                message: lines.is_empty().then_some("No data captured yet."),
                caption: &caption,
                state,
                state_color,
            },
        );
        told
    }

    /// What is shown of the capture, and what is computed from it.
    fn analysis_row(&mut self, ui: &mut egui::Ui, peak: Option<String>) {
        ui.horizontal(|ui| {
            ui.label("View");
            ui.selectable_value(&mut self.view, View::Time, "Time");
            ui.selectable_value(&mut self.view, View::Xy, "XY")
                .on_hover_text("Channel 2 over channel 1.");
            ui.selectable_value(&mut self.view, View::Spectrum, "Spectrum")
                .on_hover_text("The levels of the frequencies in the capture.");
            ui.separator();

            ui.label(RichText::new("Math").color(screen::MATH_COLOR));
            egui::ComboBox::from_id_salt("math")
                .selected_text(self.math.label())
                .show_ui(ui, |ui| {
                    for op in MathOp::ALL {
                        ui.selectable_value(&mut self.math, op, op.label());
                    }
                })
                .response
                .on_hover_text(
                    "A trace computed from both channels, in volts. It is drawn around \
                     the centre of the screen.",
                );

            if self.view == View::Spectrum {
                ui.separator();
                ui.label("Of");
                ui.selectable_value(&mut self.spectrum_of, 1, "CH1");
                ui.selectable_value(&mut self.spectrum_of, 2, "CH2");
                if self.math != MathOp::Off {
                    ui.selectable_value(&mut self.spectrum_of, MATH_CHANNEL, "Math");
                }
                ui.separator();
                ui.label("Average");
                egui::ComboBox::from_id_salt("spectrum_captures")
                    .selected_text(spectrum_captures_label(self.spectrum_captures))
                    .show_ui(ui, |ui| {
                        for captures in SPECTRUM_CAPTURES {
                            ui.selectable_value(
                                &mut self.spectrum_captures,
                                captures,
                                spectrum_captures_label(captures),
                            );
                        }
                    })
                    .response
                    .on_hover_text(
                        "Shows the mean of the spectra of the last captures. What is in one \
                         capture and not in the next evens out: noise, and the harmonics an \
                         edge makes that falls between two samples.",
                    );
                if let Some(peak) = peak {
                    ui.separator();
                    ui.label(peak);
                }
            }
        });
    }

    /// The cursors: whether they are shown and what they read.
    fn cursor_readout(&mut self, ui: &mut egui::Ui) {
        let name = |text: &str| RichText::new(text).color(screen::CURSOR_COLOR);

        ui.horizontal(|ui| {
            ui.checkbox(&mut self.cursors_time_on, name("Time cursors"))
                .on_hover_text(
                    "Two cursors to drag on the screen. Times are from the trigger point.",
                );
            if self.cursors_time_on {
                let secs_per_div = self.settings.time_scale.secs_per_div();
                let time = |div: f32| (div - self.settings.time_offset_div) as f64 * secs_per_div;
                let [x1, x2] = self.cursors_time.map(time);
                ui.label(format!("X1 {}", format_si(x1, "s")));
                ui.separator();
                ui.label(format!("X2 {}", format_si(x2, "s")));
                ui.separator();
                let delta = x2 - x1;
                ui.label(format!("Δt {}", format_si(delta, "s")));
                ui.separator();
                if delta == 0.0 {
                    ui.weak("1/Δt —");
                } else {
                    ui.label(format!("1/Δt {}", format_si(1.0 / delta.abs(), "Hz")));
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.checkbox(&mut self.smooth, "Smooth").on_hover_text(
                    "Below 500 ns per division the samples are far apart. This draws the \
                     curve sin(x)/x interpolation puts through them, not straight lines.",
                );
                ui.separator();
                if self.retain != Retain::Off && ui.button("Clear").clicked() {
                    self.clear_retained();
                }
                if self.retain != Retain::Off
                    && ui
                        .checkbox(&mut self.retain_graded, "Graded")
                        .on_hover_text(
                            "Shows the retained traces in colours for how often they pass \
                             a place, violet where one did to red where most do, in \
                             place of the colours of the channels: which widths of a \
                             pulse are the usual ones and which the rare, how far an \
                             edge moves and where it mostly is.",
                        )
                        .changed()
                {
                    self.retained_changed = true;
                }
                egui::ComboBox::from_id_salt("retain")
                    .selected_text(self.retain.label())
                    .width(48.0)
                    .show_ui(ui, |ui| {
                        for retain in Retain::ALL {
                            ui.selectable_value(&mut self.retain, retain, retain.label());
                        }
                    })
                    .response
                    .on_hover_text(
                        "Keeps the traces of the captures before on the screen, for this long \
                         or for good: brighter where they pass often. It shows an eye, and \
                         what happens once in many captures. A change of the settings starts \
                         it anew.",
                    );
                ui.label("Retain");
            });
        });

        ui.horizontal(|ui| {
            ui.checkbox(&mut self.cursors_level_on, name("Voltage cursors"))
                .on_hover_text(
                    "Two cursors to drag on the screen, read in the scale of each channel.",
                );
            if self.cursors_level_on {
                let [y1, y2] = self.cursors_level;
                for (idx, channel) in self.settings.channels.iter().enumerate() {
                    if !channel.enabled {
                        continue;
                    }
                    let volts_per_div = channel.scale.raw_value() * probe_factor(&channel.probe);
                    let volts = |div: f32| (div - channel.offset_div) * volts_per_div;
                    ui.colored_label(
                        CHANNEL_COLORS[idx],
                        RichText::new(format!("CH{}", idx + 1)).strong(),
                    );
                    ui.label(format!("Y1 {}", format_volts(volts(y1))));
                    ui.separator();
                    ui.label(format!("Y2 {}", format_volts(volts(y2))));
                    ui.separator();
                    ui.label(format!("ΔV {}", format_volts((y2 - y1) * volts_per_div)));
                    ui.add_space(12.0);
                }
            }
        });
    }

    fn dmm_view(&mut self, ui: &mut egui::Ui) {
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            for mode in DmmMode::my_iter() {
                if ui
                    .selectable_value(&mut self.dmm_mode, mode, dmm_mode_label(mode))
                    .clicked()
                {
                    self.dmm_mode_pending = true;
                }
            }
        });

        let (digits, unit, kind) = match &self.dmm_reading {
            Some(reading) if reading.is_overload() => {
                ("OL".to_string(), reading.unit_string(), reading.ac)
            }
            Some(reading) => (reading.digits_string(), reading.unit_string(), reading.ac),
            None => ("----".to_string(), String::new(), None),
        };
        let color = if self.dmm_reading.is_some() {
            CHANNEL_COLORS[0]
        } else {
            IDLE_COLOR
        };

        ui.add_space((ui.available_height() * 0.22).max(16.0));
        ui.vertical_centered(|ui| {
            ui.label(
                RichText::new(dmm_mode_label(self.dmm_mode))
                    .size(20.0)
                    .weak(),
            );
            ui.label(
                RichText::new(format!("{} {}", digits, unit).trim().to_string())
                    .monospace()
                    .size(96.0)
                    .color(color),
            );
            ui.label(
                RichText::new(match kind {
                    Some(true) => "AC",
                    Some(false) => "DC",
                    None => " ",
                })
                .size(20.0)
                .color(color),
            );

            ui.add_space(24.0);
            let stats = &self.dmm_stats;
            let unit = self
                .dmm_reading
                .as_ref()
                .map_or("", |reading| reading.unit.symbol());
            let text = if stats.count == 0 {
                "No readings yet".to_string()
            } else {
                format!(
                    "Min {}     Max {}     Average {}     ({} readings)",
                    format_si(stats.min, unit),
                    format_si(stats.max, unit),
                    format_si(stats.sum / stats.count as f64, unit),
                    stats.count,
                )
            };
            ui.label(text);
            if ui.button("Reset").clicked() {
                self.dmm_stats = DmmStats::default();
            }
            if !self.connected() {
                ui.add_space(12.0);
                ui.weak("Not connected");
            }
        });
    }

    /// Adds the measurements of a capture that is new, or of the last one
    /// at settings that are, to what is shown.
    fn measure(&mut self, ctx: &egui::Context, math: Option<&Math>) {
        let of = (self.captures, self.settings.clone(), self.math);
        if self.traces_stale() {
            // Not in the units shown, until the next capture.
            self.readout.clear();
            self.readout_of = None;
        } else if self.readout_of.as_ref() != Some(&of) {
            if self
                .readout_of
                .as_ref()
                .is_none_or(|(_, settings, math)| (settings, *math) != (&of.1, of.2))
            {
                self.readout.clear();
            }
            self.readout.add(measure::rows(
                &self.traces,
                |channel| self.volts_of(channel),
                self.settings.time_scale.secs_per_div(),
                math,
            ));
            self.readout_of = Some(of);
        }
        // Drawn again when it is due, whether captures come or not.
        if let Some(due) = self.readout.update(Instant::now()) {
            ctx.request_repaint_after(due);
        }
    }

    /// The measurements as `measure` has them shown.
    fn readout(&self, ui: &mut egui::Ui, math: Option<&Math>) {
        if self.traces.is_empty() {
            ui.weak("No data captured yet.");
            return;
        }
        // Each has its place whether there is a value or not: one that
        // comes and goes with the captures is not to move the others, nor
        // to make the row longer and shorter.
        let or_none = |value: Option<String>| value.unwrap_or(NO_VALUE.to_owned());
        if let Some(math) = math
            && let Some(values) = self.readout.row(MATH_CHANNEL)
        {
            let value = |idx: usize| or_none(values[idx].map(|v| format_math(v as f32, math.unit)));
            ui.horizontal(|ui| {
                ui.colored_label(screen::MATH_COLOR, RichText::new("M").strong());
                ui.label(self.math.label());
                ui.separator();
                let widest = if math.unit == "V" {
                    WIDEST_VOLTS
                } else {
                    WIDEST_MATH
                };
                measurement(ui, "Peak to peak", &value(measure::PP), widest);
                ui.separator();
                measurement(ui, "Mean", &value(measure::MEAN), widest);
                ui.separator();
                measurement(ui, "Min", &value(measure::MIN), widest);
                ui.separator();
                measurement(ui, "Max", &value(measure::MAX), widest);
            });
        }
        for trace in &self.traces {
            let Some(values) = self.readout.row(trace.channel) else {
                continue;
            };
            let volts = |idx: usize| or_none(values[idx].map(|v| format_volts(v as f32)));
            ui.horizontal(|ui| {
                ui.colored_label(
                    CHANNEL_COLORS[trace.channel - 1],
                    RichText::new(format!("CH{}", trace.channel)).strong(),
                );
                measurement(ui, "Vpp", &volts(measure::PP), WIDEST_VOLTS_POSITIVE);
                ui.separator();
                measurement(ui, "Mean", &volts(measure::MEAN), WIDEST_VOLTS);
                ui.separator();
                measurement(ui, "Min", &volts(measure::MIN), WIDEST_VOLTS);
                ui.separator();
                measurement(ui, "Max", &volts(measure::MAX), WIDEST_VOLTS);
                ui.separator();
                measurement(ui, "RMS", &volts(measure::RMS), WIDEST_VOLTS_POSITIVE);

                let period = values[measure::PERIOD];
                let no_period = |response: egui::Response| {
                    if period.is_none() {
                        response.on_hover_text(
                            "Needs at least one whole period of the signal on the screen.",
                        );
                    }
                };
                ui.separator();
                // Of the mean period: the mean of frequencies is not the
                // frequency of it.
                let freq = period.map(|period| format_si(1.0 / period, "Hz"));
                no_period(measurement(ui, "Freq", &or_none(freq), "888.888 kHz"));
                ui.separator();
                let time = period.map(|period| format_si(period, "s"));
                no_period(measurement(ui, "Period", &or_none(time), "888.888 ms"));
                ui.separator();
                let duty = values[measure::DUTY].map(|duty| format!("{:.1} %", duty * 100.0));
                no_period(measurement(ui, "Duty", &or_none(duty), "100.0 %"));
                // Last, not to move the others when it comes and goes.
                if trace.clipped {
                    ui.separator();
                    ui.colored_label(WARN_COLOR, "Clipped").on_hover_text(
                        "The signal goes beyond what the device captures at this scale and \
                         position: Vpp, Min, Max, Mean and RMS may be off. A larger scale \
                         shows all of it.",
                    );
                }
            });
        }
    }
}

impl Drop for HantekerApp {
    /// What changed in the last moment is to be remembered, too.
    fn drop(&mut self) {
        if self.current != self.saved {
            self.current.save();
        }
    }
}

impl eframe::App for HantekerApp {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        // wgpu keeps the views and bind groups of a texture that is gone
        // in a list it only empties in `poll`, and nothing else calls
        // that: the texture of the retained traces goes at every change
        // of the settings, and what was of it stayed for good.
        if let Some(render) = frame.wgpu_render_state() {
            let _ = render.device.poll(eframe::wgpu::PollType::Poll);
        }
        self.handle_events();
        self.handle_export(ui.ctx());
        self.sync_on_attention(ui.ctx());
        self.shortcuts(ui.ctx());
        self.remember(ui.ctx());

        egui::Panel::top("toolbar").show(ui, |ui| {
            ui.add_space(4.0);
            self.toolbar(ui);
            ui.add_space(4.0);
        });
        egui::Panel::bottom("status").show(ui, |ui| {
            ui.add_space(2.0);
            self.status_bar(ui);
            ui.add_space(2.0);
        });
        // The multimeter has its few controls in its view.
        if self.settings.function != DeviceFunction::DMM {
            egui::Panel::right("controls")
                .resizable(false)
                .exact_size(300.0)
                .show(ui, |ui| {
                    // Nothing gets through to the device while it is busy.
                    ui.add_enabled_ui(!self.auto_setting, |ui| match self.settings.function {
                        DeviceFunction::AWG => self.awg_controls(ui),
                        _ => self.controls(ui),
                    });
                });
        }
        egui::CentralPanel::default().show(ui, |ui| match self.settings.function {
            DeviceFunction::DMM => self.dmm_view(ui),
            DeviceFunction::AWG => self.awg_view(ui),
            DeviceFunction::Scope => self.scope(ui),
        });

        self.sync();
    }
}

// ------------------------------------------------------------------ helpers

const CAPTURE_RATE_HINT: &str = "After every capture that is read the device sets its inputs \
     anew, with a pulse on their relays. The stock firmware takes 100 ms a channel for that, \
     which is four or five captures in a second. Fast takes 10 ms of pulse and 10 ms of \
     waiting, Fastest 5 and 5, and both leave out a channel that is off. If the traces are \
     not where they are with Stock, or the device clicks while it captures, go back to Stock.";

fn capture_rate_label(rate: CaptureRate) -> &'static str {
    match rate {
        CaptureRate::Stock => "Stock",
        CaptureRate::Fast => "Fast",
        CaptureRate::Fastest => "Fastest",
    }
}

fn dmm_mode_label(mode: DmmMode) -> &'static str {
    match mode {
        DmmMode::AcA => "AC A",
        DmmMode::DcA => "DC A",
        DmmMode::AcMa => "AC mA",
        DmmMode::DcMa => "DC mA",
        DmmMode::DcMv => "DC mV",
        DmmMode::DcV => "DC V",
        DmmMode::AcV => "AC V",
        DmmMode::Capacitance => "Capacitance",
        DmmMode::Resistance => "Resistance",
        DmmMode::Continuity => "Continuity",
        DmmMode::Diode => "Diode",
    }
}

fn awg_type_label(waveform: &AwgType) -> &'static str {
    match waveform {
        AwgType::Square => "Square",
        AwgType::Ramp => "Ramp",
        AwgType::Sin => "Sine",
        AwgType::Trap => "Trapezoid",
        AwgType::Arb1 => "Arbitrary 1",
        AwgType::Arb2 => "Arbitrary 2",
        AwgType::Arb3 => "Arbitrary 3",
        AwgType::Arb4 => "Arbitrary 4",
    }
}

fn function_name(function: &DeviceFunction) -> &'static str {
    match function {
        DeviceFunction::Scope => "Scope",
        DeviceFunction::DMM => "Multimeter",
        DeviceFunction::AWG => "Generator",
    }
}

/// What a spectrum is of: the channel, or `MATH_CHANNEL`, its volts to the
/// division as bits, and the math.
type SpectrumOf = (usize, u32, MathOp);

/// Of how many captures the spectrum can be the mean.
const SPECTRUM_CAPTURES: [usize; 4] = [1, 4, 16, 64];

fn spectrum_captures_label(captures: usize) -> String {
    match captures {
        0 | 1 => "Off".to_owned(),
        captures => format!("{captures} captures"),
    }
}

/// As wide as what `format_volts` makes gets, with a sign and without one,
/// and what `format_math` makes of volts squared.
const WIDEST_VOLTS: &str = "-888 mV";
const WIDEST_VOLTS_POSITIVE: &str = "888 mV";
const WIDEST_MATH: &str = "-88.8888 V²";
/// In place of a measurement there is none of.
const NO_VALUE: &str = "—";

/// A measurement in a row of them, in room enough for `widest`, the name at
/// the left of it and the value at the right: a value that gets longer or
/// shorter from one capture to the next, a sign coming and going, is neither
/// to push the ones after it about nor to move its own last digits.
fn measurement(ui: &mut egui::Ui, name: &str, value: &str, widest: &str) -> egui::Response {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let color = ui.visuals().text_color();
    let width_of = |text: String| {
        ui.painter()
            .layout_no_wrap(text, font.clone(), color)
            .size()
            .x
    };
    let width = width_of(format!("{name} {widest}")).max(width_of(format!("{name} {value}")));
    let size = egui::vec2(width, ui.spacing().interact_size.y);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
    let painter = ui.painter();
    painter.text(
        rect.left_center(),
        egui::Align2::LEFT_CENTER,
        name,
        font.clone(),
        color,
    );
    painter.text(
        rect.right_center(),
        egui::Align2::RIGHT_CENTER,
        value,
        font,
        color,
    );
    response
}

/// Formats a value in a base unit with a fitting prefix: `0.0123` V as
/// `12.30 mV`.
fn format_si(value: f64, unit: &str) -> String {
    const PREFIXES: [(f64, &str); 6] = [
        (1e6, "M"),
        (1e3, "k"),
        (1.0, ""),
        (1e-3, "m"),
        (1e-6, "µ"),
        (1e-9, "n"),
    ];
    let abs = value.abs();
    let (factor, prefix) = PREFIXES
        .iter()
        .find(|(factor, _)| abs >= *factor)
        .copied()
        .unwrap_or(if abs == 0.0 { (1.0, "") } else { (1e-9, "n") });
    let scaled = value / factor;
    let decimals = if scaled.abs() >= 100.0 {
        1
    } else if scaled.abs() >= 10.0 {
        2
    } else {
        3
    };
    format!("{:.*} {}{}", decimals, scaled, prefix, unit)
}

/// A value of the math trace: volts, or volts squared.
fn format_math(value: f32, unit: &str) -> String {
    if unit == "V" {
        return format_volts(value);
    }
    let abs = value.abs();
    let decimals = if abs >= 100.0 {
        0
    } else if abs >= 1.0 {
        2
    } else {
        4
    };
    format!("{:.*} {}", decimals, value, unit)
}

/// A frequency in Hz to drag or type, with buttons to go a decade down or
/// up, from 1 Hz to `max`.
fn frequency_control(ui: &mut egui::Ui, frequency: &mut u32, max: u32) {
    ui.horizontal(|ui| {
        if ui
            .add_enabled(*frequency >= 10, egui::Button::new("÷10"))
            .clicked()
        {
            *frequency /= 10;
        }
        // A hundredth at a time, whatever the decade.
        let speed = (*frequency as f64 * 0.01).max(0.2);
        ui.add(
            egui::DragValue::new(frequency)
                .range(1..=max)
                .speed(speed)
                .suffix(" Hz"),
        );
        if ui
            .add_enabled(*frequency < max, egui::Button::new("×10"))
            .clicked()
        {
            *frequency = frequency.saturating_mul(10).min(max);
        }
    });
}

fn section(
    ui: &mut egui::Ui,
    title: &str,
    color: Option<Color32>,
    contents: impl FnOnce(&mut egui::Ui),
) {
    let mut text = RichText::new(title).strong();
    if let Some(color) = color {
        text = text.color(color);
    }
    egui::CollapsingHeader::new(text)
        .id_salt(title)
        .default_open(true)
        .show(ui, contents);
}

fn grid(ui: &mut egui::Ui, id: impl egui::AsIdSalt, contents: impl FnOnce(&mut egui::Ui)) {
    egui::Grid::new(id)
        .num_columns(2)
        .spacing([10.0, 6.0])
        .show(ui, contents);
}

/// A combo box with buttons to go to the previous and next value, for
/// settings that are a ladder of values.
fn stepper<T: PartialEq + Clone>(
    ui: &mut egui::Ui,
    id: impl egui::AsIdSalt,
    value: &mut T,
    options: impl Iterator<Item = T>,
    label: impl Fn(&T) -> String,
) {
    let options: Vec<T> = options.collect();
    let position = options.iter().position(|option| option == value);

    ui.horizontal(|ui| {
        let previous = position.and_then(|p| p.checked_sub(1));
        if ui
            .add_enabled(previous.is_some(), egui::Button::new("-"))
            .clicked()
        {
            *value = options[previous.unwrap()].clone();
        }

        egui::ComboBox::from_id_salt(id)
            .width(110.0)
            .selected_text(label(value))
            .show_ui(ui, |ui| {
                for option in &options {
                    ui.selectable_value(value, option.clone(), label(option));
                }
            });

        let next = position.map(|p| p + 1).filter(|&p| p < options.len());
        if ui
            .add_enabled(next.is_some(), egui::Button::new("+"))
            .clicked()
        {
            *value = options[next.unwrap()].clone();
        }
    });
}
