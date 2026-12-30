//! Plays the notes of the Tracker's tracks on instruments, each at the time
//! at which the sampler's sound of it is heard. The instruments have a thread
//! of their own, so that no port ever holds up the sound. Another one looks
//! for the ports, so that this holds up no note.
//!
//! An instrument keeps its sounds: only notes are sent, and a sign of life
//! (MIDI's active sensing). Every key that was struck is released, also when a
//! song is stopped, when its output hangs, when a track goes to another port,
//! when a port was away, and at the end of the program. A program that is
//! killed releases nothing. Then the sign stops, and an instrument that knows
//! it ends its notes by itself.
use crate::{
    port::{PortInfo, scan},
    synths::Outputs,
    worker::lock,
};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// How often the ports are looked for while a track plays on one.
const LOOK: Duration = Duration::from_secs(1);

/// An output that wrote nothing for so long hangs.
const HANGS: Duration = Duration::from_millis(250);

/// The time between two signs of life. An instrument waits 300 ms for one.
const SIGN: Duration = Duration::from_millis(100);

/// Where a track plays on an instrument.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub port: String,
    /// From 0.
    pub channel: u8,
    /// The key that every note strikes, as for a drum.
    pub key: Option<u8>,
}

/// What a track plays on: its samples, an instrument, or both.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Track {
    pub samples: bool,
    pub part: Option<Part>,
}

impl Default for Track {
    fn default() -> Self {
        Self { samples: true, part: None }
    }
}

/// What a window shows of the ports.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Seen {
    /// Those that are plugged in now.
    pub ports: Vec<String>,
    /// Why a chosen one cannot be used now, by its name.
    pub troubles: BTreeMap<String, String>,
}

/// Which tracks sound on their samples, one bit each, and above them which
/// ones play on an instrument. The sampler reads it for every frame.
struct Lanes(AtomicU16);

impl Lanes {
    fn set(&self, tracks: &[Track; 8]) {
        let bit = |on: bool, bit: usize| u16::from(on) << bit;
        let bits = tracks.iter().enumerate();
        let bits = bits.map(|(i, track)| bit(track.samples, i) | bit(track.part.is_some(), i + 8));
        self.0.store(bits.fold(0, |all, one| all | one), Ordering::Relaxed);
    }

    fn has(&self, bit: usize) -> bool {
        self.0.load(Ordering::Relaxed) >> bit & 1 == 1
    }
}

struct Note {
    feed: u64,
    at: Instant,
    lane: u8,
    key: u8,
    /// 0 releases it.
    velocity: u8,
}

enum Event {
    Tracks(Box<[Track; 8]>),
    Note(Note),
    /// What this feed holds is released when its output hangs.
    Begin(u64, Arc<Pulse>),
    /// Nothing more comes from this feed, and what it struck ends.
    End(u64),
    /// So it is with every feed up to this one.
    Hush(u64),
    /// The output ports that are plugged in now.
    Ports(Vec<PortInfo>),
    Stop,
}

/// When the output of a song wrote last.
struct Pulse {
    began: Instant,
    /// The nanoseconds since then, and one more. 0: it did not say yet.
    last: AtomicU64,
}

impl Pulse {
    fn new() -> Self {
        Self { began: Instant::now(), last: AtomicU64::new(0) }
    }

    fn beat(&self, written: Instant) {
        let since = written.saturating_duration_since(self.began).as_nanos() as u64;
        self.last.store(since + 1, Ordering::Release);
    }

    /// The output hangs from then on, if it says nothing more.
    fn over(&self) -> Option<Instant> {
        let since = self.last.load(Ordering::Acquire).checked_sub(1)?;
        Some(self.began + Duration::from_nanos(since) + HANGS)
    }
}

/// The notes of one song that plays. Its end releases what it struck.
pub struct Feed {
    number: u64,
    pulse: Arc<Pulse>,
    events: Sender<Event>,
    lanes: Arc<Lanes>,
    sent: bool,
    /// The thread has the pulse.
    watched: bool,
    /// The time of the last note of each lane.
    last: [Option<Instant>; 8],
}

impl Feed {
    /// The samples of this lane are to be heard.
    pub fn samples(&self, lane: usize) -> bool {
        self.lanes.has(lane)
    }

    /// This lane plays on an instrument.
    pub fn plays(&self, lane: usize) -> bool {
        self.lanes.has(lane + 8)
    }

    /// Strikes this key at `at`, or with velocity 0 releases what the lane
    /// struck. Every lane strikes one key at a time, in the order in which
    /// this is called. A device can say that it holds less than it said a
    /// moment ago, and then `at` goes back.
    pub fn note(&mut self, at: Instant, lane: u8, key: u8, velocity: u8) {
        if !self.watched && self.pulse.over().is_some() {
            self.watched = true;
            let _ = self.events.send(Event::Begin(self.number, self.pulse.clone()));
        }
        self.sent = true;
        let last = &mut self.last[usize::from(lane)];
        let at = last.map_or(at, |last| last.max(at));
        *last = Some(at);
        let note = Note { feed: self.number, at, lane, key, velocity };
        // Nobody is there any more only while the program is closing.
        let _ = self.events.send(Event::Note(note));
    }

