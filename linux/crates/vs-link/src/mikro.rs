//! A Maschine Mikro of the first generation: finds it, and turns its reports
//! into touches and what it is to show into its lamps and its display. What
//! a touch does and what is shown is decided by the engine.
//!
//! All numbers here were measured on a real one: see `linux/HARDWARE.md`.

mod font;
mod picture;

use crate::worker::Event;
use hidapi::{HidApi, HidDevice};
use picture::{HEIGHT, PARTS, Picture, WIDTH};
use std::{
    ffi::CString,
    fs, io,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError,
        mpsc::{self, Receiver, Sender, TryRecvError},
    },
    thread,
    time::{Duration, Instant},
};
use vs_engine::{Button, Lamps, Mikro as Used, Page, Touch};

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

/// The tables below that say NOT MEASURED YET are guesses. With them a press
/// could do the work of another button, so the real one is refused until they
/// are measured. A model in a test has these same tables on both sides.
const MEASURED: bool = false;

/// The bit of each button in the first report. NOT MEASURED YET.
const BUTTONS: [(u32, Button); Button::COUNT] = {
    let mut all = [(0, Button::Knob); Button::COUNT];
    let mut i = 0;
    while i < all.len() {
        all[i] = (i as u32, Button::ALL[i]);
        i += 1;
    }
    all
};
/// Which pad each of the Mikro's own numbers is. NOT MEASURED YET.
const PAD: [u8; 16] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
/// A pad is struck from this pressure on. NOT MEASURED YET.
const STRUCK: u16 = 200;
/// Below this it was let go, if it stays there for so many looks.
const LET_GO: u16 = 100;
const QUIET: u8 = 25;

/// How long one look at the reports waits. The pads send one every 1.3 ms.
const LOOK: Duration = Duration::from_millis(5);
/// One that ends sooner than this after it was opened does not work.
const WORKS: Duration = Duration::from_secs(3);
/// The display takes a new picture this often at most.
const PICTURE: Duration = Duration::from_millis(50);
/// The kernel keeps 64 reports, which is 85 ms of them. After a longer time
/// without a look the later ones are lost, and a button's release can be one
/// of them.
const GAP: Duration = Duration::from_millis(60);
const KEPT: usize = 64;
/// A real one that sends nothing for so long does not work any more.
const SILENT: Duration = Duration::from_secs(1);
/// How long the end of the program waits for it to go dark.
const LAST: Duration = Duration::from_millis(500);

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
}

/// Opens the one that was found. That can take a while, so its thread does it.
type Opener = Box<dyn FnOnce() -> Result<Box<dyn Wire>, String> + Send>;

/// Where the Mikro is.
pub enum MikroAt {
    /// Wherever it is plugged in.
    Usb,
    /// A model of it. It is asked for again after each one that ended.
    Model(Box<dyn FnMut() -> Option<Box<dyn Wire>> + Send>),
}

struct Usb(HidDevice);

impl Usb {
    fn open(path: &Path) -> Result<Self, String> {
        let name = CString::new(path.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
        let api = HidApi::new().map_err(|e| e.to_string())?;
        api.open_path(&name).map(Self).map_err(|e| e.to_string())
    }
}

impl Wire for Usb {
    fn read(&mut self, report: &mut [u8], limit: Duration) -> io::Result<usize> {
        self.0.read_timeout(report, limit.as_millis() as i32).map_err(io::Error::other)
    }

    fn write(&mut self, report: &[u8]) -> io::Result<()> {
        match self.0.write(report).map_err(io::Error::other)? {
            taken if taken == report.len() => Ok(()),
            taken => Err(io::Error::other(format!("it took {taken} of {} bytes", report.len()))),
        }
    }

    fn light(&mut self, on: bool) -> io::Result<()> {
        self.0.send_feature_report(&screen(on)).map_err(io::Error::other)
    }

