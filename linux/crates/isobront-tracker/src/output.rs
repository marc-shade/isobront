//! ALSA stereo playback. A cued pass streams digital silence before and after
//! its audio so the VS can lock to the source and stay locked until Stop.
use super::{Bus, HdmiOutput, Kit, Player, Render, Result};
use crate::clock::{Mark, Pace, Round};
use alsa::{
    Direction, ValueOr,
    device_name::HintIter,
    pcm::{Access, Format, HwParams, PCM, State},
};
use midir::{Ignore, MidiInput};
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// What a panic below an output is told as. The display of the Maschine Mikro
/// has two lines of 21 letters for it.
pub const MISTAKE: &str = "A fault in VS Studio stopped the output.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub name: String,
    pub digital: bool,
}

pub fn devices() -> Result<Vec<String>> {
    let names = HintIter::new_str(None, "pcm").map_err(|e| e.to_string())?;
    Ok(names
        .filter(|h| h.direction != Some(Direction::Capture))
        .filter_map(|h| h.name)
        .filter(|n| n != "null")
        .collect())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Opening,
    Ready,
    Lead,
    Playing,
    Holding,
    Finished,
    Failed,
}

#[derive(Debug, Clone)]
pub struct Progress {
    pub stage: Stage,
    /// The output actually selected by the audio thread after a re-cue.
    pub bus: Bus,
    pub elapsed: u64,
    pub rate: u32,
    pub format: String,
    pub peaks: [f32; 2],
    /// The gaps so far, each because the device ran out of sound.
    pub underruns: u8,
    /// What the device gave, in frames.
    pub period: u64,
    pub buffer: u64,
    pub error: Option<String>,
    written: Option<Instant>,
    mark: Option<Mark>,
    delay: Option<Duration>,
    /// How many of the songs that were loaded to play have begun.
    begun: u64,
}

impl Progress {
    /// A write blocked inside ALSA cannot report its own failure until it returns.
    pub fn stalled(&self) -> bool {
        self.written.is_some_and(|last| last.elapsed() > Duration::from_millis(250))
    }
}

struct Sink {
    pcm: PCM,
    format: Format,
    frames: usize,
    rate: u32,
}

/// Also after a panic elsewhere. The worst that one leaves is an old value
/// beside a new one.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn audio<T>(result: alsa::Result<T>) -> Result<T> {
    result.map_err(|e| e.to_string())
}

impl Device {
    pub fn is_digital_name(name: &str) -> bool {
        matches!(name, "iec958" | "spdif")
            || name.split_once(':').is_some_and(|(pcm, args)| {
                matches!(pcm, "iec958" | "spdif" | "hw") && !args.trim().is_empty()
            })
    }

    fn open(&self, rate: u32) -> Result<Sink> {
        self.open_with(rate, 256, 5)
    }

    /// `period`: the frames of a period. `periods`: how many of them the device holds.
    fn open_with(&self, rate: u32, period: i64, periods: i64) -> Result<Sink> {
        if self.name.is_empty() || self.name.contains('\0') {
            return Err("Choose an ALSA PCM.".into());
        }
        if self.digital && !Self::is_digital_name(&self.name) {
            return Err("Select the Mac's iec958, spdif or exact hw: digital output.".into());
        }
        let pcm = audio(PCM::new(&self.name, Direction::Playback, false))?;
        let hw = audio(HwParams::any(&pcm))?;
        audio(hw.set_access(Access::RWInterleaved))?;
        if self.digital {
            audio(hw.set_rate_resample(false))?;
        }
        audio(hw.set_channels(2))?;
        audio(hw.set_rate(rate, ValueOr::Nearest))?;
        let format = [Format::s32(), Format::s24_3(), Format::s24(), Format::s16()]
            .into_iter()
            .find(|&f| hw.test_format(f).is_ok())
            .ok_or("Device has no supported stereo integer PCM format.")?;
        audio(hw.set_format(format))?;
        let frames = audio(hw.set_period_size_near(period, ValueOr::Nearest))?;
        audio(hw.set_buffer_size_near(frames * periods))?;
        audio(pcm.hw_params(&hw))?;
        let actual = audio(pcm.hw_params_current())?;
        if audio(actual.get_rate())? != rate
            || audio(actual.get_channels())? != 2
            || audio(actual.get_format())? != format
            || audio(actual.get_buffer_size())? > i64::from(rate) / 2
        {
            return Err("Device did not accept the requested stereo rate, format or latency.".into());
        }
        drop(actual);
        drop(hw);
        Ok(Sink { pcm, format, frames: frames.clamp(32, 1024) as usize, rate })
    }
}

impl Sink {
    /// Some devices consume a whole period on their first callback. ALSA's
    /// default start threshold can be one frame, even when a single period
    /// is larger than our write block. Queue silence before starting the PCM.
    fn cue_threshold(&self) -> Result<usize> {
        let params = audio(self.pcm.hw_params_current())?;
        let buffer = audio(params.get_buffer_size())?;
        let period = audio(params.get_period_size())?;
        let threshold = (buffer - period).max(period).min(buffer);
        if threshold <= 0 {
            return Err("The audio device has no room for a silent cue.".into());
        }
        let sw = audio(self.pcm.sw_params_current())?;
        audio(sw.set_start_threshold(threshold))?;
        audio(self.pcm.sw_params(&sw))?;
        let applied = audio(self.pcm.sw_params_current())?;
        if audio(applied.get_start_threshold())? != threshold {
            return Err("The audio device did not accept a buffered start. Check the PCM.".into());
        }
        Ok(threshold as usize)
    }

