//! Worker thread owning the USB device, so that the UI never blocks on USB.

use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui;
use hanteker_lib::device::cfg::DeviceFunction;
use hanteker_lib::device::usb::HantekUsbError;
use hanteker_lib::models::hantek2xx2::{
    AwgReadback, DmmReading, FirmwarePatch, Hantek2xx2, Hantek2xx2Error, RawScopeSettings,
    RestartTiming, model_name,
};
use log::{debug, warn};

use crate::settings::Action;

const USB_TIMEOUT: Duration = Duration::from_millis(1000);
/// Pause between attempts while the device has nothing captured.
const WAIT_DELAY: Duration = Duration::from_millis(30);
/// The same for a device that was told to be quicker about its captures: it
/// has the next one in less than that.
const WAIT_DELAY_FAST: Duration = Duration::from_millis(4);
/// Pause between multimeter readings; the meter itself updates a few times
/// per second.
const DMM_POLL: Duration = Duration::from_millis(200);
/// How often to ask the device what was changed on it while it is talked to
/// anyway. It has no way to tell by itself.
const IDLE_POLL: Duration = Duration::from_millis(1000);

/// After a channel is turned on or off, the device may hand out captures of
/// the channels there were before: often the next one, sometimes one or two
/// later, mostly none, and also if it only gets asked much later. It does
/// not tell which channels a capture is of. Taken for one of the channels
/// there are now, two channels come out as one that zigzags between them,
/// or one channel as two.
///
/// So this many captures after such a change are looked at, and dropped if
/// they look like that: see [`layout_is_wrong`].
const SUSPECT_CAPTURES: u32 = 3;
/// How many events may wait for the window before those that are only good
/// while they are new are not sent any more: captures, readings of the
/// multimeter, that the device is waiting.
///
/// The window takes the events when it is drawn, and a window that is not
/// seen is not drawn: minimised, on another desktop or behind others it
/// took none, dozens of captures a second built up, and it stood still
/// working through them all when it was turned to again.
const EVENTS_WAITING_MOST: usize = 4;
/// How soon the window is drawn after an event is sent to it. Not at once:
/// egui draws twice for each request to draw at once, the second time for
/// widgets that settle a frame late, and once for one that is to come
/// later. The second time had the window drawn for every capture twice,
/// and an event changes nothing that has to settle: what it shows is drawn
/// once, and what then needs another frame asks for it itself.
const REPAINT_DELAY: Duration = Duration::from_millis(1);
/// How far from the value between them most samples are in a capture that
/// is taken for [`half_empty`]: more than noise is.
const HALF_EMPTY_APART: u8 = 8;

/// The mean difference between samples `step` apart.
fn mean_step(data: &[u8], step: usize) -> f32 {
    let count = data.len().saturating_sub(step);
    if count == 0 {
        return 0.0;
    }
    let sum: u32 = data
        .iter()
        .zip(&data[step..])
        .map(|(a, b)| a.abs_diff(*b) as u32)
        .sum();
    sum as f32 / count as f32
}

/// Whether a capture looks like one of other channels than the `channels`
/// it was asked for. A guess, good for a capture that is suspect anyway.
///
/// The samples of two channels alternate. Read as one channel, neighbours
/// differ by what the channels differ, far more than every second sample
/// does. One channel read as two gives the same curve twice: a sample is no
/// further from the one beside it, taken for the other channel, than from
/// the next of its own. Two channels that show the same look like that, too.
fn layout_is_wrong(data: &[u8], channels: usize) -> bool {
    let beside = mean_step(data, 1);
    let second = mean_step(data, 2);
    match channels {
        1 => beside > 3.0 * second + 2.0,
        2 => {
            let pairs = data.len() / 2;
            if pairs == 0 {
                return false;
            }
            let within: u32 = data
                .iter()
                .step_by(2)
                .zip(data.iter().skip(1).step_by(2))
                .map(|(a, b)| a.abs_diff(*b) as u32)
                .sum();
            within as f32 / pairs as f32 <= second + 1.0
        }
        _ => false,
    }
}

