//! One recording in progress: its two sources, the mix and the file.
//!
//! A session runs on its own thread and is driven by messages: audio blocks
//! and news from the captures, requests to use another device, the stop.
//! Nothing here knows what a device is. Captures are started through
//! [`Devices`], which tells them apart only by the name of what was opened,
//! so the same code runs against real devices and against the fake ones of
//! the tests.
//!
//! Changing device never stops the recording. The device in use keeps
//! delivering until the new one has started; if the new one cannot be opened
//! the old one stays. A device that goes away (a headset switched off) leaves
//! silence until another one takes over, and the session keeps trying.
//!
//! What decides that another device should be used is outside: the user
//! picking one, or a follower. The follower that exists today watches which
//! device the system would pick now for each source (its default one, or the
//! preferred one coming back) and says so with [`Message::Wanted`]. A
//! follower that looks at which device the meeting application plays to can
//! say the same thing the same way.
//!
//! The output can also be "every output" ([`EVERY_OUTPUT`]): a meeting
//! application plays where it was told to, which is often not the default
//! output of the system (the call in the headset, the system sounds in the
//! loudspeakers). Each output is then recorded on a track of its own and
//! they are all mixed: whichever carries the call, it is in the recording,
//! and an output that plays nothing adds nothing.
//!
//! The microphone and the outputs stay apart in the file, on the first and
//! the second channel.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde::Serialize;

use super::flac::FlacWriter;
use super::resample::Resampler;
use super::timeline::{position_at, Mixer, LATENESS};
use super::RATE;

pub const SOURCES: usize = 2;
/// What the computer plays: the other people of the meeting
pub const OTHERS: usize = 0;
/// The microphone
pub const ME: usize = 1;
/// The recording has two channels: the server tells the people in the room
/// from those at the other end by the side they are on (`tracks=mic_others`
/// for VoxHub, which expects the microphone first).
const CHANNELS: usize = 2;
const MIC_CHANNEL: usize = 0;
const OTHERS_CHANNEL: usize = 1;
/// The channel of each source, in the order of [`OTHERS`] and [`ME`]
const PLACEMENT: [usize; SOURCES] = [OTHERS_CHANNEL, MIC_CHANNEL];
/// What the user asks for to have every output recorded at once
pub const EVERY_OUTPUT: &str = "*";

/// How often the session mixes and reports
const TICK: Duration = Duration::from_millis(100);
/// How often the follower looks at the devices of the system
const WATCH_EVERY: Duration = Duration::from_secs(2);
/// A device that could not be opened is not tried again sooner than this
const RETRY_AFTER: Duration = Duration::from_secs(10);
/// A device that was asked for and has not answered after this long never will
const OPEN_TIMEOUT: Duration = Duration::from_secs(12);
/// A source that delivered a block less than this long ago is delivering
const HEARD_WITHIN: Duration = Duration::from_millis(600);
/// Louder than this is sound, not the noise floor of a silent output
const SOUND: f32 = 0.002;
/// An output that made a sound less than this long ago is the one playing
const PLAYING_WITHIN: Duration = Duration::from_secs(3);

/// Where captures come from.
pub trait Devices: Send + Sync + 'static {
    /// Start capturing `source` from the device `preferred` names (empty:
    /// the default one of the system). The capture answers on `events` with
    /// [`Message::Opened`] then blocks, or with [`Message::Failed`], all
    /// carrying `attempt`. Dropping what is returned stops it.
    fn open(
        &self,
        source: usize,
        preferred: &str,
        attempt: u64,
        started: Instant,
        events: Sender<Message>,
    ) -> Box<dyn Send>;

    /// Name of the device `open` would pick at this moment, if there is one.
    fn wanted(&self, source: usize, preferred: &str) -> Option<String>;

    /// Names of the devices `source` can be recorded from right now.
    fn names(&self, source: usize) -> Vec<String>;
}

pub enum Message {
    /// The device is open; blocks follow
    Opened {
        source: usize,
        attempt: u64,
        name: String,
        rate: u32,
    },
    /// The device could not be opened, or stopped delivering
    Failed {
        source: usize,
        attempt: u64,
        message: String,
    },
    /// Mono audio at the rate of the device, and when it arrived
    Block {
        source: usize,
        attempt: u64,
        samples: Vec<f32>,
        at: Duration,
    },
    /// The user picked a device for this source
    Use {
        source: usize,
        preferred: String,
    },
    /// The follower's view: the device this source should be on now
    Wanted {
        source: usize,
        name: Option<String>,
    },
    /// The follower's view: the outputs the system has now
    Outputs {
        names: Vec<String>,
    },
    Stop,
}

/// What the window shows for one source.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct SourceView {
    /// What the user asked for; empty = the default device of the system,
    /// [`EVERY_OUTPUT`] = every output at once
    pub preferred: String,
    /// The device in use. With every output: the ones that are playing.
    pub device: Option<String>,
    /// How many devices are open for this source (several with every output)
    pub open: usize,
    /// Another device is being opened
    pub switching: bool,
    /// Audio arrived in the last moments. A loopback is quiet while nothing plays.
    pub heard: bool,
    /// Loudest sample of the last tenth of a second, 0.0 to 1.0
    pub level: f32,
    /// What went wrong last, if anything
    pub note: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Snapshot {
    pub seconds: f64,
    pub sources: [SourceView; SOURCES],
}

/// A recording that ended.
#[derive(Debug, Clone, PartialEq)]
pub struct Finished {
    /// None for a level test, which writes nothing
    pub path: Option<PathBuf>,
    pub seconds: f64,
}

struct Live {
    attempt: u64,
    name: String,
    resampler: Resampler,
    _capture: Box<dyn Send>,
}

struct Opening {
    attempt: u64,
    since: Duration,
    _capture: Box<dyn Send>,
}

