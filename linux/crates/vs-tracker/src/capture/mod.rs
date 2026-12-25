//! Records channels of an ALSA input into one 24-bit WAV file each.
//!
//! One thread fetches the sound and does nothing else, another writes it, and
//! ten seconds fit between them. Every block of sound carries the number of its
//! first frame. Lost sound is a jump in these numbers, whoever lost it, and
//! silence of the same length takes its place. So a take keeps its time, and
//! no hole in it stays untold.
mod clock;
mod input;
mod take;
mod wave;

#[cfg(test)]
mod testing;

pub use input::{Input, inputs};
pub use take::{Cause, Channel, Found, Gap, Take, takes, time};

use crate::Result;
use clock::InputClock;
use input::{Alsa, Heard, Source};
use std::{
    collections::VecDeque,
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, SyncSender, TrySendError, sync_channel},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime},
};
use wave::{Disk, Origin, RealDisk, Wave};

/// A take ends when the disk has only this much left. A full disk would harm
/// other programs, and the header of a file might not fit any more.
const RESERVE: u64 = 1_000_000_000;
/// The disk must hold this much more sound before anything starts.
const ROOM: Duration = Duration::from_secs(600);
/// So much sound can wait for the disk.
const QUEUE: Duration = Duration::from_secs(10);
/// So much is kept before the beginning of a take. The word that the recorder
/// has started comes later than its first sound.
const KEPT: u64 = 2;
/// An input that starts again so often without a sound is broken.
const RESTARTS: u32 = 10;

#[derive(Clone, Debug)]
pub struct Setup {
    /// A name from [`inputs`], or any other ALSA input.
    pub input: String,
    pub rate: u32,
    /// Numbers of channels, from 1, and their names, which may be empty.
    pub channels: Vec<(u16, String)>,
    /// The folder of all recordings.
    pub folder: PathBuf,
    pub song: String,
    /// The take ends by itself after this time.
    pub length: Option<Duration>,
}

/// Where a take begins.
#[derive(Clone, Copy, Debug)]
pub struct Begin {
    pub at: Instant,
    /// And this much before it.
    pub before: Duration,
    /// The place in the song at the moment `at`, in frames.
    pub place: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// The input runs, and nothing is written yet.
    Ready,
    Taking,
    Finished,
}

#[derive(Clone, Debug)]
pub struct Progress {
    pub stage: Stage,
    /// Frames that the input has given, before the take too.
    pub heard: u64,
    /// The length of the take so far.
    pub frames: u64,
    /// The level of each chosen channel, where 1 is the most there can be.
    pub peaks: Vec<f32>,
    pub gaps: usize,
    pub measured_rate: Option<f64>,
}

struct Shared {
    begin: Option<Begin>,
    progress: Progress,
}

struct Block {
    first: u64,
    at: Instant,
    sound: Vec<i32>,
    /// Who lost the sound before this block, when some was lost.
    lost: Option<Cause>,
}

enum Message {
    Block(Block),
    /// The first frame that will not come, and what ended the input.
    End {
        next: u64,
        lost: Option<Cause>,
        why: Option<String>,
    },
}

/// Numbers that tests make smaller.
struct Limits {
    /// Blocks between the two threads.
    queue: usize,
    /// Frames in a file.
    longest: u64,
}

pub type Recorded = Option<(PathBuf, Take)>;

/// A running input, with a take once it has begun.
pub struct Capture {
    stop: Arc<AtomicBool>,
    shared: Arc<Mutex<Shared>>,
    writer: Option<JoinHandle<Result<Recorded>>>,
}

impl Capture {
    /// Opens the input. The take waits for [`begin`](Self::begin).
    pub fn start(setup: Setup) -> Result<Self> {
        let highest = check(&setup)?;
        let source = Alsa::open(&setup.input, setup.rate, highest)?;
        let blocks = QUEUE.as_secs() as usize * setup.rate as usize / source.frames();
        let limits = Limits { queue: blocks.max(8), longest: wave::LONGEST };
        Self::run(setup, Box::new(source), Box::new(RealDisk), limits)
    }

