//! A Maschine Mikro of the first generation: finds it, and turns its reports
//! into touches and what it is to show into its lamps and its display. What
//! a touch does and what is shown is decided by the engine.
//!
//! All numbers here were measured on a real one: see `linux/HARDWARE.md`.

mod font;
mod host;
mod picture;

pub use host::MikroHost;

use crate::{
    LinkError, MIKRO_LOCK, runtime_dir,
    worker::{Event, STALE, claim_alone},
};
use hidapi::{HidApi, HidDevice};
use isobront_engine::{Button, Drummed, Engine, Lamps, Local, Mikro as Used, Pads, Page, Strike, Touch};
use picture::{HEIGHT, PARTS, Picture, WIDTH};
use std::{
    ffi::CString,
    fs::{self, File},
    io,
    ops::{Deref, DerefMut},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError,
        mpsc::{self, Receiver, Sender, TryRecvError},
    },
    thread,
    time::{Duration, Instant},
};

/// Its USB numbers, as the kernel writes them.
const ID: &str = "HID_ID=0003:000017CC:00001110";
/// The second interface is for its firmware and is left alone.
const INTERFACE: &str = "/input0";

/// Reports from it: buttons and the knob, and the pads.
const HANDS: u8 = 0x01;
const PADS: u8 = 0x20;
/// Reports to it.
const LAMPS: u8 = 0x80;
const DOTS: u8 = 0xE0;
const SCREEN: u8 = 0xF8;
/// How long its reports are: the one with the pads, which is the longest, and
/// the one with the buttons and the knob.
const REPORT: usize = 65;
const HANDS_LONG: usize = 6;

fn odd(report: &[u8], long: usize) -> io::Error {
    io::Error::other(format!("it sent {} bytes where its report has {long}", report.len()))
}

/// The lamp of each button, as in [`Button::ALL`]. The knob has none.
const LAMP: [u8; 28] =
    [39, 38, 37, 36, 40, 41, 42, 43, 3, 2, 8, 1, 0, 4, 5, 6, 10, 9, 7, 11, 15, 14, 13, 12, 16, 17, 18, 19];
/// The warm light of each pad, and the blue one of pads 9 to 16.
const WARM: [u8; 16] = [23, 22, 21, 20, 27, 26, 25, 24, 47, 46, 45, 44, 51, 50, 49, 48];
const BLUE: [u8; 8] = [34, 35, 31, 29, 33, 32, 30, 28];

/// The bit of each button in the first report. Marc pressed each of them
/// once on 2026-12-24, in the order of the lamp that was lit.
const BUTTONS: [(u32, Button); Button::COUNT] = [
    (0, Button::Shift),
    (1, Button::Erase),
    (2, Button::Rec),
    (3, Button::Play),
    (4, Button::Grid),
    (5, Button::Ahead),
    (6, Button::Back),
    (7, Button::Restart),
    (11, Button::Knob),
    (12, Button::NoteRepeat),
    (13, Button::Group),
    (14, Button::Sampling),
    (15, Button::Browse),
    (16, Button::Enter),
    (17, Button::Next),
    (18, Button::Previous),
    (19, Button::Nav),
    (20, Button::Main),
    (21, Button::F3),
    (22, Button::F2),
    (23, Button::F1),
    (24, Button::Mute),
    (25, Button::Solo),
    (26, Button::Select),
    (27, Button::Duplicate),
    (28, Button::View),
    (29, Button::PadMode),
    (30, Button::Pattern),
    (31, Button::Scene),
];
/// Which pad each of the Mikro's own numbers is. It counts its rows from the
/// top, and the pads are numbered from the lower left.
const PAD: [u8; 16] = [12, 13, 14, 15, 8, 9, 10, 11, 4, 5, 6, 7, 0, 1, 2, 3];
/// A pad is struck from this pressure on. One that nobody touches says 0, and
/// the softest of Marc's strikes began near 200 and rose from there.
const STRUCK: u16 = 200;
/// Below this it was let go, if it stays there for so many looks.
const LET_GO: u16 = 100;
const QUIET: u8 = 25;
/// A strike is as hard as the highest of its first values: the one that
/// tells it, and this many more. A report has two of each pad, so they come
/// in three reports, which is 4 ms.
const RISE: u8 = 6;

/// How long one look at the reports waits. The pads send one every 1.3 ms.
const LOOK: Duration = Duration::from_millis(5);
/// One that ends sooner than this after it was opened does not work.
const WORKS: Duration = Duration::from_secs(3);
/// The display takes a new picture this often at most.
const PICTURE: Duration = Duration::from_millis(50);
/// The kernel has room for 64 reports and keeps 63 of them, which is 84 ms
/// of them. When more than that wait there the later ones are lost, and a
/// button's release can be one of them. So nothing counts any more once
/// this much time of them can wait: after one long time without a look, or
/// after several shorter ones.
const GAP: Duration = Duration::from_millis(60);
/// How long a report of its buttons can come behind an answer and be older
/// than it. This is not measured: its pads come every 1.3 ms, and a report
/// of the buttons waits for no more than a few of them.
const LAG: Duration = Duration::from_millis(25);
const KEPT: usize = 64;
/// The pads send a report every 1.33 ms. It is taken for a little less, so
/// that what waits in the kernel is never taken for less than it is.
const PERIOD: Duration = Duration::from_micros(1250);
/// Its thread looks every few milliseconds. One that did not for this long
/// is stuck, and cannot hear that a button was let go.
const STALLED: Duration = Duration::from_millis(100);
/// A real one that sends nothing for so long does not work any more.
const SILENT: Duration = Duration::from_secs(1);
/// How long the end of the program waits for it to go dark.
const LAST: Duration = Duration::from_millis(500);
/// One that is not dark after so long does not take its reports.
const STUCK: Duration = Duration::from_secs(2);

/// What plays the pads and the Tracker's song on this computer. The Mikro's
/// thread gives it a strike before anybody else hears of it, so nothing here
/// may wait.
pub trait Sounds: Send + Sync {
    /// A strike on this lane and key. Velocity 0 lets the note go. False if
    /// no output took it.
    fn play(&self, lane: u8, key: u8, velocity: u8) -> bool;
    /// The song from its start, or the end of what plays.
    /// False if no output took it. The end is told again and again while the
    /// recorder records, until [`at`](Self::at) gives no round any more.
    fn song(&self, play: bool) -> bool;
    /// What is open, and which tick of the song was heard at this time. A
    /// pass that plays into the recorder is not told here.
    fn at(&self, time: Instant) -> Local;
}

/// How the reports get to it and from it.
pub trait Wire: Send {
    /// Waits for a report for at most `limit`, and returns how long it is: 0
    /// if none came.
    fn read(&mut self, report: &mut [u8], limit: Duration) -> io::Result<usize>;
    /// The whole report, or an error.
    fn write(&mut self, report: &[u8]) -> io::Result<()>;
    /// The light behind the display. It is off until it was set once.
    fn light(&mut self, on: bool) -> io::Result<()>;
    /// How long it can send nothing while it works. A real one sends its
    /// pads all the time. A model says nothing until it is touched.
    fn quiet(&self) -> Option<Duration> {
        None
    }
    /// False if the report that was read last had waited in the kernel. Then
    /// more can wait there, and they are older than they seem. A model that
    /// keeps nothing says true.
    fn waited(&self) -> bool {
        true
    }
    /// When the last read found that nothing waited in the kernel, if it
    /// knows. The read can come back long after that, and what was sent
    /// meanwhile waits there.
    fn found_empty(&self) -> Option<Instant> {
        None
    }
    /// Asks it which buttons are down and where its knob stands: its report
    /// with them, as they are now. None if it does not answer. A model that
    /// is not asked says None.
    fn ask(&mut self) -> Option<[u8; HANDS_LONG]> {
        None
    }
}

/// Opens the one that was found. That can take a while, so its thread does it.
type Opener = Box<dyn FnOnce() -> Result<Box<dyn Wire>, String> + Send>;

/// Gives a model of it each time it is asked for one. None: it is not
/// plugged in.
type Models = Box<dyn FnMut() -> Option<Box<dyn Wire>> + Send>;

/// Where the Mikro is.
pub enum MikroAt {
    /// Wherever it is plugged in. One program at a time has it: while it is
    /// open, `mikro.lock` in [`runtime_dir`] is locked.
    Usb,
    /// A model of it. It is asked for again after each one that ended.
    Model(Models),
    /// A model that one program at a time has, as the real one. Its lock is
    /// in this folder.
    OneUser(PathBuf, Models),
}

struct Usb {
    device: HidDevice,
    /// When the last read found nothing that the kernel had kept, if it did.
    empty: Option<Instant>,
}

impl Usb {
    fn open(path: &Path) -> Result<Self, String> {
        let name = CString::new(path.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
        let api = HidApi::new().map_err(|e| e.to_string())?;
        let device = api.open_path(&name).map_err(|e| e.to_string())?;
        Ok(Self { device, empty: None })
    }
}

impl Wire for Usb {
    fn read(&mut self, report: &mut [u8], limit: Duration) -> io::Result<usize> {
        // What the kernel kept is there at once.
        let kept = self.device.read_timeout(report, 0).map_err(io::Error::other)?;
        self.empty = (kept == 0).then(Instant::now);
        if kept > 0 {
            return Ok(kept);
        }
        self.device.read_timeout(report, limit.as_millis() as i32).map_err(io::Error::other)
    }

    fn write(&mut self, report: &[u8]) -> io::Result<()> {
        match self.device.write(report).map_err(io::Error::other)? {
            taken if taken == report.len() => Ok(()),
            taken => Err(io::Error::other(format!("it took {taken} of {} bytes", report.len()))),
        }
    }

    fn light(&mut self, on: bool) -> io::Result<()> {
        self.device.send_feature_report(&screen(on)).map_err(io::Error::other)
    }

    fn quiet(&self) -> Option<Duration> {
        Some(SILENT)
    }

    fn waited(&self) -> bool {
        self.empty.is_some()
    }

    fn found_empty(&self) -> Option<Instant> {
        self.empty
    }

    fn ask(&mut self) -> Option<[u8; HANDS_LONG]> {
        asked(|room| self.device.get_input_report(room).ok())
    }
}

/// What it answers when it is asked which buttons are down. `get` asks it
/// and says how many bytes came. It answers a request that it does not know
/// with the 11 bytes of its screen setting, and an answer that is longer
/// than the room for it ends all its answers until it is plugged in again.
/// So there is room for its longest report.
fn asked(get: impl FnOnce(&mut [u8]) -> Option<usize>) -> Option<[u8; HANDS_LONG]> {
    let mut room = [0; REPORT];
    room[0] = HANDS;
    let length = get(&mut room)?;
    room[..length.min(REPORT)].try_into().ok()
}

/// Light and contrast, each from 0 to 100, between numbers that never change.
const fn screen(on: bool) -> [u8; 11] {
    [SCREEN, 0x80, 0, 0x40, 0, 1, 0, 1, if on { 80 } else { 0 }, 42, 0]
}

/// The path of the one that is plugged in.
fn find(devices: &Path) -> Option<PathBuf> {
    let is_it = |name: &std::ffi::OsStr| {
        let told = fs::read_to_string(devices.join(name).join("device/uevent")).unwrap_or_default();
        let has = |wanted: &dyn Fn(&str) -> bool| told.lines().any(wanted);
        has(&|line| line == ID) && has(&|line| line.starts_with("HID_PHYS=") && line.ends_with(INTERFACE))
    };
    let mut names: Vec<_> = fs::read_dir(devices).ok()?.flatten().map(|e| e.file_name()).collect();
    names.sort();
    names.into_iter().find(|name| is_it(name)).map(|name| Path::new("/dev").join(name))
}

// ---- reports ----

/// Whether this button is one of those that are down.
fn among(down: u32, button: Button) -> bool {
    BUTTONS.iter().any(|(bit, it)| *it == button && down >> bit & 1 != 0)
}

/// What the hands did, from one report to the next.
#[derive(Default)]
struct Hands {
    down: u32,
    /// The place of the knob, from 0 to 15. It is not known before it moved.
    knob: Option<u8>,
    struck: [bool; 16],
    /// How many looks a pad was quiet since it was let go.
    quiet: [u8; 16],
    /// A pad that was struck just now: how many of its values still count,
    /// and the highest so far.
    rising: [Option<(u8, u16)>; 16],
    /// The pads whose strike is as hard as this, since the last time anybody
    /// took these.
    peaks: Vec<(u8, u16)>,
}

impl Hands {
    /// Reports were lost. It says its buttons and its knob only when they
    /// change, so nobody knows them now: no button counts as held until a
    /// report shows it down, and the knob is somewhere. The pads are in each
    /// of their reports.
    const fn forget(&mut self) {
        (self.down, self.knob) = (0, None);
    }

    /// Whether the last report with the buttons had this one down.
    fn holds(&self, button: Button) -> bool {
        among(self.down, button)
    }

    /// It answered which buttons are down now and where its knob is. No
    /// report said that since it forgot them. A button that was up before
    /// reports were lost went down meanwhile: it is found, and held from
    /// now on. One that was down before can be held since then, and that is
    /// no press of it. It stays as unknown as it was. Gives what is down.
    fn answered(&mut self, report: &[u8; HANDS_LONG], before: u32, mut found: impl FnMut(Button)) -> u32 {
        let [_, a, b, c, d, knob] = *report;
        let down = u32::from_le_bytes([a, b, c, d]);
        (self.down, self.knob) = (down & !before, Some(knob & 15));
        for (bit, button) in BUTTONS {
            if self.down >> bit & 1 != 0 {
                found(button);
            }
        }
        down
    }

