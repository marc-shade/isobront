//! A track of the Tracker plays on an instrument, here a pipe, while the
//! sampler plays on the ALSA PCM `null` in real time. No sound card is opened,
//! and no MIDI port.
use isobront_engine::{Command, Engine, Song};
use isobront_link::{Instruments, Part, Track};
use isobront_tracker::{Bus, Device, Kit, Playback, Render, Step, edit};
use std::{
    fs::{self, File},
    io::Read,
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
    process::Command as Process,
    thread::sleep,
    time::{Duration, Instant},
};

const RATE: u32 = 44100;
/// Nobody waits longer than this.
const LIMIT: Duration = Duration::from_secs(8);

fn null() -> Device {
    Device { name: "null".into(), digital: false }
}

/// A bar at 120 bpm, which is two seconds: a Kick on its first step, and a
/// Reese from the fifth step on, for longer than the bar.
fn song() -> Song {
    let mut engine = Engine::new(16);
    for (row, lane, gate) in [(0, 0, 5), (4, 5, 90)] {
        let step = Step { velocity: 100, gate, ..Step::brush(lane) };
        let cell = edit(&engine.state().session.song, 0, row, lane, Some(step)).unwrap();
        engine.command(Command::Song(cell), Duration::ZERO).unwrap();
    }
    (*engine.state().session.song).clone()
}

fn bar() -> Render {
    Render::live(&song(), Kit::default(), RATE, Some(0)).unwrap()
}

/// The instrument: what it was sent, and when that was seen.
struct Synth {
    folder: PathBuf,
    end: File,
}

impl Synth {
    /// Tracks 1 and 6 play on it, the first one as a drum.
    fn new(name: &str) -> (Self, Instruments) {
        let folder =
            std::env::temp_dir().join(format!("isobront-tracker-synth-{}-{name}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let port = folder.join("port");
        assert!(Process::new("mkfifo").arg(&port).status().unwrap().success());
        let end = File::options().read(true).write(true).custom_flags(0o4000).open(&port).unwrap();
        let mut synth = Self { folder, end };
        let mut band = Instruments::default();
        let port = port.to_str().unwrap();
        band.choose(std::array::from_fn(|lane| {
            let part = |channel, key| Some(Part { port: port.into(), channel, key });
            match lane {
                0 => Track { samples: true, part: part(9, Some(36)) },
                5 => Track { samples: false, part: part(5, None) },
                _ => Track::default(),
            }
        }))
        .unwrap();
        // The port is open after the first look.
        let (mut probe, began) = (band.feed(), Instant::now());
        while synth.heard().is_empty() {
            assert!(began.elapsed() < LIMIT);
            probe.note(Instant::now(), 0, 1, 1);
            sleep(Duration::from_millis(20));
        }
        drop(probe);
        sleep(Duration::from_millis(40));
        synth.heard();
        (synth, band)
    }

    fn heard(&mut self) -> Vec<[u8; 3]> {
        let mut bytes = Vec::new();
        // The pipe never ends. So this stops when it is empty.
        let _ = self.end.read_to_end(&mut bytes);
        // The sign of life that an instrument gets is no note.
        bytes.retain(|&byte| byte != 0xfe);
        bytes.as_chunks().0.to_vec()
    }

    /// The next notes, each with the milliseconds since `from`.
    fn next(&mut self, count: usize, from: Instant) -> Vec<([u8; 3], u128)> {
        let mut notes = Vec::new();
        while notes.len() < count {
            assert!(from.elapsed() < LIMIT, "{notes:?}");
            let now = from.elapsed().as_millis();
            notes.extend(self.heard().into_iter().map(|note| (note, now)));
            sleep(Duration::from_millis(1));
        }
        notes
    }
}

impl Drop for Synth {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.folder).unwrap();
    }
}

const KICK: [u8; 3] = [0x99, 36, 100];
const KICK_OFF: [u8; 3] = [0x89, 36, 0];
const REESE: [u8; 3] = [0x95, 41, 100];
const REESE_OFF: [u8; 3] = [0x85, 41, 0];

/// The song goes round, and the instrument with it. The notes come at their
/// time, and the end of the output releases what is held.
#[test]
fn an_instrument_plays_along_with_the_song() {
    let (mut synth, mut band) = Synth::new("along");
    let player = Playback::live(null(), bar().with_instruments(band.feed(), Bus::Mix), Bus::Mix).unwrap();
    let live = player.handle().unwrap();
    let began = Instant::now();
    while !live.song(true) {
        assert!(began.elapsed() < LIMIT);
        sleep(Duration::from_millis(1));
    }
    let from = Instant::now();
    let notes = synth.next(7, from);
    let (what, when): (Vec<_>, Vec<_>) = notes.into_iter().unzip();
    assert_eq!(what, [KICK, KICK_OFF, REESE, REESE_OFF, KICK, KICK_OFF, REESE]);
    for (due, seen) in [0, 104, 500, 2000, 2000, 2104, 2500].into_iter().zip(&when) {
        assert!((due..due + 200).contains(seen), "{when:?}");
    }
    // The song rests: its note is released. A pad is struck then.
    assert!(live.song(false));
    assert_eq!(synth.next(1, Instant::now())[0].0, REESE_OFF);
    assert!(live.play(5, 43, 90));
    assert_eq!(synth.next(1, Instant::now())[0].0, [0x95, 43, 90]);
    drop(player);
    assert_eq!(synth.next(1, Instant::now())[0].0, [0x85, 43, 0]);
}

/// Another song on the same output, and the end of the program in the middle
/// of a note, when nobody stops the output first.
#[test]
fn another_song_and_the_end_of_the_program_release_what_is_held() {
    let (mut synth, mut band) = Synth::new("end");
    let mut render = bar().with_instruments(band.feed(), Bus::Mix);
    render.locate(20_000).unwrap();
    let player = Playback::live(null(), render, Bus::Mix).unwrap();
    let live = player.handle().unwrap();
    let began = Instant::now();
    while !live.play(5, 43, 90) {
        assert!(began.elapsed() < LIMIT);
        sleep(Duration::from_millis(1));
    }
    assert_eq!(synth.next(1, Instant::now())[0].0, [0x95, 43, 90]);
    let mut other = bar().with_instruments(band.feed(), Bus::Mix);
    other.locate(21_000).unwrap();
    player.load(other, true).unwrap();
    let notes: Vec<_> = synth.next(2, Instant::now()).into_iter().map(|(note, _)| note).collect();
    assert_eq!(notes, [[0x85, 43, 0], REESE]);
    drop(band);
    assert_eq!(synth.heard(), [REESE_OFF], "it is there when the instruments are gone");
    drop(player);
}