    fn run(setup: Setup, mut source: Box<dyn Source>, disk: Box<dyn Disk>, limits: Limits) -> Result<Self> {
        check(&setup)?;
        fs::create_dir_all(&setup.folder).map_err(|e| told(&setup.folder, &e))?;
        let free = disk.free(&setup.folder).map_err(|e| told(&setup.folder, &e))?;
        let needed = RESERVE + ROOM.as_secs() * u64::from(setup.rate) * 3 * setup.channels.len() as u64;
        if free < needed {
            let gb = |bytes: u64| bytes as f64 / 1e9;
            return Err(format!(
                "There is not enough room in {}: {:.1} GB are free, and 10 minutes need {:.1} GB.",
                setup.folder.display(),
                gb(free),
                gb(needed)
            ));
        }
        let stop = Arc::new(AtomicBool::new(false));
        let clock = Arc::new(Mutex::new(InputClock::new(setup.rate, source.started())));
        let progress = Progress {
            stage: Stage::Ready,
            heard: 0,
            frames: 0,
            peaks: vec![0.0; setup.channels.len()],
            gaps: 0,
            measured_rate: None,
        };
        let shared = Arc::new(Mutex::new(Shared { begin: None, progress }));
        let (send, queue) = sync_channel(limits.queue);
        let writer = Writer {
            width: source.width(),
            limits,
            setup,
            disk,
            clock: clock.clone(),
            shared: shared.clone(),
            kept: VecDeque::new(),
            taking: None,
        };
        let quit = stop.clone();
        let reader = thread::Builder::new()
            .name("capture-input".into())
            .spawn(move || fetch(source.as_mut(), &clock, &quit, &send))
            .map_err(|e| e.to_string())?;
        let (quit, report) = (stop.clone(), shared.clone());
        let writer = thread::Builder::new()
            .name("capture-files".into())
            .spawn(move || {
                let result = writer.run(queue);
                // The reader may wait for sound. Nobody needs it any more.
                quit.store(true, Ordering::Release);
                let died = reader.join().is_err();
                report.lock().unwrap().progress.stage = Stage::Finished;
                if died { Err("The input thread stopped unexpectedly.".into()) } else { result }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { stop, shared, writer: Some(writer) })
    }

    /// Begins the take. Only the first call counts.
    pub fn begin(&self, begin: Begin) {
        self.shared.lock().unwrap().begin.get_or_insert(begin);
    }

    pub fn progress(&self) -> Progress {
        self.shared.lock().unwrap().progress.clone()
    }

    /// Ends the take. [`finish`](Self::finish) waits for its files.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
    }

    /// Waits for the end of the take. It is nothing when none had begun.
    pub fn finish(mut self) -> Result<Recorded> {
        let writer = self.writer.take().ok_or("The recording has ended already.")?;
        writer.join().map_err(|_| "The file thread stopped unexpectedly.".to_string())?
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop();
    }
}

fn told(path: &Path, e: &io::Error) -> String {
    format!("{}: {e}", path.display())
}

/// The highest channel, when everything can be done.
fn check(setup: &Setup) -> Result<u16> {
    let numbers: Vec<_> = setup.channels.iter().map(|(number, _)| *number).collect();
    let Some(&highest) = numbers.iter().max() else {
        return Err("Choose at least one channel.".into());
    };
    if numbers.contains(&0) {
        return Err("Channels are counted from 1.".into());
    }
    if let Some(twice) = numbers.iter().enumerate().find_map(|(i, n)| numbers[..i].contains(n).then_some(n)) {
        return Err(format!("Channel {twice} is named twice."));
    }
    if take::safe(&setup.song).is_empty() {
        return Err(format!("\"{}\" cannot be the name of a song.", setup.song));
    }
    if setup.length.is_some_and(|length| length.is_zero()) {
        return Err("A take needs a length.".into());
    }
    Ok(highest)
}