#[derive(Default)]
struct Source {
    preferred: String,
    live: Option<Live>,
    opening: Option<Opening>,
    note: Option<String>,
    /// Loudest sample since the last report
    peak: f32,
    last_block: Option<Duration>,
    /// When opening last failed: not tried again right away
    refused: Option<Duration>,
}

/// One of the outputs, when every output is recorded.
struct Output {
    name: String,
    /// Its place in the mix
    track: usize,
    live: Option<Live>,
    opening: Option<Opening>,
    note: Option<String>,
    peak: f32,
    last_block: Option<Duration>,
    /// When it was last louder than silence
    last_sound: Option<Duration>,
    refused: Option<Duration>,
}

/// The logic of a session, without its thread or its clock: every call says
/// what time it is.
pub struct Engine {
    devices: Arc<dyn Devices>,
    events: Sender<Message>,
    started: Instant,
    sources: [Source; SOURCES],
    /// The outputs known so far, used when every output is recorded
    outputs: Vec<Output>,
    mixer: Mixer,
    /// None: a level test, nothing is written
    writer: Option<FlacWriter>,
    mixed: Vec<i32>,
    resampled: Vec<f32>,
    attempts: u64,
}

impl Engine {
    pub fn new(
        devices: Arc<dyn Devices>,
        events: Sender<Message>,
        started: Instant,
        preferred: [String; SOURCES],
        writer: Option<FlacWriter>,
    ) -> Self {
        let mut engine = Self {
            devices,
            events,
            started,
            sources: Default::default(),
            outputs: Vec::new(),
            mixer: Mixer::new(CHANNELS, &PLACEMENT),
            writer,
            mixed: Vec::new(),
            resampled: Vec::new(),
            attempts: 0,
        };
        for (source, preferred) in preferred.into_iter().enumerate() {
            engine.sources[source].preferred = preferred;
            engine.open(source, Duration::ZERO);
        }
        engine
    }

    fn every_output(&self) -> bool {
        self.sources[OTHERS].preferred == EVERY_OUTPUT
    }

    fn capture(&mut self, source: usize, preferred: &str, now: Duration) -> Opening {
        self.attempts += 1;
        Opening {
            attempt: self.attempts,
            since: now,
            _capture: self.devices.open(
                source,
                preferred,
                self.attempts,
                self.started,
                self.events.clone(),
            ),
        }
    }

    /// Start recording `source` from what the user prefers for it.
    fn open(&mut self, source: usize, now: Duration) {
        if source == OTHERS && self.every_output() {
            // No device of its own: all of them, each on its track
            self.sources[OTHERS].live = None;
            self.sources[OTHERS].opening = None;
            let names = self.devices.names(OTHERS);
            self.record_outputs(&names, now);
            return;
        }
        if source == OTHERS {
            for output in &mut self.outputs {
                output.live = None;
                output.opening = None;
            }
        }
        let preferred = self.sources[source].preferred.clone();
        // An attempt still under way is given up for this one
        self.sources[source].opening = Some(self.capture(source, &preferred, now));
    }

    /// Bring the outputs being recorded in line with the ones the system
    /// has: a new one is opened, one that went away is let go of.
    fn record_outputs(&mut self, names: &[String], now: Duration) {
        self.sources[OTHERS].note = if names.is_empty() {
            Some("No audio output found".into())
        } else {
            None
        };
        for name in names {
            let index = match self.outputs.iter().position(|o| &o.name == name) {
                Some(index) => index,
                None => {
                    let track = self.mixer.add_track(OTHERS_CHANNEL);
                    self.outputs.push(Output {
                        name: name.clone(),
                        track,
                        live: None,
                        opening: None,
                        note: None,
                        peak: 0.0,
                        last_block: None,
                        last_sound: None,
                        refused: None,
                    });
                    self.outputs.len() - 1
                }
            };
            let output = &self.outputs[index];
            let refused = output
                .refused
                .is_some_and(|at| now.saturating_sub(at) < RETRY_AFTER);
            if output.live.is_none() && output.opening.is_none() && !refused {
                let opening = self.capture(OTHERS, name, now);
                self.outputs[index].opening = Some(opening);
            }
        }
        for output in &mut self.outputs {
            if !names.contains(&output.name) {
                output.live = None;
                output.opening = None;
            }
        }
    }