/// Whether a capture of one channel has the samples in every second place
/// only, and the same value in all the places between.
///
/// One capture in a hundred or two of a single channel is like that, with
/// 0 between the samples, at 1 us per division on a 2C72: half as many
/// samples, of half the time. It is so in the memory of the device, not in
/// the reading of it: read again, the capture is the same. Drawn, it is a
/// filled shape from the signal down to the edge of the screen.
///
/// A signal does not do that: it would have to be of half the sample rate
/// to one part in a thousand, and clipped.
fn half_empty(data: &[u8]) -> bool {
    let places = |first: usize| data.iter().skip(first).step_by(2);
    [0, 1].into_iter().any(|empty| {
        let Some(&fill) = places(empty).next() else {
            return false;
        };
        let others = places(1 - empty).count();
        places(empty).all(|&sample| sample == fill)
            && places(1 - empty)
                .filter(|sample| sample.abs_diff(fill) >= HALF_EMPTY_APART)
                .count()
                * 4
                > others * 3
    })
}

/// How quick the device is to be about starting again after a capture, if
/// its firmware lets that be chosen: see [`RestartTiming`]. The shorter
/// timings are what was tried on one 2C72; nobody knows yet how short is
/// too short for other devices.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum CaptureRate {
    /// As the stock firmware.
    Stock,
    #[default]
    Fast,
    Fastest,
}

impl CaptureRate {
    pub const ALL: [Self; 3] = [Self::Stock, Self::Fast, Self::Fastest];

    pub fn timing(self) -> RestartTiming {
        let short = |ms| RestartTiming {
            pulse_ms: ms,
            settle_ms: ms,
            skip_off: true,
        };
        match self {
            Self::Stock => RestartTiming::STOCK,
            Self::Fast => short(10),
            Self::Fastest => short(5),
        }
    }

    /// The name it is remembered by.
    pub fn name(self) -> &'static str {
        match self {
            Self::Stock => "stock",
            Self::Fast => "fast",
            Self::Fastest => "fastest",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|rate| rate.name() == name)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AcquireMode {
    Stop,
    Run,
    Single,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Acquire {
    pub mode: AcquireMode,
    /// 1-based channel numbers.
    pub channels: Vec<usize>,
    /// Samples per channel.
    pub samples: usize,
}

/// The square that a device without a generator puts out instead.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct TestSignal {
    pub frequency_hz: u32,
    /// The part of the period it is high, in percent.
    pub duty: u8,
}

pub enum Command {
    /// Leave the device in order and end.
    Quit,
    Connect,
    Disconnect,
    Apply(Vec<Action>),
    Acquire(Acquire),
    /// Keep reading the multimeter, with the device locked, or stop that.
    Dmm(bool),
    /// Read the function and the settings back from the device.
    Sync,
    /// Have the device find its settings by itself, as its Auto key does.
    AutoSet,
    /// How quick the device is to be about its captures while they are read
    /// from here. Nothing happens with a firmware that can not do it.
    Rate(CaptureRate),
}

pub struct Capture {
    /// 1-based channel numbers the data was captured for.
    pub channels: Vec<usize>,
    /// Raw bytes, as returned by the device.
    pub data: Vec<u8>,
    /// The changes carried out before it was asked for.
    pub applied: Applied,
}

/// How many [`Command::Apply`] the worker had carried out when it read
/// something back: what was read is older than a change sent after those.
pub type Applied = u64;

pub enum Event {
    /// Device name, its current scope settings if they could be read, and
    /// whether it has a generator if it tells.
    Connected(String, Option<RawScopeSettings>, Option<bool>),
    Disconnected,
    /// What the firmware of the device can do beyond the stock one, sent
    /// after `Connected`.
    Firmware(Option<FirmwarePatch>),
    /// Settings read back after changing some: the device adjusts related
    /// ones on its own.
    Settings(RawScopeSettings, Applied),
    /// The function the device is in, read along with the settings.
    Function(DeviceFunction, Applied),
    /// The generator settings, read while the device is switched to the
    /// generator. `None` if the device does not tell them.
    Awg(Option<AwgReadback>, Applied),
    /// The square that a device without a generator puts out instead.
    TestSignal(TestSignal, Applied),
    /// The device refused to switch to this function: it does not have it.
    FunctionUnavailable(DeviceFunction),
    Capture(Capture),
    Dmm(DmmReading),
    /// Acquisition is running but the device did not deliver data in time,
    /// e.g. it is waiting for a trigger.
    Waiting,
    /// Acquisition has ended: after a single capture, or because of an error.
    AcquireStopped,
    /// The device is done finding its settings, or has failed to.
    AutoSetDone,
    Error(String),
}

pub struct DeviceHandle {
    tx: Sender<Command>,
    rx: Receiver<Event>,
    thread: Option<thread::JoinHandle<()>>,
    /// The thread has left the device in order and ended.
    done: Arc<AtomicBool>,
    /// Events sent and not taken yet: see [`EVENTS_WAITING_MOST`].
    waiting: Arc<AtomicUsize>,
    /// [`Command::Apply`] sent so far.
    applies: Cell<Applied>,
}

impl Drop for DeviceHandle {
    /// Waits until the device is left in order: out of remote control, the
    /// scope running or stopped as it was.
    ///
    /// Not for longer than [`QUIT_TIMEOUT`]: the device does not answer
    /// while it finds its settings, for up to half a minute, and the window
    /// is closed meanwhile. It is not locked then.
    fn drop(&mut self) {
        let _ = self.tx.send(Command::Quit);
        if let Some(thread) = self.thread.take() {
            if wait_done(&self.done) {
                let _ = thread.join();
            } else {
                warn!("the device thread does not end, leaving it");
            }
        }
    }
}

/// How long [`DeviceHandle::quitter`] waits for the device to be left in
/// order. Longer than anything but the device finding its settings.
const QUIT_TIMEOUT: Duration = Duration::from_secs(3);

/// Waits for the worker to have left the device in order, for no longer than
/// [`QUIT_TIMEOUT`]. Returns whether it has.
fn wait_done(done: &AtomicBool) -> bool {
    let since = Instant::now();
    while !done.load(Ordering::Relaxed) {
        if since.elapsed() >= QUIT_TIMEOUT {
            return false;
        }
        thread::sleep(Duration::from_millis(10));
    }
    true
}

impl DeviceHandle {
    pub fn spawn(ctx: egui::Context) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (event_tx, event_rx) = mpsc::channel();
        let done = Arc::new(AtomicBool::new(false));
        let ended = done.clone();
        let waiting = Arc::new(AtomicUsize::new(0));
        let sent = waiting.clone();
        let thread = thread::Builder::new()
            .name("hantek-usb".to_string())
            .spawn(move || Worker::new(cmd_rx, event_tx, sent, ended, ctx).run())
            .expect("failed to spawn the device thread");
        Self {
            tx: cmd_tx,
            rx: event_rx,
            thread: Some(thread),
            done,
            waiting,
            applies: Cell::new(0),
        }
    }