/// Fetches the sound until the end. It must never wait for the disk.
fn fetch(source: &mut dyn Source, clock: &Mutex<InputClock>, stop: &AtomicBool, queue: &SyncSender<Message>) {
    let mut next = 0;
    let mut lost = None;
    // Where the sound goes on after a new start.
    let mut again = None;
    let mut restarts = 0;
    let why = loop {
        if stop.load(Ordering::Acquire) {
            break None;
        }
        let mut sound = Vec::with_capacity(source.frames() * source.width());
        match source.read(&mut sound) {
            Ok(Heard::Sound { waiting, at }) => {
                let frames = (sound.len() / source.width()) as u64;
                let mut clock = clock.lock().unwrap();
                if let Some(started) = again.take() {
                    // The start itself is known less well: a device can take
                    // some milliseconds, and this thread could have to wait.
                    let arrived = waiting.map(|n| clock.frame_at(at).saturating_sub(frames + n));
                    next = arrived.unwrap_or(started).max(next);
                }
                let first = next;
                next += frames;
                if let Some(waiting) = waiting {
                    clock.note(next + waiting, at);
                }
                drop(clock);
                restarts = 0;
                match queue.try_send(Message::Block(Block { first, at, sound, lost })) {
                    Ok(()) => lost = None,
                    Err(TrySendError::Full(_)) => lost = Some(Cause::Disk),
                    Err(TrySendError::Disconnected(_)) => return,
                }
            }
            Ok(Heard::Restarted { at }) => {
                again = Some(clock.lock().unwrap().frame_at(at));
                lost.get_or_insert(Cause::Input);
                restarts += 1;
                if restarts > RESTARTS {
                    break Some("the input starts again and again and gives no sound.".into());
                }
            }
            Err(why) => break Some(why),
        }
    };
    let next = again.map_or(next, |started| started.max(next));
    // Nobody listens when the take has ended before the input.
    let _ = queue.send(Message::End { next, lost, why });
}

struct Writer {
    setup: Setup,
    disk: Box<dyn Disk>,
    clock: Arc<Mutex<InputClock>>,
    shared: Arc<Mutex<Shared>>,
    width: usize,
    limits: Limits,
    kept: VecDeque<Block>,
    taking: Option<Taking>,
}

/// A take whose files are open.
struct Taking {
    folder: PathBuf,
    take: Take,
    waves: Vec<Wave>,
    /// Files that this take has made, with or without sound.
    made: Vec<PathBuf>,
    /// The number of its first frame in the count of the input.
    first: u64,
    longest: u64,
    /// The length is what was asked for, and reaching it is no fault.
    asked: bool,
    renewed: u64,
}

/// A take has ended, with the reason when nobody asked for it.
struct Ended(Option<String>);

impl Writer {
    fn run(mut self, queue: Receiver<Message>) -> Result<Recorded> {
        for message in queue {
            match message {
                Message::Block(block) => {
                    self.report(&block);
                    self.kept.push_back(block);
                    if self.taking.is_none() && !self.begin()? {
                        continue;
                    }
                    while let Some(block) = self.kept.pop_front() {
                        if let Err(Ended(why)) = self.put(&block) {
                            return self.close(why);
                        }
                    }
                }
                Message::End { next, lost, why } => {
                    if self.taking.is_none() {
                        return why.map_or(Ok(None), |why| Err(sentence(&why)));
                    }
                    // Sound that was lost at the very end counts too.
                    let last = Block { first: next, at: Instant::now(), sound: Vec::new(), lost };
                    let ended = self.put(&last).err().and_then(|Ended(why)| why);
                    return self.close(why.or(ended));
                }
            }
        }
        // The reader is gone without a word. Its thread tells why.
        self.close(Some("the input ended.".into()))
    }

    /// Opens the files when the time has come.
    fn begin(&mut self) -> Result<bool> {
        let (oldest, last) = match (self.kept.front(), self.kept.back()) {
            (Some(oldest), Some(last)) => (oldest.first, (last.first, last.at)),
            _ => return Ok(false),
        };
        let begin = self.shared.lock().unwrap().begin;
        let rate = u64::from(self.setup.rate);
        let Some(begin) = begin.filter(|begin| begin.at <= last.1) else {
            while self.kept.front().is_some_and(|block| block.first + KEPT * rate < last.0) {
                self.kept.pop_front();
            }
            return Ok(false);
        };
        let at = self.clock.lock().unwrap().frame_at(begin.at);
        let before = (begin.before.as_secs_f64() * rate as f64).round() as u64;
        let first = at.saturating_sub(before).max(oldest);
        let place = begin.place.map(|place| place + first as i64 - at as i64);
        self.open(first, place)?;
        Ok(true)
    }