    /// A report of another length than it sends is none. Then nobody knows
    /// what is held, and that is an error.
    fn hear(&mut self, report: &[u8], mut touched: impl FnMut(Touch)) -> io::Result<()> {
        match report {
            [HANDS, ..] if report.len() != HANDS_LONG => return Err(odd(report, HANDS_LONG)),
            [PADS, ..] if report.len() != REPORT => return Err(odd(report, REPORT)),
            [HANDS, a, b, c, d, knob] => {
                let down = u32::from_le_bytes([*a, *b, *c, *d]);
                let changed = std::mem::replace(&mut self.down, down) ^ down;
                for (bit, button) in BUTTONS {
                    if changed >> bit & 1 != 0 {
                        let press = down >> bit & 1 != 0;
                        touched(if press { Touch::Press(button) } else { Touch::Release(button) });
                    }
                }
                self.turn(knob & 15, touched);
            }
            [PADS, words @ ..] => {
                for word in words.as_chunks::<2>().0 {
                    let word = u16::from_le_bytes(*word);
                    self.press((word >> 12) as u8, word & 0xFFF, &mut touched);
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// The knob counts round and round. The shorter way is the one it went.
    fn turn(&mut self, place: u8, mut touched: impl FnMut(Touch)) {
        if let Some(before) = self.knob.replace(place) {
            let steps = place.wrapping_sub(before) & 15;
            let steps = if steps > 8 { steps as i8 - 16 } else { steps as i8 };
            if steps != 0 {
                touched(Touch::Turn(steps));
            }
        }
    }

    /// `index` is as the Mikro counts them.
    fn press(&mut self, index: u8, pressure: u16, touched: &mut impl FnMut(Touch)) {
        let pad = PAD[usize::from(index)];
        if let Some((left, highest)) = self.rising[usize::from(index)].take() {
            let highest = highest.max(pressure);
            if left > 1 {
                self.rising[usize::from(index)] = Some((left - 1, highest));
            } else {
                self.peaks.push((pad, highest));
            }
        }
        let (struck, quiet) = (&mut self.struck[usize::from(index)], &mut self.quiet[usize::from(index)]);
        if !*struck && pressure >= STRUCK {
            (*struck, *quiet) = (true, 0);
            self.rising[usize::from(index)] = Some((RISE, pressure));
            touched(Touch::Hit { pad, pressure });
        } else if *struck {
            *quiet = if pressure < LET_GO { *quiet + 1 } else { 0 };
            if *quiet >= QUIET {
                *struck = false;
                touched(Touch::Lift(pad));
            }
        }
    }
}

/// The report with the light of all lamps.
fn lamps(lamps: &Lamps) -> [u8; 61] {
    let mut report = [0; 61];
    report[0] = LAMPS;
    let buttons = LAMP.iter().zip(&lamps.buttons);
    for (lamp, light) in buttons.chain(WARM.iter().zip(&lamps.warm)).chain(BLUE.iter().zip(&lamps.blue)) {
        report[1 + usize::from(*lamp)] = (*light).min(31);
    }
    report
}

/// The report with a part of the picture: where it begins, how wide it is and
/// how many rows of eight dots it has, then the dots.
fn dots(picture: &Picture, part: usize) -> Vec<u8> {
    let rows = HEIGHT / 8 / PARTS;
    let mut report = vec![DOTS];
    for number in [0, part * rows, WIDTH, rows] {
        report.extend((number as u16).to_le_bytes());
    }
    report.extend(picture.part(part));
    report
}

/// The dots that its display has while it shows this page: a byte for each
/// eight dots below each other, 128 of them a row, from the top down. A model
/// of it compares with this what it was sent.
pub fn picture(page: &Page) -> Vec<u8> {
    let picture = Picture::of(page);
    (0..PARTS).flat_map(|part| picture.part(part).to_vec()).collect()
}

// ---- the thread ----

/// What it is to show, from the engine.
#[derive(Clone)]
struct Wanted {
    lamps: Lamps,
    /// Counts the pages.
    number: u64,
    page: Option<Page>,
    /// The question that the page is about. The same words for another
    /// question are another page.
    about: Option<u64>,
    /// Its pads play the Tracker's sounds, and pads 9 to 16 this one when
    /// they begin to. None: the pads are the recorder's.
    pads: Option<u8>,
    /// Since when it is to go dark. Nobody asks it anything more.
    ends: Option<Instant>,
    /// When its thread looked last. Only the thread writes this.
    alive: Instant,
    /// Its thread does not know whether ENTER is up, so a press of it that
    /// comes now is no yes. Only the thread writes this.
    unsure: bool,
    /// Its first report could not be read. Only the thread writes this.
    broken: bool,
}

/// What it shows.
struct Shown {
    lamps: Option<Lamps>,
    parts: [Option<Vec<u8>>; PARTS],
}

pub(crate) enum Said {
    /// It is open, and it was read once.
    Opened,
    /// It could not be opened.
    Failed(String),
    /// And when it was touched: this can wait a while until it is heard.
    Touched(Touch, Instant),
    /// Reports were lost. Which buttons are held is not known any more, and
    /// what was touched until all is read that the kernel kept is not told.
    LetGo,
    /// PLAY or REC went down in what the kernel kept, and not before then.
    /// It is not told as a touch. It can still end a recording.
    Late(Button, Instant),
    /// The display begins to change.
    Drawing,
    /// This page is on the display, since then.
    Drawn(Page, Instant),
    /// What the hands did on pads that play the Tracker's sounds: whether an
    /// output took it, and the tick of the song that was heard then.
    Drummed {
        drummed: Drummed,
        sounded: bool,
        heard: Option<u32>,
    },
    Gone(String),
    /// It is gone by a mistake of this program.
    Panicked,
}

/// The pads while they play the Tracker's sounds. Its thread plays what
/// they do at once, and the engine hears of it afterwards.
struct Drums {
    pads: Pads,
    /// When each pad was struck, until it is known how hard.
    began: [Option<Instant>; 16],
}

impl Drums {
    /// SHIFT and ERASE count as the hands hold them.
    fn new(sound: u8, hands: &Hands) -> Self {
        let mut pads = Pads::new(sound);
        for button in [Button::Shift, Button::Erase] {
            pads.pressed(button, hands.holds(button));
        }
        Self { pads, began: [None; 16] }
    }

    /// A touch that was told at `at`. Gives the note that ends with it.
    fn touched(&mut self, touch: Touch, at: Instant) -> Option<Drummed> {
        match touch {
            Touch::Press(button) | Touch::Found(button) => self.pads.pressed(button, true),
            Touch::Release(button) => self.pads.pressed(button, false),
            Touch::Hit { pad, .. } => {
                if let Some(began) = self.began.get_mut(usize::from(pad)) {
                    *began = Some(at);
                }
            }
            Touch::Lift(pad) => return self.pads.lifted(pad),
            Touch::Turn(_) => {}
        }
        None
    }

    /// It is known how hard this pad was struck. Gives what that plays and
    /// when the strike began. A strike that was not told while the pads
    /// played, or from before reports were lost, plays nothing.
    fn struck(&mut self, pad: u8, highest: u16) -> Option<(Vec<Drummed>, Instant)> {
        let began = self.began.get_mut(usize::from(pad))?.take()?;
        Some((self.pads.struck(pad, highest), began))
    }

    /// Nobody knows any more what is down. Gives the notes that end with that.
    fn let_go(&mut self) -> Vec<Drummed> {
        self.began = [None; 16];
        self.pads.let_go()
    }
}

/// Plays what the pads did. Gives what is told of it: whether an output took
/// it, and the tick of the song that was heard at `at`.
fn play(drummed: Drummed, at: Instant, sounds: Option<&dyn Sounds>) -> Said {
    let sounded = match drummed {
        Drummed::Struck(Strike { lane, key, velocity, .. }) => {
            sounds.is_some_and(|sounds| sounds.play(lane, key, velocity))
        }
        Drummed::Lifted { lane, key, .. } => sounds.is_some_and(|sounds| sounds.play(lane, key, 0)),
        Drummed::Erase { .. } => false,
    };
    let heard = sounds.and_then(|sounds| sounds.at(at).heard);
    Said::Drummed { drummed, sounded, heard }
}

fn run(
    wire: &mut dyn Wire,
    wanted: &Mutex<Wanted>,
    sounds: Option<&dyn Sounds>,
    mut say: impl FnMut(Said),
) -> io::Result<()> {
    let mut drums = None;
    let over = follow(wire, wanted, sounds, &mut drums, &mut say);
    // However it ended: nobody hears any more that a pad is let go.
    for drummed in drums.iter_mut().flat_map(Drums::let_go) {
        say(play(drummed, Instant::now(), sounds));
    }
    over?;
    wire.write(&lamps(&Lamps::default()))?;
    for part in 0..PARTS {
        wire.write(&dots(&Picture::EMPTY, part))?;
    }
    wire.light(false)
}

/// Reads its reports and writes what it is to show, until it is to end and
/// what it sent before that is read.
fn follow(
    wire: &mut dyn Wire,
    wanted: &Mutex<Wanted>,
    sounds: Option<&dyn Sounds>,
    drums: &mut Option<Drums>,
    say: &mut impl FnMut(Said),
) -> io::Result<()> {
    let mut hands = Hands::default();
    let mut shown = Shown { lamps: None, parts: [const { None }; PARTS] };
    let mut drawing: Option<(Page, Picture, usize)> = None;
    let (mut drawn, mut began) = (0, None::<Instant>);
    let mut report = [0; REPORT];
    wire.light(true)?;
    let (mut looked, mut heard) = (Instant::now(), Instant::now());
    // How much time of its reports can wait in the kernel.
    let mut behind = Duration::ZERO;
    // How many of the next reports the kernel can have kept from before it
    // lost some.
    let mut kept = 0;
    // When all that it had sent was read and told the last time.
    let mut told = looked;
    // Since when nobody knows whether ENTER is up: no report said which
    // buttons are down since it was opened, or since reports were lost. One
    // that is found down then can have been down all that time.
    let mut unsure = Some(looked);
    // How many of those that the kernel kept were read, and whether one of
    // them said which buttons are down.
    let (mut read, mut seen) = (0, false);
    // It is to be asked which buttons are down: when it is opened, and when
    // reports were lost and all that the kernel kept is read. One that
    // takes long to answer is not asked again.
    let (mut owed, mut answers) = (true, true);
    // What it answered, and when. That counts only if no report of its
    // buttons comes for a while: such a report can be older than the answer
    // or newer, and it says all of it by itself.
    let mut answer: Option<([u8; HANDS_LONG], Instant)> = None;
    // The buttons that were down before reports were lost, or before it was
    // opened, and that no report has shown since.
    let mut earlier = u32::MAX;
    let mut works = false;
    loop {
        let before = Instant::now();
        let outcome = wire.read(&mut report, LOOK);
        if !works {
            // Not before it was read once: who waits for the Mikro takes this
            // for the answer, and one that is broken fails here.
            works = true;
            wanted.lock().unwrap_or_else(PoisonError::into_inner).broken = outcome.is_err();
            say(Said::Opened);
        }
        let length = outcome?;
        let since = looked.elapsed();
        looked = Instant::now();
        // The kernel kept nothing when the read looked. The read can have
        // come back long after that, and what was sent meanwhile waits there.
        let empty = wire.waited().then(|| wire.found_empty().unwrap_or(before));
        behind = match empty {
            Some(found) => looked.saturating_duration_since(found),
            None => behind + since,
        };
        // No more than the kernel keeps can wait there.
        behind = behind.min(PERIOD * KEPT as u32);
        if length == REPORT {
            behind = behind.saturating_sub(PERIOD);
        }
        if length > 0 {
            heard = looked;
        } else if wire.quiet().is_some_and(|limit| heard.elapsed() > limit) {
            return Err(io::Error::other("it sends nothing any more"));
        }
        // While it reads what was kept, only another long time adds to that.
        if since > GAP || (kept == 0 && behind > GAP) {
            if kept == 0 {
                say(Said::LetGo);
                // The release of a pad can be among what was lost.
                for drummed in drums.iter_mut().flat_map(Drums::let_go) {
                    say(play(drummed, looked, sounds));
                }
                (read, seen) = (0, false);
                earlier |= hands.down;
                // What it answered is from before the loss. It is asked
                // again when all that was kept is read.
                (owed, answer) = (answers, None);
            } else {
                // More were lost while it read these.
                read = KEPT;
            }
            kept = KEPT;
        } else if kept > 0 && (length == 0 || wire.waited()) {
            // None waits in the kernel any more, so this one is new.
            kept = 0;
            // The kernel loses reports only when it keeps as many as it can.
            // With fewer than that all of them were read, and the last one
            // with the buttons is true.
            let all = read < KEPT - 1 && (seen || unsure.is_none());
            unsure = if all && !hands.holds(Button::Enter) { None } else { unsure.or(Some(told)) };
            hands.forget();
        }
        if kept == 0 {
            // ENTER that is found down is as old as the time since when
            // nobody knows. It is told first: what is that old lets go of
            // all that is held, and the rest of this report is new.
            let (mut new, mut all) = (Vec::new(), Vec::new());
            hands.hear(&report[..length], |touch| {
                all.push(touch);
                match unsure {
                    Some(since) if touch == Touch::Press(Button::Enter) => say(Said::Touched(touch, since)),
                    Some(_) => new.push(touch),
                    None => say(Said::Touched(touch, looked)),
                }
            })?;
            for touch in new {
                say(Said::Touched(touch, looked));
            }
            for touch in all {
                if let Some(lifted) = drums.as_mut().and_then(|drums| drums.touched(touch, looked)) {
                    say(play(lifted, looked, sounds));
                }
            }
            if report[..length].first() == Some(&HANDS) {
                // It said all of it by itself.
                (unsure, owed, answer, earlier) = (None, false, None, 0);
            }
            if let Some(found) = empty {
                told = found;
            }
            // All that it sent before it answered is read by then.
            let due =
                |asked: Instant| empty.is_some_and(|found| found.saturating_duration_since(asked) >= LAG);
            if owed {
                owed = false;
                let began = Instant::now();
                answer =
                    wire.ask().filter(|report| report[0] == HANDS).map(|report| (report, Instant::now()));
                // Nobody looks meanwhile, and reports are lost when that takes long.
                answers = began.elapsed() <= GAP / 2;
            } else if let Some((report, _)) = answer.take_if(|(_, asked)| due(*asked)) {
                let mut found = Vec::new();
                let down = hands.answered(&report, earlier, |button| found.push(Touch::Found(button)));
                for touch in found {
                    say(Said::Touched(touch, looked));
                    // SHIFT and ERASE that are found down count for the pads.
                    if let Some(drums) = drums.as_mut() {
                        drums.touched(touch, looked);
                    }
                }
                earlier &= down;
                // ENTER that can be down since before the loss is as unknown as it was.
                if !among(earlier, Button::Enter) {
                    unsure = None;
                }
            }
        } else {
            // From before the loss: it is old, and a press in it can have
            // lost its release. The pads are followed, and no touch is told.
            // But PLAY and REC end a recording, and that must not be lost.
            hands.hear(&report[..length], |touch| {
                if let Touch::Press(button @ (Button::Play | Button::Rec)) = touch {
                    say(Said::Late(button, told));
                }
            })?;
            read += 1;
            seen |= report[..length].first() == Some(&HANDS);
            kept -= 1;
            if kept == 0 {
                // As many as the kernel keeps: it can have lost others.
                unsure = unsure.or(Some(told));
                hands.forget();
            }
        }
        let (ends, lit, number, page, pads) = {
            let mut wanted = wanted.lock().unwrap_or_else(PoisonError::into_inner);
            wanted.alive = looked;
            wanted.unsure = unsure.is_some();
            let due = drawing.is_none()
                && wanted.number != drawn
                && began.is_none_or(|began| began.elapsed() >= PICTURE);
            let page = wanted.page.clone().filter(|_| due);
            (wanted.ends, wanted.lamps, wanted.number, page, wanted.pads)
        };
        // A strike is played as soon as it is known how hard it is. None is at
        // the end: nobody would play any more that its pad is let go.
        for (pad, highest) in hands.peaks.drain(..) {
            let drums = drums.as_mut().filter(|_| ends.is_none());
            let Some((played, began)) = drums.and_then(|drums| drums.struck(pad, highest)) else {
                continue;
            };
            for drummed in played {
                say(play(drummed, began, sounds));
            }
        }
        if let Some(since) = ends {
            // What it sent until then can wait behind the reports of its pads.
            // All of that is read when the kernel kept nothing at a look since
            // then. One that never stops sending ends all the same: what waits
            // for longer than this counts as lost.
            if empty.is_some_and(|found| found >= since) || since.elapsed() > GAP {
                return Ok(());
            }
            continue;
        }
        if let Some(sound) = pads {
            drums.get_or_insert_with(|| Drums::new(sound, &hands));
        } else if let Some(mut over) = drums.take() {
            // The pads are the recorder's again, and nothing sounds on.
            for drummed in over.let_go() {
                say(play(drummed, looked, sounds));
            }
        }
        // One report at a time, so that no touch waits for a whole picture.
        if shown.lamps != Some(lit) {
            wire.write(&lamps(&lit))?;
            shown.lamps = Some(lit);
            continue;
        }
        if let Some(page) = page {
            let picture = Picture::of(&page);
            drawing = Some((page, picture, 0));
            (drawn, began) = (number, Some(Instant::now()));
            say(Said::Drawing);
        }
        let Some((_, picture, part)) = &mut drawing else { continue };
        while *part < PARTS && shown.parts[*part].as_deref() == Some(picture.part(*part)) {
            *part += 1;
        }
        if *part < PARTS {
            wire.write(&dots(picture, *part))?;
            shown.parts[*part] = Some(picture.part(*part).into());
            *part += 1;
        }
        if *part == PARTS
            && let Some((page, ..)) = drawing.take()
        {
            say(Said::Drawn(page, Instant::now()));
        }
    }
}

/// A wire that one program at a time has.
struct Locked {
    /// The first of the two, so that it is closed before the lock is free.
    wire: Box<dyn Wire>,
    _lock: Arc<File>,
}

impl Wire for Locked {
    fn read(&mut self, report: &mut [u8], limit: Duration) -> io::Result<usize> {
        self.wire.read(report, limit)
    }

    fn write(&mut self, report: &[u8]) -> io::Result<()> {
        self.wire.write(report)
    }

    fn light(&mut self, on: bool) -> io::Result<()> {
        self.wire.light(on)
    }

    fn quiet(&self) -> Option<Duration> {
        self.wire.quiet()
    }

    fn waited(&self) -> bool {
        self.wire.waited()
    }

    fn found_empty(&self) -> Option<Instant> {
        self.wire.found_empty()
    }

    fn ask(&mut self) -> Option<[u8; HANDS_LONG]> {
        self.wire.ask()
    }
}

/// What opens the one that was found, and its lock if it has one.
type Found = (Opener, Option<Arc<File>>);

/// Keeps the lock for as long as what this opens is open.
fn with_lock(lock: Arc<File>, open: Opener) -> Found {
    let held = lock.clone();
    (Box::new(move || Ok(Box::new(Locked { wire: open()?, _lock: held }))), Some(lock))
}

/// The lock in this folder, if this program does not have it already.
fn mikro_lock(dir: &Path, held: Option<Arc<File>>) -> Result<Arc<File>, LinkError> {
    held.map_or_else(|| claim_alone(dir, MIKRO_LOCK).map(Arc::new), Ok)
}

/// The real one, if it is among these devices. Its lock is in `dir`.
fn usb(
    devices: &Path,
    dir: Result<PathBuf, LinkError>,
    held: Option<Arc<File>>,
) -> Option<Result<Found, LinkError>> {
    let path = find(devices)?;
    let lock = dir.and_then(|dir| mikro_lock(&dir, held));
    Some(lock.map(|lock| {
        let open = move || {
            let opened = Usb::open(&path).map(|usb| Box::new(usb) as Box<dyn Wire>);
            opened.map_err(|why| format!("{}: {why}", path.display()))
        };
        with_lock(lock, Box::new(open))
    }))
}

/// None while there is none. `held` is its lock, when this program has it.
fn plugged_in(at: &mut MikroAt, held: Option<Arc<File>>) -> Option<Result<Found, LinkError>> {
    match at {
        MikroAt::Usb => usb(Path::new("/sys/class/hidraw"), runtime_dir(), held),
        MikroAt::Model(next) => {
            let wire = next()?;
            Some(Ok((Box::new(move || Ok(wire)), None)))
        }
        MikroAt::OneUser(dir, next) => match mikro_lock(dir, held) {
            Ok(lock) => {
                let wire = next()?;
                Some(Ok(with_lock(lock, Box::new(move || Ok(wire)))))
            }
            Err(why) => Some(Err(why)),
        },
    }
}

/// Its thread. Nothing here waits for the USB: the thread that asks is the
/// one that sends to the recorder.
pub(crate) struct Open {
    wanted: Arc<Mutex<Wanted>>,
    /// Closed at its other end when the thread is over.
    over: Receiver<()>,
    /// It said that it is open and works.
    works: bool,
    /// Its thread has this too, until the wire is closed. When it is given
    /// away, the lock goes with it from here.
    lock: Option<Arc<File>>,
}

/// The Mikro's thread has this until it ends, whichever way.
struct Running {
    generation: u64,
    events: Sender<Event>,
    /// Closed behind all that was said.
    _over: Sender<()>,
}

impl Drop for Running {
    fn drop(&mut self) {
        if thread::panicking() {
            // Nobody else says that it is gone. The wire is closed by now.
            _ = self.events.send(Event::Mikro(self.generation, Said::Panicked));
        }
    }
}

impl Open {
    fn new(
        open: Opener,
        generation: u64,
        events: Sender<Event>,
        sounds: Option<Arc<dyn Sounds>>,
    ) -> Result<Self, String> {
        let (lamps, alive) = (Lamps::default(), Instant::now());
        let first = Wanted {
            lamps,
            number: 0,
            page: None,
            about: None,
            pads: None,
            ends: None,
            alive,
            unsure: true,
            broken: false,
        };
        let wanted = Arc::new(Mutex::new(first));
        let shared = wanted.clone();
        let (ends, over) = mpsc::channel();
        let running = Running { generation, events: events.clone(), _over: ends };
        let thread = thread::Builder::new().name("mikro".into()).spawn(move || {
            let _running = running;
            // The worker is gone only while the program is closing.
            let say = |said| _ = events.send(Event::Mikro(generation, said));
            let mut wire = match open() {
                Ok(wire) => wire,
                Err(why) => return say(Said::Failed(why)),
            };
            // Opening can take long. It looks from now on.
            shared.lock().unwrap_or_else(PoisonError::into_inner).alive = Instant::now();
            if let Err(why) = run(&mut *wire, &shared, sounds.as_deref(), say) {
                say(Said::Gone(why.to_string()));
            }
        });
        thread.map_err(|e| e.to_string())?;
        Ok(Self { wanted, over, works: false, lock: None })
    }

    /// Tells it to go dark and to end. It does that by itself.
    fn end(&self) {
        self.wanted.lock().unwrap_or_else(PoisonError::into_inner).ends = Some(Instant::now());
    }

    /// It was told to go dark long ago, and did not.
    fn stays_lit(&self) -> bool {
        let ends = self.wanted.lock().unwrap_or_else(PoisonError::into_inner).ends;
        ends.is_some_and(|since| since.elapsed() > STUCK) && !self.is_over()
    }

    fn is_over(&self) -> bool {
        matches!(self.over.try_recv(), Err(TryRecvError::Disconnected))
    }
}

/// The one that this program uses, if there is one.
#[derive(Default)]
pub(crate) struct Mikro {
    /// None for a program without a window, which leaves it alone.
    at: Option<MikroAt>,
    open: Option<Open>,
    /// One that was closed and still goes dark. Another one waits for that:
    /// two threads would write to the same display.
    closing: Option<Open>,
    /// Counts every opening and closing.
    generation: u64,
    opened: Option<Instant>,
    /// Why it cannot be used, or ended again as soon as it was opened.
    trouble: Option<String>,
    /// Since when each look found its lock taken.
    taken: Option<Instant>,
    /// What plays its pads. Its thread gets this when it is opened.
    sounds: Option<Arc<dyn Sounds>>,
}

impl Mikro {
    pub fn use_it(&mut self, at: MikroAt) {
        self.close();
        self.at = Some(at);
    }

    /// What plays its pads from now on. One that is open is closed first, and
    /// the next look opens it with this: no note stays with the old one.
    pub fn use_sounds(&mut self, sounds: Arc<dyn Sounds>) {
        self.close();
        self.sounds = Some(sounds);
    }

    /// Its pads play the Tracker's sounds from now on, pads 9 to 16 this one
    /// at first. None: they are the recorder's.
    pub fn play_pads(&mut self, sound: Option<u8>) {
        if let Some(open) = &self.open {
            open.wanted.lock().unwrap_or_else(PoisonError::into_inner).pads = sound;
        }
    }

    /// Opens it when it is plugged in and wanted. Returns why it cannot be used.
    pub fn look_after(&mut self, on: bool, events: &Sender<Event>) -> Option<String> {
        let taken = self.taken.take();
        if !on && self.open.is_some() {
            self.close();
        }
        // The lock of one that was given away is the next one's now. It stays
        // here until it is known where that one is.
        let known = self.at.is_some();
        let held = self.closing.take_if(|last| known && last.is_over()).and_then(|last| last.lock);
        if !on {
            // Switched off, it is no trouble.
            self.trouble = None;
            return None;
        }
        if self.open.is_none() && self.closing.is_none() {
            let Some(open) = self.at.as_mut().and_then(|at| plugged_in(at, held)) else {
                self.trouble = None;
                return None;
            };
            if let Err(LinkError::InUse) = open {
                // The one before can still go dark, also in this program.
                // That is no trouble yet.
                let since = *self.taken.insert(taken.unwrap_or_else(Instant::now));
                self.trouble = (since.elapsed() > LAST)
                    .then(|| format!("{} is used by another VS Studio window.", Used::NAME));
                return self.trouble.clone();
            }
            if taken.is_some() {
                self.trouble = None;
            }
            let sounds = self.sounds.clone();
            // The sentence that this goes into has its own full stop.
            let open = open.map_err(|why| why.to_string().trim_end_matches('.').to_owned());
            let open = open.and_then(|(open, lock)| {
                let open = Open::new(open, self.generation + 1, events.clone(), sounds)?;
                Ok(Open { lock, ..open })
            });
            match open {
                Ok(open) => {
                    self.generation += 1;
                    (self.open, self.opened) = (Some(open), Some(Instant::now()));
                }
                Err(why) => self.failed(&why),
            }
        } else if self.is_open() && !self.is_new() {
            self.trouble = None;
        } else if self.closing.as_ref().is_some_and(Open::stays_lit) {
            // The next one waits for it, and that can last.
            return Some(format!("{} cannot be used: it does not answer.", Used::NAME));
        }
        self.trouble.clone()
    }

    fn is_new(&self) -> bool {
        self.opened.is_some_and(|opened| opened.elapsed() < WORKS)
    }

    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// It is plugged in and works.
    pub fn is_open(&self) -> bool {
        self.open.as_ref().is_some_and(|open| open.works)
    }

    /// Its thread opened it. One that could not be read then does not work:
    /// its end is told behind this.
    pub fn opened(&mut self) {
        if let Some(open) = &mut self.open {
            open.works = !open.wanted.lock().unwrap_or_else(PoisonError::into_inner).broken;
        }
    }

    /// Its thread could not open it.
    pub fn failed(&mut self, why: &str) {
        self.trouble = Some(format!("{} cannot be used: {why}.", Used::NAME));
        self.close();
    }

    /// One that worked for a while can end: it is looked for again. One that
    /// ends at once does not work, and neither does one that never did,
    /// however long that took.
    pub fn gone(&mut self, why: &str) {
        if self.is_new() || !self.is_open() {
            self.stopped(why);
        }
        self.close();
    }

    /// Its thread ended by a mistake of this program. That is always told.
    pub fn panicked(&mut self) {
        self.stopped("VS Studio made a mistake");
        self.close();
    }

    fn stopped(&mut self, why: &str) {
        self.trouble = Some(format!("{} stopped working: {why}.", Used::NAME));
    }

    /// It goes dark by itself after this. Nothing here waits for that.
    pub fn close(&mut self) {
        if let Some(open) = self.open.take() {
            open.end();
            // None is closing now: one is opened only when the last one ended.
            // Its lock is free for everybody as soon as it is dark.
            self.closing = Some(Open { lock: None, ..open });
            self.generation += 1;
        }
    }

    /// Gives away the one that is open, or still goes dark, for another user
    /// in this program. It goes dark by itself.
    pub fn leave(&mut self) -> Option<Open> {
        self.open.take().inspect(Open::end).or_else(|| self.closing.take())
    }

    /// The next one is opened after this one, which another user gave away.
    pub fn comes_after(&mut self, last: Open) {
        self.closing = Some(last);
    }

    /// The one that was given away is dark. Nobody else gets its lock before
    /// the next look, so that should come now.
    pub fn is_due(&self) -> bool {
        self.closing.as_ref().is_some_and(|last| last.lock.is_some() && last.is_over())
    }

    /// What it is to show from now on. `about` is the number of the question
    /// that the page asks.
    pub fn show(&mut self, lamps: Lamps, page: Page, about: Option<u64>) {
        let Some(open) = &self.open else { return };
        let mut wanted = open.wanted.lock().unwrap_or_else(PoisonError::into_inner);
        wanted.lamps = lamps;
        if (wanted.page.as_ref(), wanted.about) != (Some(&page), about) {
            (wanted.page, wanted.about) = (Some(page), about);
            wanted.number += 1;
        }
    }

    /// The page that it said it shows was not the one to show by then. So
    /// the next one counts as new, and it says again when that is there:
    /// also if it is the page that it was asked for last.
    pub fn show_again(&mut self) {
        if let Some(open) = &self.open {
            open.wanted.lock().unwrap_or_else(PoisonError::into_inner).page = None;
        }
    }

    /// Its thread knows that ENTER is up, or told that it went down. False
    /// after it was opened and after lost reports, until a report says which
    /// buttons are down: ENTER can have been down all that time, so a press
    /// of it that is told then is no yes.
    pub fn knows_enter(&self) -> bool {
        let unsure = |open: &Open| open.wanted.lock().unwrap_or_else(PoisonError::into_inner).unsure;
        self.open.as_ref().is_some_and(|open| !unsure(open))
    }

    /// Its thread does not look any more: a report that it writes is not
    /// taken. A button can be let go meanwhile, and nobody hears of it.
    pub fn is_stuck(&self) -> bool {
        let alive = |open: &Open| open.wanted.lock().unwrap_or_else(PoisonError::into_inner).alive;
        self.open.as_ref().is_some_and(|open| open.works && alive(open).elapsed() > STALLED)
    }
}

impl Drop for Mikro {
    /// It would keep its lamps and its picture when nobody is there any more.
    /// One that does not take them in time is left as it is.
    fn drop(&mut self) {
        self.close();
        if let Some(closing) = self.closing.take() {
            let _ = closing.over.recv_timeout(LAST);
        }
    }
}

/// Runs the Mikro for an engine: what its thread says goes to the engine, and
/// what the engine shows goes to it. The recorder's link has one, and so has
/// an engine without a link.
///
/// The engine is locked while this works with it. The outputs are asked then
/// too, so none of them may ask the engine for anything.
#[derive(Default)]
pub(crate) struct Runner {
    mikro: Mikro,
    /// What plays its pads and the Tracker's song on this computer.
    sounds: Option<Arc<dyn Sounds>>,
}

/// How it is found, opened and closed.
impl Deref for Runner {
    type Target = Mikro;

    fn deref(&self) -> &Mikro {
        &self.mikro
    }
}

impl DerefMut for Runner {
    fn deref_mut(&mut self) -> &mut Mikro {
        &mut self.mikro
    }
}

impl Runner {
    pub fn use_sounds(&mut self, sounds: Arc<dyn Sounds>) {
        self.mikro.use_sounds(sounds.clone());
        self.sounds = Some(sounds);
    }

    /// Its thread said this. `since` is when the time of the engine began.
    pub fn said(&mut self, said: Said, engine: &mut Engine, since: Instant, now: Duration) {
        let since = |at: Instant| at.saturating_duration_since(since);
        match said {
            // The engine hears of it now: a touch can come right behind this.
            Said::Opened => {
                self.mikro.opened();
                if engine.state().mikro.open != self.mikro.is_open() {
                    engine.mikro_open(self.mikro.is_open(), now);
                }
            }
            Said::Failed(why) => self.mikro.failed(&why),
            // Nobody listened to its thread for a while. What a touch from
            // then meant is over, and a release can be as old as it.
            Said::Touched(touch, at) if now.saturating_sub(since(at)) > STALE => {
                engine.mikro_let_go(now);
                // PLAY or REC that was pressed into a running take still ends it.
                if let Touch::Press(button @ (Button::Play | Button::Rec))
                | Touch::Found(button @ (Button::Play | Button::Rec)) = touch
                {
                    engine.mikro_pressed_late(button, since(at), now);
                }
            }
            Said::Touched(touch, at) => engine.mikro_touched_at(touch, since(at), now),
            Said::Late(button, at) => engine.mikro_pressed_late(button, since(at), now),
            Said::LetGo => engine.mikro_let_go(now),
            Said::Drawing => engine.mikro_draws(now),
            Said::Drawn(page, at) => {
                if !engine.mikro_drawn(&page, since(at), now) {
                    self.mikro.show_again();
                }
            }
            Said::Gone(why) => {
                self.mikro.gone(&why);
                engine.mikro_open(false, now);
            }
            Said::Panicked => {
                self.mikro.panicked();
                engine.mikro_open(false, now);
            }
            // A strike is as old as it is, and comes with the tick that was
            // heard then.
            Said::Drummed { drummed, sounded, heard } => engine.mikro_drummed(drummed, sounded, heard, now),
        }
    }

    /// Lets the engine go on up to now, and tells it what is known of the
    /// Mikro and of the output for its pads. The output gets the wish for
    /// the song, and its end when the recorder records. Gives what the
    /// engine has for the recorder.
    pub fn poll(&self, engine: &mut Engine, now: Duration) -> Vec<Vec<u8>> {
        if self.mikro.is_stuck() {
            // Nobody hears now that a button is let go. So none is held.
            engine.mikro_let_go(now);
        }
        // Its lamp says whether a press of ENTER can count now.
        engine.mikro_knows_enter(self.mikro.knows_enter());
        let messages = engine.poll(now);
        let records = engine.state().record.is_on();
        if let Some(sounds) = &self.sounds {
            let local = sounds.at(Instant::now());
            if records && local.span.is_some() {
                // Nothing plays here while the recorder records.
                sounds.song(false);
            }
            engine.mikro_sound(local);
        }
        // The song that was to begin does not: the recorder was first.
        if let Some(play) = engine.take_song_wish().filter(|play| !(records && *play))
            && !self.sounds.as_ref().is_some_and(|sounds| sounds.song(play))
        {
            engine.mikro_song_not_taken();
        }
        messages
    }

    /// Gives the Mikro what it is to show now. `same`: it is used as the
    /// engine wants it by now.
    pub fn show(&mut self, engine: &mut Engine, same: bool, now: Duration) {
        if same && engine.state().mikro.open != self.mikro.is_open() {
            // It was switched off and on before anybody looked.
            engine.mikro_open(self.mikro.is_open(), now);
        }
        if self.mikro.is_open() {
            if engine.mikro_page_again() {
                // What it named counts no more. Its page can be the same as
                // before, so it would not say again that the page is there.
                self.mikro.show_again();
            }
            let about = engine.state().question.as_ref().map(|question| question.number);
            // First, so that its thread knows of the pads when it lights their lamps.
            self.mikro.play_pads(engine.state().pads().then(|| engine.state().mikro.sound));
            self.mikro.show(engine.mikro_lamps(), engine.state().page(), about);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker::claim;
    use isobront_engine::Button::{Enter, Erase, Mute, Play, Rec, Shift};
    use isobront_engine::Strike;
    use std::sync::{
        MutexGuard,
        mpsc::{self, Receiver, RecvTimeoutError, TryRecvError},
    };

    fn touches(hands: &mut Hands, report: &[u8]) -> Vec<Touch> {
        let mut all = Vec::new();
        hands.hear(report, |touch| all.push(touch)).unwrap();
        all
    }

    /// The report while these are down, with the knob at this place.
    fn held(buttons: &[Button], knob: u8) -> Vec<u8> {
        let bit = |button: &Button| BUTTONS.iter().find(|(_, b)| b == button).unwrap().0;
        let down = buttons.iter().fold(0u32, |down, button| down | 1 << bit(button));
        [&[HANDS][..], &down.to_le_bytes(), &[knob]].concat()
    }

    /// Two looks at all pads, with these pressed.
    fn pressed(pads: &[(u8, u16)]) -> Vec<u8> {
        let mut report = vec![PADS];
        for index in (0..16).chain(0..16) {
            let pad = PAD[index];
            let pressure = pads.iter().find(|(p, _)| *p == pad).map_or(20, |(_, pressure)| *pressure);
            report.extend(((index as u16) << 12 | pressure).to_le_bytes());
        }
        report
    }

    #[test]
    fn every_button_is_told_once_when_it_goes_down_and_once_when_it_comes_up() {
        let mut hands = Hands::default();
        for button in Button::ALL {
            assert_eq!(touches(&mut hands, &held(&[button], 0)), [Touch::Press(button)]);
            assert_eq!(touches(&mut hands, &held(&[button], 0)), []);
            assert_eq!(touches(&mut hands, &held(&[], 0)), [Touch::Release(button)]);
        }
        assert_eq!(touches(&mut hands, &held(&[Shift], 0)), [Touch::Press(Shift)]);
        assert_eq!(touches(&mut hands, &held(&[Shift, Play], 0)), [Touch::Press(Play)]);
        let mut both = touches(&mut hands, &held(&[Play, Mute], 0));
        both.sort_by_key(|touch| *touch != Touch::Release(Shift));
        assert_eq!(both, [Touch::Release(Shift), Touch::Press(Mute)]);
    }

    #[test]
    fn the_knob_is_followed_over_its_end() {
        let mut hands = Hands::default();
        assert_eq!(touches(&mut hands, &held(&[], 14)), [], "it is found somewhere");
        for (place, steps) in [(15, 1), (0, 1), (2, 2), (1, -1), (15, -2), (14, -1)] {
            assert_eq!(touches(&mut hands, &held(&[], place)), [Touch::Turn(steps)], "to {place}");
        }
        assert_eq!(touches(&mut hands, &held(&[Enter], 14)), [Touch::Press(Enter)], "it stood still");
    }

    #[test]
    fn a_pad_is_struck_once_and_let_go_once() {
        let mut hands = Hands::default();
        assert_eq!(touches(&mut hands, &pressed(&[])), []);
        assert_eq!(touches(&mut hands, &pressed(&[(3, STRUCK - 1)])), [], "a hand rests on it");
        let two = pressed(&[(3, STRUCK), (12, 4095)]);
        let mut both = touches(&mut hands, &two);
        both.sort_by_key(|touch| *touch != Touch::Hit { pad: 3, pressure: STRUCK });
        assert_eq!(both, [Touch::Hit { pad: 3, pressure: STRUCK }, Touch::Hit { pad: 12, pressure: 4095 }]);
        for pressure in [LET_GO, STRUCK, LET_GO - 1, LET_GO, 4000] {
            assert_eq!(touches(&mut hands, &pressed(&[(3, pressure), (12, 900)])), [], "it is still held");
        }
        let mut told = Vec::new();
        for _ in 0..QUIET {
            told.extend(touches(&mut hands, &pressed(&[(12, 900)])));
        }
        assert_eq!(told, [Touch::Lift(3)]);
        assert_eq!(
            touches(&mut hands, &pressed(&[(3, 1000), (12, 900)])),
            [Touch::Hit { pad: 3, pressure: 1000 }]
        );
    }

    /// Two looks at all pads, with this one pressed so at the first look and
    /// so at the second.
    fn looked(pad: u8, first: u16, second: u16) -> Vec<u8> {
        let mut report = vec![PADS];
        for (pressure, index) in
            (0..16).map(|index| (first, index)).chain((0..16).map(|index| (second, index)))
        {
            let pressure = if PAD[index] == pad { pressure } else { 20 };
            report.extend(((index as u16) << 12 | pressure).to_le_bytes());
        }
        report
    }

    /// The value that tells a strike does not say how hard it is: the
    /// pressure rises for some milliseconds. So six more values of the pad
    /// are looked at, which is three reports, and the highest counts.
    #[test]
    fn a_strike_is_as_hard_as_the_highest_of_its_first_values() {
        let mut hands = Hands::default();
        assert_eq!(touches(&mut hands, &looked(0, 300, 900)), [Touch::Hit { pad: 0, pressure: 300 }]);
        assert_eq!(hands.peaks, []);
        for (first, second) in [(1600, 1500), (1200, 1000)] {
            assert_eq!(touches(&mut hands, &looked(0, first, second)), []);
            assert_eq!(hands.peaks, [], "not all of them were seen");
        }
        // The sixth is the last one that counts.
        touches(&mut hands, &looked(0, 700, 4000));
        assert_eq!(std::mem::take(&mut hands.peaks), [(0, 1600)]);
        touches(&mut hands, &looked(0, 4000, 4000));
        assert_eq!(hands.peaks, [], "it is told once");

        // One that is struck at the second look of a report, and is hardest
        // at the sixth value behind that.
        assert_eq!(touches(&mut hands, &looked(5, 20, 250)), [Touch::Hit { pad: 5, pressure: 250 }]);
        for (first, second) in [(260, 270), (280, 290)] {
            touches(&mut hands, &looked(5, first, second));
            assert_eq!(hands.peaks, []);
        }
        touches(&mut hands, &looked(5, 300, 3100));
        assert_eq!(std::mem::take(&mut hands.peaks), [(5, 3100)]);

        // One that was only tapped: the value that told it was its highest.
        assert_eq!(touches(&mut hands, &looked(9, 900, 50)), [Touch::Hit { pad: 9, pressure: 900 }]);
        for _ in 0..3 {
            assert_eq!(hands.peaks, []);
            touches(&mut hands, &looked(9, 20, 20));
        }
        assert_eq!(std::mem::take(&mut hands.peaks), [(9, 900)]);
    }

    fn bytes(hex: &str) -> Vec<u8> {
        (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect()
    }

    /// What the real one sent on 2026-12-24, when Marc pressed the button
    /// whose lamp was lit, one after the other, and then turned the knob.
    #[test]
    fn the_real_ones_reports_are_read_as_they_were_pressed() {
        use isobront_engine::Button::*;
        let pressed = [
            ("01000080000f", F1),
            ("01000040000f", F2),
            ("01000020000f", F3),
            ("01000010000f", Main),
            ("01000008000f", Nav),
            ("01000004000f", Previous),
            ("01000002000f", Next),
            ("01000001000f", Enter),
            ("01008000000f", Browse),
            ("01004000000f", Sampling),
            ("01002000000f", Group),
            ("01001000000f", NoteRepeat),
            ("01800000000f", Restart),
            ("01400000000f", Back),
            ("01200000000f", Ahead),
            ("01100000000f", Grid),
            ("01080000000f", Play),
            ("01040000000f", Rec),
            ("01020000000f", Erase),
            ("01010000000f", Shift),
            ("01000000800f", Scene),
            ("01000000400f", Pattern),
            ("01000000200f", PadMode),
            ("01000000100f", View),
            ("01000000080f", Duplicate),
            ("01000000040f", Select),
            ("01000000020f", Solo),
            ("01000000010f", Mute),
            ("01000800000f", Knob),
        ];
        let mut hands = Hands::default();
        assert_eq!(touches(&mut hands, &bytes("01000000000f")), [], "nothing is held");
        for (report, button) in pressed {
            assert_eq!(touches(&mut hands, &bytes(report)), [Touch::Press(button)], "{report}");
            assert_eq!(touches(&mut hands, &bytes("01000000000f")), [Touch::Release(button)], "{report}");
        }
        // Turned to the right, click by click, and then back.
        for report in ["010000000000", "010000000001", "010000000002"] {
            assert_eq!(touches(&mut hands, &bytes(report)), [Touch::Turn(1)], "{report}");
        }
        assert_eq!(touches(&mut hands, &bytes("010000000001")), [Touch::Turn(-1)]);
    }

    /// Which of its own numbers each pad sent when Marc struck the pad whose
    /// lamp was lit, from pad 1 at the lower left to pad 16.
    #[test]
    fn the_real_ones_pads_are_where_they_were_struck() {
        let sent = [12, 13, 14, 15, 8, 9, 10, 11, 4, 5, 6, 7, 0, 1, 2, 3];
        for (pad, index) in (0u8..).zip(sent) {
            let mut report = vec![PADS];
            for at in (0..16u16).chain(0..16) {
                report.extend((at << 12 | if at == index { 2000 } else { 0 }).to_le_bytes());
            }
            let told = touches(&mut Hands::default(), &report);
            assert_eq!(told, [Touch::Hit { pad, pressure: 2000 }], "pad {}", pad + 1);
        }
    }

    #[test]
    fn what_is_no_report_of_it_says_nothing() {
        let mut hands = Hands::default();
        for report in [&[][..], &[0x77; 6], &[0x77; 65], &[LAMPS, 1, 2]] {
            assert_eq!(touches(&mut hands, report), [], "{report:?}");
        }
    }

    /// A part of a report says nothing that can be believed: not which
    /// buttons are held, and not that a pad was struck.
    #[test]
    fn a_report_of_another_length_is_an_error() {
        let mut hands = Hands::default();
        assert_eq!(touches(&mut hands, &held(&[Play], 3)), [Touch::Press(Play)]);
        let all_up = held(&[], 3);
        let all_pads: Vec<_> = (0..16).map(|pad| (pad, 4095)).collect();
        let struck = pressed(&all_pads);
        let too_long = [&all_up[..], &[0]].concat();
        let wrong = [&[HANDS][..], &all_up[..5], &too_long, &[PADS, 0xFF], &struck[..3], &struck[..63]];
        for report in wrong {
            let mut told = Vec::new();
            let heard = hands.hear(report, |touch| told.push(touch));
            assert!(heard.is_err(), "{report:?}");
            assert_eq!(told, [], "{report:?}");
        }
        let why = hands.hear(&all_up[..4], |_| ()).unwrap_err().to_string();
        assert_eq!(why, "it sent 4 bytes where its report has 6");
        let why = hands.hear(&struck[..63], |_| ()).unwrap_err().to_string();
        assert_eq!(why, "it sent 63 bytes where its report has 65");
        assert_eq!(touches(&mut hands, &held(&[Play], 3)), [], "what was held is still held");
        assert_eq!(touches(&mut hands, &struck).len(), 16, "and no pad was struck before this");
    }

    #[test]
    fn each_lamp_is_at_a_place_of_its_own() {
        let mut places: Vec<_> = LAMP.iter().chain(&WARM).chain(&BLUE).copied().collect();
        places.sort_unstable();
        assert_eq!(places, (0..52).collect::<Vec<_>>());
        let mut buttons = BUTTONS.map(|(bit, _)| bit);
        buttons.sort_unstable();
        assert!(buttons.windows(2).all(|b| b[0] < b[1]) && buttons[28] < 32);
        let mut pads = PAD;
        pads.sort_unstable();
        assert_eq!(pads.to_vec(), (0..16).collect::<Vec<_>>());
        let mut light = Lamps::default();
        light.buttons[Button::ALL.iter().position(|b| *b == Play).unwrap()] = 31;
        light.warm[4] = 3;
        light.blue[7] = 200;
        let report = lamps(&light);
        assert_eq!((report[0], report[1 + 10], report[1 + 27], report[1 + 28]), (LAMPS, 31, 3, 31));
        assert_eq!(report.iter().filter(|b| **b != 0).count(), 4);
    }

    #[test]
    fn it_is_found_by_its_usb_numbers() {
        let dir = std::env::temp_dir().join(format!("isobront-mikro-unit-{}", std::process::id()));
        let add = |name: &str, id: &str, phys: &str| {
            let device = dir.join(name).join("device");
            fs::create_dir_all(&device).unwrap();
            let text = format!("DRIVER=hid-generic\nHID_ID={id}\nHID_NAME=x\nHID_PHYS={phys}\n");
            fs::write(device.join("uevent"), text).unwrap();
        };
        assert_eq!(find(&dir), None);
        add("hidraw0", "0003:000017CC:00001140", "usb-1/input0");
        add("hidraw1", "0003:000017CC:00001110", "usb-2/input1");
        assert_eq!(find(&dir), None);
        add("hidraw3", "0003:000017CC:00001110", "usb-2/input0");
        assert_eq!(find(&dir), Some(PathBuf::from("/dev/hidraw3")));
        fs::remove_dir_all(&dir).unwrap();
    }

    /// What was written to a model, and whether its light is on.
    #[derive(Default)]
    struct Heard {
        written: Vec<Vec<u8>>,
        light: Option<bool>,
    }

    struct Model {
        reports: Receiver<Vec<u8>>,
        heard: Arc<Mutex<Heard>>,
        /// How long it takes each report that is written to it.
        slow: Duration,
        /// As a real one, it has to send something all the time.
        quiet: Option<Duration>,
        /// When the last read found nothing that was kept, if it did: the
        /// report that it read was not there when the read began.
        empty: Option<Instant>,
        /// What it answers when it is asked which buttons are down. None for
        /// one that does not answer.
        asked: Option<Answers>,
    }

    /// What a model answers, and where the reports go that it sends then.
    type Answers = (Arc<Mutex<Asked>>, Sender<Vec<u8>>);

    /// What a model answers that is asked which buttons are down.
    #[derive(Default)]
    struct Asked {
        /// Its report with them, as they are now. Anything else is no answer.
        now: Vec<u8>,
        /// What it sends when it has answered. A real one can have sent a
        /// report before its answer that comes only behind it.
        late: Vec<Vec<u8>>,
        /// How long it takes to answer.
        slow: Duration,
        /// When it answered the last time.
        came: Option<Instant>,
    }

    impl Model {
        fn new(reports: Receiver<Vec<u8>>, heard: &Arc<Mutex<Heard>>) -> Self {
            let (slow, quiet) = (Duration::ZERO, None);
            Self { reports, heard: heard.clone(), slow, quiet, empty: None, asked: None }
        }
    }

    /// Nobody looks at the model for so many milliseconds, as on a computer
    /// that has much else to do. What is sent behind this is kept meanwhile.
    fn away(ms: u8) -> Vec<u8> {
        vec![0, ms]
    }

    /// A read looks and finds nothing kept, and then it comes back so many
    /// milliseconds late. What is sent behind this is kept meanwhile, and
    /// the read brings the first of it.
    fn held_up(ms: u8) -> Vec<u8> {
        vec![0, ms, 1]
    }

    impl Wire for Model {
        fn read(&mut self, report: &mut [u8], limit: Duration) -> io::Result<usize> {
            // As the kernel does: what it kept is there at once.
            let mut kept = self.reports.try_recv();
            self.empty = kept.is_err().then(Instant::now);
            loop {
                match kept.or_else(|_| self.reports.recv_timeout(limit)) {
                    Ok(sent) if sent.first() == Some(&0) => {
                        let found = Instant::now();
                        thread::sleep(Duration::from_millis(sent[1].into()));
                        if sent.len() > 2 {
                            self.empty = Some(found);
                            kept = Err(TryRecvError::Empty);
                        } else {
                            kept = self.reports.try_recv();
                            self.empty = kept.is_err().then(Instant::now);
                        }
                    }
                    Ok(sent) => {
                        report[..sent.len()].copy_from_slice(&sent);
                        return Ok(sent.len());
                    }
                    Err(RecvTimeoutError::Timeout) => return Ok(0),
                    Err(RecvTimeoutError::Disconnected) => return Err(io::Error::other("unplugged")),
                }
            }
        }
        fn write(&mut self, report: &[u8]) -> io::Result<()> {
            thread::sleep(self.slow);
            self.heard.lock().unwrap().written.push(report.into());
            Ok(())
        }
        fn light(&mut self, on: bool) -> io::Result<()> {
            self.heard.lock().unwrap().light = Some(on);
            Ok(())
        }
        fn quiet(&self) -> Option<Duration> {
            self.quiet
        }
        fn waited(&self) -> bool {
            self.empty.is_some()
        }
        fn found_empty(&self) -> Option<Instant> {
            self.empty
        }
        fn ask(&mut self) -> Option<[u8; HANDS_LONG]> {
            let (asked, reports) = self.asked.as_ref()?;
            let slow = asked.lock().unwrap().slow;
            thread::sleep(slow);
            let mut asked = asked.lock().unwrap();
            for late in asked.late.drain(..) {
                reports.send(late).unwrap();
            }
            asked.came = Some(Instant::now());
            asked.now.as_slice().try_into().ok()
        }
    }

    /// One that answers when it is asked which buttons are down, and what it
    /// answers. The test changes that as its buttons change.
    fn plugged_and_asked(now: Vec<u8>) -> (MikroAt, Sender<Vec<u8>>, Arc<Mutex<Asked>>) {
        let (sender, reports) = mpsc::channel();
        let asked = Arc::new(Mutex::new(Asked { now, ..Asked::default() }));
        let answers = Some((asked.clone(), sender.clone()));
        let mut one = Some(Model { asked: answers, ..Model::new(reports, &Arc::default()) });
        (MikroAt::Model(Box::new(move || one.take().map(|model| Box::new(model) as _))), sender, asked)
    }

    /// One that can be plugged in once, and its other ends.
    fn plugged_as(slow: Duration, quiet: Option<Duration>) -> (MikroAt, Sender<Vec<u8>>, Arc<Mutex<Heard>>) {
        let (sender, reports) = mpsc::channel();
        let heard = Arc::<Mutex<Heard>>::default();
        let mut one = Some(Model { slow, quiet, ..Model::new(reports, &heard) });
        (MikroAt::Model(Box::new(move || one.take().map(|model| Box::new(model) as _))), sender, heard)
    }

    fn plugged() -> (MikroAt, Sender<Vec<u8>>, Arc<Mutex<Heard>>) {
        plugged_as(Duration::ZERO, None)
    }

    /// All that it says. On a machine with much other work a look can come
    /// late at any time.
    fn next_of_all(inbox: &Receiver<Event>) -> (u64, Said) {
        match inbox.recv_timeout(Duration::from_secs(5)) {
            Ok(Event::Mikro(generation, said)) => (generation, said),
            _ => panic!("nothing was said"),
        }
    }

    /// What it says, but for looks that came late.
    fn next(inbox: &Receiver<Event>) -> (u64, Said) {
        loop {
            match next_of_all(inbox) {
                (_, Said::LetGo) => {}
                said => return said,
            }
        }
    }

    /// Plugs it in, and waits until its thread has opened it.
    fn opened(mikro: &mut Mikro, at: MikroAt, events: &Sender<Event>, inbox: &Receiver<Event>) {
        mikro.use_it(at);
        assert_eq!(mikro.look_after(true, events), None);
        assert!(!mikro.is_open(), "its thread did not say yet that it opened it");
        let (generation, Said::Opened) = next(inbox) else { panic!() };
        assert_eq!(generation, mikro.generation());
        mikro.opened();
        assert!(mikro.is_open());
    }

    fn until(mut it_is: impl FnMut() -> bool) {
        let began = Instant::now();
        while !it_is() {
            assert!(began.elapsed() < Duration::from_secs(5), "it did not come");
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// The thread of one that was closed has ended.
    fn ended(mikro: &Mikro) {
        until(|| mikro.closing.as_ref().is_none_or(Open::is_over));
    }

    fn page(line: &str) -> Page {
        Page::Text { lines: vec![line.into()], foot: None }
    }

    #[test]
    fn it_shows_only_what_changed_and_is_dark_at_the_end() {
        let (at, sender, heard) = plugged();
        let (events, inbox) = mpsc::channel();
        let mut mikro = Mikro::default();
        assert_eq!(mikro.look_after(true, &events), None);
        assert!(!mikro.is_open(), "without a window nobody uses it");
        opened(&mut mikro, at, &events, &inbox);
        let light = Lamps { warm: [3; 16], ..Lamps::default() };
        mikro.show(light, page("One"), None);
        // It says that the display changes before it writes the first dot.
        let written = |inbox: &Receiver<Event>, wanted: &str| {
            let (_, Said::Drawing) = next(inbox) else { panic!() };
            let (_, Said::Drawn(drawn, _)) = next(inbox) else { panic!() };
            assert_eq!(drawn, page(wanted));
            std::mem::take(&mut heard.lock().unwrap().written)
        };
        let first = written(&inbox, "One");
        let kinds: Vec<_> = first.iter().map(|r| (r[0], r.len())).filter(|(kind, _)| *kind == DOTS).collect();
        assert_eq!(kinds, [(DOTS, 265); 4]);
        assert!(first.contains(&lamps(&light).to_vec()));
        for (part, report) in first.iter().filter(|r| r[0] == DOTS).enumerate() {
            assert_eq!(report[1..9], [0, 0, 2 * part as u8, 0, 128, 0, 2, 0]);
        }
        // All four parts together are the picture of that page.
        let dots: Vec<u8> = first.iter().filter(|r| r[0] == DOTS).flat_map(|r| r[9..].to_vec()).collect();
        assert_eq!(dots, picture(&page("One")));
        assert_ne!(dots, picture(&page("Two")));
        // Only the first row differs.
        mikro.show(light, page("Two"), None);
        let second = written(&inbox, "Two");
        assert_eq!(second.len(), 1);
        assert_eq!(second[0][1..5], [0, 0, 0, 0]);
        assert_eq!(second[0][9..], picture(&page("Two"))[..256]);
        // The same again is nothing new.
        mikro.show(light, page("Two"), None);
        thread::sleep(Duration::from_millis(100));
        assert!(heard.lock().unwrap().written.is_empty());
        assert_eq!(heard.lock().unwrap().light, Some(true));
        // The same words for another question are another page. Not a dot
        // changes for it, but it says again that this page is there.
        mikro.show(light, page("Two"), Some(7));
        assert_eq!(written(&inbox, "Two"), [[0u8; 0]; 0]);
        mikro.show(light, page("Two"), Some(7));
        thread::sleep(Duration::from_millis(100));
        assert!(inbox.try_iter().all(|event| matches!(event, Event::Mikro(_, Said::LetGo))), "once");
        // What it said that it shows was not taken. Then the same page for
        // the same question is one more page too, and it is said again.
        mikro.show_again();
        mikro.show(light, page("Two"), Some(7));
        assert_eq!(written(&inbox, "Two"), [[0u8; 0]; 0]);
        mikro.show(light, page("Two"), Some(7));
        thread::sleep(Duration::from_millis(100));
        assert!(inbox.try_iter().all(|event| matches!(event, Event::Mikro(_, Said::LetGo))), "and once");

        let before = Instant::now();
        sender.send(held(&[Play], 0)).unwrap();
        let (generation, Said::Touched(touch, at)) = next(&inbox) else { panic!() };
        assert_eq!((generation, touch), (mikro.generation(), Touch::Press(Play)));
        assert!(before <= at && at <= Instant::now(), "it says when it heard of it");

        // Closing waits for nothing. It goes dark by itself.
        assert_eq!(mikro.look_after(false, &events), None);
        assert!(!mikro.is_open() && mikro.generation() != generation);
        ended(&mikro);
        let Heard { written: last, light } = std::mem::take(&mut *heard.lock().unwrap());
        assert_eq!(last[0], lamps(&Lamps::default()));
        assert_eq!(last.len(), 5);
        assert!(last[1..].iter().all(|r| r[0] == DOTS && r[9..].iter().all(|b| *b == 0)));
        assert_eq!(light, Some(false));
        assert!(
            inbox.try_iter().all(|event| matches!(event, Event::Mikro(_, Said::LetGo))),
            "it says no more"
        );
    }

    #[test]
    fn a_picture_is_given_time_to_be_seen() {
        let (at, _sender, heard) = plugged();
        let (events, inbox) = mpsc::channel();
        let mut mikro = Mikro::default();
        opened(&mut mikro, at, &events, &inbox);
        let began = Instant::now();
        let mut number = 0;
        while began.elapsed() < Duration::from_millis(500) {
            number += 1;
            mikro.show(Lamps::default(), page(&number.to_string()), None);
            thread::sleep(Duration::from_millis(1));
        }
        let (mut begun, mut drawn) = (0, 0);
        let mut last = 0;
        while last != number {
            match next(&inbox) {
                (_, Said::Drawing) => {
                    assert_eq!(begun, drawn, "one at a time");
                    begun += 1;
                }
                (_, Said::Drawn(Page::Text { lines, .. }, _)) => {
                    drawn += 1;
                    assert_eq!(begun, drawn, "it said before that the display changes");
                    let now = lines[0].parse().unwrap();
                    assert!(now > last, "never an older one");
                    last = now;
                }
                _ => panic!("it was not touched"),
            }
        }
        let pictures = heard.lock().unwrap().written.iter().filter(|r| r[0] == DOTS).count();
        assert!((5..=15).contains(&pictures), "{pictures} for {number} pages in half a second");
    }

    #[test]
    fn one_that_is_pulled_out_says_so_once() {
        let (at, sender, _heard) = plugged();
        let (events, inbox) = mpsc::channel();
        let mut mikro = Mikro::default();
        opened(&mut mikro, at, &events, &inbox);
        sender.send(held(&[Rec], 0)).unwrap();
        assert!(matches!(next(&inbox), (_, Said::Touched(Touch::Press(Rec), _))));
        drop(sender);
        let (generation, Said::Gone(why)) = next(&inbox) else { panic!() };
        assert_eq!(generation, mikro.generation());
        mikro.gone(&why);
        assert!(!mikro.is_open());
        ended(&mikro);
        assert_eq!(mikro.look_after(true, &events), None, "it is not plugged in any more");

        // Another one, which ends as soon as it is opened.
        mikro.use_it(MikroAt::Model(Box::new(|| {
            let (_, reports) = mpsc::channel();
            Some(Box::new(Model::new(reports, &Arc::default())))
        })));
        mikro.look_after(true, &events);
        let (_, Said::Opened) = next(&inbox) else { panic!() };
        mikro.opened();
        let (_, Said::Gone(why)) = next(&inbox) else { panic!() };
        mikro.gone(&why);
        ended(&mikro);
        let told = mikro.look_after(true, &events);
        assert_eq!(told.as_deref(), Some("The Maschine Mikro stopped working: unplugged."));
    }

    /// The next things that it says: so many touches, and nothing else.
    fn touched(inbox: &Receiver<Event>, many: usize) -> Vec<Touch> {
        let touch = |_| match next_of_all(inbox) {
            (_, Said::Touched(touch, _)) => touch,
            _ => panic!("it was touched and nothing else"),
        };
        (0..many).map(touch).collect()
    }

    /// Buttons that change in one report are told in the order of their bits.
    fn sorted(mut touches: Vec<Touch>) -> Vec<Touch> {
        touches.sort_by_key(|touch| format!("{touch:?}"));
        touches
    }

    /// By then it has read all that waited for it.
    fn settled() {
        thread::sleep(Duration::from_millis(50));
    }

    /// The kernel keeps the reports of 85 ms. After a longer time without a
    /// look, the release of a button can be among those that were lost. Then
    /// no button counts as held until a report shows it down.
    #[test]
    fn a_look_that_came_late_says_that_nothing_is_held() {
        let slow = GAP + Duration::from_millis(40);
        let (at, sender, _heard) = plugged_as(slow, None);
        let (events, inbox) = mpsc::channel();
        let mut mikro = Mikro::default();
        opened(&mut mikro, at, &events, &inbox);
        // Each report that is written keeps this one from looking for too
        // long: its first lamps too.
        let (_, Said::LetGo) = next_of_all(&inbox) else { panic!("its first lamps kept it from looking") };
        settled();
        sender.send(held(&[Play], 0)).unwrap();
        assert_eq!(touched(&inbox, 1), [Touch::Press(Play)]);
        // It says once that reports were lost, before anything else, however
        // many looks come late after that.
        mikro.show(Lamps { warm: [3; 16], ..Lamps::default() }, page("One"), None);
        let (_, Said::LetGo) = next_of_all(&inbox) else { panic!("it looked late") };
        let (_, Said::Drawing) = next_of_all(&inbox) else { panic!("it said that once") };
        let began = Instant::now();
        let (_, Said::Drawn(_, at)) = next_of_all(&inbox) else { panic!("it said that once") };
        assert!(at.duration_since(began) > slow * 7 / 2, "the page is there when its last part is written");
        settled();
        // Play is still down. Nobody knew that for certain, so it is told as
        // pressed once more.
        sender.send(held(&[Play, Mute], 0)).unwrap();
        assert_eq!(sorted(touched(&inbox, 2)), sorted(vec![Touch::Press(Play), Touch::Press(Mute)]));
        sender.send(held(&[Mute], 0)).unwrap();
        assert_eq!(touched(&inbox, 1), [Touch::Release(Play)], "and its release is told when it comes");
    }

    /// What the kernel kept while nobody looked is read first, and then what
    /// came after the loss. A press among what was kept is as old as the
    /// loss, and its release can be lost. So nothing of what was kept is
    /// told, and the first report after it says which buttons are down.
    #[test]
    fn what_was_kept_while_reports_were_lost_is_not_told() {
        let (at, sender, _heard) = plugged();
        let (events, inbox) = mpsc::channel();
        let mut mikro = Mikro::default();
        opened(&mut mikro, at, &events, &inbox);
        sender.send(held(&[], 3)).unwrap();
        settled();

        // Nobody looked for a while, and two reports were kept: a press and
        // a turn of the knob. The queue is empty after them.
        sender.send(away(100)).unwrap();
        sender.send(held(&[Enter], 3)).unwrap();
        sender.send(held(&[Enter], 9)).unwrap();
        let (_, Said::LetGo) = next_of_all(&inbox) else { panic!("it says first that reports were lost") };
        settled();
        assert!(inbox.try_recv().is_err(), "and nothing of what was kept");
        // ENTER is still down, and the knob is somewhere.
        sender.send(held(&[Enter, Play], 14)).unwrap();
        assert_eq!(sorted(touched(&inbox, 2)), sorted(vec![Touch::Press(Enter), Touch::Press(Play)]));
        sender.send(held(&[Enter, Play], 15)).unwrap();
        assert_eq!(touched(&inbox, 1), [Touch::Turn(1)], "from where the knob was found");

        // The kernel keeps 64, and more reports came before it was read
        // again. Then the 65th is the first one from after the loss. Mute
        // was down only in what was kept, and a pad was struck there.
        sender.send(away(100)).unwrap();
        sender.send(held(&[Shift], 15)).unwrap();
        // With Shift before them and Mute after them these are the 64.
        for _ in 0..62 {
            sender.send(pressed(&[(5, 900)])).unwrap();
        }
        sender.send(held(&[Shift, Mute], 15)).unwrap();
        sender.send(held(&[Shift, Rec], 15)).unwrap();
        let (_, Said::LetGo) = next_of_all(&inbox) else { panic!("it says first that reports were lost") };
        assert_eq!(sorted(touched(&inbox, 2)), sorted(vec![Touch::Press(Shift), Touch::Press(Rec)]));
        // The pad is still down, and is not struck by that. That it is let
        // go is told when it comes.
        sender.send(pressed(&[(5, 900)])).unwrap();
        for _ in 0..QUIET.div_ceil(2) {
            sender.send(pressed(&[])).unwrap();
        }
        assert_eq!(touched(&inbox, 1), [Touch::Lift(5)]);
    }

    /// The next touches that it tells, each with the time that it gives it.
    fn touched_at(inbox: &Receiver<Event>, many: usize) -> Vec<(Touch, Instant)> {
        let touch = |_| match next_of_all(inbox) {
            (_, Said::Touched(touch, at)) => (touch, at),
            _ => panic!("it was touched and nothing else"),
        };
        (0..many).map(touch).collect()
    }

    /// Its buttons are told only when they change. So after it was opened,
    /// and after reports were lost, nobody knows whether ENTER is up until a
    /// report says which buttons are down. One that is found down then can
    /// have been down all that time. It is told first, and as old as that: a
    /// press that old is no yes to anything that the display showed since.
    #[test]
    fn an_enter_that_is_found_down_is_as_old_as_the_time_since_nobody_knows() {
        let (at, sender, heard) = plugged();
        let (events, inbox) = mpsc::channel();
        let mut mikro = Mikro::default();
        opened(&mut mikro, at, &events, &inbox);
        // It looks by now.
        until(|| !heard.lock().unwrap().written.is_empty());
        assert!(!mikro.knows_enter(), "no report said yet which buttons are down");
        // The pads say nothing about the buttons. And reports that are lost
        // while nobody knows leave nobody knowing.
        sender.send(pressed(&[])).unwrap();
        sender.send(away(100)).unwrap();
        sender.send(pressed(&[])).unwrap();
        let (_, Said::LetGo) = next_of_all(&inbox) else { panic!("it says that reports were lost") };
        settled();
        assert!(!mikro.knows_enter());

        // ENTER was down when it was plugged in. F1 goes down now, and its
        // bit comes before ENTER's.
        let sent = Instant::now();
        sender.send(held(&[Button::F1, Enter], 0)).unwrap();
        let told = touched_at(&inbox, 2);
        assert_eq!((told[0].0, told[1].0), (Touch::Press(Enter), Touch::Press(Button::F1)), "ENTER first");
        assert!(told[0].1 < sent, "ENTER is as old as the Mikro is here");
        assert!(told[1].1 >= sent, "F1 is new");
        until(|| mikro.knows_enter());

        // From here on it knows the buttons, and ENTER is new when it goes down.
        sender.send(held(&[], 0)).unwrap();
        assert_eq!(
            sorted(touched(&inbox, 2)),
            sorted(vec![Touch::Release(Enter), Touch::Release(Button::F1)])
        );
        let sent = Instant::now();
        sender.send(held(&[Enter], 0)).unwrap();
        let told = touched_at(&inbox, 1);
        assert_eq!(told[0].0, Touch::Press(Enter));
        assert!(told[0].1 >= sent, "it was up, so this press is new");

        // Reports were lost while it stayed down. The one that was kept
        // shows it down, so it can be down since before the loss.
        sender.send(away(100)).unwrap();
        sender.send(held(&[Enter], 5)).unwrap();
        let lost = Instant::now();
        let (_, Said::LetGo) = next_of_all(&inbox) else { panic!("it says first that reports were lost") };
        until(|| !mikro.knows_enter());
        assert!(inbox.try_recv().is_err(), "nothing of what was kept is told");
        sender.send(held(&[Enter, Play], 5)).unwrap();
        let told = touched_at(&inbox, 2);
        assert_eq!((told[0].0, told[1].0), (Touch::Press(Enter), Touch::Press(Play)));
        assert!(told[0].1 < lost, "ENTER is as old as the loss");
        assert!(told[1].1 >= lost, "PLAY is new");
        until(|| mikro.knows_enter());
    }

    /// Fewer reports were kept than the kernel can keep, so it lost none of
    /// them. They show ENTER go down and come up again. Then it is up, and
    /// its next press is a new one.
    #[test]
    fn enter_that_came_up_in_what_was_kept_is_new_when_it_goes_down_again() {
        let (at, sender, _heard) = plugged();
        let (events, inbox) = mpsc::channel();
        let mut mikro = Mikro::default();
        opened(&mut mikro, at, &events, &inbox);
        assert!(!mikro.knows_enter(), "no report said yet which buttons are down");

        sender.send(away(100)).unwrap();
        sender.send(held(&[Enter], 3)).unwrap();
        sender.send(held(&[], 3)).unwrap();
        let (_, Said::LetGo) = next_of_all(&inbox) else { panic!("it says first that reports were lost") };
        // The last one that was kept shows it up.
        until(|| mikro.knows_enter());
        assert!(inbox.try_recv().is_err(), "nothing of what was kept is told");
        let sent = Instant::now();
        sender.send(held(&[Enter], 3)).unwrap();
        let told = touched_at(&inbox, 1);
        assert_eq!(told[0].0, Touch::Press(Enter));
        assert!(told[0].1 >= sent, "it was up when the last of them was read");

        // Nothing at all was kept, and it was up before: it is up still.
        sender.send(held(&[], 3)).unwrap();
        assert_eq!(touched(&inbox, 1), [Touch::Release(Enter)]);
        sender.send(away(100)).unwrap();
        let (_, Said::LetGo) = next_of_all(&inbox) else { panic!("it says first that reports were lost") };
        settled();
        assert!(mikro.knows_enter(), "no report came that could say otherwise");
        let sent = Instant::now();
        sender.send(held(&[Enter], 3)).unwrap();
        let told = touched_at(&inbox, 1);
        assert_eq!(told[0].0, Touch::Press(Enter));
        assert!(told[0].1 >= sent, "this press is new");
    }

    /// As many reports were kept as the kernel can keep. Then it can have
    /// lost others, and the release of ENTER can be one of them, or its
    /// press. So nobody knows whether it is up, though the last report that
    /// was kept shows it up.
    #[test]
    fn enter_is_not_known_after_as_many_reports_as_the_kernel_keeps() {
        let (at, sender, _heard) = plugged();
        let (events, inbox) = mpsc::channel();
        let mut mikro = Mikro::default();
        opened(&mut mikro, at, &events, &inbox);
        sender.send(held(&[], 3)).unwrap();
        until(|| mikro.knows_enter());

        sender.send(away(100)).unwrap();
        sender.send(held(&[], 4)).unwrap();
        for _ in 0..KEPT - 2 {
            sender.send(pressed(&[])).unwrap();
        }
        let lost = Instant::now();
        let (_, Said::LetGo) = next_of_all(&inbox) else { panic!("it says first that reports were lost") };
        // The kernel can have lost a report with it.
        until(|| !mikro.knows_enter());
        sender.send(held(&[Enter], 4)).unwrap();
        let told = touched_at(&inbox, 1);
        assert_eq!(told[0].0, Touch::Press(Enter));
        assert!(told[0].1 < lost, "it can be down since the loss");
        until(|| mikro.knows_enter());

        // One fewer, and the kernel had room for all of them.
        sender.send(held(&[], 4)).unwrap();
        assert_eq!(touched(&inbox, 1), [Touch::Release(Enter)]);
        sender.send(away(100)).unwrap();
        sender.send(held(&[], 5)).unwrap();
        for _ in 0..KEPT - 3 {
            sender.send(pressed(&[])).unwrap();
        }
        let (_, Said::LetGo) = next_of_all(&inbox) else { panic!("it says first that reports were lost") };
        settled();
        assert!(mikro.knows_enter(), "all of them were read, and the one with the buttons shows it up");
        let sent = Instant::now();
        sender.send(held(&[Enter], 5)).unwrap();
        let told = touched_at(&inbox, 1);
        assert_eq!(told[0].0, Touch::Press(Enter));
        assert!(told[0].1 >= sent, "this press is new");

        // More than the kernel keeps, and ENTER is down in the first report
        // behind them: nobody knows since when.
        sender.send(held(&[], 5)).unwrap();
        assert_eq!(touched(&inbox, 1), [Touch::Release(Enter)]);
        sender.send(away(100)).unwrap();
        for _ in 0..KEPT {
            sender.send(pressed(&[])).unwrap();
        }
        sender.send(held(&[Enter], 5)).unwrap();
        let lost = Instant::now();
        let (_, Said::LetGo) = next_of_all(&inbox) else { panic!("it says first that reports were lost") };
        let told = touched_at(&inbox, 1);
        assert_eq!(told[0].0, Touch::Press(Enter));
        assert!(told[0].1 < lost, "it can be down since the loss");

        // Few were kept, but nobody looked for a while once more before all
        // of them were read. The kernel can have lost reports in that time.
        sender.send(held(&[], 5)).unwrap();
        assert_eq!(touched(&inbox, 1), [Touch::Release(Enter)]);
        sender.send(away(100)).unwrap();
        sender.send(held(&[], 6)).unwrap();
        sender.send(away(100)).unwrap();
        sender.send(pressed(&[])).unwrap();
        let (_, Said::LetGo) = next_of_all(&inbox) else { panic!("it says first that reports were lost") };
        // The release of a press can be lost by then.
        until(|| !mikro.knows_enter());
    }

    /// Its buttons are told only when they change. So it is asked for them
    /// when it is opened. Those that are down then were down before, and that
    /// is no press: they are told when a report shows them, as without an
    /// answer. But the knob is known from then on, and its first turn is told.
    #[test]
    fn it_is_asked_where_its_knob_is_when_it_is_opened() {
        let (at, sender, _asked) = plugged_and_asked(held(&[Rec, Enter], 7));
        let (events, inbox) = mpsc::channel();
        let mut mikro = Mikro::default();
        opened(&mut mikro, at, &events, &inbox);
        // Longer than it waits for a report that is older than the answer.
        thread::sleep(LAG * 4);
        assert!(inbox.try_recv().is_err(), "what was down before it was opened is no press");
        assert!(!mikro.knows_enter(), "ENTER is down, and nobody knows since when");
        sender.send(held(&[Rec, Enter], 8)).unwrap();
        assert_eq!(touched(&inbox, 3), [Touch::Press(Enter), Touch::Press(Rec), Touch::Turn(1)]);
    }

    /// One that answers that ENTER is up: its next press is a new one, though
    /// no report said yet which buttons are down.
    #[test]
    fn enter_that_it_answers_is_up_counts_when_it_goes_down() {
        let (at, sender, _asked) = plugged_and_asked(held(&[], 0));
        let (events, inbox) = mpsc::channel();
        let mut mikro = Mikro::default();
        opened(&mut mikro, at, &events, &inbox);
        until(|| mikro.knows_enter());
        assert!(inbox.try_recv().is_err(), "nothing is down");
        let sent = Instant::now();
        sender.send(held(&[Enter], 0)).unwrap();
        let told = touched_at(&inbox, 1);
        assert_eq!(told[0].0, Touch::Press(Enter));
        assert!(told[0].1 >= sent, "it was up, so this press is new");
    }

    /// A button that goes down while reports are lost is in what the kernel
    /// kept, and nothing of that is told. No report comes for it again while
    /// it stays down. So it is asked which buttons are down when all that was
    /// kept is read. One that was up before the loss and is down now went
    /// down meanwhile. One that was down before can be held since then, and
    /// that is no press of it: it stays as unknown as without an answer.
    #[test]
    fn a_button_that_went_down_while_reports_were_lost_is_found_when_it_is_asked() {
        let (at, sender, asked) = plugged_and_asked(held(&[], 3));
        let (events, inbox) = mpsc::channel();
        let mut mikro = Mikro::default();
        opened(&mut mikro, at, &events, &inbox);
        sender.send(held(&[Shift], 3)).unwrap();
        assert_eq!(touched(&inbox, 1), [Touch::Press(Shift)]);

        // Nobody looked for a while. REC went down meanwhile, and SHIFT is
        // down all the time.
        asked.lock().unwrap().now = held(&[Shift, Rec], 3);
        sender.send(away(100)).unwrap();
        sender.send(held(&[Shift, Rec], 3)).unwrap();
        let (_, Said::LetGo) = next_of_all(&inbox) else { panic!("it says first that reports were lost") };
        let (_, Said::Late(Rec, _)) = next_of_all(&inbox) else {
            panic!("REC among what was kept is said as late")
        };
        assert_eq!(touched(&inbox, 1), [Touch::Found(Rec)], "and it is still down when it is asked");
        thread::sleep(LAG * 4);
        assert!(inbox.try_recv().is_err(), "SHIFT was down before, and that is no press of it");

        // The next report tells SHIFT as pressed once more, as without an
        // answer. REC is known by now.
        sender.send(held(&[Shift, Rec, Mute], 3)).unwrap();
        assert_eq!(sorted(touched(&inbox, 2)), sorted(vec![Touch::Press(Shift), Touch::Press(Mute)]));
        sender.send(held(&[Shift, Mute], 3)).unwrap();
        assert_eq!(touched(&inbox, 1), [Touch::Release(Rec)]);
    }

    /// Its answer and its reports come on two ways. A report of its buttons
    /// that comes soon behind an answer can be older than the answer or
    /// newer, and nobody knows which. Then the report counts, as without an
    /// answer, and the answer does not.
    #[test]
    fn a_report_of_the_buttons_that_comes_behind_its_answer_counts_and_the_answer_does_not() {
        // MUTE is down when it is asked after a loss. Then its pads come, and
        // behind them a report that shows MUTE up again.
        let (soon, waiting) = (
            vec![held_up(1), pressed(&[]), held_up(2), held(&[], 3)],
            // Nobody looks for a moment, and both wait in the kernel by then.
            vec![away(35), pressed(&[]), held(&[], 3)],
        );
        for late in [soon, waiting] {
            let (at, sender, asked) = plugged_and_asked(held(&[], 3));
            let (events, inbox) = mpsc::channel();
            let mut mikro = Mikro::default();
            opened(&mut mikro, at, &events, &inbox);
            until(|| mikro.knows_enter());
            {
                let mut asked = asked.lock().unwrap();
                (asked.now, asked.late) = (held(&[Mute], 3), late);
            }
            sender.send(away(100)).unwrap();
            sender.send(pressed(&[])).unwrap();
            let (_, Said::LetGo) = next_of_all(&inbox) else {
                panic!("it says first that reports were lost")
            };
            thread::sleep(LAG * 4);
            assert!(inbox.try_recv().is_err(), "it is up by its report, whatever it answered before");
        }
    }

    /// A report of its buttons came behind all that was kept. It says all
    /// of it, and so it is not asked.
    #[test]
    fn it_is_not_asked_when_a_report_said_which_buttons_are_down() {
        let (at, sender, asked) = plugged_and_asked(held(&[], 15));
        let (events, inbox) = mpsc::channel();
        let mut mikro = Mikro::default();
        opened(&mut mikro, at, &events, &inbox);
        until(|| mikro.knows_enter());
        asked.lock().unwrap().now = held(&[Shift, Rec], 15);
        sender.send(away(100)).unwrap();
        for _ in 0..KEPT {
            sender.send(pressed(&[])).unwrap();
        }
        sender.send(held(&[Shift, Rec], 15)).unwrap();
        let (_, Said::LetGo) = next_of_all(&inbox) else { panic!("it says first that reports were lost") };
        assert_eq!(sorted(touched(&inbox, 2)), sorted(vec![Touch::Press(Shift), Touch::Press(Rec)]));
        thread::sleep(LAG * 4);
        assert!(inbox.try_recv().is_err(), "they are told once");
    }

    /// A button that was down before one loss, and that was let go since, is
    /// like any other in the next loss: it is found when it went down then.
    #[test]
    fn a_button_that_was_let_go_since_the_last_loss_is_found_in_the_next_one() {
        let lose = |sender: &Sender<Vec<u8>>, inbox: &Receiver<Event>| {
            sender.send(away(100)).unwrap();
            sender.send(pressed(&[])).unwrap();
            let (_, Said::LetGo) = next_of_all(inbox) else { panic!("it says first that reports were lost") };
        };
        // It came up while reports were lost, and its answer shows that.
        let (at, sender, asked) = plugged_and_asked(held(&[], 3));
        let (events, inbox) = mpsc::channel();
        let mut mikro = Mikro::default();
        opened(&mut mikro, at, &events, &inbox);
        sender.send(held(&[Shift], 3)).unwrap();
        assert_eq!(touched(&inbox, 1), [Touch::Press(Shift)]);
        lose(&sender, &inbox);
        thread::sleep(LAG * 4);
        assert!(inbox.try_recv().is_err(), "nothing is down");
        asked.lock().unwrap().now = held(&[Shift], 3);
        lose(&sender, &inbox);
        assert_eq!(touched(&inbox, 1), [Touch::Found(Shift)]);

        // It stayed down, and then a report showed it come up.
        let (at, sender, asked) = plugged_and_asked(held(&[Shift], 3));
        let (events, inbox) = mpsc::channel();
        let mut mikro = Mikro::default();
        opened(&mut mikro, at, &events, &inbox);
        sender.send(held(&[Shift], 3)).unwrap();
        assert_eq!(touched(&inbox, 1), [Touch::Press(Shift)]);
        lose(&sender, &inbox);
        thread::sleep(LAG * 4);
        assert!(inbox.try_recv().is_err(), "it was down before");
        sender.send(held(&[Shift, Mute], 3)).unwrap();
        assert_eq!(sorted(touched(&inbox, 2)), sorted(vec![Touch::Press(Shift), Touch::Press(Mute)]));
        sender.send(held(&[], 3)).unwrap();
        assert_eq!(sorted(touched(&inbox, 2)), sorted(vec![Touch::Release(Shift), Touch::Release(Mute)]));
        asked.lock().unwrap().now = held(&[Shift], 3);
        lose(&sender, &inbox);
        assert_eq!(touched(&inbox, 1), [Touch::Found(Shift)]);
    }

    /// What is held through two losses was down before both. It is found
    /// in neither.
    #[test]
    fn a_button_that_is_held_through_two_losses_is_not_found() {
        let (at, sender, _asked) = plugged_and_asked(held(&[Shift], 3));
        let (events, inbox) = mpsc::channel();
        let mut mikro = Mikro::default();
        opened(&mut mikro, at, &events, &inbox);
        sender.send(held(&[Shift], 3)).unwrap();
        assert_eq!(touched(&inbox, 1), [Touch::Press(Shift)]);
        for _ in 0..2 {
            sender.send(away(100)).unwrap();
            sender.send(pressed(&[])).unwrap();
            let (_, Said::LetGo) = next_of_all(&inbox) else {
                panic!("it says first that reports were lost")
            };
            thread::sleep(LAG * 4);
            assert!(inbox.try_recv().is_err(), "it was down before");
        }
    }

    /// ENTER is held while reports are lost, and it comes up just when it is
    /// asked. A report from before that comes behind the answer, and it
    /// shows ENTER down. That is no new press of it.
    #[test]
    fn enter_in_a_report_that_is_older_than_the_answer_is_no_new_press() {
        let (at, sender, asked) = plugged_and_asked(held(&[], 3));
        let (events, inbox) = mpsc::channel();
        let mut mikro = Mikro::default();
        opened(&mut mikro, at, &events, &inbox);
        until(|| mikro.knows_enter());
        let sent = Instant::now();
        sender.send(held(&[Enter], 3)).unwrap();
        let told = touched_at(&inbox, 1);
        assert_eq!(told[0].0, Touch::Press(Enter));
        assert!(told[0].1 >= sent, "it was up, so this press is new");
        {
            let mut asked = asked.lock().unwrap();
            asked.now = held(&[Mute], 3);
            asked.late = vec![held_up(2), held(&[Enter, Mute], 3), held(&[Mute], 3)];
        }
        sender.send(away(100)).unwrap();
        sender.send(pressed(&[])).unwrap();
        let lost = Instant::now();
        let (_, Said::LetGo) = next_of_all(&inbox) else { panic!("it says first that reports were lost") };
        let told = touched_at(&inbox, 3);
        let touches: Vec<Touch> = told.iter().map(|(touch, _)| *touch).collect();
        assert_eq!(touches, [Touch::Press(Enter), Touch::Press(Mute), Touch::Release(Enter)]);
        assert!(told[0].1 < lost, "ENTER can be down since before the loss");
        assert!(told[1].1 >= lost, "MUTE is new");
    }

    /// As many reports were kept as the kernel can keep, and no more come
    /// behind them. It is asked then too.
    #[test]
    fn it_is_asked_too_after_as_many_reports_as_the_kernel_keeps() {
        let (at, sender, asked) = plugged_and_asked(held(&[], 3));
        let (events, inbox) = mpsc::channel();
        let mut mikro = Mikro::default();
        opened(&mut mikro, at, &events, &inbox);
        until(|| mikro.knows_enter());
        asked.lock().unwrap().now = held(&[Rec], 3);
        sender.send(away(100)).unwrap();
        sender.send(held(&[Rec], 3)).unwrap();
        for _ in 0..KEPT - 1 {
            sender.send(pressed(&[])).unwrap();
        }
        let (_, Said::LetGo) = next_of_all(&inbox) else { panic!("it says first that reports were lost") };
        let (_, Said::Late(Rec, _)) = next_of_all(&inbox) else {
            panic!("REC among what was kept is said as late")
        };
        assert_eq!(touched(&inbox, 1), [Touch::Found(Rec)]);
        // The kernel can have lost a report with ENTER. It answered that
        // ENTER is up.
        until(|| mikro.knows_enter());
    }

    /// One that takes long to answer keeps its thread from looking, and
    /// reports are lost by that. It is not asked again, and what it answered
    /// is from before that loss.
    #[test]
    fn one_that_takes_long_to_answer_is_not_asked_again() {
        let (at, _sender, asked) = plugged_and_asked(held(&[], 3));
        asked.lock().unwrap().slow = GAP + Duration::from_millis(20);
        let (events, inbox) = mpsc::channel();
        let mut mikro = Mikro::default();
        opened(&mut mikro, at, &events, &inbox);
        let (_, Said::LetGo) = next_of_all(&inbox) else { panic!("its answer kept it from looking") };
        thread::sleep(Duration::from_millis(400));
        assert!(inbox.try_recv().is_err(), "it was asked once");
        assert!(!mikro.knows_enter(), "and its answer does not count: reports were lost since");
    }

    /// It can take a moment to answer. A report that it sent before can
    /// come behind the answer all the same. So the time in which such a
    /// report counts runs from when the answer came, not from when it was
    /// asked.
    #[test]
    fn the_time_for_a_report_behind_its_answer_runs_from_when_the_answer_came() {
        let (at, sender, asked) = plugged_and_asked(held(&[], 3));
        let (events, inbox) = mpsc::channel();
        let mut mikro = Mikro::default();
        opened(&mut mikro, at, &events, &inbox);
        until(|| mikro.knows_enter());
        {
            let mut asked = asked.lock().unwrap();
            (asked.now, asked.slow) = (held(&[Mute], 3), LAG + Duration::from_millis(1));
        }
        sender.send(away(100)).unwrap();
        sender.send(pressed(&[])).unwrap();
        let (_, Said::LetGo) = next_of_all(&inbox) else { panic!("it says first that reports were lost") };
        // A look that comes late here is a loss of its own, and it is asked again.
        let (_, Said::Touched(Touch::Found(Mute), found)) = next(&inbox) else {
            panic!("MUTE went down meanwhile")
        };
        let came = asked.lock().unwrap().came.expect("it was asked");
        assert!(
            found.saturating_duration_since(came) >= LAG,
            "{:?} after its answer",
            found.saturating_duration_since(came)
        );
    }

    /// An answer that is no report of its buttons is none.
    #[test]
    fn an_answer_that_is_no_report_of_its_buttons_is_none() {
        let (at, _sender, _asked) = plugged_and_asked(vec![PADS, 0, 0, 0, 0, 0]);
        let (events, inbox) = mpsc::channel();
        let mut mikro = Mikro::default();
        opened(&mut mikro, at, &events, &inbox);
        thread::sleep(LAG * 4);
        assert!(inbox.try_recv().is_err(), "it goes on as without an answer");
        assert!(!mikro.knows_enter(), "and nobody knows its buttons");
    }

    /// The real one answers a request that it does not know with the 11
    /// bytes of its screen setting. An answer that is longer than the room
    /// for it ends all its answers until it is plugged in again: that was
    /// measured. So it is asked with room for more than its buttons, and
    /// only an answer that is as long as they are counts.
    #[test]
    fn it_is_asked_with_room_for_more_than_it_should_answer() {
        let confused = |room: &mut [u8]| {
            let all = screen(true);
            assert!(room.len() >= all.len(), "an answer that does not fit ends all its answers");
            room[..all.len()].copy_from_slice(&all);
            Some(all.len())
        };
        assert_eq!(asked(confused), None, "that is no answer about its buttons");
        let right = |room: &mut [u8]| {
            assert_eq!(room[0], HANDS, "it is asked for its buttons");
            room[..HANDS_LONG].copy_from_slice(&[HANDS, 8, 0, 0, 0, 14]);
            Some(HANDS_LONG)
        };
        assert_eq!(asked(right), Some([HANDS, 8, 0, 0, 0, 14]));
        assert_eq!(asked(|_| None), None, "it did not answer");
    }

    /// With a Mikro on the USB and nothing held on it. Another program can
    /// have it open meanwhile.
    #[test]
    #[ignore = "needs a Maschine Mikro on the USB"]
    fn the_real_one_answers_which_buttons_are_down() {
        let path = find(Path::new("/sys/class/hidraw")).expect("no Mikro is plugged in");
        let mut usb = Usb::open(&path).unwrap();
        for _ in 0..20 {
            let began = Instant::now();
            let answer = usb.ask().expect("it did not answer");
            let took = began.elapsed();
            assert!(took < GAP / 2, "it took {took:?}");
            assert_eq!(answer[..5], [HANDS, 0, 0, 0, 0], "no button is down");
        }
    }

    /// No single time without a look is as long as the kernel can keep
    /// reports for. But each time only one of those that came is read, so
    /// more and more of them wait, and at last some are lost.
    #[test]
    fn several_short_times_without_a_look_lose_reports_as_one_long_time_does() {
        let (at, sender, _heard) = plugged();
        let (events, inbox) = mpsc::channel();
        let mut mikro = Mikro::default();
        opened(&mut mikro, at, &events, &inbox);
        sender.send(held(&[Play], 0)).unwrap();
        assert_eq!(touched(&inbox, 1), [Touch::Press(Play)]);
        // The same times, and nothing had come when it looked again: then
        // nothing waits, and nothing is lost.
        for _ in 0..4 {
            sender.send(away(25)).unwrap();
            thread::sleep(Duration::from_millis(40));
            sender.send(pressed(&[])).unwrap();
            thread::sleep(Duration::from_millis(10));
        }
        assert!(inbox.try_recv().is_err(), "it lost nothing");

        for _ in 0..4 {
            sender.send(away(25)).unwrap();
            sender.send(pressed(&[])).unwrap();
        }
        let (_, Said::LetGo) = next_of_all(&inbox) else { panic!("more waited than the kernel keeps") };
        settled();
        sender.send(held(&[Play, Mute], 0)).unwrap();
        assert_eq!(sorted(touched(&inbox, 2)), sorted(vec![Touch::Press(Play), Touch::Press(Mute)]));
    }

    /// A read looks first whether the kernel kept something. It found
    /// nothing, and then it came back late: what was sent meanwhile waits
    /// there, though the report that it brought had to be waited for. That
    /// time counts as much as a time without a look.
    #[test]
    fn a_read_that_comes_back_late_counts_as_time_without_a_look() {
        let (at, sender, _heard) = plugged();
        let (events, inbox) = mpsc::channel();
        let mut mikro = Mikro::default();
        opened(&mut mikro, at, &events, &inbox);
        sender.send(held(&[Play], 0)).unwrap();
        assert_eq!(touched(&inbox, 1), [Touch::Press(Play)]);
        // One such read, and then all is read that waited: nothing is lost.
        sender.send(held_up(32)).unwrap();
        sender.send(pressed(&[])).unwrap();
        thread::sleep(Duration::from_millis(100));
        assert!(inbox.try_recv().is_err(), "it lost nothing");

        // After it comes a time without a look. Neither is as long as the
        // kernel can keep reports for, and together they are.
        sender.send(held_up(32)).unwrap();
        sender.send(pressed(&[])).unwrap();
        sender.send(away(32)).unwrap();
        sender.send(pressed(&[])).unwrap();
        let (_, Said::LetGo) = next_of_all(&inbox) else { panic!("more can wait than the kernel keeps") };
        settled();
        sender.send(held(&[Play, Mute], 0)).unwrap();
        assert_eq!(sorted(touched(&inbox, 2)), sorted(vec![Touch::Press(Play), Touch::Press(Mute)]));
    }

    /// PLAY and REC end a recording, and that must not be lost with what
    /// the kernel kept. A press of one of them there is said as a late one,
    /// with the time since when it can have been pressed. It is no touch,
    /// and nothing else of what was kept is said.
    #[test]
    fn play_and_rec_among_what_was_kept_are_said_as_late() {
        let (at, sender, _heard) = plugged();
        let (events, inbox) = mpsc::channel();
        let mut mikro = Mikro::default();
        opened(&mut mikro, at, &events, &inbox);
        sender.send(held(&[], 3)).unwrap();
        // It reads all the time, and all that it read is told.
        thread::sleep(Duration::from_millis(300));

        sender.send(away(100)).unwrap();
        let sent = Instant::now();
        sender.send(held(&[Enter], 3)).unwrap();
        sender.send(held(&[Enter, Play], 3)).unwrap();
        sender.send(held(&[Enter], 3)).unwrap();
        sender.send(held(&[Enter, Rec], 9)).unwrap();
        let (_, Said::LetGo) = next_of_all(&inbox) else { panic!("it says first that reports were lost") };
        let (_, Said::Late(Play, since)) = next_of_all(&inbox) else { panic!("PLAY went down meanwhile") };
        assert!(since < sent, "it can have been pressed since all was read the last time");
        assert!(sent - since < Duration::from_millis(250), "and that was a moment before");
        let (_, Said::Late(Rec, again)) = next_of_all(&inbox) else { panic!("REC went down meanwhile") };
        assert_eq!(again, since);
        settled();
        assert!(inbox.try_recv().is_err(), "and nothing else of what was kept");
        // What comes after that is a touch as before.
        sender.send(held(&[Mute], 9)).unwrap();
        assert_eq!(touched(&inbox, 1), [Touch::Press(Mute)]);
    }

    /// A report that it does not take keeps its thread from looking. Then a
    /// button can be let go, and nobody hears of it.
    #[test]
    fn one_whose_thread_does_not_look_is_stuck_until_it_looks_again() {
        let (at, _sender, heard) = plugged_as(Duration::from_millis(400), None);
        let (events, inbox) = mpsc::channel();
        let mut mikro = Mikro::default();
        assert!(!mikro.is_stuck(), "there is none");
        opened(&mut mikro, at, &events, &inbox);
        assert!(!mikro.is_stuck(), "it looked a moment ago");
        // Its first lamps take long.
        until(|| mikro.is_stuck());
        assert!(heard.lock().unwrap().written.is_empty(), "the report is not taken yet");
        until(|| !mikro.is_stuck());
        assert_eq!(heard.lock().unwrap().written.len(), 1);
        mikro.show(Lamps { warm: [3; 16], ..Lamps::default() }, page("One"), None);
        until(|| mikro.is_stuck());
        assert_eq!(mikro.look_after(false, &events), None);
        assert!(!mikro.is_stuck(), "one that is closed is not asked");

        // One that takes long to open has not begun to look.
        let (_sender, reports) = mpsc::channel();
        let model = Model::new(reports, &Arc::default());
        let slowly: Opener = Box::new(move || {
            thread::sleep(Duration::from_millis(300));
            Ok(Box::new(model) as Box<dyn Wire>)
        });
        let mut mikro = Mikro::default();
        mikro.open = Some(Open::new(slowly, 1, events.clone(), None).unwrap());
        thread::sleep(STALLED + Duration::from_millis(50));
        assert!(!mikro.is_stuck());
    }

    /// A real one sends its pads all the time. One that is read without an
    /// error and says nothing does not work.
    #[test]
    fn one_that_sends_nothing_any_more_is_gone() {
        let limit = Duration::from_millis(300);
        let (at, sender, _heard) = plugged_as(Duration::ZERO, Some(limit));
        let (events, inbox) = mpsc::channel();
        let mut mikro = Mikro::default();
        opened(&mut mikro, at, &events, &inbox);
        let began = Instant::now();
        let mut last = began;
        while began.elapsed() < 3 * limit {
            last = Instant::now();
            sender.send(pressed(&[])).unwrap();
            thread::sleep(Duration::from_millis(10));
            for event in inbox.try_iter() {
                assert!(matches!(event, Event::Mikro(_, Said::LetGo)), "it works while it sends");
            }
        }
        let (generation, Said::Gone(why)) = next(&inbox) else { panic!() };
        assert!(last.elapsed() >= limit, "not before its time");
        assert_eq!((generation, &*why), (mikro.generation(), "it sends nothing any more"));
        // Its thread ended with that, and left the display as it was.
        mikro.gone(&why);
        ended(&mikro);
        assert_eq!(mikro.look_after(true, &events), None);
    }

    /// The thread that closes it is the one that sends to the recorder.
    #[test]
    fn closing_waits_for_nothing_and_the_next_one_waits_for_the_dark() {
        let heard = Arc::<Mutex<Heard>>::default();
        // The light of the one before, whenever one is asked for.
        let seen = Arc::<Mutex<Vec<Option<bool>>>>::default();
        let (theirs, lights) = (heard.clone(), seen.clone());
        let mut senders = Vec::new();
        let at = MikroAt::Model(Box::new(move || {
            lights.lock().unwrap().push(theirs.lock().unwrap().light);
            let (sender, reports) = mpsc::channel();
            senders.push(sender);
            Some(Box::new(Model { slow: Duration::from_millis(100), ..Model::new(reports, &theirs) }))
        }));
        let (events, inbox) = mpsc::channel();
        let mut mikro = Mikro::default();
        opened(&mut mikro, at, &events, &inbox);
        let first = mikro.generation();

        // Five reports make it dark, and each takes this one 100 ms.
        let began = Instant::now();
        assert_eq!(mikro.look_after(false, &events), None);
        assert!(began.elapsed() < Duration::from_millis(250), "{:?}", began.elapsed());
        assert!(!mikro.is_open() && mikro.generation() == first + 1);
        while heard.lock().unwrap().light != Some(false) {
            assert_eq!(mikro.look_after(true, &events), None);
            assert_eq!(mikro.generation(), first + 1, "two would write to the same display");
            thread::sleep(Duration::from_millis(10));
        }
        assert!(began.elapsed() >= Duration::from_millis(500));
        ended(&mikro);
        assert_eq!(mikro.look_after(true, &events), None);
        assert_eq!(mikro.generation(), first + 2);
        let (generation, Said::Opened) = next(&inbox) else { panic!() };
        assert_eq!(generation, first + 2);
        assert_eq!(*seen.lock().unwrap(), [None, Some(false)], "the next one came when the first was dark");
    }

    #[test]
    fn the_end_of_the_program_waits_a_moment_for_the_dark_and_no_longer() {
        let (at, _sender, heard) = plugged();
        let (events, inbox) = mpsc::channel();
        let mut mikro = Mikro::default();
        opened(&mut mikro, at, &events, &inbox);
        mikro.show(Lamps { warm: [3; 16], ..Lamps::default() }, page("One"), None);
        let (_, Said::Drawing) = next(&inbox) else { panic!() };
        let (_, Said::Drawn(..)) = next(&inbox) else { panic!() };
        drop(mikro);
        let Heard { written, light } = std::mem::take(&mut *heard.lock().unwrap());
        assert_eq!(light, Some(false));
        let dark = &written[written.len() - 5..];
        assert_eq!(dark[0], lamps(&Lamps::default()));
        assert!(dark[1..].iter().all(|r| r[0] == DOTS && r[9..].iter().all(|b| *b == 0)));

        // One that takes two seconds for it is left as it is.
        let (at, _sender, heard) = plugged_as(Duration::from_millis(400), None);
        let mut mikro = Mikro::default();
        opened(&mut mikro, at, &events, &inbox);
        let began = Instant::now();
        drop(mikro);
        let took = began.elapsed();
        assert!(LAST <= took && took < LAST + Duration::from_secs(1), "{took:?}");
        assert_eq!(heard.lock().unwrap().light, Some(true));
    }

    /// The touches among all that it said.
    fn all_touches(inbox: &Receiver<Event>) -> Vec<Touch> {
        let touch = |event| match event {
            Event::Mikro(_, Said::Touched(touch, _)) => Some(touch),
            _ => None,
        };
        inbox.try_iter().filter_map(touch).collect()
    }

    /// Its pads send all the time. So when it is told to end while a page is
    /// drawn, what the hands did last waits behind their reports. It is told
    /// all the same, also behind as many as the kernel keeps. The rest of the
    /// page is not drawn any more: that would take too long.
    #[test]
    fn what_it_sent_before_it_was_told_to_end_is_told() {
        let (at, sender, heard) = plugged_as(Duration::from_millis(20), None);
        let (events, inbox) = mpsc::channel();
        let mut mikro = Mikro::default();
        opened(&mut mikro, at, &events, &inbox);
        mikro.show(Lamps::default(), page("One"), None);
        let (_, Said::Drawing) = next(&inbox) else { panic!() };
        // With the two of MUTE these are the 63 that the kernel keeps.
        for _ in 0..KEPT - 3 {
            sender.send(pressed(&[])).unwrap();
        }
        sender.send(held(&[Mute], 0)).unwrap();
        sender.send(held(&[], 0)).unwrap();
        mikro.close();
        ended(&mikro);
        assert_eq!(all_touches(&inbox), [Touch::Press(Mute), Touch::Release(Mute)]);
        assert_eq!(heard.lock().unwrap().light, Some(false), "and then it goes dark");
    }

    /// One that is told to end while a read of it waits.
    struct Waits {
        wanted: Arc<Mutex<Wanted>>,
        /// What the reads bring. Each one that begins finds nothing kept.
        reports: std::vec::IntoIter<Vec<u8>>,
    }

    impl Wire for Waits {
        fn read(&mut self, report: &mut [u8], _limit: Duration) -> io::Result<usize> {
            self.wanted.lock().unwrap().ends.get_or_insert_with(Instant::now);
            let sent = self.reports.next().unwrap_or_default();
            report[..sent.len()].copy_from_slice(&sent);
            Ok(sent.len())
        }
        fn write(&mut self, _report: &[u8]) -> io::Result<()> {
            Ok(())
        }
        fn light(&mut self, _on: bool) -> io::Result<()> {
            Ok(())
        }
    }

    /// That nothing waited when a read began says nothing about what was sent
    /// since then. So it is read once more after it was told to end, and that
    /// is all when nothing waited then.
    #[test]
    fn what_it_sent_while_a_read_waited_is_told_at_the_end() {
        let (events, inbox) = mpsc::channel();
        let (gives, given) = mpsc::channel();
        let reports = vec![pressed(&[]), held(&[Mute], 0), held(&[Mute, Shift], 0)].into_iter();
        let open: Opener = Box::new(move || Ok(Box::new(Waits { wanted: given.recv().unwrap(), reports })));
        let open = Open::new(open, 1, events, None).unwrap();
        gives.send(open.wanted.clone()).unwrap();
        until(|| open.is_over());
        assert_eq!(all_touches(&inbox), [Touch::Press(Mute)]);
    }

    /// One for which another report waits in the kernel at each read, and its
    /// light.
    struct Endless(Arc<Mutex<Option<bool>>>);

    impl Wire for Endless {
        fn read(&mut self, report: &mut [u8], _limit: Duration) -> io::Result<usize> {
            thread::sleep(Duration::from_micros(100));
            report.copy_from_slice(&pressed(&[]));
            Ok(REPORT)
        }
        fn write(&mut self, _report: &[u8]) -> io::Result<()> {
            Ok(())
        }
        fn light(&mut self, on: bool) -> io::Result<()> {
            *self.0.lock().unwrap() = Some(on);
            Ok(())
        }
        fn waited(&self) -> bool {
            false
        }
    }

    /// The end of the program waits no longer than for any other one.
    #[test]
    fn one_that_never_stops_sending_goes_dark_all_the_same() {
        let light = Arc::<Mutex<Option<bool>>>::default();
        let mut one = Some(Endless(light.clone()));
        let (events, inbox) = mpsc::channel();
        let mut mikro = Mikro::default();
        let at = MikroAt::Model(Box::new(move || one.take().map(|wire| Box::new(wire) as _)));
        opened(&mut mikro, at, &events, &inbox);
        assert_eq!(*light.lock().unwrap(), Some(true));
        let began = Instant::now();
        drop(mikro);
        assert!(began.elapsed() < LAST, "{:?}", began.elapsed());
        assert_eq!(*light.lock().unwrap(), Some(false));
    }

    #[test]
    fn one_that_cannot_be_opened_says_why_and_is_tried_again() {
        let (events, inbox) = mpsc::channel();
        let no: Opener = Box::new(|| Err("/dev/hidraw9: it is in use".into()));
        let open = Open::new(no, 4, events.clone(), None).unwrap();
        let (4, Said::Failed(why)) = next(&inbox) else { panic!() };
        until(|| open.is_over());
        assert!(inbox.try_recv().is_err(), "its thread ended with that");

        // It is still plugged in, so the next look tries it again. Until one
        // works for a while, the reason stays.
        let (at, _sender, _heard) = plugged();
        let mut mikro = Mikro::default();
        mikro.use_it(at);
        (mikro.open, mikro.generation) = (Some(open), 4);
        mikro.failed(&why);
        assert!(!mikro.is_open() && mikro.generation() == 5);
        let told = mikro.look_after(true, &events);
        assert_eq!(told.as_deref(), Some("The Maschine Mikro cannot be used: /dev/hidraw9: it is in use."));
        assert_eq!(mikro.generation(), 6);
        let (6, Said::Opened) = next(&inbox) else { panic!() };
    }

    // ---- the pads play ----

    /// An output that writes down what it was given. Its ticks are the
    /// milliseconds since it was made.
    struct Sink {
        began: Instant,
        /// Lane, key and velocity of what it was given to play.
        given: Mutex<Vec<(u8, u8, u8)>>,
        /// No output is open: it takes nothing.
        closed: bool,
    }

    impl Sink {
        fn new(closed: bool) -> Arc<Self> {
            Arc::new(Self { began: Instant::now(), given: Mutex::default(), closed })
        }

        /// What it was given since the last time.
        fn given(&self) -> Vec<(u8, u8, u8)> {
            std::mem::take(&mut self.given.lock().unwrap())
        }

        fn tick(&self, time: Instant) -> u32 {
            time.saturating_duration_since(self.began).as_millis() as u32
        }
    }

    impl Sounds for Sink {
        fn play(&self, lane: u8, key: u8, velocity: u8) -> bool {
            self.given.lock().unwrap().push((lane, key, velocity));
            !self.closed
        }
        fn song(&self, _play: bool) -> bool {
            !self.closed
        }
        fn at(&self, time: Instant) -> Local {
            let heard = (!self.closed).then(|| self.tick(time));
            Local { open: !self.closed, heard, ..Local::default() }
        }
    }

    /// One that its thread has opened, with this output, and with pads that
    /// play this sound. Its other ends come with it.
    fn drumming(sink: Option<&Arc<Sink>>, sound: Option<u8>) -> (Mikro, Sender<Vec<u8>>, Receiver<Event>) {
        let (at, sender, _heard) = plugged();
        let (events, inbox) = mpsc::channel();
        let mut mikro = Mikro::default();
        if let Some(sink) = sink {
            mikro.use_sounds(sink.clone());
        }
        opened(&mut mikro, at, &events, &inbox);
        mikro.play_pads(sound);
        settled();
        (mikro, sender, inbox)
    }

    /// A pad goes down and stays there: the report that tells it, and three
    /// more, in which its six further values are.
    fn strike(sender: &Sender<Vec<u8>>, pad: u8) {
        for _ in 0..4 {
            sender.send(pressed(&[(pad, 1600)])).unwrap();
        }
    }

    /// As loud as a pressure of 1600 is.
    const LOUD: u8 = 84;

    /// All pads are let go.
    fn lift(sender: &Sender<Vec<u8>>) {
        for _ in 0..QUIET.div_ceil(2) {
            sender.send(pressed(&[])).unwrap();
        }
    }

    /// The next thing that it says is what the pads did.
    fn drummed(inbox: &Receiver<Event>) -> (Drummed, bool, Option<u32>) {
        match next_of_all(inbox) {
            (_, Said::Drummed { drummed, sounded, heard }) => (drummed, sounded, heard),
            _ => panic!("the pads played and nothing else"),
        }
    }

    /// It says nothing more.
    fn silent(inbox: &Receiver<Event>) {
        settled();
        assert!(inbox.try_recv().is_err(), "it said more");
    }

    fn struck(pad: u8, lane: u8, key: u8) -> Drummed {
        Drummed::Struck(Strike { pad, lane, key, velocity: LOUD })
    }

    /// In PAD MODE a strike is played by this thread, as soon as it is known
    /// how hard it is. The engine is told afterwards what was played, and
    /// which tick of the song was heard when the pad was struck.
    #[test]
    fn a_strike_sounds_with_its_peak_and_is_then_told() {
        let sink = Sink::new(false);
        let (_mikro, sender, inbox) = drumming(Some(&sink), Some(0));
        let before = sink.tick(Instant::now());
        sender.send(pressed(&[(0, 300)])).unwrap();
        assert_eq!(touched(&inbox, 1), [Touch::Hit { pad: 0, pressure: 300 }]);
        thread::sleep(Duration::from_millis(100));
        let after = sink.tick(Instant::now());
        sender.send(pressed(&[(0, 900)])).unwrap();
        sender.send(pressed(&[(0, 1600)])).unwrap();
        silent(&inbox);
        assert_eq!(sink.given(), [], "how hard it is, is not known yet");
        sender.send(pressed(&[(0, 1200)])).unwrap();
        let (drummed, sounded, heard) = drummed(&inbox);
        assert_eq!((drummed, sounded), (struck(0, 0, 60), true));
        assert_eq!(sink.given(), [(0, 60, LOUD)]);
        assert!(
            heard.is_some_and(|tick| (before..after).contains(&tick)),
            "the tick of the strike, not of its peak: {heard:?} of {before} to {after}"
        );
        // Pressing harder afterwards is no other strike.
        sender.send(pressed(&[(0, 4000)])).unwrap();
        silent(&inbox);
        assert_eq!(sink.given(), []);
    }

    /// The drums ring out by themselves. The other sounds last for as long
    /// as their pad is down.
    #[test]
    fn a_sound_that_lasts_ends_when_its_pad_is_let_go() {
        let sink = Sink::new(false);
        let (_mikro, sender, inbox) = drumming(Some(&sink), Some(0));
        strike(&sender, 4);
        assert_eq!(touched(&inbox, 1), [Touch::Hit { pad: 4, pressure: 1600 }]);
        assert_eq!(drummed(&inbox).0, struck(4, 4, 29));
        silent(&inbox);
        assert_eq!(sink.given(), [(4, 29, LOUD)], "it sounds on");
        let before = sink.tick(Instant::now());
        lift(&sender);
        assert_eq!(touched(&inbox, 1), [Touch::Lift(4)]);
        let (lifted, sounded, heard) = drummed(&inbox);
        assert_eq!((lifted, sounded), (Drummed::Lifted { pad: 4, lane: 4, key: 29 }, true));
        assert_eq!(sink.given(), [(4, 29, 0)]);
        assert!(heard.is_some_and(|tick| tick >= before), "the tick at which it was let go: {heard:?}");

        strike(&sender, 1);
        assert_eq!(touched(&inbox, 1), [Touch::Hit { pad: 1, pressure: 1600 }]);
        assert_eq!(drummed(&inbox).0, struck(1, 1, 60));
        lift(&sender);
        assert_eq!(touched(&inbox, 1), [Touch::Lift(1)]);
        silent(&inbox);
        assert_eq!(sink.given(), [(1, 60, LOUD)], "nothing ends a drum");
    }

    /// No output is open, or the program has none for the pads. The engine
    /// is told all the same: the sound of pads 9 to 16 follows the strikes.
    #[test]
    fn one_that_no_output_took_is_told_as_not_sounded() {
        let closed = Sink::new(true);
        for sink in [Some(&closed), None] {
            let (_mikro, sender, inbox) = drumming(sink, Some(0));
            strike(&sender, 4);
            assert_eq!(touched(&inbox, 1), [Touch::Hit { pad: 4, pressure: 1600 }]);
            assert_eq!(drummed(&inbox), (struck(4, 4, 29), false, None));
            lift(&sender);
            assert_eq!(touched(&inbox, 1), [Touch::Lift(4)]);
            assert_eq!(drummed(&inbox), (Drummed::Lifted { pad: 4, lane: 4, key: 29 }, false, None));
        }
        assert_eq!(closed.given(), [(4, 29, LOUD), (4, 29, 0)], "it was asked once");
    }

    /// Outside PAD MODE the pads are the recorder's, and nothing here may
    /// sound while the recorder records.
    #[test]
    fn pads_sound_only_while_they_are_wanted() {
        let sink = Sink::new(false);
        let (mut mikro, sender, inbox) = drumming(Some(&sink), None);
        strike(&sender, 0);
        lift(&sender);
        assert_eq!(touched(&inbox, 2), [Touch::Hit { pad: 0, pressure: 1600 }, Touch::Lift(0)]);
        silent(&inbox);
        // One that was struck just before the pads play was the recorder's.
        sender.send(pressed(&[(2, 1600)])).unwrap();
        assert_eq!(touched(&inbox, 1), [Touch::Hit { pad: 2, pressure: 1600 }]);
        mikro.play_pads(Some(0));
        settled();
        strike(&sender, 2);
        lift(&sender);
        assert_eq!(touched(&inbox, 1), [Touch::Lift(2)]);
        silent(&inbox);
        assert_eq!(sink.given(), []);

        strike(&sender, 4);
        assert_eq!(touched(&inbox, 1), [Touch::Hit { pad: 4, pressure: 1600 }]);
        assert_eq!(drummed(&inbox).0, struck(4, 4, 29));
        assert_eq!(sink.given(), [(4, 29, LOUD)]);
        // PAD MODE is left with the pad down. Its note is let go, and no pad
        // sounds any more.
        mikro.play_pads(None);
        let (lifted, sounded, heard) = drummed(&inbox);
        assert_eq!((lifted, sounded), (Drummed::Lifted { pad: 4, lane: 4, key: 29 }, true));
        assert!(heard.is_some());
        assert_eq!(sink.given(), [(4, 29, 0)]);
        lift(&sender);
        assert_eq!(touched(&inbox, 1), [Touch::Lift(4)]);
        strike(&sender, 1);
        assert_eq!(touched(&inbox, 1), [Touch::Hit { pad: 1, pressure: 1600 }]);
        silent(&inbox);
        assert_eq!(sink.given(), []);
    }

    /// Pads 9 to 16 play the sound that pads 1 to 8 chose. While the pads
    /// play, this thread follows its own strikes: the engine hears of them
    /// later. When they begin to play, it takes what the engine has.
    #[test]
    fn the_sound_is_the_engines_when_the_pads_go_live() {
        let sink = Sink::new(false);
        let (mut mikro, sender, inbox) = drumming(Some(&sink), None);
        // SHIFT is down already when PAD MODE begins.
        sender.send(held(&[Shift], 0)).unwrap();
        assert_eq!(touched(&inbox, 1), [Touch::Press(Shift)]);
        mikro.play_pads(Some(5));
        settled();
        strike(&sender, 8);
        assert_eq!(touched(&inbox, 1), [Touch::Hit { pad: 8, pressure: 1600 }]);
        assert_eq!(drummed(&inbox).0, struck(8, 5, 53), "an octave up with SHIFT");
        sender.send(held(&[], 0)).unwrap();
        assert_eq!(touched(&inbox, 1), [Touch::Release(Shift)]);
        lift(&sender);
        assert_eq!(touched(&inbox, 1), [Touch::Lift(8)]);
        assert_eq!(drummed(&inbox).0, Drummed::Lifted { pad: 8, lane: 5, key: 53 });

        // Pad 3 chooses the hats. The engine has not heard of that yet.
        strike(&sender, 2);
        assert_eq!(touched(&inbox, 1), [Touch::Hit { pad: 2, pressure: 1600 }]);
        assert_eq!(drummed(&inbox).0, struck(2, 2, 60));
        lift(&sender);
        assert_eq!(touched(&inbox, 1), [Touch::Lift(2)]);
        mikro.play_pads(Some(5));
        settled();
        strike(&sender, 9);
        assert_eq!(touched(&inbox, 1), [Touch::Hit { pad: 9, pressure: 1600 }]);
        assert_eq!(drummed(&inbox).0, struck(9, 2, 62), "its own strike counts");
        lift(&sender);
        assert_eq!(touched(&inbox, 1), [Touch::Lift(9)]);

        // PAD MODE is left and entered again: the engine's sound counts.
        mikro.play_pads(None);
        settled();
        mikro.play_pads(Some(7));
        settled();
        strike(&sender, 9);
        assert_eq!(touched(&inbox, 1), [Touch::Hit { pad: 9, pressure: 1600 }]);
        assert_eq!(drummed(&inbox).0, struck(9, 7, 67));
        sink.given();
        silent(&inbox);
    }

    /// A note that sounds while its pad is down has to end when nobody can
    /// hear of the release any more.
    #[test]
    fn lost_reports_and_the_end_let_go_of_what_is_held() {
        let sink = Sink::new(false);
        let (mut mikro, sender, inbox) = drumming(Some(&sink), Some(0));
        strike(&sender, 4);
        assert_eq!(touched(&inbox, 1), [Touch::Hit { pad: 4, pressure: 1600 }]);
        assert_eq!(drummed(&inbox).0, struck(4, 4, 29));
        silent(&inbox);
        sink.given();
        // Nobody looked for a while. The pad is still down in what was kept.
        let before = sink.tick(Instant::now());
        sender.send(away(100)).unwrap();
        sender.send(pressed(&[(4, 1600)])).unwrap();
        let (_, Said::LetGo) = next_of_all(&inbox) else { panic!("it says first that reports were lost") };
        let (lifted, sounded, heard) = drummed(&inbox);
        assert_eq!((lifted, sounded), (Drummed::Lifted { pad: 4, lane: 4, key: 29 }, true));
        assert!(heard.is_some_and(|tick| tick >= before + 100), "it sounded until then: {heard:?}");
        assert_eq!(sink.given(), [(4, 29, 0)]);
        // It is let go for good: that the pad comes up is no other end.
        // What comes while it still reads what was kept would be old too.
        settled();
        lift(&sender);
        assert_eq!(touched(&inbox, 1), [Touch::Lift(4)]);
        silent(&inbox);
        assert_eq!(sink.given(), []);

        // A strike whose highest value comes behind a loss is old by then,
        // and one among what was kept is too.
        sender.send(pressed(&[(1, 1600)])).unwrap();
        assert_eq!(touched(&inbox, 1), [Touch::Hit { pad: 1, pressure: 1600 }]);
        sender.send(away(100)).unwrap();
        let both = pressed(&[(1, 1600), (7, 1600)]);
        for _ in 0..4 {
            sender.send(both.clone()).unwrap();
        }
        let (_, Said::LetGo) = next_of_all(&inbox) else { panic!("it says that reports were lost") };
        settled();
        for _ in 0..4 {
            sender.send(both.clone()).unwrap();
        }
        lift(&sender);
        assert_eq!(sorted(touched(&inbox, 2)), sorted(vec![Touch::Lift(1), Touch::Lift(7)]));
        silent(&inbox);
        assert_eq!(sink.given(), []);

        // It is closed with a pad down.
        strike(&sender, 5);
        assert_eq!(touched(&inbox, 1), [Touch::Hit { pad: 5, pressure: 1600 }]);
        assert_eq!(drummed(&inbox).0, struck(5, 5, 41));
        assert_eq!(sink.given(), [(5, 41, LOUD)]);
        mikro.close();
        ended(&mikro);
        assert_eq!(sink.given(), [(5, 41, 0)]);
    }

    /// When it is told to end, nobody plays any more that a pad is let go. So
    /// a strike that is read only then makes no sound, whether it began before
    /// that or not. It is told as a touch. A note that is held ends, once.
    #[test]
    fn a_strike_that_is_read_at_the_end_makes_no_sound() {
        let sink = Sink::new(false);
        let (mikro, sender, inbox) = drumming(Some(&sink), Some(0));
        strike(&sender, 4);
        assert_eq!(touched(&inbox, 1), [Touch::Hit { pad: 4, pressure: 1600 }]);
        assert_eq!(drummed(&inbox).0, struck(4, 4, 29));
        // How hard this one is, is not known before its fourth report.
        for _ in 0..3 {
            sender.send(pressed(&[(4, 1600), (5, 1600)])).unwrap();
        }
        assert_eq!(touched(&inbox, 1), [Touch::Hit { pad: 5, pressure: 1600 }]);
        silent(&inbox);
        assert_eq!(sink.given(), [(4, 29, LOUD)]);

        // Its thread reads the first of these, and hears then that it ends.
        let open = mikro.open.as_ref().unwrap();
        let mut wanted = open.wanted.lock().unwrap();
        for _ in 0..4 {
            sender.send(pressed(&[(4, 1600), (5, 1600), (0, 1600)])).unwrap();
        }
        thread::sleep(LOOK);
        wanted.ends.replace(Instant::now());
        drop(wanted);
        until(|| open.is_over());
        assert_eq!(touched(&inbox, 1), [Touch::Hit { pad: 0, pressure: 1600 }]);
        assert_eq!(drummed(&inbox).0, Drummed::Lifted { pad: 4, lane: 4, key: 29 });
        silent(&inbox);
        assert_eq!(sink.given(), [(4, 29, 0)]);
    }

    #[test]
    fn one_that_is_pulled_out_lets_go_of_what_is_held() {
        let sink = Sink::new(false);
        let (_mikro, sender, inbox) = drumming(Some(&sink), Some(0));
        strike(&sender, 6);
        assert_eq!(touched(&inbox, 1), [Touch::Hit { pad: 6, pressure: 1600 }]);
        assert_eq!(drummed(&inbox).0, struck(6, 6, 53));
        drop(sender);
        assert_eq!(drummed(&inbox).0, Drummed::Lifted { pad: 6, lane: 6, key: 53 });
        let (_, Said::Gone(_)) = next_of_all(&inbox) else { panic!("and then that it is gone") };
        assert_eq!(sink.given(), [(6, 53, LOUD), (6, 53, 0)]);
    }

    /// The program gives another output while a pad is down. No note stays
    /// with the old one: the Mikro is closed, and the next look opens it
    /// with the new one.
    #[test]
    fn another_output_gets_a_thread_of_its_own() {
        let (first, second) = (Sink::new(false), Sink::new(false));
        let (mut mikro, sender, inbox) = drumming(Some(&first), Some(0));
        strike(&sender, 4);
        assert_eq!(touched(&inbox, 1), [Touch::Hit { pad: 4, pressure: 1600 }]);
        assert_eq!(drummed(&inbox).0, struck(4, 4, 29));
        mikro.use_sounds(second.clone());
        assert!(!mikro.is_open());
        ended(&mikro);
        assert_eq!(first.given(), [(4, 29, LOUD), (4, 29, 0)]);

        let (at, sender, _heard) = plugged();
        let (events, inbox) = mpsc::channel();
        mikro.at = Some(at);
        assert_eq!(mikro.look_after(true, &events), None);
        let (_, Said::Opened) = next(&inbox) else { panic!("it is opened again") };
        mikro.opened();
        mikro.play_pads(Some(0));
        settled();
        strike(&sender, 4);
        assert_eq!(touched(&inbox, 1), [Touch::Hit { pad: 4, pressure: 1600 }]);
        assert_eq!(drummed(&inbox).0, struck(4, 4, 29));
        assert_eq!((first.given(), second.given()), (vec![], vec![(4, 29, LOUD)]));
    }

    /// The engine says when the pads play. Until it did, they are the
    /// recorder's.
    #[test]
    fn nothing_sounds_before_the_engine_wants_the_pads() {
        let sink = Sink::new(false);
        let (at, sender, _heard) = plugged();
        let (events, inbox) = mpsc::channel();
        let mut mikro = Mikro::default();
        mikro.use_sounds(sink.clone());
        opened(&mut mikro, at, &events, &inbox);
        settled();
        strike(&sender, 4);
        assert_eq!(touched(&inbox, 1), [Touch::Hit { pad: 4, pressure: 1600 }]);
        silent(&inbox);
        assert_eq!(sink.given(), []);
    }

    /// SHIFT that went down while reports were lost is found down. The pads
    /// play an octave up from then on, as after a press of it.
    #[test]
    fn a_button_that_is_found_down_counts_for_the_pads() {
        let sink = Sink::new(false);
        let (at, sender, asked) = plugged_and_asked(held(&[], 3));
        let (events, inbox) = mpsc::channel();
        let mut mikro = Mikro::default();
        mikro.use_sounds(sink.clone());
        opened(&mut mikro, at, &events, &inbox);
        mikro.play_pads(Some(5));
        settled();
        asked.lock().unwrap().now = held(&[Shift], 3);
        sender.send(away(100)).unwrap();
        sender.send(pressed(&[])).unwrap();
        let (_, Said::LetGo) = next_of_all(&inbox) else { panic!("it says first that reports were lost") };
        assert_eq!(touched(&inbox, 1), [Touch::Found(Shift)]);
        strike(&sender, 8);
        assert_eq!(touched(&inbox, 1), [Touch::Hit { pad: 8, pressure: 1600 }]);
        assert_eq!(drummed(&inbox).0, struck(8, 5, 53), "an octave up");
        assert_eq!(sink.given(), [(5, 53, LOUD)]);
    }

    /// ERASE and a pad take that sound out of the bar that plays. That is the
    /// engine's to do, with the tick that was heard.
    #[test]
    fn erase_and_a_pad_make_no_sound() {
        let sink = Sink::new(false);
        let (_mikro, sender, inbox) = drumming(Some(&sink), Some(4));
        sender.send(held(&[Erase], 0)).unwrap();
        assert_eq!(touched(&inbox, 1), [Touch::Press(Erase)]);
        let before = sink.tick(Instant::now());
        strike(&sender, 1);
        assert_eq!(touched(&inbox, 1), [Touch::Hit { pad: 1, pressure: 1600 }]);
        let (erased, sounded, heard) = drummed(&inbox);
        assert_eq!((erased, sounded), (Drummed::Erase { pad: 1, lane: 1, key: None }, false));
        assert!(heard.is_some_and(|tick| tick >= before), "{heard:?}");
        lift(&sender);
        assert_eq!(touched(&inbox, 1), [Touch::Lift(1)]);
        strike(&sender, 8);
        assert_eq!(touched(&inbox, 1), [Touch::Hit { pad: 8, pressure: 1600 }]);
        assert_eq!(drummed(&inbox).0, Drummed::Erase { pad: 8, lane: 4, key: Some(29) });
        lift(&sender);
        assert_eq!(touched(&inbox, 1), [Touch::Lift(8)]);
        silent(&inbox);
        assert_eq!(sink.given(), []);
        // ERASE comes up, and the pads play again: the sound that they had.
        sender.send(held(&[], 0)).unwrap();
        assert_eq!(touched(&inbox, 1), [Touch::Release(Erase)]);
        strike(&sender, 8);
        assert_eq!(touched(&inbox, 1), [Touch::Hit { pad: 8, pressure: 1600 }]);
        assert_eq!(drummed(&inbox).0, struck(8, 4, 29));
    }

    // ---- one user at a time ----

    /// A folder with the lock of the Mikro. A program that another test
    /// starts would hold the lock for a moment too.
    struct Place(PathBuf, #[expect(dead_code, reason = "it is held")] MutexGuard<'static, ()>);

    impl Place {
        fn new(name: &str) -> Self {
            let alone = crate::alone();
            Self(std::env::temp_dir().join(format!("isobront-mikro-{name}-{}", std::process::id())), alone)
        }

        /// A model that is locked here, and its other ends.
        fn one_user(&self, slow: Duration) -> (MikroAt, Sender<Vec<u8>>, Arc<Mutex<Heard>>) {
            let (MikroAt::Model(next), sender, heard) = plugged_as(slow, None) else { unreachable!() };
            (MikroAt::OneUser(self.0.clone(), next), sender, heard)
        }

        fn is_free(&self) -> bool {
            claim(&self.0, MIKRO_LOCK).is_ok()
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let gone = fs::remove_dir_all(&self.0);
            // A second panic would end all tests without a name.
            if !thread::panicking() {
                gone.unwrap();
            }
        }
    }

    /// A wire that does this for each read.
    struct Reads<F: FnMut() -> io::Result<usize>>(F);

    impl<F: FnMut() -> io::Result<usize> + Send> Wire for Reads<F> {
        fn read(&mut self, _report: &mut [u8], _limit: Duration) -> io::Result<usize> {
            (self.0)()
        }
        fn write(&mut self, _report: &[u8]) -> io::Result<()> {
            Ok(())
        }
        fn light(&mut self, _on: bool) -> io::Result<()> {
            Ok(())
        }
    }

    /// Whoever waits for the Mikro takes "it is open" for the answer. One that
    /// fails at its first report never says that, however late it fails.
    #[test]
    fn one_that_fails_at_once_is_never_told_as_open() {
        let (begins, began) = mpsc::channel();
        let (fail, fails) = mpsc::channel::<()>();
        let mut broken = Some(Reads(move || {
            begins.send(()).unwrap();
            fails.recv().unwrap();
            Err(io::Error::other("it is broken"))
        }));
        let (events, inbox) = mpsc::channel();
        let mut mikro = Mikro::default();
        mikro.use_it(MikroAt::Model(Box::new(move || broken.take().map(|wire| Box::new(wire) as _))));
        assert_eq!(mikro.look_after(true, &events), None);
        began.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(inbox.try_recv().is_err(), "it is told before it was read");
        fail.send(()).unwrap();
        let why = loop {
            match next(&inbox) {
                (1, Said::Opened) => mikro.opened(),
                (1, Said::Gone(why)) => break why,
                _ => panic!(),
            }
            assert!(!mikro.is_open(), "it is told as open");
        };
        mikro.gone(&why);
        assert_eq!(mikro.trouble.as_deref(), Some("The Maschine Mikro stopped working: it is broken."));
    }

    /// Whoever hears that it is open looks then whether its first report could
    /// be read. So its thread notes that before it says anything.
    #[test]
    fn what_became_of_the_first_report_is_known_before_it_is_told_as_open() {
        type First = fn() -> io::Result<usize>;
        let broken: First = || Err(io::Error::other("it is broken"));
        let nothing: First = || Ok(0);
        for (first, then, wanted_then) in [(broken, broken, true), (nothing, broken, false)] {
            let mut reads = 0;
            let mut wire = Reads(move || {
                reads += 1;
                if reads == 1 { first() } else { then() }
            });
            let wanted = Mutex::new(Wanted {
                lamps: Lamps::default(),
                number: 0,
                page: None,
                about: None,
                pads: None,
                ends: None,
                alive: Instant::now(),
                unsure: true,
                broken: false,
            });
            let mut knew = Vec::new();
            let over = run(&mut wire, &wanted, None, |said| {
                if let Said::Opened = said {
                    knew.push(wanted.lock().unwrap().broken);
                }
            });
            assert_eq!(over.unwrap_err().to_string(), "it is broken");
            assert_eq!(knew, [wanted_then]);
        }
    }

    /// Its thread can end by a mistake of this program. That is told, and
    /// others can have the Mikro.
    #[test]
    fn one_whose_thread_panics_is_gone_and_free() {
        let place = Place::new("panics");
        let mistake = || -> io::Result<usize> { panic!("a mistake") };
        let panics = Box::new(move || Some(Box::new(Reads(mistake)) as Box<dyn Wire>));
        let (events, inbox) = mpsc::channel();
        let mut mikro = Mikro::default();
        mikro.use_it(MikroAt::OneUser(place.0.clone(), panics));
        assert_eq!(mikro.look_after(true, &events), None);
        until(|| mikro.open.as_ref().unwrap().is_over());
        let (1, Said::Panicked) = next(&inbox) else { panic!() };
        mikro.panicked();
        ended(&mikro);
        assert!(place.is_free());
        let trouble = mikro.look_after(true, &events).unwrap();
        assert_eq!(trouble, "The Maschine Mikro stopped working: VS Studio made a mistake.");
    }

    /// One that worked for long and ends is looked for again, and that is all.
    /// But an early end is told, a mistake of this program is told whenever it
    /// comes, and so is the end of one that never worked.
    #[test]
    fn a_late_end_is_told_if_it_is_no_common_one() {
        type End = fn() -> io::Result<usize>;
        let told = |works: bool, late: bool, end: End| {
            let (go, goes) = mpsc::channel::<()>();
            let mut first = Some(goes);
            let at = MikroAt::Model(Box::new(move || {
                let Some(goes) = first.take() else {
                    let works = || {
                        thread::sleep(LOOK);
                        Ok(0)
                    };
                    return Some(Box::new(Reads(works)) as _);
                };
                let mut works = works;
                Some(Box::new(Reads(move || {
                    if std::mem::take(&mut works) {
                        return Ok(0);
                    }
                    goes.recv().unwrap();
                    end()
                })))
            }));
            let (events, inbox) = mpsc::channel();
            let mut mikro = Mikro::default();
            mikro.use_it(at);
            assert_eq!(mikro.look_after(true, &events), None);
            if works {
                let (1, Said::Opened) = next(&inbox) else { panic!() };
                mikro.opened();
                assert!(mikro.is_open());
            }
            if late {
                // That was long ago.
                mikro.opened = Instant::now().checked_sub(WORKS);
            }
            assert_eq!(mikro.look_after(true, &events), None);
            go.send(()).unwrap();
            loop {
                match next(&inbox) {
                    (1, Said::Opened) => mikro.opened(),
                    (1, Said::Gone(why)) => break mikro.gone(&why),
                    (1, Said::Panicked) => break mikro.panicked(),
                    _ => panic!(),
                }
            }
            ended(&mikro);
            let why = mikro.look_after(true, &events);
            // However it ended, it is looked for again.
            let (3, Said::Opened) = next(&inbox) else { panic!() };
            why
        };
        let mistake = told(true, true, || panic!("a mistake"));
        assert_eq!(mistake.as_deref(), Some("The Maschine Mikro stopped working: VS Studio made a mistake."));
        let broken: End = || Err(io::Error::other("it is broken"));
        let why = Some("The Maschine Mikro stopped working: it is broken.");
        assert_eq!(told(false, true, broken).as_deref(), why);
        assert_eq!(told(true, false, broken).as_deref(), why);
        assert_eq!(told(true, true, broken), None);
    }

    /// One that does not take its last reports keeps the next one waiting.
    /// The user hears of that, but not of the moment that it always takes.
    #[test]
    fn one_that_does_not_go_dark_is_told() {
        const TOLD: &str = "The Maschine Mikro cannot be used: it does not answer.";
        let (go, goes) = mpsc::channel::<()>();
        let mut stuck = Some(Reads(move || {
            goes.recv().unwrap();
            Ok(0)
        }));
        let (events, inbox) = mpsc::channel();
        let mut first = Mikro::default();
        first.use_it(MikroAt::Model(Box::new(move || stuck.take().map(|wire| Box::new(wire) as _))));
        assert_eq!(first.look_after(true, &events), None);
        let mut second = Mikro::default();
        let (at, _reports, _heard) = plugged();
        second.use_it(at);
        second.comes_after(first.leave().unwrap());
        assert_eq!(second.look_after(true, &events), None);
        thread::sleep(STUCK + Duration::from_millis(50));
        assert_eq!(second.look_after(true, &events).as_deref(), Some(TOLD));
        assert_eq!(second.look_after(false, &events), None, "switched off, it is no trouble");
        go.send(()).unwrap();
        ended(&second);
        drop(inbox);
        let (events, inbox) = mpsc::channel();
        assert_eq!(second.look_after(true, &events), None);
        let (1, Said::Opened) = next(&inbox) else { panic!() };
    }

    /// Two windows can want the same Mikro. The first one has it until its
    /// lamps and its display are dark. The other one says so, and takes it
    /// over then.
    #[test]
    fn the_second_program_says_who_has_it_and_takes_it_over() {
        const USED: &str = "The Maschine Mikro is used by another VS Studio window.";
        let place = Place::new("taken");
        let (at, _reports, heard) = place.one_user(Duration::from_millis(60));
        let (events, inbox) = mpsc::channel();
        let mut first = Mikro::default();
        opened(&mut first, at, &events, &inbox);
        assert!(!place.is_free());

        let (at, _reports, theirs) = place.one_user(Duration::ZERO);
        let (events, inbox) = mpsc::channel();
        let mut second = Mikro::default();
        second.use_it(at);
        assert_eq!(second.look_after(true, &events), None, "it can be free in a moment");
        thread::sleep(LAST + Duration::from_millis(50));
        assert_eq!(second.look_after(true, &events).as_deref(), Some(USED));
        assert_eq!((second.generation(), theirs.lock().unwrap().light), (0, None), "it is left alone");

        // Five reports make it dark, and each takes this one 60 ms.
        first.close();
        assert!(!place.is_free() && heard.lock().unwrap().light == Some(true));
        assert_eq!(second.look_after(true, &events).as_deref(), Some(USED));
        ended(&first);
        assert_eq!(heard.lock().unwrap().light, Some(false));
        assert_eq!(second.look_after(true, &events), None, "it is no trouble any more");
        let (1, Said::Opened) = next(&inbox) else { panic!() };
        assert!(!place.is_free());
        // One that ends by itself is free for others too.
        drop(second);
        assert!(place.is_free());
    }

    /// The offline window connects to the recorder, and its Mikro goes to the
    /// connection. The lock goes with it, so nobody else gets it meanwhile.
    #[test]
    fn one_that_is_given_away_is_free_for_nobody_else() {
        let place = Place::new("given");
        let (at, _reports, heard) = place.one_user(Duration::from_millis(20));
        let (events, inbox) = mpsc::channel();
        let mut first = Mikro::default();
        assert!(first.leave().is_none(), "none is open");
        opened(&mut first, at, &events, &inbox);
        let last = first.leave().unwrap();
        assert!(!first.is_open() && first.leave().is_none());
        // With this, whoever asks for the lock anew does not get it.
        let lock = last.lock.clone();

        let (at, _reports, theirs) = place.one_user(Duration::ZERO);
        let (events, inbox) = mpsc::channel();
        let mut second = Mikro::default();
        second.use_it(at);
        // It can look before it is given the other one, and after that.
        assert_eq!(second.look_after(true, &events), None);
        assert!(!second.is_due(), "nothing is known of one before");
        second.comes_after(last);
        assert_eq!(second.look_after(true, &events), None);
        assert!(!second.is_due() && second.generation() == 0, "the other one still goes dark");
        ended(&second);
        assert_eq!((heard.lock().unwrap().light, theirs.lock().unwrap().light), (Some(false), None));
        assert!(second.is_due() && !place.is_free(), "the lock waits for the next one");
        assert_eq!(second.look_after(true, &events), None);
        assert!(!second.is_due());
        drop(lock);
        let (1, Said::Opened) = next(&inbox) else { panic!() };
        second.opened();
        assert!(second.is_open() && !place.is_free());

        // One that is closed for any other reason is free when it is dark.
        second.close();
        ended(&second);
        assert!(!second.is_due() && place.is_free());
    }

    /// It can still go dark when it is given away. The next one waits for it
    /// too, and asks for the lock itself then.
    #[test]
    fn one_that_is_given_away_while_it_goes_dark_is_waited_for() {
        let place = Place::new("late");
        let (at, _reports, heard) = place.one_user(Duration::from_millis(20));
        let (events, inbox) = mpsc::channel();
        let mut first = Mikro::default();
        opened(&mut first, at, &events, &inbox);
        until(|| heard.lock().unwrap().light == Some(true));
        first.close();
        let (at, _reports, _theirs) = place.one_user(Duration::ZERO);
        let mut second = Mikro::default();
        second.use_it(at);
        second.comes_after(first.leave().unwrap());
        assert_eq!(second.look_after(true, &events), None);
        assert_eq!((second.generation(), heard.lock().unwrap().light), (0, Some(true)));
        ended(&second);
        assert!(!second.is_due() && place.is_free());
        assert_eq!(second.look_after(true, &events), None);
        assert_eq!(second.generation(), 1);
    }

    /// The connection can be given the Mikro before it is told where the
    /// Mikro is. The lock waits for that too.
    #[test]
    fn one_that_is_given_away_waits_until_the_next_one_is_known() {
        let place = Place::new("unknown");
        let (at, _reports, _heard) = place.one_user(Duration::ZERO);
        let (events, inbox) = mpsc::channel();
        let mut first = Mikro::default();
        opened(&mut first, at, &events, &inbox);
        let mut second = Mikro::default();
        second.comes_after(first.leave().unwrap());
        ended(&second);
        // It does not matter how long ago it was closed.
        let long_ago = Instant::now().checked_sub(STUCK * 2);
        second.closing.as_ref().unwrap().wanted.lock().unwrap().ends = long_ago;
        for _ in 0..2 {
            assert_eq!(second.look_after(true, &events), None);
            assert!(second.is_due() && !place.is_free(), "nobody else gets it");
        }
        let (at, _reports, _theirs) = place.one_user(Duration::ZERO);
        let (events, inbox) = mpsc::channel();
        second.use_it(at);
        assert_eq!(second.look_after(true, &events), None);
        assert!(!second.is_due() && !place.is_free());
        let (1, Said::Opened) = next(&inbox) else { panic!() };
    }

    /// Nor does the lock stay with a program that does not want it any more.
    #[test]
    fn one_that_is_given_away_and_not_wanted_is_free() {
        let place = Place::new("unwanted");
        for on in [true, false] {
            let (at, _reports, _heard) = place.one_user(Duration::ZERO);
            let (events, inbox) = mpsc::channel();
            let mut first = Mikro::default();
            opened(&mut first, at, &events, &inbox);
            let mut second = Mikro::default();
            second.use_it(MikroAt::OneUser(place.0.clone(), Box::new(|| None)));
            second.comes_after(first.leave().unwrap());
            ended(&second);
            assert!(!place.is_free());
            assert_eq!(second.look_after(on, &events), None);
            assert!(!second.is_due() && place.is_free());
        }
    }

    /// The one before can be closed just now, also by this program. That is
    /// no trouble, and neither is it when the next one comes much later.
    #[test]
    fn one_that_goes_dark_just_now_is_no_trouble() {
        let place = Place::new("dark");
        let (at, _reports, _heard) = place.one_user(Duration::ZERO);
        let (events, _inbox) = mpsc::channel();
        let mut mikro = Mikro::default();
        mikro.use_it(at);
        for _ in 0..2 {
            let other = claim(&place.0, MIKRO_LOCK).unwrap();
            assert_eq!(mikro.look_after(true, &events), None);
            drop(other);
            assert_eq!(mikro.look_after(true, &events), None);
            assert_eq!(mikro.look_after(false, &events), None);
            ended(&mikro);
            thread::sleep(LAST + Duration::from_millis(50));
        }
        // Nor when it was switched off meanwhile.
        let _other = claim(&place.0, MIKRO_LOCK).unwrap();
        assert_eq!(mikro.look_after(true, &events), None);
        assert_eq!(mikro.look_after(false, &events), None);
        thread::sleep(LAST + Duration::from_millis(50));
        assert_eq!(mikro.look_after(true, &events), None);
    }

    /// A folder that others can open is no place for a lock.
    #[test]
    fn a_lock_that_cannot_be_used_is_told() {
        use std::os::unix::fs::PermissionsExt;
        let place = Place::new("open");
        fs::create_dir(&place.0).unwrap();
        fs::set_permissions(&place.0, fs::Permissions::from_mode(0o755)).unwrap();
        let (at, _reports, _heard) = place.one_user(Duration::ZERO);
        let (events, _inbox) = mpsc::channel();
        let mut mikro = Mikro::default();
        mikro.use_it(at);
        let why = format!(
            "The Maschine Mikro cannot be used: {} must be a folder that only you can open.",
            place.0.display()
        );
        assert_eq!(mikro.look_after(true, &events), Some(why));
        assert_eq!(mikro.generation(), 0);
    }

    /// What finds the real one, with a folder of devices that are none. What
    /// it gives would open the device, and is not called here.
    #[test]
    fn the_real_one_is_locked_from_when_it_is_found() {
        let place = Place::new("usb");
        let (devices, dir) = (place.0.with_extension("devices"), || Ok(place.0.clone()));
        let found = || usb(&devices, dir(), None);
        let device = devices.join("hidraw99/device");
        fs::create_dir_all(&device).unwrap();
        assert!(found().is_none());
        assert!(!place.0.exists(), "one that is not plugged in locks nothing");
        fs::write(device.join("uevent"), format!("{ID}\nHID_PHYS=usb-2{INTERFACE}\n")).unwrap();
        let opener = found().unwrap().unwrap();
        assert!(!place.is_free() && place.0.join("mikro.lock").is_file());
        assert!(matches!(found(), Some(Err(LinkError::InUse))));
        // This program has the lock already, from the one before.
        let (open, held) = opener;
        drop(open);
        let again = usb(&devices, dir(), held).unwrap().unwrap();
        assert!(!place.is_free());
        drop(again);
        assert!(place.is_free());
        let nowhere = usb(&devices, Err(LinkError::NoRuntimeDir), None);
        assert!(matches!(nowhere, Some(Err(LinkError::NoRuntimeDir))));
        fs::remove_dir_all(devices).unwrap();
    }

    /// A window that was open when this program got its name has the Mikro
    /// until it is closed.
    #[test]
    fn a_window_from_before_the_name_keeps_the_mikro() {
        let place = Place::new("earlier");
        let (dir, earlier) = (place.0.join("isobront"), place.0.join("vs-studio"));
        fs::create_dir_all(&earlier).unwrap();
        let lock = File::create(earlier.join(MIKRO_LOCK)).unwrap();
        lock.lock().unwrap();
        assert!(matches!(mikro_lock(&dir, None), Err(LinkError::Earlier)));
        drop(lock);
        assert!(mikro_lock(&dir, None).is_ok());
    }

    /// The lock belongs to the wire, and is free only when that is closed.
    #[test]
    fn the_lock_ends_when_the_wire_is_closed() {
        /// Notes whether the lock was free when it was closed.
        struct Closing(PathBuf, Arc<Mutex<Option<bool>>>);

        impl Drop for Closing {
            fn drop(&mut self) {
                *self.1.lock().unwrap() = Some(claim(&self.0, MIKRO_LOCK).is_ok());
            }
        }

        impl Wire for Closing {
            fn read(&mut self, _report: &mut [u8], _limit: Duration) -> io::Result<usize> {
                Ok(0)
            }
            fn write(&mut self, _report: &[u8]) -> io::Result<()> {
                Ok(())
            }
            fn light(&mut self, _on: bool) -> io::Result<()> {
                Ok(())
            }
        }

        let place = Place::new("wire");
        let lock = || Arc::new(claim(&place.0, MIKRO_LOCK).unwrap());
        let free = Arc::<Mutex<Option<bool>>>::default();
        let closing = Closing(place.0.clone(), free.clone());
        let (open, held) = with_lock(lock(), Box::new(move || Ok(Box::new(closing))));
        let wire = open().unwrap_or_else(|why| panic!("{why}"));
        drop(held);
        assert!(!place.is_free());
        drop(wire);
        assert_eq!(*free.lock().unwrap(), Some(false), "it was closed first");
        assert!(place.is_free());
        // One that cannot be opened is free for another try.
        let (open, _) = with_lock(lock(), Box::new(|| Err("no such device".into())));
        assert_eq!(open().err().as_deref(), Some("no such device"));
        assert!(place.is_free());
    }

    /// The lock changes nothing of what the wire says and takes.
    #[test]
    fn a_wire_with_a_lock_is_the_same_wire() {
        struct Telling(Instant, Arc<Mutex<Vec<String>>>);

        impl Wire for Telling {
            fn read(&mut self, report: &mut [u8], limit: Duration) -> io::Result<usize> {
                report[0] = limit.as_millis() as u8;
                Ok(3)
            }
            fn write(&mut self, report: &[u8]) -> io::Result<()> {
                self.1.lock().unwrap().push(format!("{report:?}"));
                Err(io::Error::other("it is full"))
            }
            fn light(&mut self, on: bool) -> io::Result<()> {
                self.1.lock().unwrap().push(format!("light {on}"));
                Err(io::Error::other("no light"))
            }
            fn quiet(&self) -> Option<Duration> {
                Some(SILENT)
            }
            fn waited(&self) -> bool {
                false
            }
            fn found_empty(&self) -> Option<Instant> {
                Some(self.0)
            }
            fn ask(&mut self) -> Option<[u8; HANDS_LONG]> {
                Some([HANDS, 1, 2, 3, 4, 5])
            }
        }

        let place = Place::new("same");
        let (began, told) = (Instant::now(), Arc::<Mutex<Vec<String>>>::default());
        let telling = Telling(began, told.clone());
        let lock = Arc::new(claim(&place.0, MIKRO_LOCK).unwrap());
        let (open, _held) = with_lock(lock, Box::new(move || Ok(Box::new(telling))));
        let mut wire = open().unwrap_or_else(|why| panic!("{why}"));
        let mut report = [0; 2];
        assert_eq!(wire.read(&mut report, Duration::from_millis(7)).unwrap(), 3);
        assert_eq!(report, [7, 0]);
        assert_eq!(wire.write(&[1, 2]).unwrap_err().to_string(), "it is full");
        assert_eq!(wire.light(true).unwrap_err().to_string(), "no light");
        assert_eq!(*told.lock().unwrap(), ["[1, 2]", "light true"]);
        assert_eq!((wire.quiet(), wire.waited(), wire.found_empty()), (Some(SILENT), false, Some(began)));
        assert_eq!(wire.ask(), Some([HANDS, 1, 2, 3, 4, 5]));
        assert!(!place.is_free());
    }
}
