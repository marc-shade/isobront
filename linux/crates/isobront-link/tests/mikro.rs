//! A model of the Maschine Mikro at one end and the recorder model from
//! `virtual_vs_midi.py` at the other. The real Mikro is never opened here.
use isobront_engine::{
    Control, Link as Status, Local, MikroMode, Motion, Page, Record, State, Value, velocity,
};
use isobront_link::{Desk, Link, MikroAt, Options, Sounds, Target, Wire, mikro_picture};
use isobront_proto::{Param, Strip};
use std::{
    fs,
    io::{self, BufRead, BufReader},
    path::PathBuf,
    process::{Child, Command as Process, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread::sleep,
    time::{Duration, Instant},
};

/// Bits in its first report, as the real one sent them on 2026-12-24.
const ENTER: u32 = 1 << 16;
const AHEAD: u32 = 1 << 5;
const PLAY: u32 = 1 << 3;
const REC: u32 = 1 << 2;
const MUTE: u32 = 1 << 24;
const PAD_MODE: u32 = 1 << 29;
/// Its own number of pad 3. It counts its rows from the top.
const THIRD: u16 = 14;
/// Places of lamps in the report with all of them.
const PLAY_LAMP: usize = 1 + 10;
const REC_LAMP: usize = 1 + 9;
const THIRD_LAMP: usize = 1 + 21;
const PAD_MODE_LAMP: usize = 1 + 13;
const BRIGHT: u8 = 31;

/// Its display has 64 rows of 128 dots, eight rows to a byte.
const DOTS: usize = 128 * 8;

struct Shown {
    lamps: Vec<u8>,
    /// The dots of its display, as the parts that it was sent left them.
    dots: Vec<u8>,
    pictures: usize,
    light: bool,
}

impl Default for Shown {
    fn default() -> Self {
        Self { lamps: Vec::new(), dots: vec![0; DOTS], pictures: 0, light: false }
    }
}

struct Model {
    reports: Receiver<Vec<u8>>,
    shown: Arc<Mutex<Shown>>,
    /// The report that was read last was not there when the read began.
    waited: bool,
}

impl Wire for Model {
    fn read(&mut self, report: &mut [u8], limit: Duration) -> io::Result<usize> {
        // As the kernel does: what it kept is there at once.
        let kept = self.reports.try_recv();
        self.waited = kept.is_err();
        match kept.or_else(|_| self.reports.recv_timeout(limit)) {
            // Nobody reads its reports for so many milliseconds.
            Ok(sent) if sent.first() == Some(&0) => {
                sleep(Duration::from_millis(sent[1].into()));
                self.read(report, limit)
            }
            Ok(sent) => {
                report[..sent.len()].copy_from_slice(&sent);
                Ok(sent.len())
            }
            Err(RecvTimeoutError::Timeout) => Ok(0),
            Err(RecvTimeoutError::Disconnected) => Err(io::Error::other("unplugged")),
        }
    }
    fn write(&mut self, report: &[u8]) -> io::Result<()> {
        let mut shown = self.shown.lock().unwrap();
        match report {
            [0x80, lamps @ ..] if lamps.len() == 60 => shown.lamps = report.into(),
            // Where the part begins and how big it is, then its dots.
            [0xE0, 0, 0, row, 0, 128, 0, rows, 0, dots @ ..] if dots.len() == usize::from(*rows) * 128 => {
                shown.dots[usize::from(*row) * 128..][..dots.len()].copy_from_slice(dots);
                shown.pictures += 1;
            }
            _ => panic!("the Mikro has no such report: {report:02X?}"),
        }
        Ok(())
    }
    fn light(&mut self, on: bool) -> io::Result<()> {
        self.shown.lock().unwrap().light = on;
        Ok(())
    }
    fn waited(&self) -> bool {
        self.waited
    }
}

/// The hands on it. It is plugged in again each time after it was pulled out.
struct Hands {
    cable: Arc<Mutex<Option<Sender<Vec<u8>>>>>,
    shown: Arc<Mutex<Shown>>,
}

impl Hands {
    fn new() -> (Self, MikroAt) {
        let hands = Self { cable: Arc::default(), shown: Arc::default() };
        let (cable, shown) = (hands.cable.clone(), hands.shown.clone());
        let next = move || {
            let (sender, reports) = mpsc::channel();
            *cable.lock().unwrap() = Some(sender);
            Some(Box::new(Model { reports, shown: shown.clone(), waited: true }) as Box<dyn Wire>)
        };
        (hands, MikroAt::Model(Box::new(next)))
    }

    fn send(&self, report: Vec<u8>) {
        self.cable.lock().unwrap().as_ref().unwrap().send(report).unwrap();
    }

    /// These are held from now on, and no others.
    fn hold(&self, buttons: u32) {
        self.send([&[1][..], &buttons.to_le_bytes(), &[0]].concat());
    }

    fn tap(&self, button: u32) {
        self.hold(button);
        self.hold(0);
    }

    /// One pad goes down and comes up again.
    fn strike(&self, index: u16) {
        for pressure in std::iter::repeat_n(1500, 3).chain(std::iter::repeat_n(0, 60)) {
            let words = (0..32).map(|i| (i % 16) << 12 | if i % 16 == index { pressure } else { 0 });
            self.send(std::iter::once(0x20).chain(words.flat_map(u16::to_le_bytes)).collect());
        }
    }

    fn pull_out(&self) {
        *self.cable.lock().unwrap() = None;
    }

    fn lamp(&self, at: usize) -> u8 {
        self.shown.lock().unwrap().lamps[at]
    }

    /// Its display has exactly the dots of this page.
    fn shows(&self, page: &Page) -> bool {
        self.shown.lock().unwrap().dots == mikro_picture(page)
    }
}

struct Bench {
    dir: PathBuf,
    recorder: Child,
}

impl Bench {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("isobront-mikro-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let script = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../conformance/recorder_pipe.py");
        let mut recorder = Process::new("python3")
            .args(["-B", script, "--rx"])
            .arg(dir.join("rx"))
            .arg("--tx")
            .arg(dir.join("tx"))
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(recorder.stdout.take().unwrap()).read_line(&mut line).unwrap();
        assert_eq!(line, "ready\n");
        Self { dir, recorder }
    }

    fn online(&self) -> Link {
        let link = Link::start(Options {
            target: Target::Pipes { rx: self.dir.join("tx"), tx: self.dir.join("rx") },
            runtime_dir: Some(self.dir.join("runtime")),
            settings: Some(self.dir.join("settings.json")),
            on_change: None,
        })
        .unwrap();
        until(&link, "all strips", |s| {
            s.link == Status::Online && s.strips.iter().all(|s| s[Param::FaderGroup] != Value::Unknown)
        });
        link
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        self.recorder.kill().unwrap();
        self.recorder.wait().unwrap();
        fs::remove_dir_all(&self.dir).unwrap();
    }
}