    fn quiet(&self) -> Option<Duration> {
        Some(SILENT)
    }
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

/// What the hands did, from one report to the next.
#[derive(Default)]
struct Hands {
    down: u32,
    /// The place of the knob, from 0 to 15. It is not known before it moved.
    knob: Option<u8>,
    struck: [bool; 16],
    /// How many looks a pad was quiet since it was let go.
    quiet: [u8; 16],
}

impl Hands {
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
        let (struck, quiet) = (&mut self.struck[usize::from(index)], &mut self.quiet[usize::from(index)]);
        if !*struck && pressure >= STRUCK {
            (*struck, *quiet) = (true, 0);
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
    /// It is to go dark, and nobody asks it anything more.
    ends: bool,
}

/// What it shows.
struct Shown {
    lamps: Option<Lamps>,
    parts: [Option<Vec<u8>>; PARTS],
}

pub(crate) enum Said {
    /// It is open and works.
    Opened,
    /// It could not be opened.
    Failed(String),
    /// And when it was touched: this can wait a while until it is heard.
    Touched(Touch, Instant),
    /// Reports were lost. Which buttons are held is not known any more.
    LetGo,
    /// The display begins to change.
    Drawing,
    /// This page is on the display.
    Drawn(Page),
    Gone(String),
}

fn run(wire: &mut dyn Wire, wanted: &Mutex<Wanted>, mut say: impl FnMut(Said)) -> io::Result<()> {
    let mut hands = Hands::default();
    let mut shown = Shown { lamps: None, parts: [const { None }; PARTS] };
    let mut drawing: Option<(Page, Picture, usize)> = None;
    let (mut drawn, mut began) = (0, None::<Instant>);
    let mut report = [0; REPORT];
    wire.light(true)?;
    let (mut looked, mut heard) = (Instant::now(), Instant::now());
    // How many of the next reports the kernel can have kept from before it
    // lost some.
    let mut kept = 0;
    loop {
        let length = wire.read(&mut report, LOOK)?;
        let late = looked.elapsed() > GAP;
        looked = Instant::now();
        if length > 0 {
            heard = looked;
        } else if wire.quiet().is_some_and(|limit| heard.elapsed() > limit) {
            return Err(io::Error::other("it sends nothing any more"));
        }
        if late {
            say(Said::LetGo);
            kept = if length == 0 { 0 } else { KEPT };
        }
        hands.hear(&report[..length], |touch| say(Said::Touched(touch, looked)))?;
        if kept > 0 {
            // A press among those that were kept can have lost its release.
            // So after the last of them nothing is held either.
            kept = if length == 0 { 0 } else { kept - 1 };
            if kept == 0 {
                say(Said::LetGo);
            }
        }
        let (lit, number, page) = {
            let wanted = wanted.lock().unwrap_or_else(PoisonError::into_inner);
            if wanted.ends {
                break;
            }
            let due = drawing.is_none()
                && wanted.number != drawn
                && began.is_none_or(|began| began.elapsed() >= PICTURE);
            (wanted.lamps, wanted.number, wanted.page.clone().filter(|_| due))
        };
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
            say(Said::Drawn(page));
        }
    }
    wire.write(&lamps(&Lamps::default()))?;
    for part in 0..PARTS {
        wire.write(&dots(&Picture::EMPTY, part))?;
    }
    wire.light(false)
}

/// None while there is none.
fn plugged_in(at: &mut MikroAt) -> Option<Result<Opener, String>> {
    Some(match at {
        MikroAt::Model(next) => {
            let wire = next()?;
            Ok(Box::new(move || Ok(wire)))
        }
        MikroAt::Usb => {
            let path = find(Path::new("/sys/class/hidraw"))?;
            if !MEASURED {
                return Some(Err("its buttons are not measured yet".into()));
            }
            Ok(Box::new(move || {
                let opened = Usb::open(&path).map(|usb| Box::new(usb) as Box<dyn Wire>);
                opened.map_err(|why| format!("{}: {why}", path.display()))
            }))
        }
    })
}

/// Its thread. Nothing here waits for the USB: the thread that asks is the
/// one that sends to the recorder.
struct Open {
    wanted: Arc<Mutex<Wanted>>,
    /// Closed at its other end when the thread is over.
    over: Receiver<()>,
    /// It said that it is open and works.
    works: bool,
}

impl Open {
    fn new(open: Opener, generation: u64, events: Sender<Event>) -> Result<Self, String> {
        let first = Wanted { lamps: Lamps::default(), number: 0, page: None, about: None, ends: false };
        let wanted = Arc::new(Mutex::new(first));
        let shared = wanted.clone();
        let (running, over) = mpsc::channel();
        let thread = thread::Builder::new().name("vs-mikro".into()).spawn(move || {
            // Held until the thread ends, whichever way.
            let _running = running;
            // The worker is gone only while the program is closing.
            let say = |said| _ = events.send(Event::Mikro(generation, said));
            let mut wire = match open() {
                Ok(wire) => wire,
                Err(why) => return say(Said::Failed(why)),
            };
            say(Said::Opened);
            if let Err(why) = run(&mut *wire, &shared, say) {
                say(Said::Gone(why.to_string()));
            }
        });
        thread.map_err(|e| e.to_string())?;
        Ok(Self { wanted, over, works: false })
    }