    pub fn send(&self, command: Command) {
        if matches!(command, Command::Apply(_)) {
            self.applies.set(self.applies.get() + 1);
        }
        if self.tx.send(command).is_err() {
            warn!("device thread is gone");
        }
    }

    /// Something to call from any thread when the program is to end and
    /// nothing else may get to it, as on a signal: it has the device left
    /// in order, and returns once that is done or has taken too long.
    pub fn quitter(&self) -> impl Fn() + Send + 'static + use<> {
        let tx = self.tx.clone();
        let done = self.done.clone();
        move || {
            let _ = tx.send(Command::Quit);
            wait_done(&done);
        }
    }

    /// How many [`Command::Apply`] were sent so far.
    pub fn applies(&self) -> Applied {
        self.applies.get()
    }

    /// Whether what was read back after `applied` changes is as new as what
    /// was sent: older is not to be shown, a change sent since would be
    /// undone on the screen until it is read back too.
    pub fn is_current(&self, applied: Applied) -> bool {
        applied == self.applies.get()
    }

    pub fn poll(&self) -> impl Iterator<Item = Event> + '_ {
        self.rx.try_iter().inspect(|_| {
            self.waiting.fetch_sub(1, Ordering::Relaxed);
        })
    }
}

struct Worker {
    rx: Receiver<Command>,
    tx: Sender<Event>,
    /// Events sent and not taken yet: see [`EVENTS_WAITING_MOST`].
    waiting: Arc<AtomicUsize>,
    /// Set once the device is left in order and the worker is gone.
    done: Arc<AtomicBool>,
    ctx: egui::Context,
    usb: Option<rusb::Context>,
    device: Option<Hantek2xx2>,
    acquire: Acquire,
    /// How many of the next captures are not to be trusted: see
    /// [`SUSPECT_CAPTURES`].
    suspect_captures: u32,
    /// Settings were changed and not read back yet.
    readback_pending: bool,
    /// [`Event::Waiting`] was sent, and no capture since.
    told_waiting: bool,
    /// [`Command::Apply`] carried out so far, one for each sent.
    applied: Applied,
    /// When to read the function and the settings back if nothing else does.
    next_poll: Instant,
    /// The device is locked while acquiring: it leaves its keys and its
    /// screen alone then, and sends captures about a hundred times as fast.
    locked: bool,
    /// Whether the scope itself was running before acquisition began.
    was_running: bool,
    /// Whether the device has a generator, if it tells.
    has_generator: Option<bool>,
    /// What the firmware of the device can do beyond the stock one.
    patch: Option<FirmwarePatch>,
    /// How quick the device is to be about its captures while they are read.
    rate: CaptureRate,
    /// Whether the device was told so, and has not been told to be as the
    /// stock firmware again.
    fast: bool,
    /// Keep reading the multimeter.
    dmm: bool,
    /// The last multimeter read failed: say so once, not five times a second.
    dmm_failing: bool,
}