    pub fn handle(&mut self, message: Message, now: Duration) {
        match message {
            Message::Opened {
                source,
                attempt,
                name,
                rate,
            } => {
                let awaited = |o: &Option<Opening>| o.as_ref().map(|o| o.attempt) == Some(attempt);
                let opened = name.clone();
                let live = |opening: Opening| Live {
                    attempt,
                    name,
                    resampler: Resampler::new(rate),
                    _capture: opening._capture,
                };
                let state = &mut self.sources[source];
                if awaited(&state.opening) {
                    // The device in use until now stops here
                    state.live = state.opening.take().map(live);
                    state.note = None;
                    state.refused = None;
                } else if let Some(output) = self.outputs.iter_mut().find(|o| awaited(&o.opening)) {
                    if output.name == opened {
                        output.live = output.opening.take().map(live);
                        output.note = None;
                        output.refused = None;
                    } else {
                        // The output left between the list and here, and the
                        // default one opened in its place: that one has a
                        // track of its own, it must not be recorded twice
                        output.opening = None;
                        output.refused = Some(now);
                    }
                }
            }
            Message::Failed {
                source,
                attempt,
                message,
            } => {
                let state = &mut self.sources[source];
                if state.opening.as_ref().map(|o| o.attempt) == Some(attempt) {
                    state.opening = None;
                    state.note = Some(message);
                    state.refused = Some(now);
                } else if state.live.as_ref().map(|l| l.attempt) == Some(attempt) {
                    let gone = state.live.take().expect("checked above");
                    state.note = Some(format!("{} stopped: {message}", gone.name));
                    // Whatever the system offers now, right away
                    if state.opening.is_none() {
                        self.open(source, now);
                    }
                } else if let Some(output) = self.outputs.iter_mut().find(|o| {
                    o.opening.as_ref().is_some_and(|x| x.attempt == attempt)
                        || o.live.as_ref().is_some_and(|x| x.attempt == attempt)
                }) {
                    // One output less: the others go on. It is tried again
                    // later if the system still lists it.
                    output.opening = None;
                    output.live = None;
                    output.note = Some(message);
                    output.refused = Some(now);
                }
            }
            Message::Block {
                source,
                attempt,
                samples,
                at,
            } => {
                // The level is that of the device, before the filter
                let peak = samples.iter().fold(0.0_f32, |m, s| m.max(s.abs()));
                let state = &mut self.sources[source];
                let (live, track) = if state.live.as_ref().is_some_and(|l| l.attempt == attempt) {
                    state.peak = state.peak.max(peak);
                    state.last_block = Some(at);
                    (state.live.as_mut().expect("checked above"), source)
                } else {
                    let output = self
                        .outputs
                        .iter_mut()
                        .find(|o| o.live.as_ref().is_some_and(|l| l.attempt == attempt));
                    // From a device that was replaced, or not announced yet
                    let Some(output) = output else {
                        return;
                    };
                    output.peak = output.peak.max(peak);
                    output.last_block = Some(at);
                    if peak > SOUND {
                        output.last_sound = Some(at);
                    }
                    let track = output.track;
                    (output.live.as_mut().expect("found by it"), track)
                };
                self.resampled.clear();
                live.resampler.push(&samples, &mut self.resampled);
                self.mixer.tracks[track].place(&self.resampled, position_at(at.as_secs_f64()));
            }
            Message::Use { source, preferred } => {
                self.sources[source].preferred = preferred;
                self.sources[source].refused = None;
                self.sources[source].note = None;
                for output in &mut self.outputs {
                    output.refused = None;
                }
                self.open(source, now);
            }
            Message::Outputs { names } => {
                if self.every_output() {
                    self.record_outputs(&names, now);
                }
            }
            Message::Wanted { source, name } => {
                if source == OTHERS && self.every_output() {
                    return;
                }
                let state = &self.sources[source];
                let Some(name) = name else {
                    return;
                };
                let current = state.live.as_ref().map(|l| l.name.as_str());
                let refused = state
                    .refused
                    .is_some_and(|at| now.saturating_sub(at) < RETRY_AFTER);
                if state.opening.is_none() && current != Some(name.as_str()) && !refused {
                    self.open(source, now);
                }
            }
            Message::Stop => {}
        }
    }

    /// Give up the attempts that never answered, mix what is due and write it.
    pub fn tick(&mut self, now: Duration) -> Result<(), String> {
        for state in &mut self.sources {
            if state
                .opening
                .as_ref()
                .is_some_and(|o| now.saturating_sub(o.since) > OPEN_TIMEOUT)
            {
                state.opening = None;
                state.note = Some("The device did not start".into());
                state.refused = Some(now);
            }
        }
        for output in &mut self.outputs {
            if output
                .opening
                .as_ref()
                .is_some_and(|o| now.saturating_sub(o.since) > OPEN_TIMEOUT)
            {
                output.opening = None;
                output.note = Some(format!("{} did not start", output.name));
                output.refused = Some(now);
            }
        }
        let due = position_at(now.as_secs_f64()).saturating_sub(LATENESS);
        self.write_until(due)
    }

    fn write_until(&mut self, position: u64) -> Result<(), String> {
        self.mixed.clear();
        self.mixer.mix_until(position, &mut self.mixed);
        match self.writer.as_mut() {
            Some(writer) => writer.write(&self.mixed),
            None => Ok(()),
        }
    }

    /// What there is to show, and start a new tenth of a second for the levels.
    pub fn snapshot(&mut self, now: Duration) -> Snapshot {
        let mut snapshot = Snapshot {
            seconds: now.as_secs_f64(),
            ..Snapshot::default()
        };
        for (state, view) in self.sources.iter_mut().zip(snapshot.sources.iter_mut()) {
            *view = SourceView {
                preferred: state.preferred.clone(),
                device: state.live.as_ref().map(|l| l.name.clone()),
                open: usize::from(state.live.is_some()),
                switching: state.opening.is_some(),
                heard: state
                    .last_block
                    .is_some_and(|at| now.saturating_sub(at) < HEARD_WITHIN),
                level: state.peak.clamp(0.0, 1.0),
                note: state.note.clone(),
            };
            state.peak = 0.0;
        }
        if self.every_output() {
            let recent = |at: Option<Duration>, within: Duration| {
                at.is_some_and(|at| now.saturating_sub(at) < within)
            };
            let open = self.outputs.iter().filter(|o| o.live.is_some()).count();
            let playing: Vec<&str> = self
                .outputs
                .iter()
                .filter(|o| o.live.is_some() && recent(o.last_sound, PLAYING_WITHIN))
                .map(|o| o.name.as_str())
                .collect();
            let view = &mut snapshot.sources[OTHERS];
            view.open = open;
            view.device = (!playing.is_empty()).then(|| playing.join(", "));
            view.switching = open == 0 && self.outputs.iter().any(|o| o.opening.is_some());
            view.heard = self
                .outputs
                .iter()
                .any(|o| recent(o.last_block, HEARD_WITHIN));
            view.level = self
                .outputs
                .iter()
                .fold(0.0_f32, |m, o| m.max(o.peak))
                .clamp(0.0, 1.0);
            // Why nothing is open, when nothing is
            if open == 0 && view.note.is_none() {
                view.note = self.outputs.iter().find_map(|o| o.note.clone());
            }
            for output in &mut self.outputs {
                output.peak = 0.0;
            }
        }
        snapshot
    }

