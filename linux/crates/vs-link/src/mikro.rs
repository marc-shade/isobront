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
    sync::{Arc, Mutex, PoisonError, mpsc::Sender},
    thread::{self, JoinHandle},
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
const REPORT: usize = 65;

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

/// How the reports get to it and from it.
pub trait Wire: Send {
    /// Waits for a report for at most `limit`, and returns how long it is: 0
    /// if none came.
    fn read(&mut self, report: &mut [u8], limit: Duration) -> io::Result<usize>;
    fn write(&mut self, report: &[u8]) -> io::Result<()>;
    /// The light behind the display. It is off until it was set once.
    fn light(&mut self, on: bool) -> io::Result<()>;
}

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
        self.0.write(report).map(|_| ()).map_err(io::Error::other)
    }

    fn light(&mut self, on: bool) -> io::Result<()> {
        self.0.send_feature_report(&screen(on)).map_err(io::Error::other)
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
    fn hear(&mut self, report: &[u8], mut touched: impl FnMut(Touch)) {
        match report {
            [HANDS, a, b, c, d, knob, ..] => {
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

// ---- the thread ----

/// What it is to show, from the engine.
#[derive(Clone)]
struct Wanted {
    lamps: Lamps,
    /// Counts the pages.
    number: u64,
    page: Option<Page>,
    /// It is to go dark, and nobody asks it anything more.
    ends: bool,
}

/// What it shows.
struct Shown {
    lamps: Option<Lamps>,
    parts: [Option<Vec<u8>>; PARTS],
}

pub(crate) enum Said {
    Touched(Touch),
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
    loop {
        let length = wire.read(&mut report, LOOK)?;
        hands.hear(&report[..length], |touch| say(Said::Touched(touch)));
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
fn plugged_in(at: &mut MikroAt) -> Option<Result<Box<dyn Wire>, String>> {
    Some(match at {
        MikroAt::Model(next) => Ok(next()?),
        MikroAt::Usb => {
            let path = find(Path::new("/sys/class/hidraw"))?;
            if !MEASURED {
                return Some(Err("its buttons are not measured yet".into()));
            }
            Usb::open(&path).map(|usb| Box::new(usb) as _).map_err(|why| format!("{}: {why}", path.display()))
        }
    })
}

struct Open {
    wanted: Arc<Mutex<Wanted>>,
    thread: Option<JoinHandle<()>>,
}

impl Open {
    fn new(mut wire: Box<dyn Wire>, generation: u64, events: Sender<Event>) -> Result<Self, String> {
        let first = Wanted { lamps: Lamps::default(), number: 0, page: None, ends: false };
        let wanted = Arc::new(Mutex::new(first));
        let shared = wanted.clone();
        let thread = thread::Builder::new().name("vs-mikro".into()).spawn(move || {
            // The worker is gone only while the program is closing.
            let say = |said| _ = events.send(Event::Mikro(generation, said));
            if let Err(why) = run(&mut *wire, &shared, say) {
                _ = events.send(Event::Mikro(generation, Said::Gone(why.to_string())));
            }
        });
        Ok(Self { wanted, thread: Some(thread.map_err(|e| e.to_string())?) })
    }
}

impl Drop for Open {
    /// It would keep its lamps and its picture when nobody is there any more.
    fn drop(&mut self) {
        self.wanted.lock().unwrap_or_else(PoisonError::into_inner).ends = true;
        if let Some(thread) = self.thread.take() {
            // A panic there was already printed by the panic handler.
            let _ = thread.join();
        }
    }
}

/// The one that this program uses, if there is one.
#[derive(Default)]
pub(crate) struct Mikro {
    /// None for a program without a window, which leaves it alone.
    at: Option<MikroAt>,
    open: Option<Open>,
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
        if self.open.is_none() {
            let Some(wire) = self.at.as_mut().filter(|_| on).and_then(plugged_in) else {
                self.trouble = None;
                return None;
            };
            match wire.and_then(|wire| Open::new(wire, self.generation + 1, events.clone())) {
                Ok(open) => {
                    self.generation += 1;
                    (self.open, self.opened) = (Some(open), Some(Instant::now()));
                }
                Err(why) => self.trouble = Some(format!("{} cannot be used: {why}.", Used::NAME)),
            }
        } else if !self.is_new() {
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

    pub const fn is_open(&self) -> bool {
        self.open.is_some()
    }

    pub fn gone(&mut self, why: &str) {
        if self.is_new() {
            self.trouble = Some(format!("{} stopped working: {why}.", Used::NAME));
        }
        self.close();
    }

    pub fn close(&mut self) {
        self.open = None;
        self.generation += 1;
    }

    /// What it is to show from now on.
    pub fn show(&mut self, lamps: Lamps, page: Page) {
        let Some(open) = &self.open else { return };
        let mut wanted = open.wanted.lock().unwrap_or_else(PoisonError::into_inner);
        wanted.lamps = lamps;
        if wanted.page.as_ref() != Some(&page) {
            wanted.page = Some(page);
            wanted.number += 1;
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
        hands.hear(report, |touch| all.push(touch));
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
        for report in [&[][..], &[HANDS], &[HANDS, 255, 255, 255], &[0x77; 65], &[PADS, 0xFF]] {
            assert_eq!(touches(&mut hands, report), [], "{report:?}");
        }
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
    }

    impl Wire for Model {
        fn read(&mut self, report: &mut [u8], limit: Duration) -> io::Result<usize> {
            match self.reports.recv_timeout(limit) {
                Ok(sent) => {
                    report[..sent.len()].copy_from_slice(&sent);
                    Ok(sent.len())
                }
                Err(RecvTimeoutError::Timeout) => Ok(0),
                Err(RecvTimeoutError::Disconnected) => Err(io::Error::other("unplugged")),
            }
        }
        fn write(&mut self, report: &[u8]) -> io::Result<()> {
            self.heard.lock().unwrap().written.push(report.into());
            Ok(())
        }
        fn light(&mut self, on: bool) -> io::Result<()> {
            self.heard.lock().unwrap().light = Some(on);
            Ok(())
        }
    }

    /// One that can be plugged in once, and its other ends.
    fn plugged() -> (MikroAt, Sender<Vec<u8>>, Arc<Mutex<Heard>>) {
        let (sender, reports) = mpsc::channel();
        let heard = Arc::<Mutex<Heard>>::default();
        let mut one = Some(Model { reports, heard: heard.clone() });
        (MikroAt::Model(Box::new(move || one.take().map(|model| Box::new(model) as _))), sender, heard)
    }

    fn next(inbox: &Receiver<Event>) -> (u64, Said) {
        match inbox.recv_timeout(Duration::from_secs(5)) {
            Ok(Event::Mikro(generation, said)) => (generation, said),
            _ => panic!("nothing was said"),
        }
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
        mikro.use_it(at);
        assert_eq!(mikro.look_after(true, &events), None);
        assert!(mikro.is_open());
        let light = Lamps { warm: [3; 16], ..Lamps::default() };
        mikro.show(light, page("One"));
        let written = |inbox: &Receiver<Event>, wanted: &str| {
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
        // Only the first row differs.
        mikro.show(light, page("Two"));
        let second = written(&inbox, "Two");
        assert_eq!(second.len(), 1);
        assert_eq!(second[0][1..5], [0, 0, 0, 0]);
        // The same again is nothing new.
        mikro.show(light, page("Two"));
        thread::sleep(Duration::from_millis(100));
        assert!(heard.lock().unwrap().written.is_empty());
        assert_eq!(heard.lock().unwrap().light, Some(true));

        sender.send(held(&[Play], 0)).unwrap();
        let (generation, Said::Touched(touch)) = next(&inbox) else { panic!() };
        assert_eq!((generation, touch), (mikro.generation(), Touch::Press(Play)));

        assert_eq!(mikro.look_after(false, &events), None);
        assert!(!mikro.is_open() && mikro.generation() != generation);
        let Heard { written: last, light } = std::mem::take(&mut *heard.lock().unwrap());
        assert_eq!(last[0], lamps(&Lamps::default()));
        assert_eq!(last.len(), 5);
        assert!(last[1..].iter().all(|r| r[0] == DOTS && r[9..].iter().all(|b| *b == 0)));
        assert_eq!(light, Some(false));
    }

    #[test]
    fn a_picture_is_given_time_to_be_seen() {
        let (at, _sender, heard) = plugged();
        let (events, inbox) = mpsc::channel();
        let mut mikro = Mikro::default();
        mikro.use_it(at);
        mikro.look_after(true, &events);
        let began = Instant::now();
        let mut number = 0;
        while began.elapsed() < Duration::from_millis(500) {
            number += 1;
            mikro.show(Lamps::default(), page(&number.to_string()));
            thread::sleep(Duration::from_millis(1));
        }
        let mut drawn = 0;
        while drawn != number {
            let (_, Said::Drawn(Page::Text { lines, .. })) = next(&inbox) else { panic!() };
            let now = lines[0].parse().unwrap();
            assert!(now > drawn, "never an older one");
            drawn = now;
        }
        let pictures = heard.lock().unwrap().written.iter().filter(|r| r[0] == DOTS).count();
        assert!((5..=15).contains(&pictures), "{pictures} for {number} pages in half a second");
    }

    #[test]
    fn one_that_is_pulled_out_says_so_once() {
        let (at, sender, _heard) = plugged();
        let (events, inbox) = mpsc::channel();
        let mut mikro = Mikro::default();
        mikro.use_it(at);
        mikro.look_after(true, &events);
        sender.send(held(&[Rec], 0)).unwrap();
        assert!(matches!(next(&inbox), (_, Said::Touched(Touch::Press(Rec)))));
        drop(sender);
        let (generation, Said::Gone(why)) = next(&inbox) else { panic!() };
        assert_eq!(generation, mikro.generation());
        mikro.gone(&why);
        assert!(!mikro.is_open());
        assert_eq!(mikro.look_after(true, &events), None, "it is not plugged in any more");

        // Another one, which ends as soon as it is opened.
        mikro.use_it(MikroAt::Model(Box::new(|| {
            let (_, reports) = mpsc::channel();
            Some(Box::new(Model { reports, heard: Arc::default() }))
        })));
        mikro.look_after(true, &events);
        let (_, Said::Gone(why)) = next(&inbox) else { panic!() };
        mikro.gone(&why);
        let told = mikro.look_after(true, &events);
        assert_eq!(told.as_deref(), Some("The Maschine Mikro stopped working: unplugged."));
    }
}