fn is_timeout(error: &Hantek2xx2Error) -> bool {
    matches!(
        error,
        Hantek2xx2Error::HantekUsbError {
            error: HantekUsbError::ReadError {
                error: rusb::Error::Timeout
            },
            ..
        }
    )
}

fn is_device_gone(error: &Hantek2xx2Error) -> bool {
    use HantekUsbError::{ReadError, WriteError};
    matches!(
        error,
        Hantek2xx2Error::HantekUsbError {
            error: ReadError {
                error: rusb::Error::NoDevice | rusb::Error::Io
            } | WriteError {
                error: rusb::Error::NoDevice | rusb::Error::Io
            },
            ..
        }
    )
}

impl Drop for Worker {
    /// Leaves the device in order when the worker ends, also when it ends
    /// with a panic: the device stays locked until it is told otherwise.
    fn drop(&mut self) {
        self.disconnect();
        self.done.store(true, Ordering::Relaxed);
    }
}

impl Worker {
    fn new(
        rx: Receiver<Command>,
        tx: Sender<Event>,
        waiting: Arc<AtomicUsize>,
        done: Arc<AtomicBool>,
        ctx: egui::Context,
    ) -> Self {
        Self {
            rx,
            tx,
            waiting,
            done,
            ctx,
            usb: None,
            device: None,
            acquire: Acquire {
                mode: AcquireMode::Stop,
                channels: Vec::new(),
                samples: 0,
            },
            suspect_captures: 0,
            readback_pending: false,
            told_waiting: false,
            applied: 0,
            next_poll: Instant::now(),
            locked: false,
            was_running: true,
            has_generator: None,
            patch: None,
            rate: CaptureRate::Stock,
            fast: false,
            dmm: false,
            dmm_failing: false,
        }
    }

    fn emit(&self, event: Event) {
        self.waiting.fetch_add(1, Ordering::Relaxed);
        // If the UI is gone the next recv() ends the thread.
        let _ = self.tx.send(event);
        self.ctx.request_repaint_after(REPAINT_DELAY);
    }

    /// Sends an event that is only good while it is new, unless the window
    /// has not taken the ones before: see [`EVENTS_WAITING_MOST`].
    /// Returns whether it was sent.
    fn emit_news(&self, event: Event) -> bool {
        let send = self.waiting.load(Ordering::Relaxed) < EVENTS_WAITING_MOST;
        if send {
            self.emit(event);
        }
        send
    }

    /// Tells the window that the device has no capture for it yet: once,
    /// not every time it is asked, for each event has the window drawn anew.
    fn tell_waiting(&mut self) {
        if !self.told_waiting && self.emit_news(Event::Waiting) {
            self.told_waiting = true;
        }
    }

    fn acquiring(&self) -> bool {
        self.device.is_some() && self.acquire.mode != AcquireMode::Stop
    }