    /// The output wrote at this time. Whoever says so once has to go on:
    /// what the song holds is released when its output hangs.
    pub fn goes_on(&self, written: Instant) {
        self.pulse.beat(written);
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        if self.sent {
            let _ = self.events.send(Event::End(self.number));
        }
    }
}

/// The instruments that the tracks of the Tracker play on. No thread runs and
/// no port is looked for before the first one is wanted.
pub struct Instruments {
    events: Sender<Event>,
    lanes: Arc<Lanes>,
    feeds: u64,
    seen: Arc<Mutex<Seen>>,
    /// Taken by the thread.
    inbox: Option<Receiver<Event>>,
    player: Option<JoinHandle<()>>,
    /// Asks for a look at the ports.
    look: Option<Sender<()>>,
    /// Some track plays on an instrument.
    wanted: Arc<AtomicBool>,
    asked: Option<Instant>,
}

impl Default for Instruments {
    fn default() -> Self {
        let (events, inbox) = mpsc::channel();
        let lanes = Lanes(AtomicU16::new(0));
        lanes.set(&Default::default());
        Self {
            events,
            lanes: Arc::new(lanes),
            feeds: 0,
            seen: Arc::default(),
            inbox: Some(inbox),
            player: None,
            look: None,
            wanted: Arc::default(),
            asked: None,
        }
    }
}

impl Instruments {
    /// The tracks play on these from now on, also in a song that plays.
    pub fn choose(&mut self, tracks: [Track; 8]) -> Result<(), String> {
        let wanted = tracks.iter().any(|track| track.part.is_some());
        if !wanted && self.player.is_none() {
            self.lanes.set(&tracks);
            return Ok(());
        }
        self.start()?;
        self.wanted.store(wanted, Ordering::Release);
        // The port first: a note that comes before it is lost.
        let _ = self.events.send(Event::Tracks(Box::new(tracks.clone())));
        self.lanes.set(&tracks);
        self.asked = None;
        self.look()
    }

    /// The window shows a list of the ports now. It is to be a new one, at
    /// most as old as a look takes to come round.
    pub fn look(&mut self) -> Result<(), String> {
        self.start()?;
        if self.asked.is_none_or(|asked| asked.elapsed() >= LOOK)
            && let Some(look) = &self.look
        {
            self.asked = Some(Instant::now());
            let _ = look.send(());
        }
        Ok(())
    }

    /// What was seen at the last look.
    pub fn seen(&self) -> Seen {
        lock(&self.seen).clone()
    }

    /// For the notes of another song.
    pub fn feed(&mut self) -> Feed {
        self.feeds += 1;
        let (events, lanes) = (self.events.clone(), self.lanes.clone());
        let pulse = Arc::new(Pulse::new());
        Feed { number: self.feeds, pulse, events, lanes, sent: false, watched: false, last: [None; 8] }
    }

    /// Releases all that is held, and takes back what is still to come. For
    /// an output that hangs the thread does it too, also without a window.
    pub fn hush(&self) {
        if self.player.is_some() {
            let _ = self.events.send(Event::Hush(self.feeds));
        }
    }

    fn start(&mut self) -> Result<(), String> {
        let Some(inbox) = self.inbox.take() else { return Ok(()) };
        let failed = |why: std::io::Error| format!("The instruments cannot be played: {why}.");
        let player = Player {
            tracks: Default::default(),
            outputs: Outputs::default(),
            present: None,
            waiting: VecDeque::new(),
            held: Vec::new(),
            seen: self.seen.clone(),
            owes: Arc::default(),
            pulses: BTreeMap::new(),
            signed: None,
        };
        let (wanted, owes) = (self.wanted.clone(), player.owes.clone());
        let run = move || player.run(&inbox);
        self.player = Some(thread::Builder::new().name("instruments".into()).spawn(run).map_err(failed)?);
        let (look, asks) = mpsc::channel();
        let events = self.events.clone();
        let goes_on = move || wanted.load(Ordering::Acquire) || owes.load(Ordering::Acquire);
        let looks = move || look_for_ports(&asks, goes_on, &events);
        thread::Builder::new().name("ports".into()).spawn(looks).map_err(failed)?;
        self.look = Some(look);
        Ok(())
    }
}

impl Drop for Instruments {
    fn drop(&mut self) {
        let _ = self.events.send(Event::Stop);
        if let Some(player) = self.player.take() {
            // A panic there was already printed by the panic handler.
            let _ = player.join();
        }
    }
}