    /// Close the devices, write everything that arrived and finish the file.
    pub fn finish(mut self, now: Duration) -> Result<f64, String> {
        for state in &mut self.sources {
            state.live = None;
            state.opening = None;
        }
        for output in &mut self.outputs {
            output.live = None;
            output.opening = None;
        }
        self.write_until(position_at(now.as_secs_f64()))?;
        let samples = match self.writer.take() {
            Some(writer) => writer.finish()?,
            None => self.mixer.position(),
        };
        Ok(samples as f64 / f64::from(RATE))
    }
}

/// A session and its thread.
pub struct Session {
    messages: Sender<Message>,
    shared: Arc<Mutex<Snapshot>>,
    stopping: Arc<AtomicBool>,
    thread: Option<JoinHandle<Result<Finished, String>>>,
}

impl Session {
    /// Start capturing. With `path` the mix is written there; without, the
    /// session only measures levels.
    pub fn start(
        devices: Arc<dyn Devices>,
        preferred: [String; SOURCES],
        path: Option<PathBuf>,
    ) -> Result<Session, String> {
        let writer = match &path {
            Some(path) => Some(FlacWriter::create(path, CHANNELS)?),
            None => None,
        };
        let (messages, inbox) = mpsc::channel::<Message>();
        let shared = Arc::new(Mutex::new(Snapshot::default()));
        let stopping = Arc::new(AtomicBool::new(false));

        let thread = {
            let (devices, messages, shared) = (devices.clone(), messages.clone(), shared.clone());
            std::thread::Builder::new()
                .name("meeting".into())
                .spawn(move || run(devices, messages, inbox, shared, preferred, writer, path))
                .map_err(|e| format!("Could not start the recording thread: {e}"))?
        };
        {
            let (messages, shared, stopping) = (messages.clone(), shared.clone(), stopping.clone());
            std::thread::Builder::new()
                .name("meeting-devices".into())
                .spawn(move || follow_defaults(devices, messages, shared, stopping))
                .map_err(|e| format!("Could not start the device watch: {e}"))?;
        }
        Ok(Session {
            messages,
            shared,
            stopping,
            thread: Some(thread),
        })
    }

    /// Use another device for `source` from now on (empty: the default one).
    pub fn use_device(&self, source: usize, preferred: String) {
        let _ = self.messages.send(Message::Use { source, preferred });
    }

    pub fn snapshot(&self) -> Snapshot {
        self.shared.lock().unwrap().clone()
    }

    /// The session ended by itself (the disk is full)
    pub fn is_over(&self) -> bool {
        match &self.thread {
            Some(thread) => thread.is_finished(),
            None => true,
        }
    }

    /// Stop and finish the file. Blocks briefly.
    pub fn stop(mut self) -> Result<Finished, String> {
        self.stopping.store(true, Ordering::Relaxed);
        let _ = self.messages.send(Message::Stop);
        match self.thread.take() {
            Some(thread) => thread
                .join()
                .map_err(|_| "The recording thread crashed".to_string())?,
            None => Err("The recording already stopped".into()),
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // Dropped without stop(): the thread ends on its own and still
        // finishes the file
        self.stopping.store(true, Ordering::Relaxed);
        let _ = self.messages.send(Message::Stop);
    }
}

fn run(
    devices: Arc<dyn Devices>,
    messages: Sender<Message>,
    inbox: Receiver<Message>,
    shared: Arc<Mutex<Snapshot>>,
    preferred: [String; SOURCES],
    writer: Option<FlacWriter>,
    path: Option<PathBuf>,
) -> Result<Finished, String> {
    let started = Instant::now();
    let mut engine = Engine::new(devices, messages, started, preferred, writer);
    let mut next_tick = started + TICK;
    let stopped = 'recording: loop {
        let wait = next_tick.saturating_duration_since(Instant::now());
        match inbox.recv_timeout(wait) {
            Ok(Message::Stop) => break 'recording Ok(()),
            Ok(message) => engine.handle(message, started.elapsed()),
            Err(RecvTimeoutError::Timeout) => {}
            // Every sender is gone: nobody is left to stop this session
            Err(RecvTimeoutError::Disconnected) => break 'recording Ok(()),
        }
        if Instant::now() >= next_tick {
            let now = started.elapsed();
            if let Err(error) = engine.tick(now) {
                break 'recording Err(error);
            }
            *shared.lock().unwrap() = engine.snapshot(now);
            next_tick += TICK;
            // After a stall (the computer slept), do not run to catch up
            if next_tick < Instant::now() {
                next_tick = Instant::now() + TICK;
            }
        }
    };
    // What the devices sent before the stop is part of the recording
    while let Ok(message) = inbox.try_recv() {
        engine.handle(message, started.elapsed());
    }
    let seconds = engine.finish(started.elapsed());
    stopped?;
    Ok(Finished {
        path,
        seconds: seconds?,
    })
}