    fn start_cue(&self) -> Result<()> {
        // A plugin can consume the prefill immediately without reaching
        // its automatic start threshold. Never advertise a stopped PCM.
        if self.pcm.state() == State::Prepared {
            audio(self.pcm.start())?;
        }
        if self.pcm.state() != State::Running {
            return Err("The silent cue did not start. Check the audio output.".into());
        }
        Ok(())
    }

    /// The samples in the device's format. Returns how many bytes they are.
    fn pack(&self, samples: &[[f32; 2]], bytes: &mut [u8; 8192]) -> usize {
        let mut offset = 0;
        for &x in samples.iter().flatten() {
            if self.format == Format::s16() {
                let word = (x * 32767.0).round() as i16;
                bytes[offset..offset + 2].copy_from_slice(&word.to_ne_bytes());
                offset += 2;
            } else {
                let value = (x * 8388607.0).round() as i32;
                if self.format == Format::s24_3() {
                    let word = value.to_le_bytes();
                    #[cfg(target_endian = "little")]
                    bytes[offset..offset + 3].copy_from_slice(&word[..3]);
                    #[cfg(target_endian = "big")]
                    bytes[offset..offset + 3].copy_from_slice(&[word[2], word[1], word[0]]);
                    offset += 3;
                } else {
                    let word = if self.format == Format::s32() { value << 8 } else { value };
                    bytes[offset..offset + 4].copy_from_slice(&word.to_ne_bytes());
                    offset += 4;
                }
            }
        }
        offset
    }

    /// The period and the buffer that the device gave, in frames.
    fn sizes(&self) -> Result<(u64, u64)> {
        let params = audio(self.pcm.hw_params_current())?;
        Ok((audio(params.get_period_size())?.max(0) as u64, audio(params.get_buffer_size())?.max(0) as u64))
    }

    /// A block of a stream that stays open. Returns how often the pipe broke.
    fn write_live(&self, samples: &[[f32; 2]]) -> Result<u8> {
        let mut bytes = [0u8; 8192];
        let length = self.pack(samples, &mut bytes);
        let io = self.pcm.io_bytes();
        keep_writing(&bytes[..length], length / samples.len(), |rest| io.writei(rest), || self.pcm.prepare())
    }

    fn write(&self, samples: &[[f32; 2]], mut monitor: Option<&mut u8>) -> Result<()> {
        let hdmi = monitor.is_some();
        let mut bytes = [0u8; 8192];
        let offset = self.pack(samples, &mut bytes);
        let bytes_per_frame = offset / samples.len();
        let io = self.pcm.io_bytes();
        let mut start = 0;
        while start < offset {
            let n = match io.writei(&bytes[start..offset]) {
                Ok(n) => n,
                Err(e) => {
                    // A late preview block can be retried on the same open PCM.
                    // Never retry a take, switch devices, or hide persistent loss.
                    if let Some(count) = monitor.take()
                        && *count < 3
                        && broken(&e)
                    {
                        self.pcm.prepare().map_err(|why| format!("HDMI interrupted. {e}. {why}"))?;
                        *count += 1;
                        continue;
                    }
                    if hdmi {
                        return Err(format!("HDMI stopped. Check the output and try again. {e}"));
                    }
                    return Err(format!("PCM interrupted. Check this pass: {e}"));
                }
            };
            if n == 0 {
                return Err("ALSA accepted no audio.".into());
            }
            start += n * bytes_per_frame;
        }
        Ok(())
    }
    fn lead(&self, at: Instant) -> Result<u64> {
        let queued = audio(self.pcm.delay())?.max(0) as u64;
        let until = at.saturating_duration_since(Instant::now());
        let lead = (until.as_secs_f64() * f64::from(self.rate)).round() as u64;
        if lead <= queued {
            return Err("Late start. Stop and cue this pass again from zero.".into());
        }
        Ok(lead - queued)
    }
}

fn broken(pipe: &alsa::Error) -> bool {
    std::io::Error::from_raw_os_error(pipe.errno()).kind() == std::io::ErrorKind::BrokenPipe
}

enum Cue {
    Play(Instant),
    Hold,
    Reset(Bus),
    Arrange {
        frame: Option<u64>,
        looping: bool,
    },
    /// What plays goes round, or ends with its round.
    Looping(bool),
    /// A strike, or with velocity 0 a release, and when it was.
    Blow {
        lane: u8,
        key: u8,
        velocity: u8,
        at: Instant,
    },
    /// The song begins at its first step, or rests.
    Song(bool),
    /// Other notes for the round that plays.
    Change(Box<Render>),
    /// Another song. True: it plays at once.
    Load(Box<Render>, bool),
}

/// Earliest time the last frame submitted to ALSA could reach the recorder.
/// The first frame follows the buffer already queued at the MIDI Start edge.
struct PassClock {
    first: Instant,
    frames: u64,
}