fn until(link: &Link, what: &str, check: impl Fn(&State) -> bool) {
    let start = Instant::now();
    while !check(&link.state()) {
        let state = link.state();
        assert!(start.elapsed() < Duration::from_secs(8), "no {what}: {} {:?}", state.notice, state.mikro);
        sleep(Duration::from_millis(5));
    }
}

/// The recorder's part of the state is there at once, the lamp a moment later.
fn soon(what: &str, check: impl Fn() -> bool) {
    let start = Instant::now();
    while !check() {
        assert!(start.elapsed() < Duration::from_secs(2), "no {what}");
        sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_press_reaches_the_recorder_and_its_answer_lights_the_lamp() {
    let bench = Bench::new();
    let link = bench.online();
    let (hands, at) = Hands::new();
    assert!(!link.state().mikro.open, "nobody uses it before a window asks for it");
    link.use_mikro(at);
    until(&link, "Mikro", |s| s.mikro.open);
    soon("light", || hands.shown.lock().unwrap().light);
    soon("glow", || !hands.shown.lock().unwrap().lamps.is_empty() && hands.lamp(PLAY_LAMP) != 0);
    assert_ne!(hands.lamp(PLAY_LAMP), BRIGHT);

    hands.tap(PLAY);
    until(&link, "play", |s| s.motion == Motion::Playing && s.motion_reported);
    soon("PLAY", || hands.lamp(PLAY_LAMP) == BRIGHT);
    let pictures = hands.shown.lock().unwrap().pictures;
    soon("time that runs", || hands.shown.lock().unwrap().pictures > pictures + 3);
    hands.tap(PLAY);
    until(&link, "stop", |s| s.motion == Motion::Stopped && s.motion_reported);
    soon("PLAY dark again", || hands.lamp(PLAY_LAMP) != BRIGHT);
    soon("the page of a recorder at rest", || hands.shows(&link.state().page()));
    assert!(!hands.shows(&Page::Text { lines: Vec::new(), foot: None }), "something is on it");

    // A pad in MUTE. It is lit while its track sounds.
    hands.tap(MUTE);
    soon("pads", || hands.lamp(THIRD_LAMP) == BRIGHT);
    hands.strike(THIRD);
    until(&link, "mute", |s| {
        s.strip(Strip::Track(2)).muted(Strip::Track(2)) == Value::Reported(true)
            && s.strip(Strip::Track(1)).muted(Strip::Track(1)) == Value::Reported(false)
    });
    soon("pad 3 dark", || hands.lamp(THIRD_LAMP) != BRIGHT);
}

#[test]
fn it_records_after_its_display_asked_and_enter_was_pressed() {
    let bench = Bench::new();
    let link = bench.online();
    let (hands, at) = Hands::new();
    link.use_mikro(at);
    until(&link, "Mikro", |s| s.mikro.open);
    hands.hold(REC);
    hands.strike(THIRD);
    until(&link, "arm", |s| s.armed() == 0b100);
    hands.hold(0);
    sleep(Duration::from_millis(100));
    assert!(link.state().question.is_none(), "it was held to arm a track");

    let before = link.state().page();
    soon("the page before the question", || hands.shows(&before));
    hands.tap(REC);
    until(&link, "question", |s| s.question.is_some() && s.tracks_checked);
    let asked = link.state().page();
    assert!(asked.text().starts_with("Record on track 3?"), "{}", asked.text());
    assert!(asked.text().ends_with("[ENTER starts it]"), "{}", asked.text());
    assert_ne!(mikro_picture(&asked), mikro_picture(&before));
    // The display has to name the track for a moment, with every dot of
    // that page.
    soon("the question on the display", || hands.shows(&asked));
    sleep(Duration::from_millis(600));
    assert!(hands.shows(&asked) && link.state().page() == asked);
    assert_eq!(link.state().record, Record::Off);
    hands.tap(ENTER);
    // The recorder says that it runs. That it writes can only be seen on it.
    until(&link, "recording", |s| {
        s.record == Record::Sent && s.motion == Motion::Playing && s.motion_reported
    });
    assert!(link.state().question.is_none());
    soon("REC", || hands.lamp(REC_LAMP) == BRIGHT);
    hands.tap(PLAY);
    until(&link, "stop", |s| s.motion == Motion::Stopped && s.record == Record::Off);
}

/// Nobody read its reports for a while, and ENTER was pressed meanwhile. That
/// press is as old as the loss, and a press that took it back can be among
/// what was lost. So it starts nothing.
#[test]
fn enter_from_before_lost_reports_records_nothing() {
    let bench = Bench::new();
    let link = bench.online();
    let (hands, at) = Hands::new();
    link.use_mikro(at);
    until(&link, "Mikro", |s| s.mikro.open);
    hands.hold(REC);
    hands.strike(THIRD);
    until(&link, "arm", |s| s.armed() == 0b100);
    hands.hold(0);
    sleep(Duration::from_millis(100));
    hands.tap(REC);
    until(&link, "question", |s| s.question.is_some() && s.tracks_checked);
    let asked = link.state().page();
    soon("the question on the display", || hands.shows(&asked));
    sleep(Duration::from_millis(600));

    hands.send(vec![0, 100]);
    hands.tap(ENTER);
    sleep(Duration::from_millis(1000));
    let state = link.state();
    assert_eq!((state.record, state.motion), (Record::Off, Motion::Stopped), "{}", state.notice);
    assert!(state.question.is_some(), "it still asks");

    // The question stood there for a moment since then, and ENTER is pressed now.
    hands.tap(ENTER);
    until(&link, "recording", |s| {
        s.record == Record::Sent && s.motion == Motion::Playing && s.motion_reported
    });
    hands.tap(PLAY);
    until(&link, "stop", |s| s.motion == Motion::Stopped && s.record == Record::Off);
}

#[test]
fn it_can_be_pulled_out_in_the_middle_of_a_press_and_comes_back() {
    let bench = Bench::new();
    let link = bench.online();
    let (hands, at) = Hands::new();
    link.use_mikro(at);
    until(&link, "Mikro", |s| s.mikro.open);
    hands.hold(AHEAD);
    until(&link, "winding", |s| s.motion == Motion::Shuttling);
    hands.pull_out();
    until(&link, "stop", |s| !s.mikro.open && s.motion == Motion::Stopped);
    // It is looked for once a second.
    until(&link, "Mikro again", |s| s.mikro.open);
    soon("lamps", || hands.lamp(PLAY_LAMP) != 0);
    assert_eq!(link.state().motion, Motion::Stopped);
    // The end of the program winds on neither, and leaves nothing lit.
    hands.hold(AHEAD);
    until(&link, "winding", |s| s.motion == Motion::Shuttling);
    drop(link);
    let shown = hands.shown.lock().unwrap();
    assert!(!shown.light && shown.lamps[1..].iter().all(|lamp| *lamp == 0));
    assert!(shown.dots.iter().all(|dots| *dots == 0), "and its display is empty");
    drop(shown);
    let link = bench.online();
    until(&link, "a recorder at rest", |s| s.motion == Motion::Stopped && s.motion_reported);
    let place = link.state().position;
    sleep(Duration::from_millis(400));
    assert_eq!(link.state().position, place);
}

#[test]
fn whether_it_is_used_and_its_mode_are_remembered() {
    let bench = Bench::new();
    let link = bench.online();
    let (hands, at) = Hands::new();
    link.use_mikro(at);
    until(&link, "Mikro", |s| s.mikro.open);
    hands.tap(MUTE);
    until(&link, "mode", |s| s.mikro.mode == MikroMode::Mute);
    link.control(Control::Mikro { on: false }).unwrap();
    until(&link, "end", |s| !s.mikro.open);
    soon("dark", || !hands.shown.lock().unwrap().light);
    sleep(Duration::from_millis(1200));
    assert!(!link.state().mikro.open, "it is left alone");
    drop(link);

    let link = bench.online();
    let (_hands, at) = Hands::new();
    link.use_mikro(at);
    sleep(Duration::from_millis(1200));
    let mikro = link.state().mikro.clone();
    assert_eq!((mikro.on, mikro.open, mikro.mode), (false, false, MikroMode::Mute));
    link.control(Control::Mikro { on: true }).unwrap();
    until(&link, "Mikro", |s| s.mikro.open);
}

/// An output for the pads. It plays the song when it is told to, and a
/// little behind the second sixteenth is heard all the time.
#[derive(Default)]
struct Output {
    played: Mutex<Vec<(u8, u8, u8)>>,
    songs: Mutex<Vec<bool>>,
}

impl Sounds for Output {
    fn play(&self, lane: u8, key: u8, velocity: u8) -> bool {
        self.played.lock().unwrap().push((lane, key, velocity));
        true
    }
    fn song(&self, play: bool) -> bool {
        self.songs.lock().unwrap().push(play);
        true
    }
    fn at(&self, _time: Instant) -> Local {
        let plays = self.songs.lock().unwrap().last() == Some(&true);
        let (heard, span) = (plays.then_some(8), plays.then_some((0, 384)));
        Local { open: true, heard, span, ..Local::default() }
    }
}

/// From the hands to the output, and into the song, through the threads
/// that a window has.
#[test]
fn a_strike_in_pad_mode_sounds_here_and_goes_into_the_song() {
    let bench = Bench::new();
    let link = bench.online();
    let (hands, at) = Hands::new();
    let output = Arc::new(Output::default());
    link.use_sounds(output.clone());
    link.use_mikro(at);
    until(&link, "Mikro", |s| s.mikro.open && s.mikro.local.open);
    hands.strike(THIRD);
    until(&link, "the track of pad 3", |s| s.selected == Strip::Track(2));
    assert!(output.played.lock().unwrap().is_empty(), "outside PAD MODE the pads are the recorder's");

    hands.tap(PAD_MODE);
    until(&link, "PAD MODE", State::pads);
    hands.tap(PLAY);
    soon("the song", || *output.songs.lock().unwrap() == [true]);
    hands.tap(REC);
    until(&link, "capture of a song that plays", |s| s.mikro.capture && s.mikro.local.span.is_some());
    // Its thread knows of the pads when their lamps are lit.
    soon("the lamp of PAD MODE", || hands.lamp(PAD_MODE_LAMP) == BRIGHT);
    hands.strike(THIRD);
    until(&link, "the strike in the song", |s| !s.session.song.notes(2, 0, 384).is_empty());
    let state = link.state();
    let notes = state.session.song.notes(2, 0, 384);
    assert_eq!((notes.len(), notes[0].start, notes[0].key), (1, 6, 60), "at the sixteenth that was heard");
    assert_eq!(*output.played.lock().unwrap(), [(2, 60, velocity(1500))]);
    assert_eq!(state.mikro.sound, 2, "pads 9 to 16 play the hats now");
    assert_ne!(state.motion, Motion::Playing, "PLAY was for the song here");
}