/// The follower: every so often, tell the session which device each source
/// would be opened on now.
fn follow_defaults(
    devices: Arc<dyn Devices>,
    messages: Sender<Message>,
    shared: Arc<Mutex<Snapshot>>,
    stopping: Arc<AtomicBool>,
) {
    let step = Duration::from_millis(100);
    let mut waited = Duration::ZERO;
    while !stopping.load(Ordering::Relaxed) {
        std::thread::sleep(step);
        waited += step;
        if waited < WATCH_EVERY {
            continue;
        }
        waited = Duration::ZERO;
        let preferred: Vec<String> = shared
            .lock()
            .unwrap()
            .sources
            .iter()
            .map(|s| s.preferred.clone())
            .collect();
        for (source, preferred) in preferred.iter().enumerate() {
            let message = if source == OTHERS && preferred == EVERY_OUTPUT {
                // A headset switched on in the middle of the meeting joins in
                Message::Outputs {
                    names: devices.names(OTHERS),
                }
            } else {
                Message::Wanted {
                    source,
                    name: devices.wanted(source, preferred),
                }
            };
            if messages.send(message).is_err() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Devices that exist only as names: the test plays their part.
    #[derive(Default)]
    struct Fake {
        /// (source, preferred, attempt) of every capture asked for
        opened: Mutex<Vec<(usize, String, u64)>>,
        /// Attempts whose capture was dropped
        closed: Arc<Mutex<Vec<u64>>>,
    }

    struct Handle(u64, Arc<Mutex<Vec<u64>>>);
    impl Drop for Handle {
        fn drop(&mut self) {
            self.1.lock().unwrap().push(self.0);
        }
    }

    impl Devices for Fake {
        fn open(
            &self,
            source: usize,
            preferred: &str,
            attempt: u64,
            _: Instant,
            _: Sender<Message>,
        ) -> Box<dyn Send> {
            self.opened
                .lock()
                .unwrap()
                .push((source, preferred.to_string(), attempt));
            Box::new(Handle(attempt, self.closed.clone()))
        }

        fn wanted(&self, _: usize, _: &str) -> Option<String> {
            None
        }

        fn names(&self, _: usize) -> Vec<String> {
            ["Speakers", "Headphones (Poly)"].map(String::from).to_vec()
        }
    }

    fn secs(seconds: f64) -> Duration {
        Duration::from_secs_f64(seconds)
    }

    struct Rig {
        engine: Engine,
        fake: Arc<Fake>,
        path: PathBuf,
        _keep: Receiver<Message>,
    }

    fn rig(name: &str) -> Rig {
        rig_with(name, [String::new(), "HiDock".to_string()])
    }

    fn rig_with(name: &str, preferred: [String; SOURCES]) -> Rig {
        let dir = std::env::temp_dir().join(format!("ohn-session-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("meeting.flac");
        let fake = Arc::new(Fake::default());
        let (events, keep) = mpsc::channel();
        let engine = Engine::new(
            fake.clone(),
            events,
            Instant::now(),
            preferred,
            Some(FlacWriter::create(&path, CHANNELS).unwrap()),
        );
        Rig {
            engine,
            fake,
            path,
            _keep: keep,
        }
    }

    impl Rig {
        fn attempt(&self, source: usize) -> u64 {
            let opened = self.fake.opened.lock().unwrap();
            opened
                .iter()
                .rev()
                .find(|o| o.0 == source)
                .expect("a capture was asked for")
                .2
        }

        /// The last capture asked for by that name
        fn attempt_for(&self, preferred: &str) -> u64 {
            let opened = self.fake.opened.lock().unwrap();
            let found = opened.iter().rev().find(|o| o.1 == preferred);
            found
                .unwrap_or_else(|| panic!("no capture was asked for {preferred}"))
                .2
        }

        /// The output `name` has started
        fn output_starts(&mut self, name: &str, rate: u32, at: f64) -> u64 {
            let attempt = self.attempt_for(name);
            self.engine.handle(
                Message::Opened {
                    source: OTHERS,
                    attempt,
                    name: name.into(),
                    rate,
                },
                secs(at),
            );
            attempt
        }

        fn asked_for(&self) -> Vec<String> {
            let opened = self.fake.opened.lock().unwrap();
            opened
                .iter()
                .filter(|o| o.0 == OTHERS)
                .map(|o| o.1.clone())
                .collect()
        }

        fn opens(&self, source: usize) -> usize {
            self.fake
                .opened
                .lock()
                .unwrap()
                .iter()
                .filter(|o| o.0 == source)
                .count()
        }

        fn closed(&self) -> Vec<u64> {
            self.fake.closed.lock().unwrap().clone()
        }

        fn answer(&mut self, source: usize, name: &str, rate: u32, at: f64) -> u64 {
            let attempt = self.attempt(source);
            self.engine.handle(
                Message::Opened {
                    source,
                    attempt,
                    name: name.into(),
                    rate,
                },
                secs(at),
            );
            attempt
        }

        /// `seconds` of a steady level from `source`, in 10 ms blocks at `rate`
        fn play(
            &mut self,
            source: usize,
            attempt: u64,
            rate: u32,
            level: f32,
            from: f64,
            seconds: f64,
        ) {
            let block = vec![level; rate as usize / 100];
            let blocks = (seconds * 100.0).round() as usize;
            for index in 1..=blocks {
                let at = secs(from + index as f64 / 100.0);
                self.engine.handle(
                    Message::Block {
                        source,
                        attempt,
                        samples: block.clone(),
                        at,
                    },
                    at,
                );
                if index % 10 == 0 {
                    self.engine.tick(at).unwrap();
                }
            }
        }
    }

    #[test]
    fn each_source_is_opened_with_what_the_user_prefers() {
        let rig = rig("prefer");
        assert_eq!(
            *rig.fake.opened.lock().unwrap(),
            vec![(OTHERS, String::new(), 1), (ME, "HiDock".to_string(), 2)]
        );
    }

    #[test]
    fn the_window_sees_devices_levels_and_whether_audio_arrives() {
        let mut rig = rig("view");
        let before = rig.engine.snapshot(secs(0.0));
        assert_eq!(before.sources[ME].device, None);
        assert!(before.sources[ME].switching, "being opened");

        let me = rig.answer(ME, "Microphone (HiDock H1)", 48_000, 0.1);
        let others = rig.answer(OTHERS, "Speakers (Realtek)", 48_000, 0.1);
        rig.play(ME, me, 48_000, 0.4, 0.1, 0.5);
        let view = rig.engine.snapshot(secs(0.6));
        assert_eq!(
            view.sources[ME].device.as_deref(),
            Some("Microphone (HiDock H1)")
        );
        assert_eq!(view.sources[ME].preferred, "HiDock");
        assert!(view.sources[ME].heard && !view.sources[ME].switching);
        assert!(
            (view.sources[ME].level - 0.4).abs() < 0.01,
            "{}",
            view.sources[ME].level
        );
        // Nothing plays on the computer: a loopback sends nothing, which is not a fault
        let quiet = &view.sources[OTHERS];
        assert_eq!(quiet.device.as_deref(), Some("Speakers (Realtek)"));
        assert!(!quiet.heard && quiet.level == 0.0 && quiet.note.is_none());
        let _ = others;
        // The level is that of the last moments, not of the whole meeting
        assert_eq!(rig.engine.snapshot(secs(0.7)).sources[ME].level, 0.0);
    }

    #[test]
    fn switching_keeps_the_old_device_until_the_new_one_has_started() {
        let mut rig = rig("switch");
        let speakers = rig.answer(OTHERS, "Speakers", 48_000, 0.0);
        rig.play(OTHERS, speakers, 48_000, 0.5, 0.0, 1.0);

        rig.engine.handle(
            Message::Use {
                source: OTHERS,
                preferred: "Headset".into(),
            },
            secs(1.0),
        );
        assert_eq!(rig.opens(OTHERS), 2);
        assert!(
            !rig.closed().contains(&speakers),
            "still recording from the speakers"
        );
        // The headset takes a moment: the speakers go on
        rig.play(OTHERS, speakers, 48_000, 0.5, 1.0, 0.5);
        let view = rig.engine.snapshot(secs(1.5));
        assert_eq!(view.sources[OTHERS].device.as_deref(), Some("Speakers"));
        assert!(view.sources[OTHERS].switching);

        let headset = rig.answer(OTHERS, "Headset (Poly)", 16_000, 1.5);
        assert!(
            rig.closed().contains(&speakers),
            "the speakers are let go of"
        );
        // A last block from the speakers, on its way when they were replaced
        rig.engine.handle(
            Message::Block {
                source: OTHERS,
                attempt: speakers,
                samples: vec![0.9; 480],
                at: secs(1.51),
            },
            secs(1.51),
        );
        rig.play(OTHERS, headset, 16_000, 0.25, 1.5, 1.0);
        let view = rig.engine.snapshot(secs(2.5));
        assert_eq!(
            view.sources[OTHERS].device.as_deref(),
            Some("Headset (Poly)")
        );
        assert_eq!(view.sources[OTHERS].preferred, "Headset");
        assert!(
            (view.sources[OTHERS].level - 0.25).abs() < 0.01,
            "the stray block is not in"
        );
    }

    #[test]
    fn a_device_that_cannot_be_opened_leaves_the_one_in_use() {
        let mut rig = rig("refused");
        let mic = rig.answer(ME, "Microphone (HiDock H1)", 48_000, 0.0);
        rig.engine.handle(
            Message::Use {
                source: ME,
                preferred: "Headset".into(),
            },
            secs(1.0),
        );
        let attempt = rig.attempt(ME);
        rig.engine.handle(
            Message::Failed {
                source: ME,
                attempt,
                message: "Headset: the device is in use".into(),
            },
            secs(1.2),
        );
        let view = rig.engine.snapshot(secs(1.3));
        assert_eq!(
            view.sources[ME].device.as_deref(),
            Some("Microphone (HiDock H1)")
        );
        assert_eq!(
            view.sources[ME].note.as_deref(),
            Some("Headset: the device is in use")
        );
        assert!(!view.sources[ME].switching);
        assert!(!rig.closed().contains(&mic));
    }

    #[test]
    fn a_device_that_goes_away_is_replaced_at_once_and_the_recording_goes_on() {
        let mut rig = rig("gone");
        let headset = rig.answer(ME, "Headset (Poly)", 16_000, 0.0);
        rig.play(ME, headset, 16_000, 0.5, 0.0, 1.0);
        // Switched off in the middle of the meeting
        rig.engine.handle(
            Message::Failed {
                source: ME,
                attempt: headset,
                message: "the device is no longer available".into(),
            },
            secs(1.0),
        );
        assert_eq!(
            rig.opens(ME),
            2,
            "the system is asked for another microphone"
        );
        let view = rig.engine.snapshot(secs(1.0));
        assert_eq!(view.sources[ME].device, None);
        assert!(view.sources[ME]
            .note
            .as_deref()
            .unwrap()
            .starts_with("Headset (Poly) stopped"));

        let laptop = rig.answer(ME, "Microphone Array", 48_000, 1.6);
        rig.play(ME, laptop, 48_000, 0.25, 1.6, 1.0);
        let seconds = rig.engine.finish(secs(2.6)).unwrap();
        assert!((seconds - 2.6).abs() < 0.01, "{seconds}");
        assert!(std::fs::metadata(&rig.path).unwrap().len() > 100);
    }

    #[test]
    fn the_follower_moves_a_source_to_the_device_the_system_now_picks() {
        let mut rig = rig("follow");
        rig.answer(OTHERS, "Speakers", 48_000, 0.0);
        let wanted = |name: &str| Message::Wanted {
            source: OTHERS,
            name: Some(name.into()),
        };

        // Same device: nothing to do
        rig.engine.handle(wanted("Speakers"), secs(2.0));
        assert_eq!(rig.opens(OTHERS), 1);
        // The headset became the default output
        rig.engine.handle(wanted("Headset"), secs(4.0));
        assert_eq!(rig.opens(OTHERS), 2);
        // Said again while it is being opened: not opened twice
        rig.engine.handle(wanted("Headset"), secs(6.0));
        assert_eq!(rig.opens(OTHERS), 2);
        rig.answer(OTHERS, "Headset", 48_000, 6.5);
        rig.engine.handle(wanted("Headset"), secs(8.0));
        assert_eq!(rig.opens(OTHERS), 2);
        // No device at all: the one in use is kept
        rig.engine.handle(
            Message::Wanted {
                source: OTHERS,
                name: None,
            },
            secs(10.0),
        );
        assert_eq!(rig.opens(OTHERS), 2);
    }

    #[test]
    fn a_device_that_refuses_is_not_asked_again_every_two_seconds() {
        let mut rig = rig("retry");
        let attempt = rig.attempt(ME);
        rig.engine.handle(
            Message::Failed {
                source: ME,
                attempt,
                message: "No microphone found".into(),
            },
            secs(0.1),
        );
        let wanted = || Message::Wanted {
            source: ME,
            name: Some("Microphone (HiDock H1)".into()),
        };
        for at in [2.0, 4.0, 6.0, 8.0] {
            rig.engine.handle(wanted(), secs(at));
        }
        assert_eq!(rig.opens(ME), 1);
        rig.engine.handle(wanted(), secs(10.5));
        assert_eq!(rig.opens(ME), 2, "tried again after a while");
        // The user picking a device is not made to wait
        let attempt = rig.attempt(ME);
        rig.engine.handle(
            Message::Failed {
                source: ME,
                attempt,
                message: "No microphone found".into(),
            },
            secs(10.6),
        );
        rig.engine.handle(
            Message::Use {
                source: ME,
                preferred: String::new(),
            },
            secs(10.7),
        );
        assert_eq!(rig.opens(ME), 3);
    }

    #[test]
    fn a_device_that_never_answers_is_given_up() {
        let mut rig = rig("timeout");
        rig.engine.tick(secs(5.0)).unwrap();
        assert!(rig.engine.snapshot(secs(5.0)).sources[ME].switching);
        rig.engine.tick(secs(13.0)).unwrap();
        let view = rig.engine.snapshot(secs(13.0));
        assert!(!view.sources[ME].switching);
        assert_eq!(
            view.sources[ME].note.as_deref(),
            Some("The device did not start")
        );
        assert_eq!(rig.closed().len(), 2, "both captures were let go of");
    }

    fn every_output(name: &str) -> Rig {
        rig_with(name, [EVERY_OUTPUT.to_string(), String::new()])
    }

    #[test]
    fn with_every_output_the_call_is_recorded_wherever_it_plays() {
        let mut rig = every_output("every");
        assert_eq!(
            rig.asked_for(),
            vec!["Speakers", "Headphones (Poly)"],
            "each by its name"
        );
        let speakers = rig.output_starts("Speakers", 48_000, 0.1);
        let headset = rig.output_starts("Headphones (Poly)", 48_000, 0.1);
        let view = rig.engine.snapshot(secs(0.2));
        assert_eq!(
            (
                view.sources[OTHERS].open,
                view.sources[OTHERS].device.as_deref()
            ),
            (2, None)
        );
        assert!(view.sources[OTHERS].note.is_none());

        // The call is in the headset; the loudspeakers deliver silence
        rig.play(OTHERS, speakers, 48_000, 0.0, 0.2, 1.0);
        rig.play(OTHERS, headset, 48_000, 0.3, 0.2, 1.0);
        let view = rig.engine.snapshot(secs(1.2));
        assert_eq!(
            view.sources[OTHERS].device.as_deref(),
            Some("Headphones (Poly)")
        );
        assert_eq!(view.sources[OTHERS].preferred, EVERY_OUTPUT);
        assert!(view.sources[OTHERS].heard && (view.sources[OTHERS].level - 0.3).abs() < 0.01);

        // A sound of the system in the loudspeakers: both are playing
        rig.play(OTHERS, speakers, 48_000, 0.2, 1.2, 0.5);
        let view = rig.engine.snapshot(secs(1.7));
        assert_eq!(
            view.sources[OTHERS].device.as_deref(),
            Some("Speakers, Headphones (Poly)")
        );
        // Nobody speaks for a while: nothing is playing, and that is not a fault
        rig.play(OTHERS, headset, 48_000, 0.0, 1.7, 4.0);
        let view = rig.engine.snapshot(secs(5.7));
        assert_eq!(
            (
                view.sources[OTHERS].open,
                view.sources[OTHERS].device.as_deref()
            ),
            (2, None)
        );
        assert!(view.sources[OTHERS].note.is_none());
        // The follower's word about the default output changes nothing here
        rig.engine.handle(
            Message::Wanted {
                source: OTHERS,
                name: Some("Speakers".into()),
            },
            secs(6.0),
        );
        assert_eq!(rig.asked_for().len(), 2);
    }

    #[test]
    fn an_output_switched_on_during_the_meeting_joins_and_one_that_goes_is_let_go() {
        let mut rig = every_output("join");
        let speakers = rig.output_starts("Speakers", 48_000, 0.1);
        let headset = rig.output_starts("Headphones (Poly)", 48_000, 0.1);
        let names = |list: &[&str]| Message::Outputs {
            names: list.iter().map(|n| n.to_string()).collect(),
        };

        // Same outputs: nothing is opened twice
        rig.engine
            .handle(names(&["Speakers", "Headphones (Poly)"]), secs(2.0));
        assert_eq!(rig.asked_for().len(), 2);
        // A second headset appears
        rig.engine.handle(
            names(&["Speakers", "Headphones (Poly)", "Earbuds"]),
            secs(4.0),
        );
        assert_eq!(rig.asked_for().last().map(String::as_str), Some("Earbuds"));
        let earbuds = rig.output_starts("Earbuds", 44_100, 4.3);
        rig.play(OTHERS, earbuds, 44_100, 0.25, 4.3, 1.0);
        let view = rig.engine.snapshot(secs(5.3));
        assert_eq!(
            (
                view.sources[OTHERS].open,
                view.sources[OTHERS].device.as_deref()
            ),
            (3, Some("Earbuds"))
        );

        // The first headset is switched off: its capture reports it, then the list no longer has it
        rig.engine.handle(
            Message::Failed {
                source: OTHERS,
                attempt: headset,
                message: "the device is no longer available".into(),
            },
            secs(6.0),
        );
        rig.engine
            .handle(names(&["Speakers", "Earbuds"]), secs(6.1));
        assert!(rig.closed().contains(&headset) && !rig.closed().contains(&speakers));
        let view = rig.engine.snapshot(secs(6.2));
        assert_eq!(view.sources[OTHERS].open, 2);
        assert!(
            view.sources[OTHERS].note.is_none(),
            "the others go on: nothing to report"
        );
        assert_eq!(
            rig.asked_for().len(),
            3,
            "a device that left is not asked for"
        );
        // It comes back
        rig.engine.handle(
            names(&["Speakers", "Earbuds", "Headphones (Poly)"]),
            secs(20.0),
        );
        assert_eq!(rig.asked_for().len(), 4);

        let seconds = rig.engine.finish(secs(21.0)).unwrap();
        assert!((seconds - 21.0).abs() < 0.01);
    }

    #[test]
    fn going_from_every_output_to_one_and_back() {
        let mut rig = every_output("modes");
        let speakers = rig.output_starts("Speakers", 48_000, 0.1);
        let headset = rig.output_starts("Headphones (Poly)", 48_000, 0.1);

        rig.engine.handle(
            Message::Use {
                source: OTHERS,
                preferred: "Headphones (Poly)".into(),
            },
            secs(1.0),
        );
        assert!(rig.closed().contains(&speakers) && rig.closed().contains(&headset));
        let only = rig.output_starts("Headphones (Poly)", 48_000, 1.2);
        rig.play(OTHERS, only, 48_000, 0.3, 1.2, 0.5);
        let view = rig.engine.snapshot(secs(1.7));
        assert_eq!(
            (
                view.sources[OTHERS].open,
                view.sources[OTHERS].device.as_deref()
            ),
            (1, Some("Headphones (Poly)"))
        );
        // The list of the system is of no interest with one device chosen
        rig.engine.handle(
            Message::Outputs {
                names: vec!["Speakers".into(), "Headphones (Poly)".into()],
            },
            secs(2.0),
        );
        assert_eq!(rig.asked_for().len(), 3);

        rig.engine.handle(
            Message::Use {
                source: OTHERS,
                preferred: EVERY_OUTPUT.into(),
            },
            secs(3.0),
        );
        assert!(rig.closed().contains(&only));
        assert_eq!(rig.asked_for()[3..], ["Speakers", "Headphones (Poly)"]);
        rig.output_starts("Speakers", 48_000, 3.2);
        rig.output_starts("Headphones (Poly)", 48_000, 3.2);
        assert_eq!(rig.engine.snapshot(secs(3.3)).sources[OTHERS].open, 2);
    }

    #[test]
    fn an_output_that_left_before_it_opened_is_not_replaced_by_the_default_one() {
        let mut rig = every_output("left");
        let speakers = rig.output_starts("Speakers", 48_000, 0.1);
        // The headset was switched off right after it was listed: asked for
        // by its name, the system opened its default output instead
        let stray = rig.attempt_for("Headphones (Poly)");
        rig.engine.handle(
            Message::Opened {
                source: OTHERS,
                attempt: stray,
                name: "Speakers".into(),
                rate: 48_000,
            },
            secs(0.2),
        );
        assert!(rig.closed().contains(&stray) && !rig.closed().contains(&speakers));
        // What it would have delivered is the same sound a second time
        rig.play(OTHERS, speakers, 48_000, 0.3, 0.2, 1.0);
        rig.play(OTHERS, stray, 48_000, 0.3, 0.2, 1.0);
        let view = rig.engine.snapshot(secs(1.2));
        assert_eq!(
            (
                view.sources[OTHERS].open,
                view.sources[OTHERS].device.as_deref()
            ),
            (1, Some("Speakers"))
        );
        assert!((view.sources[OTHERS].level - 0.3).abs() < 0.01);
        assert!(view.sources[OTHERS].note.is_none());
    }

    #[test]
    fn an_output_that_cannot_be_opened_does_not_stop_the_others() {
        let mut rig = every_output("partial");
        rig.output_starts("Speakers", 48_000, 0.1);
        let attempt = rig.attempt_for("Headphones (Poly)");
        rig.engine.handle(
            Message::Failed {
                source: OTHERS,
                attempt,
                message: "Headphones (Poly): the device is in use".into(),
            },
            secs(0.2),
        );
        let view = rig.engine.snapshot(secs(0.3));
        assert_eq!(view.sources[OTHERS].open, 1);
        assert!(view.sources[OTHERS].note.is_none());
        let again = || Message::Outputs {
            names: vec!["Speakers".into(), "Headphones (Poly)".into()],
        };
        // Not asked again every two seconds, but again after a while
        rig.engine.handle(again(), secs(2.0));
        rig.engine.handle(again(), secs(4.0));
        assert_eq!(rig.asked_for().len(), 2);
        rig.engine.handle(again(), secs(11.0));
        assert_eq!(rig.asked_for().len(), 3);

        // No output at all can be opened: the reason is shown
        let mut rig = every_output("none");
        for name in ["Speakers", "Headphones (Poly)"] {
            let attempt = rig.attempt_for(name);
            rig.engine.handle(
                Message::Failed {
                    source: OTHERS,
                    attempt,
                    message: format!("{name}: access denied"),
                },
                secs(0.2),
            );
        }
        let view = rig.engine.snapshot(secs(0.3));
        assert_eq!(view.sources[OTHERS].open, 0);
        assert_eq!(
            view.sources[OTHERS].note.as_deref(),
            Some("Speakers: access denied")
        );
    }

    #[test]
    fn a_level_test_writes_no_file() {
        let fake = Arc::new(Fake::default());
        let (events, _keep) = mpsc::channel();
        let mut engine = Engine::new(fake, events, Instant::now(), Default::default(), None);
        engine.handle(
            Message::Opened {
                source: ME,
                attempt: 2,
                name: "Microphone".into(),
                rate: 16_000,
            },
            secs(0.0),
        );
        engine.handle(
            Message::Block {
                source: ME,
                attempt: 2,
                samples: vec![0.3; 1_600],
                at: secs(0.1),
            },
            secs(0.1),
        );
        engine.tick(secs(1.0)).unwrap();
        assert!((engine.snapshot(secs(1.0)).sources[ME].level - 0.3).abs() < 1e-6);
        assert!((engine.finish(secs(1.0)).unwrap() - 1.0).abs() < 1e-6);
    }
}