    /// Tells it to go dark and to end. It does that by itself.
    fn end(&self) {
        self.wanted.lock().unwrap_or_else(PoisonError::into_inner).ends = true;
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
}

impl Mikro {
    pub fn use_it(&mut self, at: MikroAt) {
        self.close();
        self.at = Some(at);
    }

    /// Opens it when it is plugged in and wanted. Returns why it cannot be used.
    pub fn look_after(&mut self, on: bool, events: &Sender<Event>) -> Option<String> {
        if !on && self.open.is_some() {
            self.close();
        }
        if self.closing.as_ref().is_some_and(Open::is_over) {
            self.closing = None;
        }
        if !on {
            // Switched off, it is no trouble.
            self.trouble = None;
            return None;
        }
        if self.open.is_none() && self.closing.is_none() {
            let Some(open) = self.at.as_mut().and_then(plugged_in) else {
                self.trouble = None;
                return None;
            };
            match open.and_then(|open| Open::new(open, self.generation + 1, events.clone())) {
                Ok(open) => {
                    self.generation += 1;
                    (self.open, self.opened) = (Some(open), Some(Instant::now()));
                }
                Err(why) => self.failed(&why),
            }
        } else if self.is_open() && !self.is_new() {
            self.trouble = None;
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

    /// Its thread opened it.
    pub fn opened(&mut self) {
        if let Some(open) = &mut self.open {
            open.works = true;
        }
    }

    /// Its thread could not open it.
    pub fn failed(&mut self, why: &str) {
        self.trouble = Some(format!("{} cannot be used: {why}.", Used::NAME));
        self.close();
    }

    pub fn gone(&mut self, why: &str) {
        if self.is_new() {
            self.trouble = Some(format!("{} stopped working: {why}.", Used::NAME));
        }
        self.close();
    }

    /// It goes dark by itself after this. Nothing here waits for that.
    pub fn close(&mut self) {
        if let Some(open) = self.open.take() {
            open.end();
            // None is closing now: one is opened only when the last one ended.
            self.closing = Some(open);
            self.generation += 1;
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
    use vs_engine::Button::{Enter, Mute, Play, Rec, Shift};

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
        let dir = std::env::temp_dir().join(format!("vs-mikro-unit-{}", std::process::id()));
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
    }

    impl Model {
        fn new(reports: Receiver<Vec<u8>>, heard: &Arc<Mutex<Heard>>) -> Self {
            Self { reports, heard: heard.clone(), slow: Duration::ZERO, quiet: None }
        }
    }

    impl Wire for Model {
        fn read(&mut self, report: &mut [u8], limit: Duration) -> io::Result<usize> {
            match self.reports.recv_timeout(limit) {
                // Nobody looks at it for a while, as on a computer that has
                // much else to do. What it kept meanwhile comes after that.
                Ok(sent) if sent.is_empty() => {
                    thread::sleep(GAP + Duration::from_millis(40));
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
            let (_, Said::Drawn(drawn)) = next(inbox) else { panic!() };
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
                (_, Said::Drawn(Page::Text { lines, .. })) => {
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

    /// The kernel keeps the reports of 85 ms. After a longer time without a
    /// look, the release of a button can be among those that were lost.
    #[test]
    fn a_look_that_came_late_says_that_nothing_is_held() {
        let (at, sender, _heard) = plugged_as(GAP + Duration::from_millis(40), None);
        let (events, inbox) = mpsc::channel();
        let mut mikro = Mikro::default();
        opened(&mut mikro, at, &events, &inbox);
        sender.send(held(&[Play], 0)).unwrap();
        let (_, Said::Touched(Touch::Press(Play), _)) = next(&inbox) else { panic!() };
        // Each report that is written keeps it from looking for too long.
        mikro.show(Lamps { warm: [3; 16], ..Lamps::default() }, page("One"), None);
        let (mut for_the_lamps, mut for_the_dots) = (0, 0);
        let mut drawing = false;
        loop {
            match next_of_all(&inbox) {
                (_, Said::LetGo) if drawing => for_the_dots += 1,
                (_, Said::LetGo) => for_the_lamps += 1,
                (_, Said::Drawing) => drawing = true,
                (_, Said::Drawn(_)) => break,
                _ => panic!("it was not touched"),
            }
        }
        assert!(for_the_lamps >= 1 && for_the_dots >= 3, "{for_the_lamps} and {for_the_dots}");
        let (_, Said::LetGo) = next_of_all(&inbox) else { panic!("after the last part too") };
        // A button that is still down is not pressed again by that.
        sender.send(held(&[Play, Mute], 0)).unwrap();
        let (_, Said::Touched(touch, _)) = next(&inbox) else { panic!() };
        assert_eq!(touch, Touch::Press(Mute));
        sender.send(held(&[Mute], 0)).unwrap();
        let (_, Said::Touched(touch, _)) = next(&inbox) else { panic!() };
        assert_eq!(touch, Touch::Release(Play), "and its release is told when it comes");
    }

    /// What the kernel kept while nobody looked is read first, and then what
    /// came after the loss. A press among what was kept can have lost its
    /// release. So nothing is held after the last report that was kept.
    #[test]
    fn a_press_that_was_kept_while_reports_were_lost_is_not_held_either() {
        let (at, sender, _heard) = plugged();
        let (events, inbox) = mpsc::channel();
        let mut mikro = Mikro::default();
        opened(&mut mikro, at, &events, &inbox);
        // All that it says from a press on, up to the next press.
        let after = |inbox: &Receiver<Event>, from: Button, to: Button| {
            let mut between = Vec::new();
            let mut began = false;
            loop {
                match next_of_all(inbox) {
                    (_, Said::Touched(Touch::Press(button), _)) if button == to => return between,
                    (_, Said::Touched(Touch::Press(button), _)) if button == from => began = true,
                    (_, said) if began => between.push(matches!(said, Said::LetGo)),
                    _ => {}
                }
            }
        };

        // Nobody looked for a while, and one report was kept: a press. The
        // queue is empty after it.
        sender.send(Vec::new()).unwrap();
        sender.send(held(&[Enter], 0)).unwrap();
        let mut late = false;
        loop {
            match next_of_all(&inbox) {
                (_, Said::LetGo) => late = true,
                (_, Said::Touched(Touch::Press(Enter), _)) => break,
                _ => panic!("nothing else was done"),
            }
        }
        assert!(late, "it says first that reports were lost");
        let (_, Said::LetGo) = next_of_all(&inbox) else { panic!("that press is not held either") };

        // The kernel keeps 64. The last of them is a press too, and what
        // comes after them was not lost.
        sender.send(Vec::new()).unwrap();
        sender.send(held(&[Enter, Play], 0)).unwrap();
        for _ in 0..KEPT - 2 {
            sender.send(pressed(&[])).unwrap();
        }
        sender.send(held(&[Enter, Play, Mute], 0)).unwrap();
        for _ in 0..200 {
            sender.send(pressed(&[])).unwrap();
        }
        sender.send(held(&[Enter, Play, Mute, Rec], 0)).unwrap();
        let said = after(&inbox, Mute, Rec);
        assert!(said.contains(&true), "after the last one that was kept, nothing is held: {said:?}");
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
        let (_, Said::Drawn(_)) = next(&inbox) else { panic!() };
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

    #[test]
    fn one_that_cannot_be_opened_says_why_and_is_tried_again() {
        let (events, inbox) = mpsc::channel();
        let no: Opener = Box::new(|| Err("/dev/hidraw9: it is in use".into()));
        let open = Open::new(no, 4, events.clone()).unwrap();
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
}
