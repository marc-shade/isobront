//! A made-up input and made-up disks, so that every trouble comes when a test wants it.
use super::{
    input::{Heard, Source},
    wave::{Disk, HEADER, Media, RealDisk},
};
use crate::Result;
use std::{
    collections::VecDeque,
    env, fs,
    io::{self, Seek, SeekFrom, Write},
    mem::take,
    ops::Deref,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    thread::sleep,
    time::{Duration, Instant},
};

/// A folder of its own that goes away with the test.
pub struct Folder(PathBuf);

impl Folder {
    pub fn new(name: &str) -> Self {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let path = env::temp_dir().join(format!("isobront-capture-{}-{count}-{name}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Deref for Folder {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

/// The sample at a frame of a channel. Each one is different for 11 seconds.
pub fn sample(frame: u64, channel: u16) -> i32 {
    ((frame as i32) << 4 | i32::from(channel)) << 8 >> 8
}

pub enum Act {
    /// So many frames of 10 ms blocks.
    Sound(u64),
    /// Digital zeros instead.
    Silence(u64),
    /// Frames that pass while nobody listens.
    Lose(u64),
    /// Waits until the test says so.
    Gate(Arc<AtomicBool>),
    Fail(&'static str),
    /// The next answer tells a moment that is so much too late.
    Late(Duration),
    /// The next sound does not tell where the input is.
    Blind,
}

pub struct Script {
    pub acts: VecDeque<Act>,
    pub width: u16,
    pub rate: u32,
    /// The moment of frame 0.
    pub zero: Instant,
    pub frame: u64,
    /// Whether sound comes as fast as it would in a room.
    pub real_time: bool,
    late: Duration,
    blind: bool,
}

impl Script {
    pub fn new(width: u16, rate: u32, acts: impl IntoIterator<Item = Act>) -> Self {
        Self {
            acts: acts.into_iter().collect(),
            width,
            rate,
            zero: Instant::now(),
            frame: 0,
            real_time: false,
            late: Duration::ZERO,
            blind: false,
        }
    }

    pub fn moment(&self, frame: u64) -> Instant {
        self.zero + Duration::from_secs_f64(frame as f64 / f64::from(self.rate))
    }
}

impl Source for Script {
    fn width(&self) -> usize {
        self.width.into()
    }
    fn frames(&self) -> usize {
        self.rate as usize / 100
    }
    fn started(&self) -> Instant {
        self.zero
    }
    fn read(&mut self, sound: &mut Vec<i32>) -> Result<Heard> {
        loop {
            let (left, silent) = match self.acts.front_mut() {
                Some(Act::Sound(0) | Act::Silence(0)) => {
                    self.acts.pop_front();
                    continue;
                }
                Some(Act::Sound(left)) => (left, false),
                Some(Act::Silence(left)) => (left, true),
                Some(Act::Lose(frames)) => {
                    self.frame += *frames;
                    self.acts.pop_front();
                    return Ok(Heard::Restarted { at: self.moment(self.frame) + take(&mut self.late) });
                }
                Some(Act::Late(time)) => {
                    self.late = *time;
                    self.acts.pop_front();
                    continue;
                }
                Some(Act::Blind) => {
                    self.blind = true;
                    self.acts.pop_front();
                    continue;
                }
                Some(Act::Gate(open)) => {
                    while !open.load(Ordering::Acquire) {
                        sleep(Duration::from_millis(1));
                    }
                    self.acts.pop_front();
                    continue;
                }
                Some(Act::Fail(why)) => return Err((*why).into()),
                None => return Err("the script is over.".into()),
            };
            let frames = (*left).min(u64::from(self.rate) / 100);
            *left -= frames;
            for frame in self.frame..self.frame + frames {
                sound.extend((1..=self.width).map(|c| if silent { 0 } else { sample(frame, c) }));
            }
            self.frame += frames;
            let at = self.moment(self.frame);
            if self.real_time {
                sleep(at.saturating_duration_since(Instant::now()));
            }
            let waiting = (!take(&mut self.blind)).then_some(0);
            return Ok(Heard::Sound { waiting, at: at + take(&mut self.late) });
        }
    }
}

/// A disk that can be slow once, get full, or tell what it likes about its room.
#[derive(Clone)]
pub struct Trouble {
    /// Before the write that brings all files together to so many bytes, it sleeps.
    pub sleep: Option<(u64, Duration)>,
    /// So many bytes fit.
    pub full: u64,
    /// Nothing reaches the disk any more.
    pub broken: Arc<AtomicBool>,
    pub free: Arc<AtomicU64>,
    pub written: Arc<AtomicU64>,
}

impl Trouble {
    pub fn none() -> Self {
        let free = Arc::new(AtomicU64::new(u64::MAX / 2));
        Self { sleep: None, full: u64::MAX, broken: Arc::default(), free, written: Arc::default() }
    }
}

impl Disk for Trouble {
    fn create(&self, path: &Path) -> io::Result<Box<dyn Media>> {
        let note = path.with_file_name("take.json");
        Ok(Box::new(Troubled { file: RealDisk.create(path)?, note, at: 0, length: 0, trouble: self.clone() }))
    }
    fn free(&self, _: &Path) -> io::Result<u64> {
        Ok(self.free.load(Ordering::Acquire))
    }
}

struct Troubled {
    file: Box<dyn Media>,
    note: PathBuf,
    at: u64,
    length: u64,
    trouble: Trouble,
}

impl Write for Troubled {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        // Whenever this program is killed, the note has told more than the
        // header of a file claims.
        if self.at == HEADER - 4 {
            let claimed = u32::from_le_bytes(bytes.try_into().unwrap()) / 3;
            let note = fs::read(&self.note).unwrap_or_else(|_| b"{\"frames\": 0}".to_vec());
            let note: serde_json::Value = serde_json::from_slice(&note).unwrap();
            assert!(note["frames"].as_u64().unwrap() >= claimed.into(), "{claimed} frames before {note}");
        }
        // Only what makes a file longer takes room.
        let new = (self.at + bytes.len() as u64).saturating_sub(self.length);
        let before = self.trouble.written.fetch_add(new, Ordering::AcqRel);
        if new > 0 && before + new > self.trouble.full {
            self.trouble.written.fetch_sub(new, Ordering::AcqRel);
            // A part still fits, as on a real disk.
            let part = (self.trouble.full - before).min(new) as usize;
            if part == 0 {
                return Err(io::Error::from_raw_os_error(28));
            }
            return self.write(&bytes[..part]);
        }
        if let Some((limit, time)) = self.trouble.sleep
            && before < limit
            && before + new >= limit
        {
            sleep(time);
        }
        self.file.write_all(bytes)?;
        self.at += bytes.len() as u64;
        self.length = self.length.max(self.at);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

impl Seek for Troubled {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.at = self.file.seek(to)?;
        Ok(self.at)
    }
}

impl Media for Troubled {
    fn sync(&mut self) -> io::Result<()> {
        if self.trouble.broken.load(Ordering::Acquire) {
            return Err(io::Error::from_raw_os_error(5));
        }
        self.file.sync()
    }
    fn cut(&mut self, length: u64) -> io::Result<()> {
        self.trouble.written.fetch_sub(self.length.saturating_sub(length), Ordering::AcqRel);
        self.length = length;
        self.file.cut(length)
    }
}