    fn open(&mut self, first: u64, place: Option<i64>) -> Result<()> {
        let setup = &self.setup;
        let song = setup.folder.join(take::safe(&setup.song));
        let (number, folder) = take::next_folder(&song).map_err(|e| told(&song, &e))?;
        let channels = setup.channels.iter().map(|(input, name)| {
            let safe = take::safe(name);
            let file =
                if safe.is_empty() { format!("{input:02}.wav") } else { format!("{input:02}-{safe}.wav") };
            Channel { input: *input, name: name.clone(), file, peak: 0.0 }
        });
        let take = Take {
            song: setup.song.clone(),
            number,
            started: take::utc(SystemTime::now()),
            input: setup.input.clone(),
            rate: setup.rate,
            frames: 0,
            place,
            measured_rate: None,
            gaps: Vec::new(),
            channels: channels.collect(),
            closed: false,
            ended: None,
        };
        let asked = setup.length.map(|t| ((t.as_secs_f64() * f64::from(setup.rate)).round() as u64).max(1));
        let mut taking = Taking {
            longest: asked.unwrap_or(u64::MAX).min(self.limits.longest),
            asked: asked.is_some_and(|asked| asked <= self.limits.longest),
            waves: Vec::new(),
            made: Vec::new(),
            renewed: 0,
            folder,
            take,
            first,
        };
        if let Err(why) = taking.create(self.disk.as_ref()) {
            // Nothing was recorded, so nothing is lost with these files.
            taking.discard()?;
            return Err(why);
        }
        self.taking = Some(taking);
        self.shared.lock().unwrap().progress.stage = Stage::Taking;
        Ok(())
    }

    fn put(&mut self, block: &Block) -> std::result::Result<(), Ended> {
        let Some(taking) = &mut self.taking else { return Ok(()) };
        let fault = |e: io::Error| Ended(Some(format!("the files could not be written: {e}.")));
        let full = || Ended(Some("the disk has less than 1 GB left.".into()));
        // The silence for a long gap has to fit too.
        let hole = taking.hole(block);
        if hole > u64::from(self.setup.rate) {
            let bytes = hole * 3 * taking.waves.len() as u64;
            if self.disk.free(&taking.folder).map_err(fault)? < RESERVE + bytes {
                return Err(full());
            }
        }
        let ended = taking.put(block, self.width).map_err(fault)?;
        if ended || taking.take.frames - taking.renewed >= u64::from(self.setup.rate) {
            taking.take.measured_rate = self.clock.lock().unwrap().measured();
            taking.renew().map_err(fault)?;
            let mut shared = self.shared.lock().unwrap();
            shared.progress.frames = taking.take.frames;
            shared.progress.gaps = taking.take.gaps.len();
            drop(shared);
            if self.disk.free(&taking.folder).map_err(fault)? < RESERVE {
                return Err(full());
            }
        }
        match ended {
            true if taking.asked => Err(Ended(None)),
            true => Err(Ended(Some("a WAV file cannot be longer.".into()))),
            false => Ok(()),
        }
    }

    fn close(&mut self, why: Option<String>) -> Result<Recorded> {
        let measured = self.clock.lock().unwrap().measured();
        let Some(mut taking) = self.taking.take() else {
            return why.map_or(Ok(None), |why| Err(sentence(&why)));
        };
        if taking.take.frames == 0 {
            taking.discard()?;
            return why.map_or(Ok(None), |why| Err(sentence(&why)));
        }
        taking.take.measured_rate = measured;
        taking.close(why).map(Some)
    }

    /// Levels fall slowly, so that a short sound can be seen.
    fn report(&self, block: &Block) {
        let frames = block.sound.len() / self.width;
        let fall = (-10.0 * frames as f32 / self.setup.rate as f32).exp();
        let mut shared = self.shared.lock().unwrap();
        for ((number, _), level) in self.setup.channels.iter().zip(&mut shared.progress.peaks) {
            let peak =
                channel(&block.sound, self.width, *number).fold(0, |peak, x| peak.max(x.unsigned_abs()));
            *level = (*level * fall).max(peak as f32 / FULL);
        }
        shared.progress.measured_rate = self.clock.lock().unwrap().measured();
        shared.progress.heard += frames as u64;
    }
}

/// The largest sample of 24 bits.
const FULL: f32 = 0x80_0000 as f32;