impl PassClock {
    fn written(&mut self, count: usize, rate: u32, now: Instant) -> Result<()> {
        self.frames += count as u64;
        let elapsed = Duration::from_secs_f64(self.frames as f64 / f64::from(rate));
        let late = now.saturating_duration_since(self.first + elapsed);
        // Allow 25 ms of scheduling jitter plus 100 ppm for separate clocks.
        // Once this bound is exceeded, playing the rest faster can't repair the take.
        if late > Duration::from_millis(25) + elapsed / 10_000 {
            return Err(format!(
                "Audio fell behind by {} ms. Verify Stop on the VS and check the take.",
                late.as_millis()
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Play,
    Hdmi,
    Cue,
    /// It stays open for the pads, on an ALSA device or a display.
    Live,
}

pub struct Playback {
    mode: Mode,
    stop: Arc<AtomicBool>,
    cue: mpsc::Sender<Cue>,
    cued: AtomicBool,
    progress: Arc<Mutex<Progress>>,
    /// The round of the song that the stream has.
    round: Mutex<Round>,
    /// How many songs were loaded to play.
    loaded: AtomicU64,
    worker: Option<JoinHandle<()>>,
}
impl Playback {
    pub fn start(device: Device, render: Render, bus: Bus, wait_for_start: bool) -> Result<Self> {
        let mode = if wait_for_start { Mode::Cue } else { Mode::Play };
        Self::launch(move || Ok(device), render, bus, mode)
    }

    /// A display has no corresponding input on the recorder. Only local
    /// playback can use this path, even for an isolated stereo pair.
    pub fn preview_hdmi(display: HdmiOutput, render: Render, bus: Bus) -> Result<Self> {
        Self::launch(move || display.device(), render, bus, Mode::Hdmi)
    }

    /// An output that stays open for the pads. It rests until the song is
    /// started, and never ends by itself.
    pub fn live(device: Device, render: Render, bus: Bus) -> Result<Self> {
        Self::launch(move || Ok(device), render, bus, Mode::Live)
    }

    /// The same on a display.
    pub fn live_hdmi(display: HdmiOutput, render: Render, bus: Bus) -> Result<Self> {
        Self::launch(move || display.live_device(), render, bus, Mode::Live)
    }

    /// What plays strikes on this stream. A recording pass has none.
    pub fn handle(&self) -> Option<Live> {
        (self.mode != Mode::Cue).then(|| Live {
            cue: self.cue.clone(),
            stop: self.stop.clone(),
            progress: self.progress.clone(),
            live: self.mode == Mode::Live,
        })
    }

    /// Other notes for the round that plays.
    pub fn take_over(&self, render: Render) -> Result<()> {
        if self.mode == Mode::Cue {
            return Err("A recording pass keeps its song.".into());
        }
        if render.round() != *lock(&self.round) {
            return Err("The song has another tempo or length now.".into());
        }
        self.cue.send(Cue::Change(Box::new(render))).map_err(|e| e.to_string())
    }

    /// Another song on a stream that stays open. `play`: it begins at once.
    pub fn load(&self, render: Render, play: bool) -> Result<()> {
        if self.mode != Mode::Live {
            return Err("Only an output that stays open takes another song.".into());
        }
        if render.rate() != self.progress().rate {
            return Err("The output is open at another rate.".into());
        }
        let mut round = lock(&self.round);
        let other = render.round();
        self.cue.send(Cue::Load(Box::new(render), play)).map_err(|e| e.to_string())?;
        *round = other;
        self.loaded.fetch_add(u64::from(play), Ordering::AcqRel);
        Ok(())
    }

    fn launch(
        device: impl FnOnce() -> Result<Device> + Send + 'static,
        render: Render,
        bus: Bus,
        mode: Mode,
    ) -> Result<Self> {
        if !bus.valid() || (mode == Mode::Cue && matches!(bus, Bus::Solo(_))) {
            return Err("Choose a mix or two individual lanes.".into());
        }
        // A stream that stays open plays strikes, also on a song without a note.
        if mode != Mode::Live && !render.sounds(bus) {
            return Err("No notes on this output in the chosen bars.".into());
        }
        let stop = Arc::new(AtomicBool::new(false));
        let progress = Arc::new(Mutex::new(Progress {
            stage: Stage::Opening,
            bus,
            elapsed: render.elapsed(),
            rate: render.rate(),
            format: String::new(),
            peaks: [0.0; 2],
            underruns: 0,
            period: 0,
            buffer: 0,
            error: None,
            written: None,
            mark: None,
            delay: None,
            begun: 0,
        }));
        let round = Mutex::new(render.round());
        let (cue, receive) = mpsc::channel();
        let (quit, report) = (stop.clone(), progress.clone());
        let worker = thread::Builder::new()
            .name("tracker-output".into())
            .spawn(move || {
                let pass = || device().and_then(|pcm| play(pcm, render, bus, mode, receive, &quit, &report));
                let outcome = catch_unwind(AssertUnwindSafe(pass)).unwrap_or_else(|_| Err(MISTAKE.into()));
                let mut last = lock(&report);
                last.error = outcome.err();
                last.mark = None;
                last.delay = None;
                last.stage = if last.error.is_some() { Stage::Failed } else { Stage::Finished };
            })
            .map_err(|e| e.to_string())?;
        let (cued, loaded) = (AtomicBool::new(false), AtomicU64::new(0));
        Ok(Self { mode, stop, cue, cued, progress, round, loaded, worker: Some(worker) })
    }
    pub fn progress(&self) -> Progress {
        lock(&self.progress).clone()
    }
    /// The song plays on a stream that stays open, or it was loaded to play
    /// and has not begun yet.
    pub fn plays(&self) -> bool {
        let progress = lock(&self.progress);
        match progress.stage {
            Stage::Playing => true,
            Stage::Opening | Stage::Holding => progress.begun != self.loaded.load(Ordering::Acquire),
            _ => false,
        }
    }
    pub fn trigger(&self, at: Instant) -> Result<()> {
        let progress = self.progress();
        if progress.stalled() {
            return Err("Audio output stalled. Release it and cue again.".into());
        }
        if progress.stage != Stage::Ready || self.cued.swap(true, Ordering::AcqRel) {
            return Err("The Tracker output is not ready.".into());
        }
        self.cue.send(Cue::Play(at)).map_err(|e| e.to_string())
    }
    /// Keep the PCM open across successive takes, including a retake of the
    /// same source. The worker resets all voices before reporting Ready.
    pub fn recue(&self, bus: Bus) -> Result<()> {
        if self.mode != Mode::Cue || !bus.valid() || matches!(bus, Bus::Solo(_)) {
            return Err("Choose a mix or two individual lanes on a cued output.".into());
        }
        if self.progress().stage != Stage::Holding {
            return Err("Wait for the previous pass to end.".into());
        }
        self.cued.store(false, Ordering::Release);
        self.cue.send(Cue::Reset(bus)).map_err(|e| e.to_string())
    }
    /// Mute a stopped pass without dropping the digital carrier.
    pub fn hold(&self) -> Result<()> {
        self.cued.store(true, Ordering::Release);
        self.cue.send(Cue::Hold).map_err(|e| e.to_string())
    }
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
    }
    pub fn stop_requested(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }
    /// Change a live song preview without closing and reopening its PCM.
    /// A cued mix follows the VS MIDI clock and cannot be moved from Arrange.
    pub fn arrange(&self, frame: Option<u64>, looping: bool) -> Result<()> {
        let progress = self.progress();
        if self.mode == Mode::Cue
            || progress.bus != Bus::Mix
            || !matches!(progress.stage, Stage::Opening | Stage::Playing)
        {
            return Err("Start a song preview first.".into());
        }
        self.cue.send(Cue::Arrange { frame, looping }).map_err(|e| e.to_string())
    }
    /// What plays goes round from now on, or ends with its round. On a stream
    /// that stays open this counts for the song that rests there too.
    pub fn set_looping(&self, on: bool) -> Result<()> {
        if self.mode == Mode::Cue {
            return Err("A recording pass plays its song once.".into());
        }
        self.cue.send(Cue::Looping(on)).map_err(|e| e.to_string())
    }
    pub fn finish(mut self) -> Result<()> {
        if let Some(worker) = self.worker.take() {
            worker.join().map_err(|_| "Audio thread stopped unexpectedly.".to_string())?;
        }
        match self.progress().error {
            Some(why) => Err(why),
            None => Ok(()),
        }
    }
}
/// Plays strikes and the song on a stream, from any thread. Nothing here waits.
#[derive(Clone)]
pub struct Live {
    cue: mpsc::Sender<Cue>,
    stop: Arc<AtomicBool>,
    progress: Arc<Mutex<Progress>>,
    /// It stays open, so the song can be started and stopped on it.
    live: bool,
}

impl Live {
    /// A strike on this lane and key. Velocity 0 lets the note go. False if
    /// the stream did not take it.
    pub fn play(&self, lane: u8, key: u8, velocity: u8) -> bool {
        // A release is always sent, so that no note hangs.
        (velocity == 0 || self.up())
            && self.cue.send(Cue::Blow { lane, key, velocity, at: Instant::now() }).is_ok()
    }

    /// The stream writes, and nobody asked it to stop.
    fn up(&self) -> bool {
        let progress = lock(&self.progress);
        matches!(progress.stage, Stage::Playing | Stage::Holding)
            && !progress.stalled()
            && !self.stop.load(Ordering::Acquire)
    }

    /// The output is up: a strike sounds.
    pub fn open(&self) -> bool {
        self.up()
    }

    /// A preview that nobody has ended yet, also one that still opens or that
    /// stalls. A stream that stays open is none.
    pub fn preview(&self) -> bool {
        let over = matches!(lock(&self.progress).stage, Stage::Finished | Stage::Failed);
        !self.live && !over && !self.stop.load(Ordering::Acquire)
    }

    /// Ends a preview. False if none is there, and for a stream that stays open.
    pub fn end(&self) -> bool {
        let ends = self.preview();
        if ends {
            self.stop.store(true, Ordering::Release);
        }
        ends
    }

    /// The song from its first step, or its end.
    pub fn song(&self, play: bool) -> bool {
        self.live && (!play || self.up()) && self.cue.send(Cue::Song(play)).is_ok()
    }

    /// The tick of the song that was heard at this time.
    pub fn heard(&self, at: Instant) -> Option<u32> {
        lock(&self.progress).mark?.heard(at)
    }

    /// The first tick and the end of what plays.
    pub fn span(&self) -> Option<(u32, u32)> {
        let mark = lock(&self.progress).mark?;
        Some((mark.round.begin, mark.round.end))
    }

    /// What plays ends with its round.
    pub fn once(&self) -> bool {
        lock(&self.progress).mark.is_some_and(|mark| !mark.looping)
    }

    /// How long a frame waits in the device.
    pub fn delay(&self) -> Option<Duration> {
        lock(&self.progress).delay
    }
}

/// Writes a whole block and goes on after a broken pipe. `write` takes bytes
/// and says how many frames it took. Returns how often the pipe broke.
fn keep_writing(
    block: &[u8],
    frame: usize,
    mut write: impl FnMut(&[u8]) -> alsa::Result<usize>,
    mut recover: impl FnMut() -> alsa::Result<()>,
) -> Result<u8> {
    let stopped = |why: alsa::Error| format!("The output stopped. Check it and open it again. {why}");
    // `row`: how often it broke since it last took something.
    let (mut start, mut broke, mut row) = (0, 0u8, 0);
    while start < block.len() {
        match write(&block[start..]) {
            Ok(0) => return Err("ALSA accepted no audio.".into()),
            Ok(frames) => {
                start += frames * frame;
                row = 0;
            }
            Err(pipe) if broken(&pipe) && row < MENDS => {
                recover().map_err(stopped)?;
                broke = broke.saturating_add(1);
                row += 1;
            }
            Err(why) => return Err(stopped(why)),
        }
    }
    Ok(broke)
}

/// The output goes on after each gap. A pass never does, because its take is
/// spoiled. What is heard once has the few gaps of [`Sink::write`]. What goes
/// round plays for hours, and there they would add up to its end.
fn mends(mode: Mode, looping: bool) -> bool {
    mode == Mode::Live || mode != Mode::Cue && looping
}

/// A device that breaks this often in a row without taking a frame is gone.
const MENDS: u8 = 8;

impl Drop for Playback {
    fn drop(&mut self) {
        self.stop();
    }
}

fn play(
    device: Device,
    mut render: Render,
    mut bus: Bus,
    mode: Mode,
    trigger: Receiver<Cue>,
    stop: &AtomicBool,
    progress: &Mutex<Progress>,
) -> Result<()> {
    if stop.load(Ordering::Acquire) {
        return Ok(());
    }
    let (wait, live) = (mode == Mode::Cue, mode == Mode::Live);
    // A strike must not wait long in the device.
    let sink = if live { device.open_with(render.rate(), 128, 3)? } else { device.open(render.rate())? };
    let mut underruns: u8 = 0;
    // Those in what is heard once. It has only a few of them.
    let mut few: u8 = 0;
    let mut priming = if wait { sink.cue_threshold()? } else { 0 };
    let mut stage = match mode {
        Mode::Cue => Stage::Opening,
        Mode::Live => Stage::Holding,
        Mode::Play | Mode::Hdmi => Stage::Playing,
    };
    let mut pace = Pace::new(Instant::now());
    // The frames of the song since it began at its place.
    let mut since = 0;
    let mut begun = 0;
    let mut block = vec![[0.0; 2]; sink.frames];
    let mut remaining = 0;
    let mut clock = None;
    {
        let (period, buffer) = sink.sizes()?;
        let mut p = lock(progress);
        p.format = sink.format.to_string();
        (p.period, p.buffer) = (period, buffer);
    }
    while !stop.load(Ordering::Acquire) {
        if live {
            // A strike that comes during the wait goes into this block.
            thread::sleep(pace.wait(Instant::now()));
        }
        while let Ok(cue) = trigger.try_recv() {
            match cue {
                Cue::Play(at) => {
                    remaining = sink.lead(at)?;
                    let lead = Duration::from_secs_f64(remaining as f64 / f64::from(sink.rate));
                    clock = Some(PassClock { first: at - lead, frames: 0 });
                    stage = Stage::Lead;
                }
                Cue::Hold => {
                    clock = None;
                    stage = Stage::Holding;
                }
                Cue::Reset(output) => {
                    render.rewind();
                    clock = None;
                    bus = output;
                    stage = Stage::Ready;
                }
                Cue::Arrange { frame, looping } => {
                    if wait || bus != Bus::Mix {
                        return Err("Only a local mix can follow Arrange.".into());
                    }
                    if let Some(at) = frame {
                        render.locate(at)?;
                        since = 0;
                    }
                    render.set_looping(looping);
                }
                Cue::Looping(on) => render.set_looping(on),
                Cue::Blow { lane, key, velocity, at } => {
                    render.blow(lane, key, velocity, at.elapsed());
                }
                Cue::Song(true) => {
                    render.restart();
                    since = 0;
                    stage = Stage::Playing;
                }
                Cue::Song(false) => {
                    render.rest();
                    stage = Stage::Holding;
                }
                Cue::Change(other) => render.take_over(*other)?,
                Cue::Load(other, play) => {
                    render = *other;
                    since = 0;
                    begun += u64::from(play);
                    stage = if play { Stage::Playing } else { Stage::Holding };
                }
            }
        }
        let start = Instant::now();
        let mut n = 0;
        let mut peak = [0.0_f32; 2];
        for frame in &mut block {
            if stage == Stage::Lead && remaining == 0 {
                stage = Stage::Playing;
            }
            *frame = match stage {
                Stage::Playing => match render.next_parts() {
                    Some(x) => {
                        since += 1;
                        bus.stereo(x)
                    }
                    None if wait => {
                        stage = Stage::Holding;
                        [0.0; 2]
                    }
                    // The song ended. The stream stays open for the pads.
                    None if live => {
                        stage = Stage::Holding;
                        bus.stereo(render.rest_parts())
                    }
                    None => {
                        stage = Stage::Finished;
                        break;
                    }
                },
                Stage::Lead => {
                    remaining -= 1;
                    [0.0; 2]
                }
                _ if live => bus.stereo(render.rest_parts()),
                _ => [0.0; 2],
            };
            for ch in 0..2 {
                peak[ch] = peak[ch].max(frame[ch].abs());
            }
            n += 1;
        }
        if n > 0 && mends(mode, render.looping()) {
            underruns = underruns.saturating_add(sink.write_live(&block[..n])?);
        } else if n > 0 {
            let before = few;
            sink.write(&block[..n], (mode == Mode::Hdmi).then_some(&mut few))?;
            underruns = underruns.saturating_add(few - before);
        }
        let written = Instant::now();
        // What the device still holds. One that cannot say holds nothing.
        let waits = if wait { 0 } else { sink.pcm.delay().map_or(0, |frames| frames.max(0) as u64) };
        render.strike(written, waits);
        if live {
            pace.wrote(Duration::from_secs_f64(n as f64 / f64::from(sink.rate)), waits, written);
        }
        if stage == Stage::Opening {
            priming = priming.saturating_sub(n);
            if priming == 0 {
                sink.start_cue()?;
                stage = Stage::Ready;
            }
        }
        if let Some(pass) = &mut clock {
            pass.written(n, sink.rate, written)?;
            if stage == Stage::Holding {
                clock = None;
            }
        }
        if stage == Stage::Finished {
            return audio(sink.pcm.drain());
        }
        {
            let mut p = lock(progress);
            p.written = Some(written);
            p.stage = stage;
            p.bus = bus;
            p.elapsed = render.elapsed();
            p.underruns = underruns;
            p.begun = begun;
            p.mark = (!wait && stage == Stage::Playing).then(|| Mark {
                round: render.round(),
                looping: render.looping(),
                again: since > render.elapsed(),
                at: written,
                frame: render.elapsed(),
                waits,
                since,
            });
            p.delay = (!wait).then(|| Duration::from_secs_f64(waits as f64 / f64::from(sink.rate)));
            let decay = (-10.0 * n as f32 / sink.rate as f32).exp();
            for (old, current) in p.peaks.iter_mut().zip(peak) {
                *old = (*old * decay).max(current);
            }
        }
        // Non-hardware PCM plugins can accept data at unlimited speed.
        if wait && matches!(stage, Stage::Ready | Stage::Holding) {
            let minimum = Duration::from_secs_f64(n as f64 / f64::from(render.rate()) * 0.5);
            if start.elapsed() < minimum {
                thread::sleep(minimum.saturating_sub(start.elapsed()));
            }
        }
    }
    audio(sink.pcm.drop())
}

/// Use the Atari's own sequencer over a dedicated MIDI cable. This opens an
/// input only, never an output to the VS. Stop releases every held note.
pub fn listen(port: &str, device: Device, kit: Kit, rate: u32, bus: Bus) -> Result<()> {
    if !bus.valid() {
        return Err("Invalid print bus.".into());
    }
    let mut input = MidiInput::new("VS Studio sampler").map_err(|e| e.to_string())?;
    input.ignore(Ignore::None);
    let found: Vec<_> =
        input.ports().into_iter().filter(|p| input.port_name(p).is_ok_and(|s| s == port)).collect();
    let [source] = found.as_slice() else {
        return Err("Choose one exact MIDI input name (isobront-tracker ports).".into());
    };
    let mut player = Player::new(kit, rate)?;
    let sink = device.open(rate)?;
    let (tx, rx) = mpsc::sync_channel(1024);
    let overflow = Arc::new(AtomicBool::new(false));
    let failure = overflow.clone();
    let _input = input
        .connect(
            source,
            "Atari tracker",
            move |_, bytes, _| {
                let msg = match bytes {
                    [0xfc] | [0xff] => [0xfc, 0, 0],
                    [s, a, b] if matches!(*s & 0xf0, 0x80 | 0x90 | 0xb0) => [*s, *a, *b],
                    _ => return,
                };
                if tx.try_send(msg).is_err() {
                    failure.store(true, Ordering::Release);
                }
            },
            (),
        )
        .map_err(|e| e.to_string())?;
    let mut block = vec![[0.0; 2]; sink.frames];
    println!("MIDI input {port} to {}, {rate} Hz, {}. Ctrl+C to close.", device.name, sink.format);
    loop {
        if overflow.load(Ordering::Acquire) {
            return Err("MIDI input overflow. Playback stopped.".into());
        }
        while let Ok([s, a, b]) = rx.try_recv() {
            if s == 0xfc {
                for ch in 0..8 {
                    player.midi(0xb0 + ch, 123, 0);
                }
            } else {
                player.midi(s, a, b);
            }
        }
        for f in &mut block {
            *f = bus.stereo(player.parts());
        }
        sink.write(&block, None)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use isobront_engine::Song;
    use std::panic::resume_unwind;

    const EPIPE: i32 = 32;
    const EIO: i32 = 5;

    /// A device that takes at most `most` frames of 8 bytes at a time and
    /// fails at these calls with these errors. The crate keeps them positive.
    fn written(most: usize, fails: &[(usize, i32)], mends: bool) -> (Result<u8>, Vec<u8>, usize) {
        let block: Vec<u8> = (0..=255).collect();
        let (mut taken, mut calls, mut mended) = (Vec::new(), 0, 0);
        let outcome = keep_writing(
            &block,
            8,
            |bytes| {
                calls += 1;
                if let Some(&(_, errno)) = fails.iter().find(|(call, _)| *call == calls) {
                    return Err(alsa::Error::new("snd_pcm_writei", errno));
                }
                let frames = (bytes.len() / 8).min(most);
                taken.extend(&bytes[..frames * 8]);
                Ok(frames)
            },
            || {
                mended += 1;
                if mends { Ok(()) } else { Err(alsa::Error::new("snd_pcm_prepare", EIO)) }
            },
        );
        (outcome, taken, mended)
    }

    #[test]
    fn a_block_is_written_whole_and_goes_on_after_a_broken_pipe() {
        let block: Vec<u8> = (0..=255).collect();
        // The device takes all of it at once, or in pieces.
        assert_eq!(written(64, &[], true), (Ok(0), block.clone(), 0));
        assert_eq!(written(5, &[], true), (Ok(0), block.clone(), 0));
        // The pipe breaks at the first call, in the middle, and twice in a row.
        // Each time the device is made ready, and the rest follows: nothing
        // twice, nothing left out.
        assert_eq!(written(5, &[(1, EPIPE)], true), (Ok(1), block.clone(), 1));
        assert_eq!(written(5, &[(3, EPIPE), (4, EPIPE), (6, EPIPE)], true), (Ok(3), block.clone(), 3));
        // It breaks before each piece: that is often, but never twice in a row.
        let each: Vec<_> = (0..12).map(|piece| (2 * piece + 1, EPIPE)).collect();
        assert_eq!(written(3, &each, true), (Ok(11), block, 11));
    }

    #[test]
    fn what_goes_round_goes_on_after_each_gap_and_a_pass_never_does() {
        for (mode, once, round) in [
            (Mode::Play, false, true),
            (Mode::Hdmi, false, true),
            (Mode::Live, true, true),
            (Mode::Cue, false, false),
        ] {
            assert_eq!((mends(mode, false), mends(mode, true)), (once, round));
        }
    }

    /// A handle on a stream in this state, what the stream is sent, and its stop.
    fn handle(stage: Stage, written: Option<Instant>, live: bool) -> (Live, Receiver<Cue>, Arc<AtomicBool>) {
        let progress = Progress {
            stage,
            bus: Bus::Mix,
            elapsed: 0,
            rate: 44100,
            format: String::new(),
            peaks: [0.0; 2],
            underruns: 0,
            period: 0,
            buffer: 0,
            error: None,
            written,
            mark: None,
            delay: None,
            begun: 0,
        };
        let (cue, sent) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        (Live { cue, stop: stop.clone(), progress: Arc::new(Mutex::new(progress)), live }, sent, stop)
    }

    /// What was sent: a strike with its lane, key and velocity, or the song.
    fn sent(cues: &Receiver<Cue>) -> Vec<(u8, u8, u8)> {
        let told = |cue| match cue {
            Cue::Blow { lane, key, velocity, at } => {
                assert!(at.elapsed() < Duration::from_secs(1));
                (lane, key, velocity)
            }
            Cue::Song(play) => (255, 255, u8::from(play)),
            _ => panic!("another cue"),
        };
        cues.try_iter().map(told).collect()
    }

    /// A strike, the start of the song, a release and the end of the song.
    /// Returns which of them the stream was sent.
    fn tried(live: &Live, cues: &Receiver<Cue>) -> Vec<(u8, u8, u8)> {
        let taken = [live.play(3, 61, 90), live.song(true), live.play(3, 61, 0), live.song(false)];
        let all = [(3, 61, 90), (255, 255, 1), (3, 61, 0), (255, 255, 0)];
        let due: Vec<_> =
            all.into_iter().zip(taken).filter_map(|(cue, taken)| taken.then_some(cue)).collect();
        assert_eq!(sent(cues), due);
        due
    }

    #[test]
    fn a_strike_goes_only_to_a_stream_that_is_up_and_a_release_always() {
        let now = Some(Instant::now());
        let (strike, start, release, end) = ((3, 61, 90), (255, 255, 1), (3, 61, 0), (255, 255, 0));
        for stage in [Stage::Opening, Stage::Ready, Stage::Lead, Stage::Finished, Stage::Failed] {
            let (live, cues, _) = handle(stage, now, true);
            assert_eq!(tried(&live, &cues), [release, end], "{stage:?}");
        }
        for stage in [Stage::Playing, Stage::Holding] {
            let (live, cues, _) = handle(stage, now, true);
            assert_eq!(tried(&live, &cues), [strike, start, release, end], "{stage:?}");
            // The stream wrote nothing for too long.
            let late = Instant::now().checked_sub(Duration::from_millis(300));
            assert!(late.is_some());
            let (live, cues, _) = handle(stage, late, true);
            assert_eq!(tried(&live, &cues), [release, end], "{stage:?}");
            // It was asked to stop.
            let (live, cues, stop) = handle(stage, now, true);
            stop.store(true, Ordering::Release);
            assert_eq!(tried(&live, &cues), [release, end], "{stage:?}");
        }
        // A preview plays strikes. The song is not started or stopped on it.
        let (live, cues, _) = handle(Stage::Playing, now, false);
        assert_eq!(tried(&live, &cues), [strike, release]);
        // The stream is gone.
        let (live, cues, _) = handle(Stage::Holding, now, true);
        drop(cues);
        assert_eq!(
            [live.play(3, 61, 90), live.song(true), live.play(3, 61, 0), live.song(false)],
            [false; 4]
        );
    }

    /// It can still open, or its device takes nothing for a moment. Then it
    /// would sound later. So it can be ended there too, once.
    #[test]
    fn a_preview_can_be_ended_as_long_as_it_can_sound() {
        let now = Some(Instant::now());
        let late = Instant::now().checked_sub(Duration::from_millis(300));
        assert!(late.is_some());
        let stages = [(Stage::Opening, None), (Stage::Playing, now), (Stage::Playing, late)];
        for (stage, written) in stages {
            let (live, _cues, stop) = handle(stage, written, false);
            assert!(live.preview(), "{stage:?}");
            assert!(live.end() && stop.load(Ordering::Acquire), "{stage:?}");
            assert!(!live.preview() && !live.end(), "{stage:?}");
            // One that stays open for the pads is not ended so.
            let (live, _cues, stop) = handle(stage, written, true);
            assert!(!live.preview() && !live.end() && !stop.load(Ordering::Acquire), "{stage:?}");
        }
        for stage in [Stage::Finished, Stage::Failed] {
            let (live, _cues, stop) = handle(stage, now, false);
            assert!(!live.preview() && !live.end() && !stop.load(Ordering::Acquire), "{stage:?}");
        }
    }

    #[test]
    fn a_device_that_is_gone_ends_the_writing() {
        // Another error than a broken pipe is not mended.
        let (outcome, taken, mended) = written(5, &[(3, EIO)], true);
        assert!(outcome.unwrap_err().starts_with("The output stopped."));
        assert_eq!((taken.len(), mended), (80, 0));
        // The device cannot be made ready again.
        let (outcome, taken, mended) = written(5, &[(2, EPIPE)], false);
        assert!(outcome.unwrap_err().starts_with("The output stopped."));
        assert_eq!((taken.len(), mended), (40, 1));
        // It takes nothing.
        let (outcome, _, mended) = written(0, &[], true);
        assert_eq!((outcome, mended), (Err("ALSA accepted no audio.".into()), 0));
        // The pipe breaks at every call: this ends, and nothing was taken.
        let always: Vec<_> = (1..=1000).map(|call| (call, EPIPE)).collect();
        let (outcome, taken, mended) = written(5, &always, true);
        assert!(outcome.unwrap_err().starts_with("The output stopped."));
        assert_eq!((taken.len(), mended), (0, 8));
    }

    fn until(what: &str, check: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !check() {
            assert!(Instant::now() < end, "no {what}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn song() -> Render {
        Render::live(&Song::default(), Kit::default(), 44100, None).unwrap()
    }

    /// Here without a report of it.
    #[test]
    fn a_panic_on_the_audio_thread_ends_the_output_and_says_so() {
        let panics = || resume_unwind(Box::new("elsewhere"));
        let player = Playback::launch(panics, song(), Bus::Mix, Mode::Live).unwrap();
        until("end", || player.progress().stage == Stage::Failed);
        assert_eq!(player.progress().error.as_deref(), Some(MISTAKE));
        assert!(!player.plays() && !player.handle().unwrap().open());
        assert_eq!(player.finish(), Err(MISTAKE.into()));
    }

    /// A panic elsewhere left the locks of an output behind. It opens, plays
    /// and ends all the same.
    #[test]
    fn a_lock_that_a_panic_left_behind_is_still_good() {
        fn poison<T>(mutex: &Mutex<T>) {
            let panics = || {
                let _held = mutex.lock();
                resume_unwind(Box::new("elsewhere"))
            };
            let Err(_) = catch_unwind(AssertUnwindSafe(panics));
            assert!(mutex.is_poisoned());
        }
        let (go, ready) = mpsc::channel();
        let device = move || {
            ready.recv().unwrap();
            Ok(Device { name: "null".into(), digital: false })
        };
        let player = Playback::launch(device, song(), Bus::Mix, Mode::Live).unwrap();
        poison(&player.progress);
        poison(&player.round);
        go.send(()).unwrap();
        let live = player.handle().unwrap();
        until("output", || live.open());
        assert!(live.play(0, 60, 90) && live.song(true));
        until("song", || player.plays() && live.span().is_some());
        until("place in the song", || live.heard(Instant::now()).is_some());
        assert!(live.delay().is_some());
        player.take_over(song()).unwrap();
        player.load(song(), false).unwrap();
        until("rest", || !player.plays());
        player.stop();
        until("end", || player.progress().stage == Stage::Finished);
        assert_eq!(player.finish(), Ok(()));
    }

    #[test]
    fn cue_buffers_whole_periods_even_when_writes_are_smaller() {
        // Same ALSA negotiation as a 2048-frame PipeWire period, with no
        // physical output. The app's largest write is only 1024 frames.
        let pcm = PCM::new("null", Direction::Playback, false).unwrap();
        let hw = HwParams::any(&pcm).unwrap();
        hw.set_access(Access::RWInterleaved).unwrap();
        hw.set_channels(2).unwrap();
        hw.set_format(Format::s32()).unwrap();
        hw.set_rate(44100, ValueOr::Nearest).unwrap();
        hw.set_period_size(2048, ValueOr::Nearest).unwrap();
        hw.set_buffer_size(10240).unwrap();
        pcm.hw_params(&hw).unwrap();
        drop(hw);
        let sink = Sink { pcm, format: Format::s32(), frames: 1024, rate: 44100 };
        assert_eq!(sink.cue_threshold().unwrap(), 8192);
        let applied = sink.pcm.sw_params_current().unwrap();
        assert_eq!(applied.get_start_threshold().unwrap(), 8192);
        let silence = [[0.0; 2]; 1024];
        for _ in 0..7 {
            sink.write(&silence, None).unwrap();
            assert_eq!(sink.pcm.state(), State::Prepared);
        }
        sink.write(&silence, None).unwrap();
        sink.start_cue().unwrap();
        assert_eq!(sink.pcm.state(), State::Running);
    }
}
