//! The pads of a Maschine Mikro through the whole program: from the hand on a
//! model of it to the samples in the file of an ALSA PCM. Each test runs in a
//! process of its own, with folders of its own and no other PCM. The recorder
//! is the model.
//!
//! Not covered: the real Mikro, a sound device, a display, and how long after
//! the strike a sound is heard.
use super::*;
use egui::{Key, vec2};
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};
use isobront::gamepad::{Axes, Pad};
use isobront_engine::{Control, Local, MikroMode, Motion, Note, Record, Song, SongCommand, velocity};
use isobront_link::{JoyFile, Wire};
use isobront_proto::{Strip, TrackStatus};
use isobront_tracker::{Bus, JUNGLE, Kit, Render, Step, edit};
use std::{
    collections::VecDeque,
    env, fs, io,
    io::{BufRead, BufReader},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    process::{self, Child, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
    thread::sleep,
};

/// Buttons of the Mikro, as bits of its first report.
const REC: u32 = 1 << 2;
const PLAY: u32 = 1 << 3;
const GRID: u32 = 1 << 4;
const SELECT: u32 = 1 << 26;
const PAD_MODE: u32 = 1 << 29;
/// Pads that play these lanes. Both count from 0.
const KICK: usize = 0;
const SNARE: usize = 1;
const HATS: usize = 2;
const SUB: usize = 4;
/// How hard a pad is struck.
const HARD: u16 = 1500;
/// Of the line output. A frame in the file has 8 bytes.
const RATE: usize = 44100;

/// The hands on the Mikro, and how often it was opened.
#[derive(Clone, Default)]
struct Hands(Arc<Mutex<Held>>);

#[derive(Default)]
struct Held {
    /// What its next reports with the buttons say.
    buttons: VecDeque<u32>,
    /// How hard each pad is pressed, as the Mikro counts them.
    pads: [u16; 16],
    opened: usize,
}

impl Hands {
    fn at(&self, lock: PathBuf) -> MikroAt {
        let hands = self.clone();
        let next = move || {
            let mut held = hands.0.lock().unwrap();
            held.opened += 1;
            held.buttons.clear();
            Some(Box::new(Model(hands.clone())) as Box<dyn Wire>)
        };
        MikroAt::OneUser(lock, Box::new(next))
    }

    /// It counts the rows of its pads from the top.
    fn press(&self, pad: usize, pressure: u16) {
        self.0.lock().unwrap().pads[pad ^ 12] = pressure;
    }

    fn opened(&self) -> usize {
        self.0.lock().unwrap().opened
    }
}

/// It sends its pads all the time, and its buttons when they change.
struct Model(Hands);

impl Wire for Model {
    fn read(&mut self, report: &mut [u8], _limit: Duration) -> io::Result<usize> {
        sleep(Duration::from_millis(2));
        let mut held = self.0.0.lock().unwrap();
        if let Some(buttons) = held.buttons.pop_front() {
            (report[0], report[5]) = (1, 0);
            report[1..5].copy_from_slice(&buttons.to_le_bytes());
            return Ok(6);
        }
        report[0] = 0x20;
        for (i, word) in report[1..65].as_chunks_mut::<2>().0.iter_mut().enumerate() {
            *word = ((i as u16 % 16) << 12 | held.pads[i % 16]).to_le_bytes();
        }
        Ok(65)
    }
    fn write(&mut self, _report: &[u8]) -> io::Result<()> {
        Ok(())
    }
    fn light(&mut self, _on: bool) -> io::Result<()> {
        Ok(())
    }
}

struct Recorder(Child);

impl Recorder {
    fn start(dir: &Path) -> Self {
        let script = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../conformance/recorder_pipe.py");
        let mut model = process::Command::new("python3")
            .args(["-B", script, "--tx"])
            .arg(dir.join("from-recorder"))
            .arg("--rx")
            .arg(dir.join("to-recorder"))
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut ready = String::new();
        BufReader::new(model.stdout.take().unwrap()).read_line(&mut ready).unwrap();
        assert_eq!(ready, "ready\n");
        Self(model)
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

fn configuration(dir: &Path) -> String {
    format!(
        "pcm.null {{ type null }}\n\
         pcm.default {{ type file slave.pcm \"null\" file \"{}\" format \"raw\" }}\n",
        dir.join("line.raw").display()
    )
}

/// The program, the hands on its Mikro, and what its line output writes.
struct Room {
    w: Harness<'static, App>,
    hands: Hands,
    began: Instant,
    /// The window is drawn while the test waits.
    drawn: bool,
    dir: PathBuf,
    file: PathBuf,
    recorder: Option<Recorder>,
}

/// Runs this in the window without a recorder, and in the one that was started
/// with a recorder.
fn both(name: &str, run: fn(&mut Room)) {
    alone(name, &["offline", "recorder"], run);
}

/// Runs a test in a process of its own for each of these windows.
fn alone(name: &str, windows: &[&str], run: fn(&mut Room)) {
    apart(name, windows, |dir| run(&mut Room::new(dir)));
}

/// The same, and the test starts the windows itself in this folder.
fn apart(name: &str, windows: &[&str], run: impl Fn(&Path)) {
    if let Some(dir) = env::var_os("ISOBRONT_TEST_PADS").map(PathBuf::from) {
        assert_eq!(env::var_os("ISOBRONT_RUNTIME_DIR").unwrap(), dir.join("run"));
        assert_eq!(env::var_os("ALSA_CONFIG_PATH").unwrap(), dir.join("alsa.conf"));
        assert_eq!(fs::read_to_string(dir.join("alsa.conf")).unwrap(), configuration(&dir));
        return run(&dir);
    }
    // The path of a socket has a limit of 108 bytes, so this is short.
    static ROOMS: AtomicUsize = AtomicUsize::new(0);
    let room = ROOMS.fetch_add(1, Ordering::Relaxed);
    let root = env::temp_dir().join(format!("isobront-pads-{}-{room}", process::id()));
    fs::create_dir(&root).unwrap();
    let mut failed = Vec::new();
    for window in windows {
        let dir = root.join(window);
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("alsa.conf"), configuration(&dir)).unwrap();
        let status = process::Command::new(env::current_exe().unwrap())
            .args(["--exact", &format!("pads_test::{name}"), "--nocapture"])
            .env("ISOBRONT_TEST_PADS", &dir)
            .env("ALSA_CONFIG_PATH", dir.join("alsa.conf"))
            .env("ISOBRONT_RUNTIME_DIR", dir.join("run"))
            .env("ISOBRONT_CONFIG_DIR", dir.join("config"))
            .env("ISOBRONT_DATA_DIR", dir.join("data"))
            .status()
            .unwrap();
        if !status.success() {
            failed.push(window);
        }
    }
    // The files are large, and the folder for them can be in the memory.
    fs::remove_dir_all(root).unwrap();
    assert!(failed.is_empty(), "{name} failed in the window {failed:?}");
}

impl Room {
    /// The program as `main` starts it, but with the model of the Mikro and
    /// with a gamepad that is not there.
    fn start(dir: &Path) -> Self {
        let recorder = dir.ends_with("recorder").then(|| Recorder::start(dir));
        let target = Target::Pipes { rx: dir.join("from-recorder"), tx: dir.join("to-recorder") };
        let mut app = App::new(&egui::Context::default(), target, recorder.is_none(), false);
        let pad = Pad::at(dir.join("gamepad"), Axes::default());
        app.console = app.console.with_gamepad(pad, JoyFile::at(dir.join("joymap.cfg")));
        let (hands, lock) = (Hands::default(), dir.join("run"));
        let model = hands.clone();
        let kept = settings_file().map(|settings| Kept { settings, runtime_dir: None });
        app.keep(&egui::Context::default(), kept.as_ref());
        app.use_mikro(Box::new(move || model.at(lock.clone())), kept);
        let draw = |ui: &mut egui::Ui, app: &mut App| {
            app.update_connection(ui.ctx());
            app.console.ui(ui, &*app.desk);
        };
        let w = Harness::builder()
            .with_size(vec2(1600.0, 900.0))
            .with_context_setup(theme::install)
            .build_ui_state(draw, app);
        let file = dir.join("line.raw");
        Self { w, hands, began: Instant::now(), drawn: true, dir: dir.into(), file, recorder }
    }

    /// The same with the line output, on page 8.
    fn new(dir: &Path) -> Self {
        let mut room = Self::start(dir);
        room.key(Key::Num8);
        room.click("RCA line");
        room.ready();
        room
    }

    /// The window has what it was started or connected with.
    fn ready(&mut self) {
        if self.recorder.is_some() {
            self.until("recorder", |room| {
                matches!(room.w.state().desk, Connection::Owner(_)) && room.state().link == Status::Online
            });
        }
        self.until("Mikro", |room| room.state().mikro.open);
    }

    /// Draws the window at the time that it is, unless nobody sees it.
    fn step(&mut self) {
        if self.drawn {
            self.w.input_mut().time = Some(self.began.elapsed().as_secs_f64());
            self.w.step();
        }
        sleep(Duration::from_millis(5));
    }

    fn wait(&mut self, time: u64) {
        let end = Instant::now() + Duration::from_millis(time);
        while Instant::now() < end {
            self.step();
        }
    }

    /// Whether this is so within so many seconds.
    fn within(&mut self, time: u64, check: impl Fn(&Self) -> bool) -> bool {
        let end = Instant::now() + Duration::from_secs(time);
        while !check(self) {
            if Instant::now() > end {
                return false;
            }
            self.step();
        }
        true
    }

    fn until(&mut self, what: &str, check: impl Fn(&Self) -> bool) {
        let came = self.within(30, check);
        let state = self.state();
        assert!(came, "no {what}: {:?} {} {:?}", state.link, state.notice, state.mikro);
    }

    fn click(&mut self, name: &str) {
        let button = self.w.get_by_label(name);
        assert!(!button.accesskit_node().is_disabled(), "{name} disabled");
        button.click();
        for _ in 0..4 {
            self.step();
        }
    }

    fn key(&mut self, key: Key) {
        self.w.key_press(key);
        for _ in 0..3 {
            self.step();
        }
    }

    fn state(&self) -> Arc<State> {
        self.w.state().desk.state()
    }

    /// What the output says of this moment. The state has it by the beat.
    fn heard(&self, at: Instant) -> Option<u32> {
        self.w.state().console.sounds().at(at).heard
    }

    /// What the program knows of the output that the pads play on.
    fn local(&self) -> Local {
        self.state().mikro.local.clone()
    }

    fn song(&self, change: SongCommand) {
        self.w.state().desk.send(Command::Song(change)).unwrap();
    }

    fn notes(&self, lane: usize) -> Vec<Note> {
        let song = &self.state().session.song;
        song.notes(lane as u8, 0, song.end())
    }

    /// Presses a button of the Mikro. Its thread forgets a touch when it could
    /// not look for 60 ms, as when this computer is busy. Then it is pressed
    /// again.
    fn tap(&mut self, button: u32, what: &str, check: impl Fn(&Self) -> bool) {
        for _ in 0..3 {
            self.hands.0.lock().unwrap().buttons.extend([button, 0]);
            if self.within(4, &check) {
                return;
            }
        }
        panic!("no {what}: {:?}", self.state().mikro);
    }

    /// PAD MODE, and the output that opens with it.
    fn pads(&mut self) {
        self.tap(PAD_MODE, "PAD MODE", |room| room.state().mikro.mode == MikroMode::Pads);
        self.until("output for the pads", |room| room.local().open);
    }

    /// Strikes a pad until that is heard, and holds it. Gives the place in the
    /// file from before the strike.
    fn hold(&mut self, pad: usize) -> usize {
        for _ in 0..3 {
            let from = self.size();
            self.hands.press(pad, HARD);
            if self.within(4, |room| room.loud(from)) {
                return from;
            }
            self.hands.press(pad, 0);
            self.wait(100);
        }
        panic!("the strike is not heard: {:?}", self.state().mikro);
    }

    fn strike(&mut self, pad: usize) -> usize {
        let from = self.hold(pad);
        self.hands.press(pad, 0);
        from
    }

    /// The open output goes on with this file. One that is opened again
    /// writes another one.
    fn keep_output(&mut self) {
        let kept = self.dir.join("kept.raw");
        fs::rename(&self.file, &kept).unwrap();
        self.file = kept;
    }

    fn opened_again(&self) -> bool {
        self.dir.join("line.raw").exists()
    }

    /// How many bytes the output wrote.
    fn size(&self) -> usize {
        fs::metadata(&self.file).map_or(0, |data| data.len() as usize)
    }

    /// The samples from this byte on.
    fn samples(&self, from: usize) -> Vec<i32> {
        let bytes = fs::read(&self.file).unwrap_or_default();
        bytes[from.min(bytes.len())..].as_chunks::<4>().0.iter().copied().map(i32::from_ne_bytes).collect()
    }

    fn loud(&self, from: usize) -> bool {
        self.samples(from).iter().any(|&x| x != 0)
    }

    /// Waits until the output wrote so many milliseconds more. Gives the
    /// place in the file from before them.
    fn plays_on(&mut self, time: usize) -> usize {
        let from = self.size();
        self.until("open output", |room| room.size() >= from + time * RATE / 1000 * 8);
        from
    }

    /// The output is open, and nothing is heard for so many milliseconds.
    fn silent(&mut self, time: usize) -> bool {
        let from = self.plays_on(time);
        !self.loud(from)
    }

    /// The output ends within seconds: it writes nothing any more.
    fn closes(&mut self) -> bool {
        (0..20).any(|_| {
            let from = self.size();
            self.wait(200);
            self.size() == from
        })
    }
}

/// From the first sample that is not silent.
fn sound(samples: &[i32]) -> &[i32] {
    &samples[samples.iter().position(|&x| x != 0).unwrap_or(samples.len())..]
}

/// The mix of these frames, as the file has them.
fn mixed(parts: impl Iterator<Item = [f32; 8]>) -> Vec<i32> {
    let mix = parts.flat_map(|x| Bus::Mix.stereo(x)).map(|x| ((x * 8388607.0).round() as i32) << 8);
    sound(&mix.collect::<Vec<_>>()).to_vec()
}

fn jungle() -> Song {
    Song::from_midi(JUNGLE).unwrap().song
}

fn open(song: Song) -> SongCommand {
    SongCommand::Open { name: None, song, moves: false, confirmed: true }
}

#[test]
fn a_strike_sounds() {
    both("a_strike_sounds", |room| {
        room.pads();
        let from = room.strike(KICK);
        let mut render = Render::live(&room.state().session.song, Kit::default(), RATE as u32, None).unwrap();
        assert!(render.blow(KICK as u8, Step::brush(KICK).key, velocity(HARD), Duration::ZERO));
        let expected = mixed((0..RATE / 4).map(|_| render.rest_parts()));
        room.until("the whole strike", |room| sound(&room.samples(from)).len() > expected.len());
        assert!(sound(&room.samples(from)).starts_with(&expected), "it sounds another way");
        // One that gets the output later goes dark, and is opened again up to
        // a second after that.
        assert_eq!(room.hands.opened(), 1);
    });
}

#[test]
fn play_runs_the_song_and_ends_it() {
    both("play_runs_the_song_and_ends_it", |room| {
        room.song(open(jungle()));
        room.pads();
        let from = room.size();
        room.tap(PLAY, "song", |room| room.local().heard.is_some());
        let mut render = Render::live(&jungle(), Kit::default(), RATE as u32, None).unwrap();
        let expected = mixed((0..RATE / 2).map(|_| render.next_parts().unwrap()));
        room.until("half a second of it", |room| sound(&room.samples(from)).len() > expected.len());
        assert!(sound(&room.samples(from)).starts_with(&expected), "it plays something else");
        room.tap(PLAY, "end of the song", |room| room.local().span.is_none());
        // Its last notes ring out.
        room.plays_on(800);
        assert!(room.silent(300));
    });
}

/// The song is left playing, so that tracks can be chosen. Then one PLAY is
/// for the song and the next one is for the recorder.
#[test]
fn without_pad_mode_play_ends_the_song_and_then_runs_the_recorder() {
    both("without_pad_mode_play_ends_the_song_and_then_runs_the_recorder", |room| {
        let recorder = room.recorder.is_some();
        let page = |room: &Room| room.state().page().text();
        room.song(open(jungle()));
        room.pads();
        room.tap(PLAY, "song", |room| room.local().heard.is_some());
        room.keep_output();
        room.tap(SELECT, "choice of tracks", |room| room.state().mikro.mode == MikroMode::Select);
        if recorder {
            room.hands.press(4, HARD);
            room.until("other track", |room| room.state().selected == Strip::Track(4));
            room.hands.press(4, 0);
        }
        let from = room.plays_on(500);
        assert!(room.loud(from), "the song ended");
        assert!(page(room).contains("PLAY stops the song"), "{}", page(room));
        let quiet = |room: &Room| {
            let state = room.state();
            assert_eq!(state.mikro.message, None);
            assert!(state.motion != Motion::Playing && state.notice != "Play sent.", "{}", state.notice);
        };
        quiet(room);
        room.tap(PLAY, "end of the song", |room| !room.local().plays());
        assert!(room.closes());
        quiet(room);
        assert!(!page(room).contains("PLAY stops"), "{}", page(room));
        if recorder {
            room.tap(PLAY, "recorder that plays", |room| room.state().motion == Motion::Playing);
        } else {
            let why = Some("The recorder is not connected.");
            room.tap(PLAY, "reason", |room| room.state().mikro.message.as_deref() == why);
        }
        assert!(!room.local().plays() && !room.opened_again(), "the song began again");
    });
}

#[test]
fn rec_puts_a_strike_where_it_was_heard() {
    both("rec_puts_a_strike_where_it_was_heard", |room| {
        // A tick is 1/24 s, a sixteenth 1/4 s and the bar 4 s. The Kick on the
        // first step says where the song begins in the file. All places are
        // measured there, and are not what the program says of itself.
        const TICK: usize = RATE / 24 * 8;
        room.song(SongCommand::Tempo { bpm: 60 });
        room.song(SongCommand::Bars { bars: 1 });
        room.song(edit(&room.state().session.song, 0, 0, KICK, Some(Step::brush(KICK))).unwrap());
        room.pads();
        room.tap(REC, "REC", |room| room.state().mikro.capture);
        let from = room.size();
        room.tap(PLAY, "song", |room| room.local().heard.is_some());
        room.until("Kick", |room| room.loud(from));
        let first = |samples: &[i32]| samples.iter().position(|&x| x != 0).unwrap() * 4;
        let start = from + first(&room.samples(from));
        for (pad, tick) in [(SNARE, 30), (HATS, 62)] {
            let grid = pad == SNARE;
            if !grid {
                room.tap(GRID, "end of GRID", |room| !room.state().mikro.grid);
            }
            // It is struck at this tick, or in the next round if that was lost
            // or took long, as on a busy computer.
            let place = |at: usize| (at - start) as f64 / TICK as f64 % 96.0;
            let (mut hand, mut sound) = (0.0, 96.0);
            for _ in 0..5 {
                let now = (room.size() - start) / TICK;
                let next = start + (tick + (now + 96 - tick) / 96 * 96) * TICK;
                room.until("its place", |room| room.size() >= next);
                let struck = room.size();
                room.hands.press(pad, HARD);
                let caught = room.within(1, |room| !room.notes(pad).is_empty());
                room.hands.press(pad, 0);
                if caught {
                    room.until("the strike", |room| room.loud(struck));
                    (hand, sound) = (place(struck), place(struck + first(&room.samples(struck))));
                    if (0.0..2.0).contains(&(sound - hand)) {
                        break;
                    }
                    room.song(SongCommand::Undo);
                }
            }
            let [note] = room.notes(pad)[..] else { panic!("struck at {hand}, heard at {sound}") };
            // Between the two the hand was seen on the pad, and that is its
            // place. The tick before is for a file that is ahead of the clock.
            let put = |tick: u32| if grid { (tick + 3) / 6 * 6 } else { tick };
            let places = put(hand as u32 - 1)..=put(sound as u32);
            assert!(places.contains(&note.start), "heard at {sound}, put at {}", note.start);
            if grid {
                assert_eq!((note.start % 6, room.notes(KICK).len()), (0, 1));
            }
        }
        // It is told late how hard a pad was struck. So the output is asked
        // for the time of the strike. A second is 24 ticks.
        let now = Instant::now();
        let [then, now] = [now - Duration::from_secs(1), now].map(|at| room.heard(at).unwrap());
        let ticks = (now + 96 - then) % 96;
        assert!((22..=26).contains(&ticks), "{ticks} ticks in a second");
    });
}

/// The last three ticks are nearer to the end than to the last step. A song
/// that goes round begins there again. Without LOOP SONG it is heard once.
#[test]
fn a_strike_at_the_end_of_a_song_that_is_heard_once_goes_to_its_last_step() {
    both("a_strike_at_the_end_of_a_song_that_is_heard_once_goes_to_its_last_step", |room| {
        room.song(SongCommand::Tempo { bpm: 60 });
        room.song(SongCommand::Bars { bars: 1 });
        room.song(edit(&room.state().session.song, 0, 0, KICK, Some(Step::brush(KICK))).unwrap());
        room.pads();
        room.tap(REC, "REC", |room| room.state().mikro.capture);
        for (pad, once, grid) in [(SNARE, true, true), (HATS, false, true), (SUB, true, false)] {
            // It is on at the start, and each of these needs it the other way.
            room.click("Loop song: at its end the song starts again");
            if !grid {
                room.tap(GRID, "end of GRID", |room| !room.state().mikro.grid);
            }
            for _ in 0..3 {
                if once {
                    room.click("Play mix");
                } else {
                    room.tap(PLAY, "song", |room| room.local().span.is_some());
                }
                // Three ticks are an eighth of a second. The pad is struck on the
                // second one, and no window is drawn before that.
                room.until("the last beat", |room| room.heard(Instant::now()) >= Some(80));
                let end = Instant::now() + Duration::from_secs(5);
                while room.heard(Instant::now()).is_some_and(|tick| tick < 94) && Instant::now() < end {
                    sleep(Duration::from_millis(1));
                }
                room.hands.press(pad, HARD);
                room.within(1, |room| !room.notes(pad).is_empty());
                room.hands.press(pad, 0);
                if once {
                    room.until("end of the mix", |room| room.local().span.is_none());
                } else {
                    room.tap(PLAY, "end of the song", |room| room.local().span.is_none());
                }
                room.wait(60);
                // It comes too late when this computer is busy.
                if !room.notes(pad).is_empty() {
                    break;
                }
            }
            let [note] = room.notes(pad)[..] else { panic!("{:?}", room.notes(pad)) };
            let places = match (once, grid) {
                (true, true) => 90..91,
                (false, _) => 0..1,
                (true, false) => 93..96,
            };
            assert!(places.contains(&note.start), "once {once}, GRID {grid}: {}", note.start);
        }
    });
}

#[test]
fn the_pads_play_again_after_the_mikro_was_switched_off_and_on() {
    both("the_pads_play_again_after_the_mikro_was_switched_off_and_on", |room| {
        room.pads();
        room.key(Key::Num7);
        let before = room.hands.opened();
        room.click("Use the Mikro");
        room.until("end of the Mikro", |room| !room.state().mikro.open);
        room.until("end of the output", |room| !room.local().open);
        assert!(room.closes(), "another program cannot have the output");
        assert_eq!((room.state().mikro.on, room.hands.opened()), (false, before));
        room.click("Use the Mikro");
        room.until("output", |room| room.local().open);
        room.strike(KICK);
        assert_eq!(room.hands.opened(), before + 1);
    });
}

/// The reason comes from the window to the Mikro, which shows it for PLAY.
#[test]
fn the_mikro_says_why_no_output_is_open() {
    both("the_mikro_says_why_no_output_is_open", |room| {
        room.pads();
        for (output, why) in
            [("HDMI", "Select a display under Stereo out"), ("S/PDIF", "Choose an S/PDIF device")]
        {
            room.click(output);
            room.until(why, |room| room.local().why.as_deref() == Some(why));
            assert!(!room.local().open);
            room.tap(PLAY, why, |room| room.state().mikro.message.as_deref() == Some(why));
        }
        room.click("RCA line");
        room.until("output", |room| room.local().open);
        assert_eq!(room.local().why, None);
    });
}

/// The program ends and is started again. The output that was chosen opens by
/// itself for PAD MODE, and only for that.
#[test]
fn the_pads_sound_at_once_after_a_restart() {
    apart("the_pads_sound_at_once_after_a_restart", &["offline", "recorder"], |dir| {
        let settings = || fs::read_to_string(settings_file().unwrap()).unwrap_or_default();
        let mut room = Room::new(dir);
        room.until("choice of the output", |_| settings().contains(r#""route": "line""#));
        room.pads();
        room.until("choice of PAD MODE", |_| settings().contains(r#""mode": "pads""#));
        drop(room);
        // Neither of the two writers took anything from the other one.
        assert!(settings().contains(r#""route": "line""#) && settings().contains(r#""mode": "pads""#));

        fs::remove_file(dir.join("line.raw")).unwrap();
        let mut room = Room::start(dir);
        room.until("output", |room| room.local().open);
        room.strike(KICK);
        room.tap(SELECT, "end of PAD MODE", |room| room.state().mikro.mode == MikroMode::Select);
        room.until("other choice", |_| settings().contains(r#""mode": "select""#));
        drop(room);

        fs::remove_file(dir.join("line.raw")).unwrap();
        let mut room = Room::start(dir);
        room.ready();
        for page in [Key::Num8, Key::Num6] {
            room.key(page);
            room.wait(300);
        }
        assert!(!dir.join("line.raw").exists() && !room.local().open, "nobody wants it open");
        room.pads();
        room.strike(KICK);
    });
}

#[test]
fn a_pad_that_is_held_at_connect_is_let_go_once() {
    alone("a_pad_that_is_held_at_connect_is_let_go_once", &["offline"], |room| {
        room.pads();
        room.keep_output();
        room.recorder = Some(Recorder::start(&room.dir));
        let from = room.hold(SUB);
        assert_eq!(room.hands.opened(), 1);
        room.click("Connect VS-1680");
        room.ready();
        // The first one let it go before the other one got the Mikro. It is
        // still down, and it does not sound again.
        room.plays_on(100);
        assert!(room.silent(400), "it goes on, or it was struck again");
        // Without the release it sounds for five seconds.
        let samples = room.samples(from);
        let long = sound(&samples).iter().rposition(|&x| x != 0).unwrap() / 2;
        assert!(long < 4 * RATE, "it sounded for {long} frames");
        room.hands.press(SUB, 0);
        room.wait(100);
        // The same output goes on, and the Mikro was opened once by each.
        room.strike(KICK);
        assert_eq!((room.opened_again(), room.hands.opened()), (false, 2));
    });
}

#[test]
fn the_song_goes_on_at_connect() {
    alone("the_song_goes_on_at_connect", &["offline"], |room| {
        room.song(open(jungle()));
        room.pads();
        room.keep_output();
        room.recorder = Some(Recorder::start(&room.dir));
        // PLAY comes after the click, and before the window has the recorder.
        // The file that keeps other programs out is a pipe here. So the link
        // waits in opening it until somebody reads from it.
        let lock = room.dir.join("run/lock");
        assert!(process::Command::new("mkfifo").arg(&lock).status().unwrap().success());
        room.w.get_by_label("Connect VS-1680").click();
        room.until("connection that begins", |room| room.w.state().next.is_some());
        room.drawn = false;
        let from = room.size();
        room.tap(PLAY, "song", |room| room.local().heard.is_some());
        assert!(matches!(room.w.state().desk, Connection::Offline(_)));
        let _reads = fs::File::options().read(true).custom_flags(0o4000).open(lock).unwrap();
        room.drawn = true;
        room.ready();
        room.until("song in the window with the recorder", |room| room.local().heard.is_some());
        room.plays_on(1000);
        // All that was written since is the song, without a gap.
        let written = room.samples(from);
        let written = sound(&written);
        let mut render = Render::live(&jungle(), Kit::default(), RATE as u32, None).unwrap();
        let expected = mixed((0..written.len()).map(|_| render.next_parts().unwrap()));
        assert!(written.len() > RATE, "only {} samples of the song", written.len());
        assert!(expected.starts_with(written), "the song has a gap");
        room.tap(PLAY, "end of the song", |room| room.local().span.is_none());
        assert_eq!((room.opened_again(), room.hands.opened()), (false, 2));
    });
}

/// Nobody draws the window from PLAY to the end of the test, as when it is
/// hidden. So the link alone can end the song.
#[test]
fn a_recording_ends_the_song_and_the_strikes() {
    alone("a_recording_ends_the_song_and_the_strikes", &["recorder"], |room| {
        room.song(open(jungle()));
        room.pads();
        room.strike(KICK);
        // On the page of the Tracker it would refuse to record.
        room.key(Key::Num1);
        room.drawn = false;
        room.tap(PLAY, "song", |room| room.local().heard.is_some());
        room.w.state().desk.send(Command::Track { track: 2, status: TrackStatus::Arm }).unwrap();
        room.until("armed track", |room| room.state().armed() == 0b100);
        room.w.state().desk.control(Control::Ask).unwrap();
        room.until("question", |room| {
            let state = room.state();
            state.question.is_some() && state.tracks_checked
        });
        let question = room.state().question.as_ref().unwrap().number;
        room.w.state().desk.control(Control::Start { question, tracks: 0b100 }).unwrap();
        room.until("recording", |room| room.state().record == Record::Sent);
        room.until("end of the song", |room| room.local().span.is_none());
        // Its last notes ring out.
        room.plays_on(800);
        for pad in [KICK, SUB] {
            room.hands.press(pad, HARD);
            assert!(room.silent(300), "pad {} sounds", pad + 1);
            room.hands.press(pad, 0);
        }
        assert_eq!(room.state().record, Record::Sent);
        // The window closes the output as soon as it is drawn.
        room.drawn = true;
        room.until("end of the output", |room| !room.local().open);
        assert!(room.closes());
    });
}