/// Looks for the ports when somebody asks, and every second while this goes
/// on: while some track plays on one, or one has not got its releases.
fn look_for_ports(asks: &Receiver<()>, goes_on: impl Fn() -> bool, events: &Sender<Event>) {
    loop {
        let ask = if goes_on() {
            asks.recv_timeout(LOOK)
        } else {
            asks.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        if ask == Err(RecvTimeoutError::Disconnected) {
            return;
        }
        // Without a sequencer no port is there. The files that a name can
        // stand for are.
        let ports = scan().map(|found| found.outputs).unwrap_or_default();
        if events.send(Event::Ports(ports)).is_err() {
            return;
        }
    }
}

/// A key that was struck and not released yet.
struct Held {
    feed: u64,
    lane: u8,
    port: String,
    channel: u8,
    key: u8,
}

struct Player {
    tracks: [Track; 8],
    outputs: Outputs,
    /// None before the first look.
    present: Option<Vec<PortInfo>>,
    /// In the order of their times.
    waiting: VecDeque<Note>,
    held: Vec<Held>,
    seen: Arc<Mutex<Seen>>,
    /// Some port did not get its releases yet.
    owes: Arc<AtomicBool>,
    /// Of the songs that play.
    pulses: BTreeMap<u64, Arc<Pulse>>,
    /// The last sign of life.
    signed: Option<Instant>,
}

impl Player {
    /// What is still held at the end is released when the ports are dropped.
    fn run(mut self, inbox: &Receiver<Event>) {
        loop {
            let now = Instant::now();
            while let Some(note) = self.waiting.pop_front_if(|note| note.at <= now) {
                self.play(&note);
            }
            let next = self.waiting.front().map(|note| note.at);
            let event = match [next, self.watch(now), self.sign(now)].into_iter().flatten().min() {
                Some(at) => inbox.recv_timeout(at.saturating_duration_since(Instant::now())),
                None => inbox.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match event {
                Ok(Event::Stop) | Err(RecvTimeoutError::Disconnected) => return,
                Ok(event) => self.take(event),
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    }

    /// Ends the notes of a song whose output hangs, also those that are still
    /// to come. Returns when the next one that has some can do so.
    fn watch(&mut self, now: Instant) -> Option<Instant> {
        let held = self.held.iter().map(|held| held.feed);
        let feeds: BTreeSet<u64> = held.chain(self.waiting.iter().map(|note| note.feed)).collect();
        let overs = feeds.into_iter().filter_map(|feed| Some((feed, self.pulses.get(&feed)?.over()?)));
        let (hang, go_on): (Vec<_>, Vec<_>) = overs.partition(|&(_, over)| over <= now);
        for (feed, _) in hang {
            self.quiet(|other| other == feed);
        }
        go_on.into_iter().map(|(_, over)| over).min()
    }

    /// Gives the instruments a sign of life when it is time. Returns when the
    /// next one is due.
    fn sign(&mut self, now: Instant) -> Option<Instant> {
        if !self.outputs.struck() {
            return None;
        }
        let due = self.signed.map_or(now, |last| last + SIGN);
        if due > now {
            return Some(due);
        }
        self.outputs.sign();
        self.signed = Some(now);
        Some(now + SIGN)
    }

    fn take(&mut self, event: Event) {
        match event {
            Event::Tracks(tracks) => {
                let before = std::mem::replace(&mut self.tracks, *tracks);
                let same: [bool; 8] = std::array::from_fn(|i| before[i].part == self.tracks[i].part);
                self.end(|held| !same[usize::from(held.lane)]);
                self.look_after();
            }
            Event::Note(note) => {
                let place = self.waiting.partition_point(|other| other.at <= note.at);
                self.waiting.insert(place, note);
            }
            Event::Begin(feed, pulse) => _ = self.pulses.insert(feed, pulse),
            Event::End(feed) => {
                self.quiet(|other| other == feed);
                self.pulses.remove(&feed);
            }
            Event::Hush(last) => self.quiet(|feed| feed <= last),
            Event::Ports(ports) => {
                self.outputs.found(&ports);
                self.present = Some(ports);
                self.look_after();
            }
            Event::Stop => {}
        }
    }

    /// Opens and closes ports, and tells the window about them.
    fn look_after(&mut self) {
        let Some(present) = &self.present else { return };
        let parts = || self.tracks.iter().filter_map(|track| track.part.as_ref());
        let on = |port: &str, channel| parts().any(|part| part.port == port && part.channel == channel);
        let names = parts().map(|part| &part.port);
        let troubles = self.outputs.look_after(names, on, present, None);
        let ports = present.iter().map(|port| port.name.clone()).collect();
        *lock(&self.seen) = Seen { ports, troubles };
        self.owes.store(self.outputs.owes(), Ordering::Release);
    }

    fn play(&mut self, note: &Note) {
        // A lane strikes one key at a time.
        self.end(|held| (held.feed, held.lane) == (note.feed, note.lane));
        let part = self.tracks.get(usize::from(note.lane)).and_then(|track| track.part.clone());
        let Some(Part { port, channel, key }) = part.filter(|_| note.velocity > 0) else { return };
        let key = key.unwrap_or(note.key);
        // Two tracks can strike one drum. It is released before it is struck
        // again, and from then on it is the other track's.
        self.end(|held| held.port == port && (held.channel, held.key) == (channel, key));
        self.outputs.send(&port, &[0x90 | channel, key, note.velocity]);
        self.held.push(Held { feed: note.feed, lane: note.lane, port, channel, key });
    }

    /// Nothing sounds or comes from these feeds any more.
    fn quiet(&mut self, which: impl Fn(u64) -> bool) {
        self.waiting.retain(|note| !which(note.feed));
        self.end(|held| which(held.feed));
    }

    /// Releases these.
    fn end(&mut self, which: impl Fn(&Held) -> bool) {
        for held in self.held.extract_if(.., |held| which(held)) {
            self.outputs.send(&held.port, &[0x80 | held.channel, held.key, 0]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs::{self, File, OpenOptions},
        io::Read,
        os::unix::fs::OpenOptionsExt,
        path::PathBuf,
        process::Command,
    };

    /// No test waits longer than this.
    const LIMIT: Duration = Duration::from_secs(5);

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("isobront-instruments-{}-{name}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        /// A pipe as the port of an instrument, and its other end.
        fn port(&self, name: &str) -> (String, File) {
            let path = self.0.join(name);
            assert!(Command::new("mkfifo").arg(&path).status().unwrap().success());
            let path = path.to_str().unwrap().to_owned();
            let end = end(&path);
            (path, end)
        }

        /// The path leads nowhere from now on. Who has the pipe open can go
        /// on writing, as with a MIDI port whose device is gone.
        fn unplug(&self, name: &str) {
            fs::remove_file(self.0.join(name)).unwrap();
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    /// The other end of a pipe, which does not wait for bytes.
    fn end(path: &str) -> File {
        OpenOptions::new().read(true).write(true).custom_flags(0o4000).open(path).unwrap()
    }

    fn raw(end: &mut File) -> Vec<u8> {
        let mut bytes = vec![0; 256];
        let count = end.read(&mut bytes).unwrap_or(0);
        bytes.truncate(count);
        bytes
    }

    /// The notes. The sign of life can stand between any two of them.
    fn heard(end: &mut File) -> Vec<u8> {
        let mut bytes = raw(end);
        bytes.retain(|&byte| byte != 0xfe);
        bytes
    }

    fn on(port: &str, channel: u8, key: Option<u8>) -> Track {
        Track { samples: false, part: Some(Part { port: port.into(), channel, key }) }
    }

    /// These tracks from the first one on. The others have their samples.
    fn tracks<const N: usize>(first: [Track; N]) -> Box<[Track; 8]> {
        let mut first = first.into_iter();
        Box::new(std::array::from_fn(|_| first.next().unwrap_or_default()))
    }

    /// The thread without its loop, after a look that found no sequencer.
    fn player() -> Player {
        let mut player = Player {
            tracks: Default::default(),
            outputs: Outputs::default(),
            present: None,
            waiting: VecDeque::new(),
            held: Vec::new(),
            seen: Arc::default(),
            owes: Arc::default(),
            pulses: BTreeMap::new(),
            signed: None,
        };
        player.take(Event::Ports(Vec::new()));
        player
    }

    /// Waits until the port of the first track is open, and ends what that took.
    fn opened(instruments: &mut Instruments, instrument: &mut File) {
        let (mut probe, began) = (instruments.feed(), Instant::now());
        while heard(instrument).is_empty() {
            assert!(began.elapsed() < LIMIT);
            probe.note(Instant::now(), 0, 1, 1);
            thread::sleep(Duration::from_millis(5));
        }
        drop(probe);
        thread::sleep(Duration::from_millis(30));
        heard(instrument);
    }

    impl Player {
        fn strikes(&mut self, feed: u64, lane: u8, key: u8, velocity: u8) {
            self.play(&Note { feed, at: Instant::now(), lane, key, velocity });
        }
    }

    #[test]
    fn a_note_is_struck_at_its_time() {
        let _alone = crate::alone();
        let folder = Folder::new("time");
        let (port, mut instrument) = folder.port("port");
        let mut instruments = Instruments::default();
        instruments.choose(*tracks([on(&port, 9, Some(36)), on(&port, 4, None)])).unwrap();
        let mut feed = instruments.feed();
        assert!(feed.plays(0) && feed.plays(1) && !feed.plays(2));
        assert!(!feed.samples(0) && !feed.samples(1) && feed.samples(2));
        // The port is open after the first look.
        let began = Instant::now();
        while heard(&mut instrument).is_empty() {
            assert!(began.elapsed() < LIMIT);
            feed.note(Instant::now(), 1, 1, 1);
            thread::sleep(Duration::from_millis(5));
        }
        feed.note(Instant::now(), 1, 1, 0);
        thread::sleep(Duration::from_millis(30));
        heard(&mut instrument);

        let from = Instant::now();
        let at = |ms| from + Duration::from_millis(ms);
        feed.note(at(150), 0, 60, 100);
        feed.note(at(150), 1, 29, 90);
        feed.note(at(300), 1, 29, 0);
        feed.note(at(300), 0, 60, 0);
        let (mut bytes, mut first) = (Vec::new(), None);
        while bytes.len() < 12 {
            assert!(from.elapsed() < LIMIT, "{bytes:?}");
            let now = Instant::now();
            bytes.extend(heard(&mut instrument));
            first = first.or((!bytes.is_empty()).then_some(now));
            if bytes.len() > 6 {
                assert!(from.elapsed() >= Duration::from_millis(300), "{bytes:?}");
            }
        }
        // It cannot be seen before it is sent, whatever else the computer does.
        assert!(first.unwrap() + Duration::from_millis(5) >= at(150));
        assert_eq!(bytes, [0x99, 36, 100, 0x94, 29, 90, 0x84, 29, 0, 0x89, 36, 0]);
    }

    /// The end of a song also takes back what was still to come.
    #[test]
    fn every_key_that_was_struck_is_released() {
        let _alone = crate::alone();
        let folder = Folder::new("released");
        let ((port, mut instrument), (other, mut second)) = (folder.port("port"), folder.port("other"));
        let mut player = player();
        player.take(Event::Tracks(tracks([on(&port, 0, None), on(&port, 1, None)])));
        // One key at a time on a lane, and each song has its own.
        player.strikes(1, 0, 60, 100);
        player.strikes(1, 0, 62, 90);
        player.strikes(1, 1, 40, 80);
        player.strikes(2, 1, 41, 80);
        let struck = [0x90, 60, 100, 0x80, 60, 0, 0x90, 62, 90, 0x91, 40, 80, 0x91, 41, 80];
        assert_eq!(heard(&mut instrument), struck);
        // The song ends, with a note on its way.
        let at = Instant::now() + LIMIT;
        for feed in [1, 2] {
            player.take(Event::Note(Note { feed, at, lane: 0, key: 64, velocity: 1 }));
        }
        player.take(Event::End(1));
        assert_eq!(heard(&mut instrument), [0x80, 62, 0, 0x81, 40, 0]);
        assert_eq!(player.waiting.iter().map(|note| note.feed).collect::<Vec<_>>(), [2]);
        // An output hangs, and the next one plays.
        player.strikes(3, 0, 50, 80);
        player.strikes(4, 0, 51, 80);
        heard(&mut instrument);
        player.take(Event::Hush(3));
        assert_eq!(heard(&mut instrument), [0x81, 41, 0, 0x80, 50, 0]);
        assert!(player.waiting.is_empty());
        player.strikes(4, 0, 51, 0);
        player.strikes(2, 1, 41, 80);
        assert_eq!(heard(&mut instrument), [0x80, 51, 0, 0x91, 41, 80]);
        // Its second track goes to another channel, and then to another port.
        player.take(Event::Tracks(tracks([on(&port, 0, None), on(&port, 2, None)])));
        assert_eq!(heard(&mut instrument), [0x81, 41, 0]);
        player.strikes(2, 0, 60, 100);
        player.strikes(2, 1, 41, 80);
        heard(&mut instrument);
        player.take(Event::Tracks(tracks([on(&port, 0, None), on(&other, 2, None)])));
        assert_eq!(heard(&mut instrument), [0x82, 41, 0], "the first one goes on");
        player.strikes(2, 1, 42, 80);
        assert_eq!((heard(&mut instrument), heard(&mut second)), (vec![], vec![0x92, 42, 80]));
        // It plays its samples again.
        player.take(Event::Tracks(tracks([on(&port, 0, None)])));
        assert_eq!((heard(&mut instrument), heard(&mut second)), (vec![], vec![0x82, 42, 0]));
        player.strikes(2, 1, 43, 80);
        assert_eq!((heard(&mut instrument), heard(&mut second)), (vec![], vec![]));
        // So it is also while another track plays on the same channel.
        player.take(Event::Tracks(tracks([on(&port, 0, None), on(&port, 0, None)])));
        player.strikes(2, 1, 45, 80);
        player.take(Event::Tracks(tracks([on(&port, 0, None)])));
        assert_eq!(heard(&mut instrument), [0x90, 45, 80, 0x80, 45, 0]);
        // The program ends.
        drop(player);
        assert_eq!(heard(&mut instrument), [0x80, 60, 0]);
    }

    /// The window has no part in this: it can be minimized.
    #[test]
    fn a_song_whose_output_hangs_lets_its_keys_go() {
        let _alone = crate::alone();
        let folder = Folder::new("hangs");
        let (port, mut instrument) = folder.port("port");
        let mut player = player();
        player.take(Event::Tracks(tracks([on(&port, 0, None), on(&port, 1, None)])));
        let from = Instant::now();
        let after = |ms| from + Duration::from_millis(ms);
        let [first, second, untold] = [0; 3].map(|_| Arc::new(Pulse::new()));
        for (feed, pulse) in [(1, &first), (2, &second), (3, &untold)] {
            player.take(Event::Begin(feed, pulse.clone()));
        }
        assert_eq!(player.watch(after(9000)), None, "nothing is held");
        player.strikes(1, 0, 60, 100);
        player.strikes(2, 1, 40, 80);
        player.strikes(3, 0, 70, 80);
        let at = after(9000);
        for feed in [1, 2] {
            player.take(Event::Note(Note { feed, at, lane: 0, key: 64, velocity: 1 }));
        }
        heard(&mut instrument);
        // Whoever never said that it writes is not watched.
        assert_eq!(player.watch(after(9000)), None);
        first.beat(after(1000));
        second.beat(after(1100));
        // The next look is when the first one can be over.
        assert_eq!(player.watch(after(1249)), Some(after(1250)));
        assert_eq!(heard(&mut instrument), [0; 0]);
        assert_eq!(player.watch(after(1250)), Some(after(1350)));
        assert_eq!(heard(&mut instrument), [0x80, 60, 0]);
        assert_eq!(player.waiting.iter().map(|note| note.feed).collect::<Vec<_>>(), [2]);
        // It writes again, and hangs again.
        first.beat(after(1300));
        second.beat(after(1400));
        player.strikes(1, 0, 62, 90);
        assert_eq!(player.watch(after(1300)), Some(after(1550)));
        assert_eq!(heard(&mut instrument), [0x90, 62, 90]);
        player.watch(after(1550));
        assert_eq!(heard(&mut instrument), [0x80, 62, 0]);
        // A song that ended is not watched any more.
        player.take(Event::End(1));
        assert_eq!(player.pulses.keys().copied().collect::<Vec<_>>(), [2, 3]);
    }

    /// It holds no key when it hangs, and a note is still to come. Struck
    /// then, it would be cut in the same moment: a click.
    #[test]
    fn a_song_whose_output_hangs_strikes_nothing_more() {
        let _alone = crate::alone();
        let folder = Folder::new("nothing-more");
        let (port, mut instrument) = folder.port("port");
        let mut player = player();
        player.take(Event::Tracks(tracks([on(&port, 0, None)])));
        let from = Instant::now();
        let after = |ms| from + Duration::from_millis(ms);
        let [hangs, goes_on] = [0; 2].map(|_| Arc::new(Pulse::new()));
        for (feed, pulse) in [(1, &hangs), (2, &goes_on)] {
            player.take(Event::Begin(feed, pulse.clone()));
            player.take(Event::Note(Note { feed, at: after(1400), lane: 0, key: 60, velocity: 100 }));
        }
        hangs.beat(after(1000));
        goes_on.beat(after(1200));
        // Both wait, and the first one can be over at 1250 ms.
        assert_eq!(player.watch(after(1249)), Some(after(1250)));
        assert_eq!(player.waiting.len(), 2);
        assert_eq!(player.watch(after(1250)), Some(after(1450)));
        assert_eq!(player.waiting.iter().map(|note| note.feed).collect::<Vec<_>>(), [2]);
        assert_eq!(heard(&mut instrument), [0; 0]);
    }

    /// Nobody sends the thread anything while an output hangs.
    #[test]
    fn the_thread_itself_finds_that_an_output_hangs() {
        let _alone = crate::alone();
        let folder = Folder::new("itself");
        let (port, mut instrument) = folder.port("port");
        let mut instruments = Instruments::default();
        instruments.choose(*tracks([on(&port, 0, None)])).unwrap();
        opened(&mut instruments, &mut instrument);
        let mut feed = instruments.feed();
        feed.goes_on(Instant::now());
        feed.note(Instant::now(), 0, 60, 100);
        // It writes, for longer than one that hangs may.
        for _ in 0..40 {
            feed.goes_on(Instant::now());
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(heard(&mut instrument), [0x90, 60, 100]);
        let last = Instant::now();
        feed.goes_on(last);
        let mut told = Vec::new();
        while told.is_empty() {
            assert!(last.elapsed() < Duration::from_secs(1), "the key sounds on");
            thread::sleep(Duration::from_millis(1));
            told = heard(&mut instrument);
        }
        assert!(last.elapsed() >= Duration::from_millis(250));
        assert_eq!(told, [0x80, 60, 0]);
        feed.goes_on(Instant::now());
        feed.note(Instant::now(), 0, 62, 90);
        thread::sleep(Duration::from_millis(50));
        assert_eq!(heard(&mut instrument), [0x90, 62, 90]);
    }

    /// The Roland D-20 mutes what sounds when it once had the sign and then
    /// gets nothing for 300 ms (its manual, MIDI implementation, FEH). So it
    /// goes silent when the program is killed, and must not while it runs.
    #[test]
    fn an_instrument_that_was_struck_hears_that_somebody_is_there() {
        let _alone = crate::alone();
        let folder = Folder::new("sign");
        let [(a, first), (b, second), (c, mut quiet)] = ["a", "b", "c"].map(|name| folder.port(name));
        let mut struck = [first, second];
        let mut instruments = Instruments::default();
        instruments.choose(*tracks([on(&a, 0, None), on(&b, 1, None), on(&c, 2, None)])).unwrap();
        // The ports are open after the first look. Nobody has struck them.
        thread::sleep(Duration::from_millis(400));
        assert_eq!(struck.each_mut().map(raw), [[0; 0]; 2]);
        let mut feed = instruments.feed();
        for (lane, key) in [(0, 60), (1, 61)] {
            feed.note(Instant::now(), lane, key, 100);
        }
        // Both get something at least every 300 ms. Returns their notes and
        // how many signs each of them got.
        let mut listen = |millis| {
            let (from, mut last) = (Instant::now(), [Instant::now(); 2]);
            let mut got = [(Vec::new(), 0), (Vec::new(), 0)];
            while from.elapsed() < Duration::from_millis(millis) {
                for ((end, last), (notes, signs)) in struck.iter_mut().zip(&mut last).zip(&mut got) {
                    let bytes = raw(end);
                    if !bytes.is_empty() {
                        *last = Instant::now();
                    }
                    assert!(last.elapsed() < Duration::from_millis(300), "an instrument goes silent");
                    *signs += bytes.iter().filter(|&&byte| byte == 0xfe).count();
                    notes.extend(bytes.into_iter().filter(|&byte| byte != 0xfe));
                }
                thread::sleep(Duration::from_millis(5));
            }
            // Every 100 ms, with one at each end and one that was on its way.
            let most = millis as usize / 100 + 3;
            assert!(got.iter().all(|(_, signs)| (millis as usize / 250..=most).contains(signs)), "{got:?}");
            got.map(|(notes, _)| notes)
        };
        assert_eq!(listen(800), [[0x90, 60, 100], [0x91, 61, 100]]);
        // Nothing is held from here on, and the sound still fades.
        for (lane, key) in [(0, 60), (1, 61)] {
            feed.note(Instant::now(), lane, key, 0);
        }
        assert_eq!(listen(800), [[0x80, 60, 0], [0x81, 61, 0]]);
        // No track plays on them any more. But a hand can hold a key there,
        // through another page, and that one would be cut too.
        instruments.choose(Default::default()).unwrap();
        assert_eq!(listen(1500), [[0; 0]; 2]);
        // The third one was open and was not struck.
        assert_eq!(raw(&mut quiet), [0; 0]);
        drop((feed, instruments));
        let _ = struck.each_mut().map(raw);
        thread::sleep(Duration::from_millis(300));
        assert_eq!(struck.each_mut().map(raw), [[0; 0]; 2]);
    }

    /// The notes of the lanes come in blocks, one lane after the other.
    #[test]
    fn notes_wait_in_the_order_of_their_times() {
        let _alone = crate::alone();
        let mut player = player();
        let at = Instant::now() + LIMIT;
        for (lane, later) in [(0, 20), (1, 10), (2, 20), (3, 0)] {
            let at = at + Duration::from_millis(later);
            player.take(Event::Note(Note { feed: 1, at, lane, key: 60, velocity: 1 }));
        }
        assert_eq!(player.waiting.iter().map(|note| note.lane).collect::<Vec<_>>(), [3, 1, 0, 2]);
    }

    /// A device that says that it holds less than before does not turn the
    /// notes of a lane round: the release of one would end the next one.
    #[test]
    fn the_notes_of_a_lane_keep_their_order() {
        let mut instruments = Instruments::default();
        let mut feed = instruments.feed();
        let begin = Instant::now();
        let after = |ms| begin + Duration::from_millis(ms);
        for (ms, lane, key, velocity) in [(40, 0, 60, 0), (20, 0, 62, 90), (30, 1, 40, 90), (50, 0, 62, 0)] {
            feed.note(after(ms), lane, key, velocity);
        }
        let inbox = instruments.inbox.as_ref().unwrap();
        let times = inbox.try_iter().map(|event| match event {
            Event::Note(note) => note.at,
            _ => unreachable!("only notes were sent"),
        });
        assert_eq!(times.collect::<Vec<_>>(), [40, 40, 30, 50].map(after));
    }

    /// A port that is gone takes a release without an error, until the next
    /// look finds that it is gone. So it gets the release again.
    #[test]
    fn a_release_that_nobody_heard_is_sent_again() {
        let _alone = crate::alone();
        let folder = Folder::new("again");
        let (port, mut instrument) = folder.port("port");
        let mut player = player();
        let look = |player: &mut Player| player.take(Event::Ports(Vec::new()));
        player.take(Event::Tracks(tracks([on(&port, 0, None)])));
        player.strikes(1, 0, 59, 100);
        player.strikes(1, 0, 59, 0);
        assert!(player.outputs.owes(), "nobody knows yet whether it was there");
        look(&mut player);
        assert!(!player.outputs.owes());
        player.strikes(1, 0, 60, 100);
        assert_eq!(heard(&mut instrument), [0x90, 59, 100, 0x80, 59, 0, 0x90, 60, 100]);
        folder.unplug("port");
        player.strikes(1, 0, 60, 0);
        assert_eq!(heard(&mut instrument), [0x80, 60, 0], "here somebody sees what is lost");
        look(&mut player);
        assert!(lock(&player.seen).troubles.contains_key(&port));
        let (_, mut instrument) = folder.port("port");
        look(&mut player);
        assert_eq!(heard(&mut instrument), [0x80, 60, 0], "and not that of the note before");
        // It was reset at once, and lost that too. Then it stays.
        folder.unplug("port");
        look(&mut player);
        let (_, mut instrument) = folder.port("port");
        look(&mut player);
        assert_eq!(heard(&mut instrument), [0x80, 60, 0]);
        look(&mut player);
        look(&mut player);
        assert_eq!(heard(&mut instrument), [0; 0]);
        assert!(!player.outputs.owes());

        // The track goes back to its samples in such a moment.
        player.strikes(1, 0, 61, 100);
        folder.unplug("port");
        player.take(Event::Tracks(Box::default()));
        look(&mut player);
        for _ in 0..2 {
            let (_, mut instrument) = folder.port("port");
            look(&mut player);
            assert_eq!(heard(&mut instrument), [0x80, 61, 0]);
            assert!(player.outputs.owes());
            folder.unplug("port");
            look(&mut player);
        }
        let (_, mut instrument) = folder.port("port");
        look(&mut player);
        look(&mut player);
        assert_eq!(heard(&mut instrument), [0x80, 61, 0]);
        assert!(!player.outputs.owes());

        // Here the port says that it is gone, but only for the last one.
        player.take(Event::Tracks(tracks([on(&port, 0, None)])));
        for (key, velocity) in [(63, 90), (63, 0), (64, 90)] {
            player.strikes(1, 0, key, velocity);
        }
        drop(instrument);
        player.strikes(1, 0, 64, 0);
        let mut instrument = end(&port);
        look(&mut player);
        assert_eq!(heard(&mut instrument), [0x80, 63, 0, 0x80, 64, 0]);

        // The key is still down when the port goes.
        player.strikes(1, 0, 65, 90);
        look(&mut player);
        folder.unplug("port");
        look(&mut player);
        let (_, mut instrument) = folder.port("port");
        look(&mut player);
        assert_eq!(heard(&mut instrument), [0x80, 65, 0]);

        // The track went back to its samples a moment before.
        look(&mut player);
        player.strikes(1, 0, 66, 90);
        player.take(Event::Tracks(Box::default()));
        assert_eq!(heard(&mut instrument), [0x90, 66, 90, 0x80, 66, 0]);
        folder.unplug("port");
        look(&mut player);
        let (_, mut instrument) = folder.port("port");
        look(&mut player);
        assert_eq!(heard(&mut instrument), [0x80, 66, 0]);
    }

    /// The ports are looked for as long as one has not got its releases, also
    /// when no track plays on an instrument any more.
    #[test]
    fn a_port_that_comes_back_late_gets_its_releases() {
        let _alone = crate::alone();
        let folder = Folder::new("late");
        let (port, mut instrument) = folder.port("port");
        let mut instruments = Instruments::default();
        instruments.choose(*tracks([on(&port, 0, None)])).unwrap();
        let mut feed = instruments.feed();
        let until = |done: &mut dyn FnMut() -> bool| {
            let began = Instant::now();
            while !done() {
                assert!(began.elapsed() < LIMIT);
                thread::sleep(Duration::from_millis(5));
            }
        };
        until(&mut || {
            feed.note(Instant::now(), 0, 60, 100);
            !heard(&mut instrument).is_empty()
        });
        folder.unplug("port");
        until(&mut || instruments.seen().troubles.contains_key(&port));
        instruments.choose(Default::default()).unwrap();
        // The look that the choice asked for finds nothing either.
        thread::sleep(LOOK / 2);
        let (_, mut instrument) = folder.port("port");
        let mut told = Vec::new();
        until(&mut || {
            told.extend(heard(&mut instrument));
            !told.is_empty()
        });
        assert!(told.chunks(3).all(|off| off == [0x80, 60, 0]), "{told:?}");
    }

    #[test]
    fn two_tracks_strike_one_drum_in_turn() {
        let _alone = crate::alone();
        let folder = Folder::new("drum");
        let (port, mut instrument) = folder.port("port");
        let mut player = player();
        player.take(Event::Tracks(tracks([on(&port, 9, Some(36)), on(&port, 9, Some(36))])));
        player.strikes(1, 0, 60, 100);
        player.strikes(1, 1, 60, 50);
        assert_eq!(heard(&mut instrument), [0x99, 36, 100, 0x89, 36, 0, 0x99, 36, 50]);
        player.strikes(1, 0, 60, 0);
        assert_eq!(heard(&mut instrument), [0; 0], "it is the other one's now");
        player.strikes(1, 1, 60, 0);
        assert_eq!(heard(&mut instrument), [0x89, 36, 0]);
    }

    #[test]
    fn a_port_that_was_away_is_told_and_gets_its_releases_when_it_is_back() {
        let _alone = crate::alone();
        let folder = Folder::new("away");
        let (port, mut instrument) = folder.port("port");
        let mut player = player();
        let missing = "Keys that are not there";
        player.take(Event::Tracks(tracks([on(&port, 0, None), on(missing, 0, None)])));
        let troubles = |player: &Player| lock(&player.seen).troubles.clone();
        assert_eq!(troubles(&player), [(missing.into(), format!("{missing} is not plugged in."))].into());
        player.strikes(1, 0, 60, 100);
        assert_eq!(heard(&mut instrument), [0x90, 60, 100]);
        drop(instrument);
        player.strikes(1, 0, 60, 0);
        player.take(Event::Ports(Vec::new()));
        assert!(troubles(&player)[&port].contains("cannot be opened"));
        let mut instrument = end(&port);
        player.take(Event::Ports(Vec::new()));
        assert_eq!(troubles(&player).keys().collect::<Vec<_>>(), [missing]);
        player.strikes(1, 0, 61, 100);
        assert_eq!(heard(&mut instrument), [0x80, 60, 0, 0x90, 61, 100]);
    }

    /// Whoever plays only samples has no thread and no open port more.
    #[test]
    fn nothing_begins_before_an_instrument_is_wanted() {
        let mut instruments = Instruments::default();
        instruments.choose(Default::default()).unwrap();
        let feed = instruments.feed();
        assert!((0..8).all(|lane| feed.samples(lane) && !feed.plays(lane)));
        assert!(instruments.player.is_none() && instruments.look.is_none());
        assert_eq!(instruments.seen(), Seen::default());
    }
}