    fn run(mut self) {
        loop {
            // Idle: block until told what to do. Otherwise go on with the
            // work as soon as nothing is queued, or when its time has come.
            let command = if self.readback_pending || self.acquiring() {
                match self.rx.try_recv() {
                    Ok(command) => Some(command),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => break,
                }
            } else if self.dmm && self.device.is_some() {
                match self.rx.recv_timeout(DMM_POLL) {
                    Ok(command) => Some(command),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            } else {
                // Not a word to the device without need: it throws away the
                // first key pressed on it after every command.
                match self.rx.recv() {
                    Ok(command) => Some(command),
                    Err(_) => break,
                }
            };

            match command {
                Some(Command::Quit) => break,
                Some(command) => self.handle(command),
                // Once per burst of changes, not once per change.
                None if self.readback_pending => self.readback(),
                None if self.acquiring() => {
                    self.capture();
                    // Nothing changes on the device while it is locked, but
                    // the queue of its keys wants emptying.
                    self.readback_pending = self.acquiring() && Instant::now() >= self.next_poll;
                }
                None => {
                    self.read_dmm();
                    if Instant::now() >= self.next_poll {
                        self.readback_pending = self.device.is_some();
                    }
                }
            }
        }
        // Dropping the worker leaves the device in order.
    }

    fn handle(&mut self, command: Command) {
        match command {
            // Ends the thread before it gets here.
            Command::Quit => {}
            Command::Connect => {
                self.disconnect();
                match self.connect() {
                    Ok((info, settings)) => {
                        self.emit(Event::Connected(info, settings, self.has_generator));
                        self.emit(Event::Firmware(self.patch));
                        self.read_test_signal();
                    }
                    Err(message) => self.emit(Event::Error(message)),
                }
            }
            Command::Disconnect => {
                self.disconnect();
                self.emit(Event::Disconnected);
            }
            Command::Apply(actions) => {
                self.applied += 1;
                self.apply(actions);
                self.readback_pending = self.device.is_some();
            }
            Command::Dmm(read) => {
                self.dmm_failing = false;
                let Some(device) = self.device.as_mut() else {
                    self.dmm = false;
                    return;
                };
                if read != self.dmm {
                    self.dmm = read;
                    match device.set_remote_control(read) {
                        Ok(()) => self.locked = read,
                        Err(error) => self.fail(error),
                    }
                }
            }
            Command::Sync => self.readback_pending = self.device.is_some(),
            Command::Rate(rate) => {
                self.rate = rate;
                if self.acquiring()
                    && let Err(error) = self.set_restart_timing(rate.timing())
                {
                    self.fail(error);
                }
            }
            Command::AutoSet => {
                // The device does not answer for a quarter of a minute.
                if let Some(device) = self.device.as_mut()
                    && let Err(error) = device.auto_set()
                {
                    self.fail(error);
                }
                self.emit(Event::AutoSetDone);
                self.readback_pending = self.device.is_some();
            }
            Command::Acquire(acquire) => {
                debug!("acquire: {:?}", acquire);
                self.told_waiting = false;
                let was = self.acquire.mode;
                if !self.acquire.channels.is_empty() && acquire.channels != self.acquire.channels {
                    self.suspect_captures = SUSPECT_CAPTURES;
                }
                self.acquire = acquire;
                let result = match (was, self.acquire.mode) {
                    (AcquireMode::Stop, AcquireMode::Run | AcquireMode::Single) => {
                        self.begin_acquiring()
                    }
                    (AcquireMode::Run | AcquireMode::Single, AcquireMode::Stop) => {
                        self.end_acquiring()
                    }
                    _ => Ok(()),
                };
                if let Err(error) = result {
                    self.fail(error);
                }
            }
        }
    }

    /// Makes sure the scope is running, remembering whether it was, and locks
    /// the device.
    fn begin_acquiring(&mut self) -> Result<(), Hantek2xx2Error> {
        let Some(device) = self.device.as_mut() else {
            return Ok(());
        };
        // If the device does not say, take it to have been running: leaving
        // it running by mistake is the lesser surprise.
        let running = device
            .read_scope_settings()
            .map_or(true, |settings| settings.running);
        self.was_running = running;
        if !running {
            device.start()?;
        }
        device.set_remote_control(true)?;
        self.locked = true;
        self.set_restart_timing(self.rate.timing())
    }

    /// Tells the device how to pulse its relays when it starts again after a
    /// capture, if its firmware can be told.
    fn set_restart_timing(&mut self, timing: RestartTiming) -> Result<(), Hantek2xx2Error> {
        let Some(device) = self.device.as_mut() else {
            return Ok(());
        };
        if !self.patch.is_some_and(|patch| patch.restart_timing) {
            return Ok(());
        }
        let took = device.set_restart_timing(timing)?;
        debug!("restart timing: {:?}", took);
        self.fast = took != RestartTiming::STOCK;
        Ok(())
    }

    /// Leaves the scope the way it was before acquiring, running or stopped,
    /// or stopped in any case after a single capture, and unlocked.
    fn end_acquiring(&mut self) -> Result<(), Hantek2xx2Error> {
        // Other programs get the device as the stock firmware has it. Tried
        // first, but what follows is not to be left undone if it fails.
        let timing = self.set_restart_timing(RestartTiming::STOCK);
        let Some(device) = self.device.as_mut() else {
            return Ok(());
        };
        debug!("leaving the scope running: {}", self.was_running);
        let restored = if self.was_running {
            device.start()
        } else {
            device.stop()
        };
        self.locked = false;
        device.set_remote_control(false)?;
        restored.and(timing)
    }

    fn connect(&mut self) -> Result<(String, Option<RawScopeSettings>), String> {
        if self.usb.is_none() {
            let usb = rusb::Context::new().map_err(|e| format!("can not initialise USB: {}", e))?;
            self.usb = Some(usb);
        }
        let usb = self.usb.as_ref().unwrap();

        let mut device = Hantek2xx2::open(usb, USB_TIMEOUT).map_err(|e| e.to_string())?;
        device
            .usb
            .claim()
            .map_err(|e| format!("can not claim the device: {}", e))?;

        let info = format!(
            "{} {}",
            device
                .usb
                .get_manufacturer()
                .unwrap_or_else(|_| "Hantek".to_string()),
            device.usb.get_product().unwrap_or_default(),
        );

        // A program that was killed while it captured has left the device
        // locked, its keys and its screen off.
        device
            .set_remote_control(false)
            .map_err(|e| e.to_string())?;

        // The steps below start the scope, the device does that after every
        // capture. Find out first whether it was stopped, to stop it again.
        let was_running = device
            .read_scope_settings()
            .map_or(true, |settings| settings.running);

        // An earlier program may have left a capture half read.
        device.reset_capture_state().map_err(|e| e.to_string())?;
        device
            .set_device_function(DeviceFunction::Scope)
            .map_err(|e| e.to_string())?;
        if !was_running {
            device.stop().map_err(|e| e.to_string())?;
        }
        let settings = match device.read_scope_settings() {
            Ok(settings) => Some(settings),
            Err(error) => {
                warn!("can not read the device settings: {}", error);
                None
            }
        };
        self.has_generator = match device.read_has_generator() {
            Ok(has) => Some(has),
            Err(error) => {
                debug!("the device does not tell its model: {}", error);
                None
            }
        };
        self.patch = match device.read_firmware_patch() {
            Ok(patch) => patch,
            Err(error) => {
                debug!("can not ask for the firmware patch: {}", error);
                None
            }
        };
        debug!("firmware patch: {:?}", self.patch);
        self.fast = false;
        // The device keeps the timing of its restart as long as it is on: a
        // program that was killed while it captured has left its own.
        if self.patch.is_some_and(|patch| patch.restart_timing)
            && let Err(error) = device.set_restart_timing(RestartTiming::STOCK)
        {
            debug!("can not set the restart timing: {}", error);
        }
        // All the models call themselves the same over USB: name the one
        // this is, if it tells.
        let info = match self.has_generator {
            Some(has_generator) => {
                let serial = device.read_serial_number().unwrap_or_else(|error| {
                    debug!("can not read the serial number: {}", error);
                    None
                });
                format!("Hantek {}", model_name(has_generator, serial.as_deref()))
            }
            None => info,
        };

        self.device = Some(device);
        Ok((info.trim().to_string(), settings))
    }

    fn readback(&mut self) {
        self.readback_pending = false;
        self.next_poll = Instant::now() + IDLE_POLL;
        let Some(device) = self.device.as_mut() else {
            return;
        };
        // The keys do nothing while locked, but their queue on the device is
        // small.
        if self.locked
            && let Err(error) = device.read_keys()
        {
            debug!("can not read the keys: {}", error);
        }
        let function = device.read_device_function();
        let awg = match function {
            Ok(DeviceFunction::AWG) => Some(device.read_awg_settings()),
            _ => None,
        };
        match device.read_scope_settings() {
            Ok(settings) => {
                if let Ok(function) = function {
                    self.emit(Event::Function(function, self.applied));
                }
                self.emit(Event::Settings(settings, self.applied));
            }
            Err(error) => return self.fail(error),
        }
        match awg {
            Some(Ok(awg)) => self.emit(Event::Awg(Some(awg), self.applied)),
            Some(Err(error)) => {
                debug!("can not read the generator: {}", error);
                self.emit(Event::Awg(None, self.applied));
            }
            None => {}
        }
        self.read_test_signal();
    }

    /// Reads what a device without a generator puts out instead.
    fn read_test_signal(&mut self) {
        if self.has_generator != Some(false) {
            return;
        }
        let Some(device) = self.device.as_mut() else {
            return;
        };
        let read = device.read_awg_frequency().and_then(|frequency_hz| {
            let duty = device.read_awg_duty_square()?;
            Ok(TestSignal {
                frequency_hz,
                duty: (duty * 100.0).round() as u8,
            })
        });
        match read {
            Ok(signal) => self.emit(Event::TestSignal(signal, self.applied)),
            Err(error) => debug!("can not read the test signal: {}", error),
        }
    }

    fn read_dmm(&mut self) {
        let Some(device) = self.device.as_mut() else {
            return;
        };
        match device.read_dmm() {
            Ok(reading) => {
                self.dmm_failing = false;
                self.emit_news(Event::Dmm(reading));
            }
            Err(error) if is_device_gone(&error) => self.fail(error),
            Err(error) => {
                debug!("multimeter read failed: {}", error);
                if !self.dmm_failing {
                    self.dmm_failing = true;
                    self.emit(Event::Error(error.to_string()));
                }
            }
        }
    }

    fn disconnect(&mut self) {
        self.dmm = false;
        self.has_generator = None;
        self.readback_pending = false;
        if self.acquire.mode != AcquireMode::Stop
            && let Err(error) = self.end_acquiring()
        {
            debug!("can not restore the scope: {}", error);
        }
        self.acquire.mode = AcquireMode::Stop;
        self.patch = None;
        self.fast = false;
        if let Some(mut device) = self.device.take() {
            // Give the device its keys and its screen back. Even if it was
            // not locked from here: an earlier program may have left it so.
            if let Err(error) = device.set_remote_control(false) {
                debug!("can not unlock the device: {}", error);
            }
            self.locked = false;
            if let Err(error) = device.usb.release() {
                debug!("release failed: {}", error);
            }
        }
    }

    fn apply(&mut self, actions: Vec<Action>) {
        for action in actions {
            let Some(device) = self.device.as_mut() else {
                return;
            };
            match action(device) {
                Ok(()) => {}
                // Not a failure of the device, and it goes on as before.
                Err(Hantek2xx2Error::FunctionNotAvailable { function }) => {
                    self.emit(Event::FunctionUnavailable(function));
                }
                Err(error) => {
                    self.fail(error);
                    return;
                }
            }
        }
    }

    /// Reports an error and stops acquiring, leaving the device as `Stop`
    /// does; drops the device if it has gone away.
    fn fail(&mut self, error: Hantek2xx2Error) {
        let was_acquiring = self.acquiring();
        let gone = is_device_gone(&error);
        self.acquire.mode = AcquireMode::Stop;
        self.emit(Event::Error(error.to_string()));
        // The device stays locked until it is told otherwise, and keeps the
        // timing of its restart. An I/O error is taken for an unplugged
        // device, but it may still be there: if it is gone, this fails at
        // once.
        if was_acquiring && let Err(error) = self.end_acquiring() {
            debug!("can not restore the scope: {}", error);
        }
        if gone {
            if let Some(mut device) = self.device.take()
                && self.locked
                && let Err(error) = device.set_remote_control(false)
            {
                debug!("can not unlock the device: {}", error);
            }
            self.locked = false;
            self.emit(Event::Disconnected);
        } else if was_acquiring {
            self.emit(Event::AcquireStopped);
        }
    }

    fn capture(&mut self) {
        let Some(device) = self.device.as_mut() else {
            return;
        };

        let total = self.acquire.channels.len() * self.acquire.samples;
        if total == 0 {
            self.acquire.mode = AcquireMode::Stop;
            self.emit(Event::Error("no channel enabled".to_string()));
            self.emit(Event::AcquireStopped);
            if let Err(error) = self.end_acquiring() {
                self.fail(error);
            }
            return;
        }

        let started = Instant::now();
        let result = device.try_capture(total);
        debug!("capture of {} bytes took {:?}", total, started.elapsed());
        match result {
            Ok(None) => {
                self.tell_waiting();
                thread::sleep(if self.fast {
                    WAIT_DELAY_FAST
                } else {
                    WAIT_DELAY
                });
            }
            Ok(Some(data))
                if self.suspect_captures > 0
                    && layout_is_wrong(&data, self.acquire.channels.len()) =>
            {
                debug!("dropped a capture of other channels than asked for");
                self.suspect_captures -= 1;
                self.tell_waiting();
            }
            Ok(Some(data)) if self.acquire.channels.len() == 1 && half_empty(&data) => {
                debug!("dropped a capture with every second sample missing");
                self.tell_waiting();
            }
            Ok(Some(data)) => {
                self.suspect_captures = self.suspect_captures.saturating_sub(1);
                let capture = Event::Capture(Capture {
                    channels: self.acquire.channels.clone(),
                    data,
                    applied: self.applied,
                });
                // The one capture that was asked for is not to be lost.
                if self.acquire.mode == AcquireMode::Single {
                    self.emit(capture);
                } else {
                    self.emit_news(capture);
                }
                self.told_waiting = false;
                if self.acquire.mode == AcquireMode::Single {
                    self.acquire.mode = AcquireMode::Stop;
                    self.emit(Event::AcquireStopped);
                    // A single capture is one to look at: the scope is not
                    // to go on by itself, whatever it did before.
                    self.was_running = false;
                    if let Err(error) = self.end_acquiring() {
                        self.fail(error);
                    }
                }
            }
            Err(error) if is_timeout(&error) => self.tell_waiting(),
            Err(error) => self.fail(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sine with a little noise around `level`.
    fn signal(level: f32, count: usize) -> Vec<u8> {
        (0..count)
            .map(|i| {
                let noise = (i * 7919 % 5) as f32 - 2.0;
                (level + 40.0 * (i as f32 / 30.0).sin() + noise) as u8
            })
            .collect()
    }

    fn interleave(ch1: &[u8], ch2: &[u8]) -> Vec<u8> {
        ch1.iter().zip(ch2).flat_map(|(a, b)| [*a, *b]).collect()
    }

    #[test]
    fn capture_rates() {
        for rate in CaptureRate::ALL {
            assert_eq!(CaptureRate::from_name(rate.name()), Some(rate));
            let timing = rate.timing();
            // The device takes a 0 for the stock timing.
            assert!(timing.pulse_ms > 0 && timing.settle_ms > 0);
        }
        assert_eq!(CaptureRate::Stock.timing(), RestartTiming::STOCK);
        assert_eq!(CaptureRate::from_name("faster"), None);
    }

    #[test]
    fn layouts() {
        let one = signal(130.0, 1200);
        let two = interleave(&signal(150.0, 1200), &[80; 1200]);
        assert!(!layout_is_wrong(&one, 1));
        assert!(!layout_is_wrong(&two, 2));
        // Two channels where one was asked for, and the other way round.
        assert!(layout_is_wrong(&two[..1200], 1));
        assert!(layout_is_wrong(&signal(130.0, 2400), 2));

        // Two channels crossing each other all the time are two channels.
        let crossing = interleave(&signal(130.0, 1200), &signal(130.0, 1300)[100..]);
        assert!(!layout_is_wrong(&crossing, 2));
        // A flat line is one channel.
        assert!(!layout_is_wrong(&[130; 1200], 1));
    }

    #[test]
    fn half_empty_captures() {
        let one = signal(130.0, 1200);
        // As the device sends them: 0 first, a sample, 0, the next.
        assert!(half_empty(&interleave(&[0; 600], &one[..600])));
        assert!(half_empty(&interleave(&one[..600], &[3; 600])));
        assert!(!half_empty(&one));
        // Flat lines, at the edge of the screen too, and nothing at all.
        assert!(!half_empty(&[130; 1200]));
        assert!(!half_empty(&[0; 1200]));
        assert!(!half_empty(&[]));
        // A signal that is clipped at the bottom now and then.
        let clipped: Vec<u8> = one
            .iter()
            .map(|s| s.saturating_sub(128).saturating_mul(20))
            .collect();
        assert!(!half_empty(&clipped));
        // Noise of one step around a flat line.
        let noise: Vec<u8> = (0..1200).map(|i| 130 + (i % 2) as u8).collect();
        assert!(!half_empty(&noise));
    }
}