/// Reasons are parts of a sentence elsewhere.
fn sentence(why: &str) -> String {
    let mut letters = why.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

/// The samples of one channel, by its number from 1.
fn channel(sound: &[i32], width: usize, number: u16) -> impl Iterator<Item = i32> {
    sound.iter().skip(usize::from(number) - 1).step_by(width).copied()
}

impl Taking {
    fn create(&mut self, disk: &dyn Disk) -> Result<()> {
        let take = &self.take;
        for channel in &take.channels {
            let path = self.folder.join(&channel.file);
            let description =
                format!("{}, take {}, input {} {}", take.song, take.number, channel.input, channel.name);
            let origin = Origin {
                description: description.trim_end(),
                started: &take.started,
                reference: take.reference(),
            };
            let media = disk.create(&path).map_err(|e| told(&path, &e))?;
            self.made.push(path.clone());
            self.waves.push(Wave::create(media, take.rate, &origin).map_err(|e| told(&path, &e))?);
        }
        take.save(&self.folder).map_err(|e| told(&self.folder, &e))
    }

    /// Frames of the take that are missing before this block.
    fn hole(&self, block: &Block) -> u64 {
        let next = self.first + self.take.frames;
        block.first.saturating_sub(next).min(self.longest - self.take.frames)
    }

    /// Writes what belongs to the take, and says whether it is as long as it can be.
    fn put(&mut self, block: &Block, width: usize) -> io::Result<bool> {
        let frames = self.hole(block);
        // Lost sound is told even when nobody can say how much it was. Before
        // the first frame it is not a matter of this take.
        if frames > 0 || block.lost.is_some() && self.take.frames > 0 {
            self.silence(frames)?;
            let cause = block.lost.unwrap_or(Cause::Input);
            self.take.gaps.push(Gap { frame: self.take.frames, frames, cause });
            self.take.frames += frames;
        }
        let next = self.first + self.take.frames;
        let end = block.first + (block.sound.len() / width) as u64;
        let frames = end.saturating_sub(next).min(self.longest - self.take.frames);
        if frames > 0 {
            let from = (next - block.first) as usize * width;
            let sound = &block.sound[from..from + frames as usize * width];
            for (wave, to) in self.waves.iter_mut().zip(&mut self.take.channels) {
                wave.write(channel(sound, width, to.input))?;
                let peak = channel(sound, width, to.input).fold(0, |peak, x| peak.max(x.unsigned_abs()));
                to.peak = to.peak.max(peak as f32 / FULL);
            }
            self.take.frames += frames;
        }
        Ok(self.take.frames == self.longest)
    }

    fn silence(&mut self, frames: u64) -> io::Result<()> {
        let part = u64::from(self.take.rate);
        for wave in &mut self.waves {
            for start in (0..frames).step_by(part as usize) {
                wave.write((0..part.min(frames - start)).map(|_| 0))?;
            }
        }
        Ok(())
    }

    /// Makes everything so far good, even if this program is killed now. The
    /// note goes first: a file must never show a gap that is not told.
    fn renew(&mut self) -> io::Result<()> {
        self.take.save(&self.folder)?;
        for wave in &mut self.waves {
            wave.renew(self.take.frames)?;
        }
        self.renewed = self.take.frames;
        Ok(())
    }

    fn close(mut self, why: Option<String>) -> Result<(PathBuf, Take)> {
        self.take.ended = why;
        // The gaps have to be told before the files show them. Whether a note
        // can be written at all is said by the last one.
        let _ = self.take.save(&self.folder);
        let mut bad = Vec::new();
        for (wave, channel) in self.waves.iter_mut().zip(&self.take.channels) {
            // All channels end at the last frame that all of them have.
            if let Err(e) = wave.close(self.take.frames) {
                bad.push(format!("{} could not be closed: {e}.", channel.file));
            }
        }
        self.take.closed = bad.is_empty();
        if !bad.is_empty() {
            self.take.ended = Some(self.take.ended.into_iter().chain(bad).collect::<Vec<_>>().join(" "));
        }
        self.take.save(&self.folder).map_err(|e| {
            format!("The sound is in {}, but take.json could not be written: {e}", self.folder.display())
        })?;
        Ok((self.folder, self.take))
    }

    /// Takes back files without sound. They are all from this run.
    fn discard(&mut self) -> Result<()> {
        self.waves.clear();
        for path in self.made.drain(..).chain([self.folder.join(take::NOTE)]) {
            match fs::remove_file(&path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(told(&path, &e)),
                _ => {}
            }
        }
        fs::remove_dir(&self.folder).map_err(|e| told(&self.folder, &e))
    }
}

#[cfg(test)]
mod tests;
