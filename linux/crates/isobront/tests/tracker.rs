//! Real Isobront window, engine, MIDI link and Python VS-1680. The only PCM
//! available to this subprocess is a file. No settings or physical ports.
use egui::{Event, Key, Modifiers, PointerButton, accesskit::Role, vec2};
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};
use isobront::{
    console::Console,
    gamepad::{Axes, Pad},
    theme,
};
use isobront_engine::{
    Button, Command, Control, Engine, Link as Status, Local, MAX_BARS, MikroMode, Motion, Pass, Playback,
    PrintPlan, PrintTarget, Question, Record, Refusal, Song, SongCommand, State, Touch, Value,
};
use isobront_link::{
    Desk, JoyFile, Kept, KitNote, Link, Options, RouteFiles, SendError, SongFiles, Sounds, Target,
};
use isobront_proto::{Mmc, Param, Setup, Strip, TrackStatus};
use isobront_tracker::{Bus, Cell, JUNGLE, Kit, LANES, Pattern, Render, Step, TRIP_HOP, edit};
use std::{
    env,
    ffi::OsStr,
    fs,
    io::{BufRead, BufReader, ErrorKind, Read, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    process::{Child, Command as Process, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread::{sleep, spawn},
    time::{Duration, Instant},
};

struct Model(Child);

/// Faults are applied to the recorder's actual real-time Start byte. Keep
/// position updates, clock pulses, SysEx, and the rest of the MIDI link intact.
#[derive(Default)]
struct Cable {
    handling: AtomicUsize,
    starts: AtomicUsize,
    stops: AtomicUsize,
}

impl Cable {
    fn forward(&self, source: &Path, mut output: fs::File) {
        let mut input = fs::File::open(source).unwrap();
        let mut block = [0; 4096];
        let mut messages = Vec::new();
        loop {
            let count = input.read(&mut block).unwrap();
            if count == 0 {
                return;
            }
            messages.clear();
            for &byte in &block[..count] {
                if byte == 0xfa {
                    self.starts.fetch_add(1, Ordering::SeqCst);
                    messages.extend_from_slice(match self.handling.load(Ordering::SeqCst) {
                        0 => &[0xfa][..],
                        1 => &[],
                        2 => &[0xfb],
                        3 => &[0xfa, 0xfa],
                        _ => unreachable!(),
                    });
                } else {
                    if byte == 0xfc {
                        self.stops.fetch_add(1, Ordering::SeqCst);
                    }
                    messages.push(byte);
                }
            }
            output.write_all(&messages).unwrap();
        }
    }
}

#[derive(Debug)]
struct DroppedSong(PathBuf);
impl egui::DroppedFile for DroppedSong {
    fn path(&self) -> &Path {
        &self.0
    }
    fn bytes(&self) -> Result<Vec<u8>, String> {
        fs::read(&self.0).map_err(|e| e.to_string())
    }
}

impl Drop for Model {
    fn drop(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

fn wait(link: &Link, what: &str, check: impl Fn(&State) -> bool) {
    let start = Instant::now();
    while !check(&link.state()) {
        let s = link.state();
        assert!(
            start.elapsed() < Duration::from_secs(24),
            "Waiting for {what}: {} {:?} {:?} {:?} arms {:x} routes {} {:?}",
            s.notice,
            s.motion,
            s.position,
            s.setup(Setup::Sync),
            s.armed(),
            s.routes().is_some(),
            PrintTarget::read(&s, PrintPlan::Individual { pair: 0, bank: 0 }, false, 44100)
        );
        sleep(Duration::from_millis(10));
    }
}

/// Clicks what has this name. The bar of the Tracker names the way out that
/// is chosen, as its button does: then the button is meant.
fn click(window: &mut Harness<'_, Console>, name: &str) {
    match window.query_by_role_and_label(Role::Button, name) {
        Some(button) => button.click(),
        None => window.get_by_label(name).click(),
    }
    window.run_steps(4);
}

fn press(window: &mut Harness<'_, Console>, key: Key) {
    window.key_press(key);
    window.run_steps(3);
}

fn config(path: &Path) -> String {
    format!(
        "pcm.null {{ type null }}\n\
        pcm.default {{ type file slave.pcm \"null\" file \"{}\" format \"raw\" }}\n\
        pcm.iec958 {{ type file slave.pcm \"null\" file \"{}\" format \"raw\" }}\n",
        path.join("analog.raw").display(),
        path.join("digital.raw").display()
    )
}

#[test]
fn tracker_to_recorder() {
    // Isolate ALSA at process startup, including its cached configuration.
    let exe = env::current_exe().unwrap();
    if let Some(dir) = env::var_os("ISOBRONT_TEST_TRACKER_CHILD") {
        let dir = PathBuf::from(dir);
        assert_eq!(env::var_os("ALSA_CONFIG_PATH").unwrap(), dir.join("alsa.conf"));
        assert_eq!(fs::read_to_string(dir.join("alsa.conf")).unwrap(), config(&dir));
        exercise(&dir, dir.ends_with("digital"));
        return;
    }
    let root = env::temp_dir().join(format!("isobront-tracker-ui-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    for output in ["analog", "digital"] {
        let dir = root.join(output);
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("alsa.conf"), config(&dir)).unwrap();
        let status = Process::new(&exe)
            .args(["--exact", "tracker_to_recorder", "--nocapture"])
            .env("ALSA_CONFIG_PATH", dir.join("alsa.conf"))
            .env("ISOBRONT_TEST_TRACKER_CHILD", &dir)
            .env("ISOBRONT_DATA_DIR", dir.join("private"))
            .env("ISOBRONT_CONFIG_DIR", dir.join("private"))
            .status()
            .unwrap();
        assert!(status.success(), "Tracker window failed. Evidence {}", dir.display());
    }
    fs::remove_dir_all(root).unwrap();
}

fn exercise(dir: &Path, digital: bool) {
    let rx = dir.join("from-vs");
    let tx = dir.join("to-vs");
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../conformance/recorder_pipe.py");
    let mut model = Model(
        Process::new("python3")
            .arg("-B")
            .arg(script)
            .arg("--tx")
            .arg(&rx)
            .arg("--rx")
            .arg(&tx)
            .args(["--sync", "Clock"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut ready = String::new();
    BufReader::new(model.0.stdout.take().unwrap()).read_line(&mut ready).unwrap();
    assert_eq!(ready, "ready\n");
    let cable = Arc::new(Cable::default());
    let mut wire = None;
    let rx = if digital {
        let incoming = dir.join("clock-in");
        assert!(Process::new("mkfifo").args(["-m", "600"]).arg(&incoming).status().unwrap().success());
        let output = fs::OpenOptions::new().read(true).write(true).open(&incoming).unwrap();
        let relay = cable.clone();
        wire = Some(spawn(move || relay.forward(&rx, output)));
        incoming
    } else {
        rx
    };
    let link = Arc::new(
        Link::start(Options {
            target: Target::Pipes { rx, tx },
            runtime_dir: Some(dir.join("run")),
            settings: None,
            on_change: None,
        })
        .unwrap(),
    );
    wait(&link, "initial read", |s| s.link == Status::Online && s.at_rest() && s.routes().is_some());
    let desk = link.clone();
    let mut console = own(Console::default(), dir);
    // Every track plays on an instrument here. The pass has the samples of
    // all of them, and strikes no key.
    let mut synth = Synth::new(dir);
    let track = serde_json::json!({ "on": "instrument", "port": synth.port });
    let kept = Kept { settings: dir.join("settings.json"), runtime_dir: Some(dir.join("kept")) };
    fs::write(&kept.settings, serde_json::json!({ "tracker_tracks": vec![track; 8] }).to_string()).unwrap();
    console.keep_output(&egui::Context::default(), kept);
    console.show_tracker();
    let mut w = Harness::builder()
        .with_size(vec2(1600.0, 900.0))
        .with_context_setup(theme::install)
        .build_ui_state(move |ui, console: &mut Console| console.ui(ui, &*desk), console);
    w.run_steps(4);
    click(&mut w, "Jungle 172");
    assert_eq!(link.state().session.song.to_midi(), JUNGLE);
    click(&mut w, "Hats row 2");
    press(&mut w, Key::X);
    press(&mut w, Key::Enter);
    let edited = link.state().session.song.clone();
    let Cell::Hit(note) = Pattern::read(&edited, 0).steps[1][2] else { panic!("missing roll") };
    assert_eq!((note.hits, note.velocity, note.gate), (2, 104, 2));
    click(&mut w, "Trip hop 84");
    assert!(w.query_by_label("Discard the unsaved edits?").is_some());
    click(&mut w, "Cancel");
    assert_eq!(link.state().session.song, edited);
    click(&mut w, "Undo");
    assert_eq!(link.state().session.song.to_midi(), JUNGLE);
    click(&mut w, "Redo");
    assert_eq!(link.state().session.song, edited);
    press(&mut w, Key::Num6);
    w.get_by_label("Song").focus();
    w.run_steps(3);
    w.get_by_label("Song").type_text("SONG2");
    w.run_steps(3);
    click(&mut w, "Save");
    assert_eq!(fs::read(dir.join("songs/SONG2.mid")).unwrap(), edited.to_midi());
    if let Some(atari) = env::var_os("ISOBRONT_TRACKER_COMPARE_MIDI") {
        assert_eq!(fs::read(atari).unwrap(), fs::read(dir.join("songs/SONG2.mid")).unwrap());
        eprintln!("PASS Linux save matches the Hatari save byte for byte");
    }
    press(&mut w, Key::Num8);
    click(&mut w, "Trip hop 84");
    assert_eq!(link.state().session.song.to_midi(), TRIP_HOP);
    let saved = env::var_os("ISOBRONT_TRACKER_COMPARE_MIDI")
        .map(PathBuf::from)
        .unwrap_or_else(|| dir.join("songs/SONG2.mid"));
    w.input_mut().dropped_files.push(Arc::new(DroppedSong(saved)));
    w.run_steps(5);
    assert_eq!(link.state().session.song, edited);
    assert!(!link.state().session.moves);
    click(&mut w, "Trip hop 84");
    press(&mut w, Key::Num6);
    click(&mut w, "Open...");
    click(&mut w, "SONG2");
    assert_eq!(link.state().session.song, edited);
    assert!(!link.state().session.moves);
    assert!(link.state().at_rest());
    assert_eq!(link.state().armed(), 0);
    eprintln!("PASS tracker edit, Cancel, Undo, Redo, Arrange save, MIDI drop and reopen");

    // Print a bar containing both drums. The rest of this exercise runs with
    // the real-time model. Use its normal reads and read-back for every write.
    let song = Song::from_midi(JUNGLE).unwrap().song;
    for change in [
        SongCommand::New { confirmed: false },
        SongCommand::Bars { bars: 1 },
        SongCommand::Moves { on: false },
        SongCommand::Tempo { bpm: 172 },
        SongCommand::Paste { bar: 0, clip: song.copy_bar(5, false) },
    ] {
        link.send(Command::Song(change)).unwrap();
    }
    press(&mut w, Key::Num8);
    if digital {
        click(&mut w, "S/PDIF");
        w.get_by_label("PCM name").focus();
        w.run_steps(3);
        w.get_by_label("PCM name").type_text("iec958");
        w.run_steps(3);
        press(&mut w, Key::Escape);
        click(&mut w, "RCA line");
        click(&mut w, "S/PDIF");
    } else {
        click(&mut w, "RCA line");
    }
    click(&mut w, "HDMI");
    assert!(w.query_by_label("HDMI output").is_some());
    assert!(w.query_by_label("Cue pair").is_none());
    press(&mut w, Key::R);
    assert!(w.query_by_label("No track is armed").is_none());
    assert!(w.query_by_label("Start recording").is_none());
    assert_eq!(link.state().record, Record::Off);
    assert!(link.state().print.is_none());
    click(&mut w, if digital { "S/PDIF" } else { "RCA line" });
    click(&mut w, "Cue pair");
    for _ in 0..8 {
        w.step();
        sleep(Duration::from_millis(10));
    }
    assert!(w.query_by_label_contains("Carrier open").is_some());
    press(&mut w, Key::R);
    assert!(w.query_by_label("Start recording").is_none());
    press(&mut w, Key::Escape);
    assert_eq!(link.state().record, Record::Off);
    link.send(Command::ReadSetup).unwrap();
    for track in 0..2 {
        link.send(Command::Track { track, status: TrackStatus::Arm }).unwrap();
        let input = if digital { 8 + track } else { track };
        link.send(Command::Set { strip: Strip::Input(input), param: Param::Route(track), value: 1 }).unwrap();
    }
    wait(&link, "routes and arms", |s| {
        PrintTarget::read(s, PrintPlan::Individual { pair: 0, bank: 0 }, digital, 44100).is_ok()
    });
    let target =
        PrintTarget::read(&link.state(), PrintPlan::Individual { pair: 0, bank: 0 }, digital, 44100).unwrap();
    assert!(
        PrintTarget::read(&link.state(), PrintPlan::Individual { pair: 0, bank: 0 }, !digital, 44100)
            .is_err()
    );
    assert!(
        PrintTarget::read(&link.state(), PrintPlan::Individual { pair: 1, bank: 0 }, digital, 44100).is_err()
    );
    assert!(
        PrintTarget::read(&link.state(), PrintPlan::Individual { pair: 0, bank: 0 }, digital, 48000).is_err()
    );
    link.send(Command::Set { strip: Strip::Input(2), param: Param::Route(0), value: 1 }).unwrap();
    wait(&link, "additional source", |s| s.strip(Strip::Input(2))[Param::Route(0)] == Value::Reported(1));
    assert!(!target.matches(&link.state()));
    // No question is open. The pass that changed is refused before that counts.
    assert!(matches!(link.record_tracker(target, 0), Err(SendError::Refused(Refusal::PrintChanged))));
    assert_eq!(link.state().record, Record::Off);
    link.send(Command::Set { strip: Strip::Input(2), param: Param::Route(0), value: 0 }).unwrap();
    wait(&link, "single source", |s| target.matches(s));
    press(&mut w, Key::R);
    wait(&link, "track check", |s| s.tracks_checked);
    w.run_steps(6);
    assert!(w.query_by_label("Record on tracks 1 and 2?").is_some());
    assert!(w.query_by_label_contains("T1 V1").is_some());
    assert!(link.state().at_rest());
    if digital {
        link.send(Command::Set { strip: Strip::Track(0), param: Param::Take, value: 2 }).unwrap();
        wait(&link, "different V-Track", |s| s.strip(Strip::Track(0))[Param::Take] == Value::Reported(2));
        w.run_steps(6);
        assert!(w.query_by_label_contains("destination changed").is_some());
        assert!(w.query_by_label("Start recording").is_none());
        // A yes to the question that is open, for the pass as it was before.
        let open = link.state().question.as_ref().expect("the question is still open").number;
        assert!(matches!(link.record_tracker(target, open), Err(SendError::Refused(Refusal::PrintChanged))));
        assert_eq!(link.state().record, Record::Off);
        press(&mut w, Key::Escape);
        press(&mut w, Key::R);
        wait(&link, "second track check", |s| s.tracks_checked);
        w.run_steps(6);
        assert!(w.query_by_label_contains("T1 V3").is_some());
        eprintln!("PASS V-Track changed during review. New confirmation required.");
    }
    click(&mut w, "Start recording");
    // The yes goes to the engine, which asks the recorder once more which
    // tracks are armed. The window starts the pass when it sees the answer.
    let said = Instant::now();
    while !link.state().print.is_some_and(|p| p.started.is_some()) {
        assert!(said.elapsed() < Duration::from_secs(24), "Waiting for MIDI Start: {}", link.state().notice);
        w.step();
        sleep(Duration::from_millis(10));
    }
    assert_eq!(link.state().session.playback, Playback::Stopped);
    assert_eq!(link.state().record, Record::Sent);
    assert!(link.send(Command::Song(SongCommand::Tempo { bpm: 100 })).is_err());
    let deadline = Instant::now() + Duration::from_secs(12);
    while !link.state().at_rest() {
        w.step();
        sleep(Duration::from_millis(10));
        assert!(Instant::now() < deadline, "Auto-stop did not complete.");
    }
    w.run_steps(6);
    assert!(link.state().print.is_none());
    assert!(w.query_by_label_contains("Holding silence").is_some());
    assert_eq!(link.state().record, Record::Off);
    if digital {
        for (mode, fault) in [(1, "missing Start"), (2, "Continue"), (3, "repeated Start")] {
            link.send(Command::Transport { action: Mmc::LocateZero, confirmed: false }).unwrap();
            wait(&link, "return to zero", |s| {
                PrintTarget::read(s, PrintPlan::Individual { pair: 0, bank: 0 }, true, 44100).is_ok()
            });
            w.run_steps(5);
            click(&mut w, "Re-cue");
            sleep(Duration::from_millis(50));
            w.run_steps(5);
            assert!(w.query_by_label_contains("Carrier open").is_some());
            press(&mut w, Key::R);
            wait(&link, "fresh arms", |s| s.tracks_checked);
            w.run_steps(6);
            let count = cable.starts.load(Ordering::SeqCst);
            let stops = cable.stops.load(Ordering::SeqCst);
            cable.handling.store(mode, Ordering::SeqCst);
            let start = Instant::now();
            click(&mut w, "Start recording");
            while cable.stops.load(Ordering::SeqCst) == stops || !link.state().at_rest() {
                w.step();
                sleep(Duration::from_millis(10));
                assert!(start.elapsed() < Duration::from_secs(9), "{fault} did not stop");
            }
            assert_eq!(cable.starts.load(Ordering::SeqCst), count + 1);
            assert!(link.state().print.is_none());
            assert_eq!(link.state().record, Record::Off);
            if mode == 1 {
                assert!(start.elapsed() >= Duration::from_secs(3), "premature timeout");
            }
            w.run_steps(6);
            sleep(Duration::from_millis(40));
            w.run_steps(4);
            assert!(w.query_by_label_contains("Holding silence").is_some());
            eprintln!("PASS recorder stopped on {fault}");
        }
    }
    click(&mut w, "3 + 4");
    click(&mut w, "Re-cue");
    for _ in 0..6 {
        w.step();
        sleep(Duration::from_millis(10));
    }
    assert!(w.query_by_label_contains("Carrier open").is_some());
    press(&mut w, Key::R);
    assert!(w.query_by_label("Start recording").is_none(), "wrong armed pair");
    press(&mut w, Key::Escape);
    click(&mut w, "Release output");
    sleep(Duration::from_millis(40));
    w.run_steps(4);
    let mut render = Render::new(&link.state().session.song, Kit::default(), 44100, None, false).unwrap();
    let mut expected = Vec::new();
    while let Some(parts) = render.next_parts() {
        for x in Bus::Pair(0).stereo(parts) {
            expected.push(((x * 8388607.0).round() as i32) << 8);
        }
    }
    let (file, unused) = if digital { ("digital.raw", "analog.raw") } else { ("analog.raw", "digital.raw") };
    assert!(!dir.join(unused).exists());
    let raw = fs::read(dir.join(file)).unwrap();
    let (samples, remainder) = raw.as_chunks::<4>();
    assert!(remainder.is_empty());
    let actual: Vec<_> = samples.iter().copied().map(i32::from_ne_bytes).collect();
    let offset = actual.iter().position(|&x| x != 0).expect("nothing reached the PCM")
        - expected.iter().position(|&x| x != 0).unwrap();
    assert!(offset > 2 * 44100, "no silent lead");
    assert_eq!(offset % 2, 0);
    assert!(actual[offset..].starts_with(&expected), "PCM differed from the pair");
    assert!(actual[offset + expected.len()..].iter().all(|v| *v == 0));
    assert!(w.query_by_label("Kick plays on: Instrument").is_some());
    assert_eq!(synth.heard(), Vec::<[u8; 3]>::new(), "the pass strikes the instrument");
    drop(w);
    drop(link);
    drop(model);
    if let Some(relay) = wire {
        relay.join().unwrap();
    }
    eprintln!(
        "PASS {file} MIDI Start to pair audio, automatic Stop, re-cue, silent hold and rejection of the wrong tracks"
    );
}

// The output for the pads of the Maschine Mikro. The engine is the real one,
// the test touches the buttons, and the only PCMs are files, pipes and `null`.

const RATE: u32 = 44100;
/// With this tempo a bar lasts 0.96 s.
const FAST: u16 = 250;

/// A PCM that writes everything into this file.
fn into(file: &Path) -> String {
    format!("type file slave.pcm \"null\" file \"{}\" format \"raw\"", file.display())
}

/// The line output, and the only S/PDIF output of the machine. ALSA lists a
/// PCM that has a hint, and needs `ctl.hw` for that.
fn pcms(line: &str, optical: &str) -> String {
    format!(
        "ctl.hw {{ @args [ CARD ] @args.CARD {{ type string default \"0\" }} type hw card $CARD }}\n\
        pcm.null {{ type null }}\n\
        pcm.default {{ {line} }}\n\
        pcm.iec958 {{ {optical} hint {{ show on description \"S/PDIF\" }} }}\n"
    )
}

fn two_files(dir: &Path) -> String {
    pcms(&into(&dir.join("analog.raw")), &into(&dir.join("digital.raw")))
}

/// The S/PDIF output takes everything at once, and keeps nothing.
fn file_and_null(dir: &Path) -> String {
    pcms(&into(&dir.join("analog.raw")), "type null")
}

/// The line output opens when somebody reads the pipe, and waits when it is full.
fn pipe_and_null(dir: &Path) -> String {
    pcms(&into(&dir.join("pipe")), "type null")
}

/// Runs a test in a process of its own, because libasound reads its
/// configuration once in a process. Nothing of the desktop is in reach there.
fn alone(name: &str, config: fn(&Path) -> String, run: fn(&Path)) {
    if let Some(dir) = env::var_os("ISOBRONT_TEST_PADS_CHILD") {
        let dir = PathBuf::from(dir);
        assert_eq!(env::var_os("ALSA_CONFIG_PATH").unwrap(), dir.join("alsa.conf"));
        assert_eq!(fs::read_to_string(dir.join("alsa.conf")).unwrap(), config(&dir));
        return run(&dir);
    }
    let dir = env::temp_dir().join(format!("isobront-{name}-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("alsa.conf"), config(&dir)).unwrap();
    let status = Process::new(env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env("ALSA_CONFIG_PATH", dir.join("alsa.conf"))
        .env("ISOBRONT_TEST_PADS_CHILD", &dir)
        .env("ISOBRONT_DATA_DIR", dir.join("private"))
        .env("ISOBRONT_CONFIG_DIR", dir.join("private"))
        .env("ISOBRONT_KITS_DIR", dir.join("kits"))
        .env("XDG_RUNTIME_DIR", &dir)
        // A program that a test puts there is found first.
        .env("PATH", format!("{}:{}", dir.join("bin").display(), env::var("PATH").unwrap()))
        .status()
        .unwrap();
    // The files can be large, and the folder for them can be in the memory.
    fs::remove_dir_all(&dir).unwrap();
    assert!(status.success(), "{name} failed");
}

/// What the window works on: the engine with a Mikro, and a recorder that
/// records when the test says so.
#[derive(Clone)]
struct Bench(Arc<Mutex<Table>>);

struct Table {
    engine: Engine,
    began: Instant,
    record: Record,
    /// This window has the MIDI connection.
    owner: bool,
    /// What the window said last about recording.
    pass: Pass,
    /// What a test lets the window see of the recorder, other than the engine has it.
    seen: fn(&mut State),
    /// Every command of the window, in its order.
    sent: Vec<Command>,
    /// What the window wanted about the question before recording and the like.
    asked: Vec<Control>,
}

impl Desk for Bench {
    fn clock_origin(&self) -> Option<Instant> {
        let table = self.0.lock().unwrap();
        table.owner.then_some(table.began)
    }
    fn pass(&self, pass: &Pass) {
        self.0.lock().unwrap().pass = pass.clone();
    }
    /// Refused as before. A test can see what was wanted.
    fn control(&self, control: Control) -> Result<(), SendError> {
        self.0.lock().unwrap().asked.push(control);
        Err(SendError::Refused(Refusal::NotConnected))
    }
    fn state(&self) -> Arc<State> {
        let table = self.0.lock().unwrap();
        let mut state = State { record: table.record, ..table.engine.state().clone() };
        (table.seen)(&mut state);
        Arc::new(state)
    }
    fn send(&self, command: Command) -> Result<u64, SendError> {
        let mut table = self.0.lock().unwrap();
        table.sent.push(command.clone());
        let now = table.began.elapsed();
        Ok(table.engine.command(command, now)?)
    }
}

impl Bench {
    fn new(owner: bool) -> Self {
        let mut engine = Engine::new(16);
        engine.mikro_open(true, Duration::ZERO);
        let (began, record, sent, asked) = (Instant::now(), Record::Off, Vec::new(), Vec::new());
        let table = Table { engine, began, record, owner, pass: Pass::Free, seen: |_| {}, sent, asked };
        Self(Arc::new(Mutex::new(table)))
    }
    /// The window sees the state of the engine with this change.
    fn seen(&self, how: fn(&mut State)) {
        self.0.lock().unwrap().seen = how;
    }
    /// What the window wanted since the last call, other than a command.
    fn asked(&self) -> Vec<Control> {
        std::mem::take(&mut self.0.lock().unwrap().asked)
    }
    /// What the window sent since the last call that moves the recorder, or
    /// starts and stops the song that runs with it.
    fn moves(&self) -> Vec<Command> {
        let sent = std::mem::take(&mut self.0.lock().unwrap().sent);
        let song =
            |command: &Command| matches!(command, Command::Song(SongCommand::Play | SongCommand::Stop));
        sent.into_iter()
            .filter(|command| matches!(command, Command::Transport { .. }) || song(command))
            .collect()
    }
    fn change(&self, change: SongCommand) {
        self.send(Command::Song(change)).unwrap();
    }
    /// A Kick in this bar and row, as the pads put one in.
    fn kick(&self, bar: u16, row: usize) {
        let step = Some(Step::brush(0));
        self.change(edit(&self.state().session.song, bar, row, 0, step).unwrap());
    }
    fn touch(&self, button: Button) {
        let table = &mut *self.0.lock().unwrap();
        let now = table.began.elapsed();
        table.engine.mikro_touched(Touch::Press(button), now);
        table.engine.mikro_touched(Touch::Release(button), now);
    }
    fn mikro(&self, there: bool) {
        let table = &mut *self.0.lock().unwrap();
        table.engine.mikro_open(there, table.began.elapsed());
    }
    /// "Use it" on page 7. The link lets it go, or takes it again.
    fn use_mikro(&self, on: bool) {
        let table = &mut *self.0.lock().unwrap();
        table.engine.control(Control::Mikro { on }, table.began.elapsed()).unwrap();
        table.engine.mikro_open(on, table.began.elapsed());
    }
    fn record(&self, record: Record) {
        self.0.lock().unwrap().record = record;
    }
    /// The sentence on the display of the Mikro.
    fn message(&self) -> Option<String> {
        self.state().mikro.message.clone()
    }
    /// What the link does about every 20 ms, while it has the engine.
    fn look(&self, sounds: &dyn Sounds) {
        let table = &mut *self.0.lock().unwrap();
        let engine = &mut table.engine;
        engine.poll(table.began.elapsed());
        engine.mikro_sound(sounds.at(Instant::now()));
        if let Some(play) = engine.take_song_wish()
            && !sounds.song(play)
        {
            engine.mikro_song_not_taken();
        }
    }
}

/// The window, what it works on, and what its pads reach.
struct Room {
    w: Harness<'static, Console>,
    bench: Bench,
    sounds: Arc<dyn Sounds>,
}

impl Room {
    fn new(bench: Bench, console: Console) -> Self {
        let (desk, sounds) = (bench.clone(), console.sounds());
        let w = Harness::builder()
            .with_size(vec2(1600.0, 900.0))
            .with_context_setup(theme::install)
            .build_ui_state(move |ui, console: &mut Console| console.ui(ui, &desk), console);
        Self { w, bench, sounds }
    }
    /// The window with the MIDI connection, on page 8.
    fn connected(dir: &Path) -> Self {
        let mut room = Self::new(Bench::new(true), own(Console::default(), dir));
        press(&mut room.w, Key::Num8);
        room
    }
    /// The window without the recorder.
    fn offline(dir: &Path) -> Self {
        let mut room = Self::new(Bench::new(false), own(Console::offline_tracker(), dir));
        room.w.run_steps(4);
        room
    }
    /// One of these windows as the program starts it: with the output that was
    /// chosen before, and with PAD MODE as it was kept.
    fn started(dir: &Path, offline: bool, pads: bool) -> Self {
        Self::started_with(&egui::Context::default(), dir, offline, pads)
    }
    fn started_with(ctx: &egui::Context, dir: &Path, offline: bool, pads: bool) -> Self {
        let mut console = if offline { Console::offline_tracker() } else { Console::default() };
        let kept = Kept { settings: dir.join("settings.json"), runtime_dir: Some(dir.join("run")) };
        console.keep_output(ctx, kept);
        let bench = Bench::new(!offline);
        if pads {
            bench.0.lock().unwrap().engine.mikro_chosen(true, MikroMode::Pads);
        }
        Self::new(bench, own(console, dir))
    }
    /// What this field of the window has.
    fn value(&self, label: &str) -> String {
        self.w.get_by_label(label).accesskit_node().value().unwrap_or_default()
    }
    fn step(&mut self) {
        self.w.step();
        self.bench.look(&*self.sounds);
        sleep(Duration::from_millis(8));
    }
    /// Draws the window for so many milliseconds.
    fn draw(&mut self, time: u64) {
        let end = Instant::now() + Duration::from_millis(time);
        while Instant::now() < end {
            self.step();
        }
    }
    /// Draws the window until this is so.
    fn until(&mut self, what: &str, mut check: impl FnMut(&Self) -> bool) {
        let end = Instant::now() + Duration::from_secs(12);
        while !check(self) {
            assert!(Instant::now() < end, "Waiting for {what}: {:?}", self.local());
            self.step();
        }
    }
    /// The same for a window that is drawn only when it asked for that, as the
    /// desktop does it, and with the time as it is. Returns how long it took.
    fn wakes(&mut self, what: &str, mut check: impl FnMut(&Self) -> bool) -> Duration {
        let (began, from) = (Instant::now(), self.w.ctx.input(|i| i.time));
        let mut next = Duration::ZERO;
        while !check(self) {
            let now = began.elapsed();
            assert!(now < Duration::from_secs(12), "Waiting for {what}: {:?}", self.local());
            if now >= next {
                self.w.input_mut().time = Some(from + now.as_secs_f64());
                self.step();
                next = now.saturating_add(repaint(self));
            }
            sleep(Duration::from_millis(1));
        }
        // From here on each step is a quarter of a second again.
        self.w.input_mut().time = None;
        began.elapsed()
    }
    fn click(&mut self, name: &str) {
        click(&mut self.w, name);
    }
    /// This switch is on.
    fn lit(&self, name: &str) -> bool {
        self.w.get_by_label(name).accesskit_node().toggled() == Some(egui::accesskit::Toggled::True)
    }
    /// Chooses this way out. The top of the offline window names it too.
    fn way(&mut self, name: &str) {
        self.w.get_by_role_and_label(Role::Button, name).click();
        self.w.run_steps(4);
    }
    /// Another name in the field of the PCM. The field keeps the focus.
    fn name(&mut self, pcm: &str) {
        self.w.get_by_label("PCM name").focus();
        self.w.run_steps(2);
        self.w.key_press_modifiers(egui::Modifiers::COMMAND, Key::A);
        self.w.run_steps(2);
        self.w.get_by_label("PCM name").type_text(pcm);
        self.w.run_steps(2);
    }
    /// PLAY on the Mikro, between two looks of the link.
    fn play(&mut self) {
        self.step();
        self.bench.touch(Button::Play);
        self.step();
    }
    /// PAD MODE, and the open output that comes with it.
    fn pads(&mut self) {
        self.bench.touch(Button::PadMode);
        self.until("an output for the pads", |room| room.local().open);
    }
    /// PAD MODE is left, and the output is closed.
    fn no_pads(&mut self) {
        self.bench.touch(Button::Mute);
        self.until("the end of the output", |room| !room.local().open);
        // Its thread writes the last block.
        self.draw(60);
    }
    /// What the link sees.
    fn local(&self) -> Local {
        self.sounds.at(Instant::now())
    }
    /// A strike on pad 1, the Kick.
    fn strike(&self) -> bool {
        self.sounds.play(0, Step::brush(0).key, 100)
    }
    fn shows(&self, text: &str) -> bool {
        self.w.query_all_by_label_contains(text).next().is_some()
    }
    /// The pointer rests on this control, and its hint has these words.
    fn hint_of(&mut self, name: &str, text: &str) -> bool {
        self.w.get_by_label(name).hover();
        self.w.run_steps(60);
        self.shows(text)
    }
    /// The bar at the top is the Tracker's. The page has a longer sentence
    /// that begins with these words, so they are looked for alone.
    fn has_bar(&self) -> bool {
        self.w.query_by_label("Local playback").is_some()
    }
    fn enabled(&self, name: &str) -> bool {
        !self.w.get_by_label(name).accesskit_node().is_disabled()
    }
    /// The file gets longer while the window is drawn.
    fn grows(&mut self, file: &Path) -> bool {
        let before = size(file);
        self.draw(120);
        size(file) != before
    }
}

/// This window with files of its own, and with a gamepad that is not there.
/// Before that it looks for files only where the process of the test is told.
fn own(window: Console, dir: &Path) -> Console {
    window
        .with_routes(RouteFiles::at(dir.join("routes")))
        .with_songs(SongFiles::at(dir.join("songs")))
        .with_gamepad(Pad::at(dir.join("gamepad"), Axes::default()), JoyFile::at(dir.join("joymap.cfg")))
}

const OPEN: Local = Local { open: true, heard: None, span: None, once: false, other: false, why: None };

/// How many bytes are in the file. One that is not there has none.
fn size(file: &Path) -> usize {
    fs::metadata(file).map_or(0, |data| data.len() as usize)
}

/// The samples in the file from this byte on.
fn samples(file: &Path, from: usize) -> Vec<i32> {
    let bytes = fs::read(file).unwrap();
    bytes[from.min(bytes.len())..].as_chunks::<4>().0.iter().copied().map(i32::from_ne_bytes).collect()
}

fn loud(file: &Path, from: usize) -> bool {
    samples(file, from).iter().any(|&x| x != 0)
}

/// The mix of these frames, as the file has them.
fn mixed(parts: impl Iterator<Item = [f32; 8]>) -> Vec<i32> {
    parts.flat_map(|x| Bus::Mix.stereo(x)).map(|x| ((x * 8388607.0).round() as i32) << 8).collect()
}

/// From the first sample that is not silent.
fn sound(samples: &[i32]) -> &[i32] {
    &samples[samples.iter().position(|&x| x != 0).unwrap_or(samples.len())..]
}

/// The first quarter of a second of a strike on pad 1 with this kit.
fn strike_with(kit: &Kit) -> Vec<i32> {
    let mut render = Render::live(&Song::default(), kit.clone(), RATE, None).unwrap();
    assert!(render.blow(0, Step::brush(0).key, 100, Duration::ZERO));
    let all = mixed((0..RATE / 4).map(|_| render.rest_parts()));
    sound(&all).to_vec()
}

#[test]
fn pad_mode_opens_the_output_and_leaving_it_closes_it() {
    alone("pad_mode_opens_the_output_and_leaving_it_closes_it", two_files, |dir| {
        let (analog, digital) = (dir.join("analog.raw"), dir.join("digital.raw"));
        // A window that never showed page 8. The only S/PDIF output is chosen.
        let mut room = Room::new(Bench::new(true), own(Console::default(), dir));
        room.draw(60);
        assert!(!digital.exists());
        assert_eq!((room.local(), room.strike()), (Local::default(), false));
        room.pads();
        assert_eq!(room.local(), OPEN);
        let from = size(&digital);
        assert!(room.strike());
        room.until("the strike", |_| loud(&digital, from));
        assert!(!analog.exists());
        // It rests, so nothing of it is in the way of a recording.
        assert_eq!(room.bench.0.lock().unwrap().pass, Pass::Free);
        assert!(!room.shows("Stop audio"));

        // Another output is chosen while it rests.
        press(&mut room.w, Key::Num8);
        assert!(room.shows("Open for the pads"));
        room.click("RCA line");
        room.until("the line output", |room| room.local().open && analog.exists());
        assert!(!room.grows(&digital));
        // One that cannot be opened yet. The Mikro says why.
        room.click("HDMI");
        let why = "Select a display under Stereo out";
        room.until("the reason", |room| room.local().why.as_deref() == Some(why));
        assert_eq!((room.local().open, room.strike()), (false, false));
        room.play();
        assert_eq!(room.bench.message().as_deref(), Some(why));
        // The reason is there without PAD MODE too, and nothing opens.
        room.bench.touch(Button::Mute);
        room.draw(60);
        assert_eq!(room.local().why.as_deref(), Some(why));
        room.click("RCA line");
        assert!(!room.grows(&analog));
        assert_eq!(room.local(), Local::default());

        // Leaving PAD MODE closes the output, and says nothing about it.
        room.pads();
        assert!(room.grows(&analog));
        room.no_pads();
        assert!(!room.grows(&analog));
        assert_eq!((room.local(), room.strike()), (Local::default(), false));
        assert!(!room.shows("Preview ended"));

        // A song that plays goes on without PAD MODE. The output closes after it.
        room.pads();
        room.play();
        room.until("the song", |room| room.local().heard.is_some());
        room.bench.touch(Button::Mute);
        assert!(room.grows(&analog) && room.local().heard.is_some());
        room.click("Stop audio");
        room.until("the end of the output", |room| !room.local().open);
        room.draw(60);
        assert!(!room.grows(&analog));

        // Another window has the MIDI connection and the Mikro.
        room.bench.0.lock().unwrap().owner = false;
        room.bench.touch(Button::PadMode);
        assert!(!room.grows(&analog) && !room.local().open);
        room.bench.0.lock().unwrap().owner = true;
        room.until("the output of the window with the Mikro", |room| room.local().open);
        // The Mikro goes away, or is not to be used.
        room.bench.mikro(false);
        room.until("the end without a Mikro", |room| !room.local().open);
        room.draw(60);
        assert!(!room.grows(&analog));
    });
}

/// A connection that begins takes the Mikro over, and that needs a moment.
/// The clock of the window moves only when the test says so.
#[test]
fn the_output_stays_open_while_the_mikro_is_away_for_a_moment() {
    alone("the_output_stays_open_while_the_mikro_is_away_for_a_moment", two_files, |dir| {
        let digital = dir.join("digital.raw");
        let mut room = Room::connected(dir);
        let clock = |room: &mut Room, now: f64| {
            room.w.input_mut().time = Some(now);
            room.draw(60);
        };
        // Nothing opens for a Mikro that was never there.
        room.bench.mikro(false);
        clock(&mut room, 100.0);
        assert!(!digital.exists());
        room.bench.mikro(true);
        room.pads();
        for (away, back) in [(100.0, 102.9), (110.0, 112.9)] {
            clock(&mut room, away);
            room.bench.mikro(false);
            clock(&mut room, away);
            clock(&mut room, back);
            assert!(room.local().open && room.grows(&digital), "closed after {} s", back - away);
            room.bench.mikro(true);
            clock(&mut room, back);
        }
        // It does not come back.
        room.bench.mikro(false);
        clock(&mut room, 120.0);
        clock(&mut room, 123.0);
        assert!(!room.local().open && !room.grows(&digital));
        room.bench.mikro(true);
        room.until("the output again", |room| room.local().open);
        // It is not to be used, or PAD MODE is left. Another program can have
        // the output at once.
        room.bench.use_mikro(false);
        clock(&mut room, 124.0);
        assert!(!room.local().open && !room.grows(&digital));
        room.bench.use_mikro(true);
        room.until("the output once more", |room| room.local().open);
        room.bench.touch(Button::Mute);
        clock(&mut room, 124.0);
        assert!(!room.local().open && !room.grows(&digital));
    });
}

#[test]
fn another_kind_or_rate_is_another_output() {
    alone("another_kind_or_rate_is_another_output", two_files, |dir| {
        let (digital, old) = (dir.join("digital.raw"), dir.join("old.raw"));
        let mut room = Room::connected(dir);
        room.click("RCA line");
        // Both kinds name the same PCM. A digital output is opened in another way.
        room.name("iec958");
        press(&mut room.w, Key::Enter);
        room.pads();
        for change in ["S/PDIF", "48000 Hz"] {
            // The open output goes on with this file. A new one is another output.
            fs::rename(&digital, &old).unwrap();
            if change == "48000 Hz" {
                room.click("Sample rate");
            }
            room.click(change);
            room.until("the other output", |room| room.local() == OPEN && digital.exists());
            assert!(!room.grows(&old), "{change}");
        }
        assert_eq!(room.w.get_by_label("Sample rate").accesskit_node().value().as_deref(), Some("48000 Hz"));
    });
}

/// The folder for the files of two line outputs is not there yet.
fn late_line(dir: &Path) -> String {
    let late = |name| into(&dir.join("late").join(name));
    let two = pcms(&late("analog.raw"), &into(&dir.join("digital.raw")));
    format!("{two}pcm.other {{ {} }}\n", late("other.raw"))
}

#[test]
fn an_output_that_fails_is_tried_again_after_two_seconds() {
    alone("an_output_that_fails_is_tried_again_after_two_seconds", late_line, |dir| {
        let analog = dir.join("late/analog.raw");
        let mut room = Room::connected(dir);
        room.click("RCA line");
        // The clock of the window stands still from now on.
        let clock = |room: &mut Room, now: f64| {
            room.w.input_mut().time = Some(now);
            room.draw(100);
        };
        clock(&mut room, 100.0);
        room.bench.touch(Button::PadMode);
        room.until("the reason", |room| room.local().why.is_some());
        let why = room.local().why.unwrap();
        assert_eq!((room.local().open, room.strike()), (false, false));
        assert!(room.shows(&why));
        // The window is drawn when the time is over, also if nothing else happens.
        room.until("a window that waits", |room| repaint(room) == Duration::from_secs(2));

        // Another output is opened at once, and nothing is wrong any more.
        room.click("S/PDIF");
        room.until("the other output", |room| room.local().open);
        assert_eq!(room.local().why, None);
        assert!(!room.shows(&why));
        room.click("RCA line");
        room.until("the reason again", |room| room.local().why.as_ref() == Some(&why));

        assert!(room.shows(&why));

        // The same failure of another output is told too.
        let empty = "No notes on tracker lanes 1–8.";
        room.click("Solo lane");
        assert!(room.shows(empty) && !room.shows(&why));
        room.name("other");
        press(&mut room.w, Key::Enter);
        room.until("the failure of the other name", |room| room.shows(&why));
        room.name("default");
        press(&mut room.w, Key::Enter);
        room.until("the reason again", |room| room.local().why.as_ref() == Some(&why));
        // With an output that is still to be chosen, that is the reason.
        room.click("HDMI");
        room.until("the prompt", |room| {
            room.local().why.as_deref() == Some("Select a display under Stereo out")
        });
        room.click("RCA line");
        room.until("the reason again", |room| room.local().why.as_ref() == Some(&why));

        // Without PAD MODE nothing is tried again, and nothing draws the window.
        room.bench.touch(Button::Mute);
        room.until("a window at rest", |room| repaint(room) > Duration::from_secs(60));
        room.bench.touch(Button::PadMode);
        room.until("a window that waits", |room| repaint(room) == Duration::from_secs(2));

        // Something else takes the place of the message. The failure is not
        // told a second time, but it stays the reason.
        room.click("Solo lane");
        assert!(room.shows(empty) && !room.shows(&why));
        clock(&mut room, 101.9);
        fs::create_dir(dir.join("late")).unwrap();
        clock(&mut room, 101.95);
        assert!(!analog.exists() && !room.local().open);
        fs::remove_dir(dir.join("late")).unwrap();
        room.w.input_mut().time = Some(102.0);
        room.until("the next failure", |room| repaint(room) == Duration::from_secs(2));
        assert!(!room.shows(&why));
        assert_eq!(room.local().why.as_ref(), Some(&why));
        // It was tried at 102.0. So the next time is 104.0.
        fs::create_dir(dir.join("late")).unwrap();
        clock(&mut room, 103.9);
        assert!(!analog.exists() && !room.local().open);
        clock(&mut room, 104.0);
        room.until("the output", |room| room.local().open);
        assert!(analog.exists());
        assert_eq!(room.local(), OPEN);
        // The message is of something else, so it stays.
        room.draw(30);
        assert!(room.shows(empty));
    });
}

/// The pipe is in a folder that is not there yet.
fn late_pipe(dir: &Path) -> String {
    pcms(&into(&dir.join("late/pipe")), "type null")
}

#[test]
fn a_failure_is_the_reason_until_an_output_is_open() {
    alone("a_failure_is_the_reason_until_an_output_is_open", late_pipe, |dir| {
        let mut room = Room::connected(dir);
        room.bench.kick(0, 0);
        room.click("RCA line");
        room.w.input_mut().time = Some(100.0);
        room.bench.touch(Button::PadMode);
        room.until("the reason", |room| room.local().why.is_some());
        let why = room.local().why;
        // Now it opens, but not at once.
        let late = dir.join("late");
        fs::create_dir(&late).unwrap();
        Tap::make(&late);
        room.w.input_mut().time = Some(102.0);
        room.until("the next try", |room| repaint(room) < Duration::from_secs(1));
        room.draw(60);
        assert_eq!(room.local(), Local { why: why.clone(), ..Local::default() });
        let mut tap = Tap::open(&late);
        room.until("the output", |room| {
            tap.drain(1 << 16);
            room.local() == OPEN
        });
        room.step();
        assert!(!room.shows(why.as_deref().unwrap()));
        // At rest the window is drawn now and then, to see that it broke.
        assert_eq!(repaint(&room), Duration::from_millis(100));
        drop(tap);
        room.until("the next reason", |room| room.local().why.is_some());

        // A preview can open before the pads try again. Then no reason is left.
        let mut tap = Tap::open(&late);
        room.w.get_by_label("Solo lane").click();
        room.until("the preview", |room| {
            tap.drain(1 << 15);
            room.local().open
        });
        assert_eq!((room.local().span, room.local().why), (Some((0, 96)), None));
    });
}

/// How long the window can wait until it is drawn again.
fn repaint(room: &Room) -> Duration {
    room.w.output().viewport_output[&egui::ViewportId::ROOT].repaint_delay
}

#[test]
fn a_changed_song_is_taken_over_and_another_tempo_stops() {
    alone("a_changed_song_is_taken_over_and_another_tempo_stops", file_and_null, |dir| {
        let analog = dir.join("analog.raw");
        let mut room = Room::connected(dir);
        room.bench.change(SongCommand::Tempo { bpm: FAST });
        room.click("RCA line");
        room.pads();
        room.play();
        room.until("the song", |room| room.local().heard.is_some());
        assert_eq!(room.local().span, Some((0, 384)));
        // A Kick goes into the third bar while the first one plays.
        let from = size(&analog);
        room.bench.kick(2, 0);
        let mut last = 0;
        room.until("the Kick", |room| {
            let heard = room.local().heard.expect("the song stopped");
            assert!(heard >= last, "from {last} back to {heard}");
            last = heard;
            loud(&analog, from)
        });
        assert!((150..288).contains(&last), "the Kick came at {last}");

        // With another tempo the song stops. The output stays open for the pads.
        room.bench.change(SongCommand::Tempo { bpm: 240 });
        room.until("the end of the song", |room| {
            assert!(room.local().open);
            room.local().heard.is_none()
        });
        room.draw(60);
        assert_eq!(room.local(), OPEN);
        // It has the new song now: this one plays, and is taken over too.
        room.play();
        room.until("the new song", |room| room.local().heard.is_some());
        let from = size(&analog);
        room.bench.kick(0, 8);
        let mut last = 0;
        room.until("the other Kick", |room| {
            last = room.local().heard.expect("the new song stopped");
            loud(&analog, from)
        });
        assert!(last < 100, "the other Kick came at {last}");
        // So does another length.
        room.bench.change(SongCommand::Bars { bars: 3 });
        room.until("the end of the song", |room| room.local().heard.is_none());

        // A preview goes on with a changed song, and stops with another tempo.
        room.click("S/PDIF");
        room.until("the other output", |room| room.local().open && room.shows("Open for the pads"));
        for _ in 0..4 {
            press(&mut room.w, Key::PageUp);
        }
        room.click("Solo lane");
        room.until("the preview", |room| room.local().span == Some((0, 96)));
        room.bench.kick(0, 12);
        room.draw(150);
        assert_eq!(room.local().span, Some((0, 96)));
        // Only its lane sounds. So a strike on another one was not taken.
        assert!(room.strike());
        assert!(!room.sounds.play(1, Step::brush(1).key, 100));
        assert!(room.sounds.play(1, Step::brush(1).key, 0));
        room.bench.change(SongCommand::Tempo { bpm: 200 });
        room.until("the end of the preview", |room| room.shows("Preview ended."));
        room.until("the output for the pads", |room| room.local() == OPEN);
    });
}

#[test]
fn the_grid_is_edited_while_the_song_plays() {
    alone("the_grid_is_edited_while_the_song_plays", file_and_null, |dir| {
        let analog = dir.join("analog.raw");
        for offline in [false, true] {
            let mut room = if offline { Room::offline(dir) } else { Room::connected(dir) };
            room.bench.change(SongCommand::Tempo { bpm: FAST });
            room.bench.change(SongCommand::Bars { bars: 1 });
            room.click("RCA line");
            room.pads();
            assert!(room.enabled("Factory"));
            room.play();
            room.until("the song", |room| room.local().heard.is_some());
            let from = size(&analog);
            room.click("Hats row 2");
            press(&mut room.w, Key::Enter);
            let song = room.bench.state().session.song.clone();
            assert!(matches!(Pattern::read(&song, 0).steps[1][2], Cell::Hit(_)), "offline {offline}");
            room.until("the Hat", |room| {
                assert!(room.local().heard.is_some());
                loud(&analog, from)
            });
            // What a song that plays cannot take over waits until it rests.
            let rest: &[_] = if offline { &["Factory", "Connect VS-1680"] } else { &["Factory"] };
            assert!(rest.iter().all(|name| !room.enabled(name)));
            room.play();
            room.until("the rest", |room| room.local() == OPEN);
            room.draw(30);
            assert!(rest.iter().all(|name| room.enabled(name)));
            room.no_pads();
            // The clock of the recorder keeps the song as it is.
            if !offline {
                room.bench.change(SongCommand::Play);
                room.draw(30);
                press(&mut room.w, Key::Delete);
                assert_eq!(room.bench.state().session.song, song);
            }
        }
    });
}

#[test]
fn a_cue_closes_the_pads_output_and_takes_no_strike() {
    alone("a_cue_closes_the_pads_output_and_takes_no_strike", two_files, |dir| {
        let (analog, pads) = (dir.join("analog.raw"), dir.join("pads.raw"));
        let mut room = Room::connected(dir);
        room.click("Jungle 172");
        room.click("RCA line");
        room.pads();
        // The open output goes on with this file. A new one is another output.
        fs::rename(&analog, &pads).unwrap();
        room.click("Cue pair");
        room.until("the cue", |room| room.shows("Carrier open"));
        assert!(analog.exists());
        assert!(!room.grows(&pads));
        let closed = Local { why: Some("A cue has the output.".into()), ..Local::default() };
        assert_eq!((room.local(), room.strike()), (closed, false));
        assert!(!room.sounds.play(0, Step::brush(0).key, 0));
        assert!(!room.sounds.song(true) && !room.sounds.song(false));
        room.play();
        assert_eq!(room.bench.message().as_deref(), Some("A cue has the output."));
        room.draw(60);
        assert!(room.shows("Carrier open"));
        // It is no preview, and the song is not edited under it.
        assert!(!room.enabled("Stop audio"));
        press(&mut room.w, Key::Delete);
        assert_eq!(room.bench.state().session.song.to_midi(), JUNGLE);

        let cue = dir.join("cue.raw");
        fs::rename(&analog, &cue).unwrap();
        room.click("Release output");
        room.until("the output for the pads", |room| room.local() == OPEN && analog.exists());
        assert!(size(&cue) > 0 && !loud(&cue, 0));
        assert!(room.shows("Output released."));

        // The open output plays the whole mix, but a cue of it is not for that one.
        fs::rename(&analog, &pads).unwrap();
        room.click("Stereo mix");
        room.click("Cue mix");
        room.until("the cue", |room| room.shows("Carrier open"));
        assert!(analog.exists() && !room.grows(&pads));
        assert!(!room.strike() && !loud(&analog, 0));
    });
}

#[test]
fn recording_closes_it() {
    alone("recording_closes_it", two_files, |dir| {
        let analog = dir.join("analog.raw");
        let mut room = Room::connected(dir);
        room.click("RCA line");
        room.pads();
        for plays in [false, true] {
            if plays {
                room.play();
                room.until("the song", |room| room.local().heard.is_some());
            }
            room.bench.record(Record::Sent);
            room.until("the end of the output", |room| !room.local().open);
            room.draw(60);
            assert!(!room.grows(&analog), "plays {plays}");
            assert_eq!((room.local(), room.strike()), (Local::default(), false));
            // It comes back after the recording, and the song does not.
            room.bench.record(Record::Off);
            room.until("the output", |room| room.local().open);
            assert!(room.grows(&analog));
            assert_eq!(room.local(), OPEN);
        }
    });
}

#[test]
fn play_mix_uses_the_open_output() {
    alone("play_mix_uses_the_open_output", two_files, |dir| {
        let (analog, pads) = (dir.join("analog.raw"), dir.join("pads.raw"));
        let mut room = Room::connected(dir);
        room.click("Jungle 172");
        room.click("RCA line");
        room.pads();
        fs::rename(&analog, &pads).unwrap();
        assert!(!room.enabled("Stop audio"));
        let from = size(&pads);
        room.click("Play mix");
        room.until("the song", |room| room.local().heard.is_some());
        assert!(!room.enabled("Play mix") && room.enabled("Stop audio"));
        let song = room.bench.state().session.song.clone();
        assert_eq!(room.local().span, Some((0, song.end())));
        assert!(
            matches!(&room.bench.0.lock().unwrap().pass, Pass::Held(why) if why.starts_with("Stop local"))
        );
        room.until("two seconds of it", |_| size(&pads) > from + 2 * 8 * RATE as usize);
        let mut render = Render::new(&song, Kit::default(), RATE, None, false).unwrap();
        let expected = mixed((0..RATE).map(|_| render.next_parts().unwrap()));
        assert!(sound(&samples(&pads, from)).starts_with(sound(&expected)));
        room.click("Stop audio");
        room.until("the rest", |room| room.local() == OPEN);
        room.draw(30);
        // The place of the song is the recorder's here.
        assert_eq!(room.bench.state().session.position, 0);

        // One bar of it, round and round.
        for _ in 0..8 {
            press(&mut room.w, Key::PageUp);
        }
        room.click(">");
        room.click("Loop bar");
        room.until("the bar", |room| room.local().span == Some((96, 192)));
        // It goes on with a changed song.
        room.bench.kick(1, 1);
        room.draw(100);
        assert_eq!(room.local().span, Some((96, 192)));
        let song = room.bench.state().session.song.clone();
        // On another page it can be stopped too.
        press(&mut room.w, Key::Num1);
        room.click("Stop audio");
        room.until("the rest", |room| room.local() == OPEN);
        room.draw(30);
        assert!(!room.shows("Stop audio"));
        // PLAY on the Mikro is the whole song, whatever was heard before.
        room.play();
        room.until("the song", |room| room.local().span == Some((0, song.end())));
        assert!(!analog.exists(), "a second output was opened");
    });
}

#[test]
fn a_changed_kit_reaches_the_pads_at_rest() {
    alone("a_changed_kit_reaches_the_pads_at_rest", file_and_null, |dir| {
        let analog = dir.join("analog.raw");
        let wave = dir.join("click.wav");
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: RATE,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut file = hound::WavWriter::create(&wave, spec).unwrap();
        (0..20000).for_each(|i: i32| file.write_sample((i % 100 * 200 - 10000) as i16).unwrap());
        file.finalize().unwrap();
        let mut other = Kit::default();
        other.replace(0, &wave).unwrap();

        let mut room = Room::connected(dir);
        room.click("RCA line");
        room.pads();
        // The song is never played here. The kit is changed while it rests.
        for (change, kit) in [(0, &Kit::default()), (1, &other), (2, &Kit::default())] {
            match change {
                1 => {
                    room.w.input_mut().dropped_files.push(Arc::new(DroppedSong(wave.clone())));
                    room.until("the dropped file", |room| room.shows("Loaded click.wav on"));
                }
                2 => room.click("Factory"),
                _ => {}
            }
            room.draw(60);
            assert_eq!(room.local(), OPEN);
            let expected = strike_with(kit);
            let from = size(&analog);
            assert!(room.strike());
            room.until("the strike", |_| sound(&samples(&analog, from)).len() > expected.len());
            assert!(sound(&samples(&analog, from)).starts_with(&expected), "change {change}");
            // It ends before the next one.
            room.draw(1000);
            assert!(!loud(&analog, size(&analog) - 8000));
        }
        // While the song plays, a file changes nothing.
        room.play();
        room.until("the song", |room| room.local().heard.is_some());
        room.w.input_mut().dropped_files.push(Arc::new(DroppedSong(wave.clone())));
        room.draw(200);
        assert!(!room.shows("Loaded click.wav on"));
    });
}

/// The list of the kit folders, and its line for the built-in kit.
const KIT: &str = "Kit";
const FACTORY_KIT: &str = "Factory kit";
/// What every page says once at the start.
const NOT_LOADED: &str = "The Tracker's kit was not loaded, so the built-in sounds play. Page 8 says why.";

/// A kit folder whose Kick is a saw of this period, so each one sounds its own.
fn kit_at(folder: &Path, period: i32) -> Kit {
    fs::create_dir_all(folder).unwrap();
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: RATE,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut file = hound::WavWriter::create(folder.join("01.wav"), spec).unwrap();
    (0..20000).for_each(|i: i32| file.write_sample((i % period * (20000 / period) - 10000) as i16).unwrap());
    file.finalize().unwrap();
    Kit::load(folder).unwrap()
}

/// A strike on pad 1 sounds as with this kit. The output is open for the pads.
fn strikes_as(room: &mut Room, analog: &Path, kit: &Kit, when: &str) {
    room.draw(60);
    assert_eq!(room.local(), OPEN, "{when}");
    let expected = strike_with(kit);
    let from = size(analog);
    assert!(room.strike());
    room.until("the strike", |_| sound(&samples(analog, from)).len() > expected.len());
    assert!(sound(&samples(analog, from)).starts_with(&expected), "{when}");
    // It ends before the next one.
    room.until("the end of the strike", |_| !loud(analog, size(analog) - 8000));
}

/// What the settings file has now.
fn settings(dir: &Path) -> serde_json::Value {
    let text = fs::read(dir.join("settings.json"));
    text.map_or(serde_json::Value::Null, |text| serde_json::from_slice(&text).unwrap())
}

#[test]
fn a_kit_of_the_list_plays_and_is_there_at_the_next_start() {
    alone("a_kit_of_the_list_plays_and_is_there_at_the_next_start", file_and_null, |dir| {
        let analog = dir.join("analog.raw");
        let kits = dir.join("kits");
        let (bright, soft) = (kits.join("Bright"), kits.join("Bank/Soft"));
        let (bright_kit, soft_kit) = (kit_at(&bright, 100), kit_at(&soft, 160));
        // Sounds with other names are no kit.
        fs::create_dir_all(kits.join("Bank/Extras")).unwrap();
        fs::write(kits.join("Bank/Extras/clap.wav"), "x").unwrap();
        let kept = || settings(dir)["tracker_kit"].clone();
        for offline in [false, true] {
            _ = fs::remove_file(dir.join("settings.json"));
            // Nobody chose: the built-in kit plays.
            let mut room = Room::started(dir, offline, false);
            press(&mut room.w, Key::Num8);
            room.click("RCA line");
            room.pads();
            assert_eq!(room.value(KIT), FACTORY_KIT, "offline {offline}");
            strikes_as(&mut room, &analog, &Kit::default(), "nobody chose");
            // The list names the kit folders of both levels.
            room.click(KIT);
            assert!(room.shows("Bright") && room.shows("Bank / Soft") && !room.shows("Extras"));
            // The line of the kit that plays is marked.
            assert!(room.lit(FACTORY_KIT) && !room.lit("Bright") && !room.lit("Bank / Soft"));
            room.click("Bank / Soft");
            room.until("the kit", |room| room.shows("Loaded kit Bank / Soft"));
            assert_eq!(room.value(KIT), "Bank / Soft");
            room.until("the settings", |_| kept() == soft.to_str().unwrap());
            room.click(KIT);
            assert!(!room.lit(FACTORY_KIT) && !room.lit("Bright") && room.lit("Bank / Soft"));
            room.click("Bank / Soft");
            strikes_as(&mut room, &analog, &soft_kit, "chosen in the list");
            drop(room);

            // The next start has it, also for a window that never showed
            // page 8.
            let mut room = Room::started(dir, offline, true);
            room.until("the output for the pads", |room| room.local().open);
            strikes_as(&mut room, &analog, &soft_kit, "kept");
            press(&mut room.w, Key::Num8);
            assert_eq!(room.value(KIT), "Bank / Soft");
            assert!(!room.shows("was not loaded"));
            // "Factory" is a choice too.
            room.click("Factory");
            assert_eq!(room.value(KIT), FACTORY_KIT);
            room.until("the settings", |_| kept() == "");
            strikes_as(&mut room, &analog, &Kit::default(), "Factory");
            // And so is the line of the list for the built-in kit.
            room.click(KIT);
            room.click("Bright");
            room.until("the settings", |_| kept() == bright.to_str().unwrap());
            strikes_as(&mut room, &analog, &bright_kit, "the other kit");
            room.click(KIT);
            room.click(FACTORY_KIT);
            assert!(room.shows("Factory kit restored."));
            assert_eq!(room.value(KIT), FACTORY_KIT);
            room.until("the settings", |_| kept() == "");
            strikes_as(&mut room, &analog, &Kit::default(), "the built-in kit of the list");
            // It is no choice of an output, and the output stays as it was.
            assert_eq!(settings(dir)["output"]["route"], "line");
            drop(room);

            let mut room = Room::started(dir, offline, true);
            room.until("the output for the pads", |room| room.local().open);
            strikes_as(&mut room, &analog, &Kit::default(), "kept as the built-in kit");
            press(&mut room.w, Key::Num8);
            assert_eq!(room.value(KIT), FACTORY_KIT);
        }
    });
}

#[test]
fn a_dropped_kit_folder_is_kept_and_a_single_sound_is_not() {
    alone("a_dropped_kit_folder_is_kept_and_a_single_sound_is_not", file_and_null, |dir| {
        let away = dir.join("elsewhere/Loud Room");
        let soft = dir.join("kits/Bank/Soft");
        kit_at(&away, 70);
        kit_at(&soft, 160);
        let kept = || settings(dir)["tracker_kit"].clone();
        let drop_on = |room: &mut Room, path: &Path| {
            room.w.input_mut().dropped_files.push(Arc::new(DroppedSong(path.to_owned())));
        };
        let mut room = Room::started(dir, false, false);
        press(&mut room.w, Key::Num8);
        // One sound on a lane of the built-in kit: the list says that the kit
        // is not as it was loaded, and nothing is kept.
        let one = "Loaded 01.wav on Kick. A single sound is not kept for the next start.";
        drop_on(&mut room, &soft.join("01.wav"));
        room.until("the dropped file", |room| room.shows(one));
        room.draw(300);
        assert_eq!((room.value(KIT).as_str(), kept()), ("Factory kit (changed)", serde_json::Value::Null));
        room.click("Factory");
        assert_eq!(room.value(KIT), FACTORY_KIT);
        // A folder from another place has the name of the folder.
        drop_on(&mut room, &away);
        room.until("the dropped folder", |room| room.shows(&format!("Loaded {}", away.display())));
        assert_eq!(room.value(KIT), "Loud Room");
        room.until("the settings", |_| kept() == away.to_str().unwrap());
        // One sound on a lane changes the kit that plays, and not what is kept.
        drop_on(&mut room, &soft.join("01.wav"));
        room.until("the dropped file", |room| room.shows(one));
        room.draw(300);
        assert_eq!(
            (room.value(KIT).as_str(), kept()),
            ("Loud Room (changed)", away.to_str().unwrap().into())
        );
        // A folder that is no kit changes nothing.
        drop_on(&mut room, &dir.join("elsewhere"));
        room.until("the answer", |room| room.shows("No samples found."));
        room.draw(300);
        assert_eq!(
            (room.value(KIT).as_str(), kept()),
            ("Loud Room (changed)", away.to_str().unwrap().into())
        );
        // A folder of the list has its name there.
        drop_on(&mut room, &soft);
        room.until("the settings", |_| kept() == soft.to_str().unwrap());
        assert_eq!(room.value(KIT), "Bank / Soft");
        // A folder whose name is no text plays, and the window says that the
        // next start does not have it.
        let odd = dir.join(OsStr::from_bytes(b"elsewhere/No\xfftext"));
        kit_at(&odd, 90);
        drop_on(&mut room, &odd);
        let told =
            "Loaded kit No?text. The name of its folder is no text, so the next start does not have it.";
        room.until("the dropped folder", |room| room.shows(told));
        room.draw(300);
        assert_eq!((room.value(KIT).as_str(), kept()), ("No?text", soft.to_str().unwrap().into()));
        drop(room);

        let room = Room::started(dir, true, false);
        assert_eq!(room.value(KIT), "Bank / Soft");
        assert!(!room.shows("was not loaded"));
    });
}

#[test]
fn a_kept_kit_that_cannot_be_loaded_leaves_the_built_in_sounds_and_says_so() {
    alone("a_kept_kit_that_cannot_be_loaded_leaves_the_built_in_sounds_and_says_so", file_and_null, |dir| {
        let analog = dir.join("analog.raw");
        let (gone, bad, empty) = (dir.join("kits/Gone"), dir.join("kits/Bad"), dir.join("kits/Empty"));
        fs::create_dir_all(&bad).unwrap();
        fs::write(bad.join("01.wav"), "no sound").unwrap();
        fs::create_dir_all(&empty).unwrap();
        let cases = [
            (&gone, format!("Kit directory missing: {}", gone.display())),
            (&bad, format!("{}: ", bad.join("01.wav").display())),
            (&empty, "No samples found.".to_owned()),
        ];
        for (n, (folder, why)) in cases.iter().enumerate() {
            let offline = n == 1;
            let line =
                format!("The kit {} was not loaded, so the built-in sounds play. {why}", folder.display());
            let kept = serde_json::json!({ "output": { "route": "line" }, "tracker_kit": folder });
            fs::write(dir.join("settings.json"), kept.to_string()).unwrap();
            let mut room = Room::started(dir, offline, true);
            // The window says it on the page that is open, which is the one
            // of the mixer with the recorder. The reason is on page 8 only.
            room.until("the notice", |room| room.shows(NOT_LOADED));
            assert_eq!(room.shows(&line), offline);
            room.until("the output for the pads", |room| room.local().open);
            strikes_as(&mut room, &analog, &Kit::default(), &line);
            room.until("the end of the notice", |room| !room.shows(NOT_LOADED));
            // On page 8 it stays below the list.
            press(&mut room.w, Key::Num8);
            assert!(room.shows(&line), "{line}");
            assert_eq!(room.value(KIT), FACTORY_KIT);
            // The folder is perhaps on a drive that is not there today.
            room.draw(300);
            assert_eq!(settings(dir), kept, "left as it is");
            // It goes when a kit is chosen.
            room.click("Factory");
            assert!(!room.shows("was not loaded"));
        }
        // The built-in kit as a choice says nothing.
        for kit in [r#""""#, "null", "7"] {
            fs::write(dir.join("settings.json"), format!(r#"{{"tracker_kit": {kit}}}"#)).unwrap();
            let mut room = Room::started(dir, false, false);
            press(&mut room.w, Key::Num8);
            assert!(!room.shows("was not loaded") && room.value(KIT) == FACTORY_KIT, "{kit}");
        }
    });
}

#[test]
fn the_kit_list_is_read_when_it_opens_and_waits_while_the_song_plays() {
    alone("the_kit_list_is_read_when_it_opens_and_waits_while_the_song_plays", file_and_null, |dir| {
        let kits = dir.join("kits");
        let nothing = format!("Put kit folders in {}", kits.display());
        // A window without a place for its settings.
        let mut room = Room::connected(dir);
        room.click(KIT);
        assert!(room.shows(&nothing) && !room.shows("Bright"));
        room.click(FACTORY_KIT);
        assert!(!room.shows(&nothing), "the list is closed");
        // The folder came since.
        kit_at(&kits.join("Bright"), 100);
        room.click(KIT);
        assert!(room.shows("Bright") && !room.shows(&nothing));
        room.click("Bright");
        assert!(room.shows("Loaded kit Bright") && room.value(KIT) == "Bright");
        assert!(!dir.join("settings.json").exists());
        // The list stays as it was read while it is open. A kit that went
        // since leaves the one that plays.
        kit_at(&kits.join("Later"), 50);
        room.click(KIT);
        fs::remove_dir_all(kits.join("Later")).unwrap();
        room.draw(100);
        room.click("Later");
        assert!(room.shows(&format!("Kit directory missing: {}", kits.join("Later").display())));
        assert_eq!(room.value(KIT), "Bright");
        // And one that cannot be read.
        kit_at(&kits.join("Later"), 50);
        fs::write(kits.join("Later/01.wav"), "no sound").unwrap();
        room.click(KIT);
        room.click("Later");
        assert!(room.shows(&format!("{}: ", kits.join("Later/01.wav").display())));
        assert_eq!(room.value(KIT), "Bright");

        // What a song that plays cannot take over waits until it rests. A
        // list that is open then closes, and does not open again by itself.
        two_bars(&mut room);
        room.pads();
        assert!(room.enabled(KIT));
        room.click(KIT);
        assert!(room.w.query_by_label("Later").is_some());
        room.play();
        room.until("the song", |room| room.local().heard.is_some());
        room.draw(30);
        assert!(!room.enabled(KIT) && !room.enabled("Factory"));
        assert!(room.w.query_by_label("Later").is_none(), "the list is open while the song plays");
        room.play();
        room.until("the rest", |room| room.local() == OPEN);
        room.draw(30);
        assert!(room.enabled(KIT) && room.enabled("Factory"));
        assert!(room.w.query_by_label("Later").is_none(), "the list opened by itself");
        assert_eq!(room.value(KIT), "Bright");
    });
}

/// While the song of ARRANGE plays on the recorder's side, the sounds wait
/// and the output does not. So only the list of the kits is closed.
#[test]
fn the_lists_of_the_output_stay_open_while_the_kit_waits() {
    alone("the_lists_of_the_output_stay_open_while_the_kit_waits", file_and_null, |dir| {
        kit_at(&dir.join("kits/Bright"), 100);
        let mut room = Room::connected(dir);
        room.click("RCA line");
        room.click(KIT);
        assert!(room.w.query_by_label("Bright").is_some());
        room.bench.seen(|s| {
            online(s);
            s.session.playback = Playback::Playing;
        });
        room.draw(100);
        assert!(!room.enabled(KIT) && room.enabled("Sample rate"));
        assert!(room.w.query_by_label("Bright").is_none(), "the list of the kits is open");
        room.click("Sample rate");
        room.draw(200);
        assert!(room.w.query_by_label("48000 Hz").is_some(), "the list of the rates was closed");
        room.click("48000 Hz");
        assert_eq!(room.value("Sample rate"), "48000 Hz");
    });
}

#[test]
fn a_kit_is_chosen_also_when_the_settings_cannot_keep_it() {
    alone("a_kit_is_chosen_also_when_the_settings_cannot_keep_it", file_and_null, |dir| {
        let file = dir.join("settings.json");
        kit_at(&dir.join("kits/Bright"), 100);
        fs::write(&file, "{ not json").unwrap();
        let why = format!("The choice is not kept: The settings in {} cannot be read: ", file.display());
        let mut room = Room::started(dir, false, false);
        press(&mut room.w, Key::Num8);
        room.click(KIT);
        room.click("Bright");
        room.draw(300);
        assert!(room.shows("Loaded kit Bright") && room.value(KIT) == "Bright");
        assert!(room.shows(&why));
        assert_eq!(fs::read_to_string(&file).unwrap(), "{ not json", "left for the user to mend");
    });
}

/// The window looks for the screens at its start, and takes its own
/// messages away when it has found the one that was missing. What it says
/// about the kit stays. And a kit that loads leaves the search as it is.
#[test]
fn a_kept_kit_and_a_kept_screen_are_both_there_after_the_start() {
    alone("a_kept_kit_and_a_kept_screen_are_both_there_after_the_start", all_outputs, |dir| {
        screens(dir, &["a"], 0.3);
        let file = dir.join("out.hdmi-a.raw");
        let (gone, bright) = (dir.join("kits/Gone"), dir.join("kits/Bright"));
        kit_at(&bright, 100);
        let line = format!(
            "The kit {0} was not loaded, so the built-in sounds play. Kit directory missing: {0}",
            gone.display()
        );
        for (offline, there) in [(false, false), (true, false), (false, true), (true, true)] {
            let what = format!("offline {offline}, there {there}");
            let folder = if there { &bright } else { &gone };
            let output = serde_json::json!({ "route": "hdmi", "display": screen("a"), "hdmi_rate": 44100 });
            let kept = serde_json::json!({ "output": output, "tracker_kit": folder });
            fs::write(dir.join("settings.json"), kept.to_string()).unwrap();
            let mut room = Room::started(dir, offline, true);
            room.until(&what, |room| room.local().open && file.exists());
            let from = size(&file);
            assert!(room.strike());
            room.until("the strike", |_| loud(&file, from));
            press(&mut room.w, Key::Num8);
            room.until("end of the scan", |room| !room.shows("Scanning"));
            room.draw(300);
            assert_eq!(
                (room.value("HDMI output"), room.value("Sample rate")),
                ("Screen a".into(), "44100 Hz".into())
            );
            assert_eq!(room.shows(&line), !there, "{what}");
            assert_eq!(room.value(KIT), if there { "Bright" } else { FACTORY_KIT }, "{what}");
            // The window looked for its outputs, with the kit and without it.
            room.click("RCA line");
            room.click("ALSA output");
            assert!(room.w.query_by_label("other").is_some(), "{what}");
        }
    });
}

/// The songs of a window of these tests.
fn library(dir: &Path) -> SongFiles {
    SongFiles::at(dir.join("songs"))
}

/// A song of so many bars in the library, and the kit that is noted for it.
fn saved(dir: &Path, name: &str, bars: u16, kit: Option<KitNote>) {
    let song = serde_json::from_value(serde_json::json!({ "bars": bars, "bpm": 120, "events": [] }));
    library(dir).save(name, &song.unwrap(), true).unwrap();
    library(dir).note_kit(name, kit.as_ref()).unwrap();
}

/// Opens a saved song as `isobrontctl song open` does: the engine gets it, and no
/// page of the window is used.
fn opened_from_outside(room: &mut Room, dir: &Path, name: &str) {
    let (opened, moves) = library(dir).load(name).unwrap();
    room.bench.change(SongCommand::Open {
        name: Some(name.into()),
        song: opened.song,
        moves,
        confirmed: true,
    });
    room.step();
}

/// The settings of these tests: the line output, and this kit from the last time.
fn kept_kit(dir: &Path, folder: &Path) -> serde_json::Value {
    let kept = serde_json::json!({ "output": { "route": "line" }, "tracker_kit": folder });
    fs::write(dir.join("settings.json"), kept.to_string()).unwrap();
    kept
}

#[test]
fn a_song_brings_its_kit_whoever_opens_it() {
    alone("a_song_brings_its_kit_whoever_opens_it", file_and_null, |dir| {
        let analog = dir.join("analog.raw");
        let (bright, soft) = (dir.join("kits/Bright"), dir.join("kits/Soft"));
        let (bright_kit, soft_kit) = (kit_at(&bright, 100), kit_at(&soft, 37));
        saved(dir, "Night", 2, Some(KitNote::Folder(bright.clone())));
        saved(dir, "Stock", 2, Some(KitNote::BuiltIn));
        saved(dir, "Plain", 3, None);
        for offline in [false, true] {
            // The kit of the last time is another one.
            let kept = kept_kit(dir, &soft);
            let mut room = Room::started(dir, offline, true);
            room.until("the output for the pads", |room| room.local().open);
            strikes_as(&mut room, &analog, &soft_kit, "kept");
            // With the recorder the page of the mixer is open: the Tracker's is not drawn.
            opened_from_outside(&mut room, dir, "Night");
            strikes_as(&mut room, &analog, &bright_kit, "the kit of the song");
            press(&mut room.w, Key::Num8);
            assert_eq!(room.value(KIT), "Bright", "offline {offline}");
            assert!(!room.shows("was not loaded"));
            // A song without a note, and one without a name, leave the kit.
            opened_from_outside(&mut room, dir, "Plain");
            assert_eq!(room.bench.state().session.song.bars(), 3);
            strikes_as(&mut room, &analog, &bright_kit, "a song without a kit");
            room.bench.change(SongCommand::New { confirmed: true });
            strikes_as(&mut room, &analog, &bright_kit, "a new song");
            assert_eq!(room.value(KIT), "Bright");
            // The built-in kit is noted too.
            opened_from_outside(&mut room, dir, "Stock");
            strikes_as(&mut room, &analog, &Kit::default(), "the built-in kit of the song");
            assert_eq!(room.value(KIT), FACTORY_KIT);
            // No song changed the kit of the next start. The user's choice does.
            room.draw(300);
            assert_eq!(settings(dir), kept, "left as it is");
            room.click(KIT);
            room.click("Bright");
            room.until("the settings", |_| settings(dir)["tracker_kit"] == bright.to_str().unwrap());
            // The same song again brings its kit again.
            opened_from_outside(&mut room, dir, "Stock");
            strikes_as(&mut room, &analog, &Kit::default(), "the song opened again");
            room.draw(300);
            assert_eq!(settings(dir)["tracker_kit"], bright.to_str().unwrap());
            drop(room);
            let mut room = Room::started(dir, offline, true);
            room.until("the output for the pads", |room| room.local().open);
            strikes_as(&mut room, &analog, &bright_kit, "the next start");
        }
    });
}

#[test]
fn a_song_whose_kit_cannot_be_loaded_plays_the_built_in_sounds_and_says_so() {
    alone("a_song_whose_kit_cannot_be_loaded_plays_the_built_in_sounds_and_says_so", file_and_null, |dir| {
        let analog = dir.join("analog.raw");
        let bright = dir.join("kits/Bright");
        let bright_kit = kit_at(&bright, 100);
        let (gone, empty) = (dir.join("kits/Gone"), dir.join("kits/Empty"));
        fs::create_dir_all(&empty).unwrap();
        saved(dir, "Away", 2, Some(KitNote::Folder(gone.clone())));
        saved(dir, "Hollow", 2, Some(KitNote::Folder(empty.clone())));
        saved(dir, "Odd", 2, None);
        saved(dir, "Night", 2, Some(KitNote::Folder(bright.clone())));
        let note = dir.join("songs/Odd.kit");
        fs::write(&note, "what is this\n").unwrap();
        let cases = [
            (
                "Away",
                format!("The kit {} of the song Away", gone.display()),
                "Kit directory missing: ".to_owned(),
            ),
            (
                "Hollow",
                format!("The kit {} of the song Hollow", empty.display()),
                "No samples found.".to_owned(),
            ),
            (
                "Odd",
                "The kit of the song Odd".to_owned(),
                format!("{}: This file does not say", note.display()),
            ),
        ];
        for (n, (song, which, why)) in cases.iter().enumerate() {
            let offline = n == 1;
            let line = format!("{which} was not loaded, so the built-in sounds play. {why}");
            let kept = kept_kit(dir, &bright);
            let mut room = Room::started(dir, offline, true);
            room.until("the output for the pads", |room| room.local().open);
            strikes_as(&mut room, &analog, &bright_kit, "kept");
            assert!(!room.shows("was not loaded"));
            opened_from_outside(&mut room, dir, song);
            // The window says it on the page that is open, which is the one
            // of the mixer with the recorder. The reason is on page 8 only.
            room.until("the notice", |room| room.shows(NOT_LOADED));
            assert_eq!(room.shows(&line), offline, "{line}");
            strikes_as(&mut room, &analog, &Kit::default(), &line);
            room.until("the end of the notice", |room| !room.shows(NOT_LOADED));
            // On page 8 it stays below the list.
            press(&mut room.w, Key::Num8);
            assert!(room.shows(&line), "{line}");
            assert_eq!(room.value(KIT), FACTORY_KIT);
            room.draw(300);
            assert_eq!(settings(dir), kept, "left as it is");
            // It goes with a song whose kit is there.
            opened_from_outside(&mut room, dir, "Night");
            strikes_as(&mut room, &analog, &bright_kit, "the next song");
            assert!(!room.shows("was not loaded"));
            assert_eq!(room.value(KIT), "Bright");
        }
    });
}

#[test]
fn a_song_opened_before_the_tracker_was_used_has_its_kit_when_the_tracker_is() {
    alone(
        "a_song_opened_before_the_tracker_was_used_has_its_kit_when_the_tracker_is",
        file_and_null,
        |dir| {
            let analog = dir.join("analog.raw");
            let (bright, soft) = (dir.join("kits/Bright"), dir.join("kits/Soft"));
            let (bright_kit, _soft_kit) = (kit_at(&bright, 100), kit_at(&soft, 37));
            saved(dir, "Night", 2, Some(KitNote::Folder(bright.clone())));
            saved(dir, "Plain", 3, None);
            saved(dir, "Away", 2, Some(KitNote::Folder(dir.join("kits/Gone"))));
            let kept = kept_kit(dir, &soft);
            // The window with the recorder shows the mixer. Nothing of the Tracker runs yet.
            let mut room = Room::started(dir, false, false);
            room.draw(60);
            opened_from_outside(&mut room, dir, "Night");
            // A song without a note leaves the kit, here as later.
            opened_from_outside(&mut room, dir, "Plain");
            room.bench.change(SongCommand::New { confirmed: true });
            room.draw(60);
            assert!(!room.local().open);
            room.pads();
            strikes_as(&mut room, &analog, &bright_kit, "the kit of the song, not the kept one");
            press(&mut room.w, Key::Num8);
            assert_eq!(room.value(KIT), "Bright");
            assert_eq!(settings(dir), kept, "left as it is");
            drop(room);

            // The page of the Tracker sets it up as well as the pads do.
            let mut room = Room::started(dir, false, false);
            opened_from_outside(&mut room, dir, "Night");
            press(&mut room.w, Key::Num8);
            assert_eq!(room.value(KIT), "Bright");
            drop(room);

            // A kit that is gone is told when the Tracker is used, and not before.
            let mut room = Room::started(dir, false, false);
            opened_from_outside(&mut room, dir, "Night");
            opened_from_outside(&mut room, dir, "Away");
            room.draw(120);
            assert!(!room.shows(NOT_LOADED));
            room.pads();
            room.until("the notice", |room| room.shows(NOT_LOADED));
            strikes_as(&mut room, &analog, &Kit::default(), "the built-in kit for the song");
            press(&mut room.w, Key::Num8);
            assert!(room.shows("of the song Away was not loaded, so the built-in sounds play."));
            assert_eq!(room.value(KIT), FACTORY_KIT);
        },
    );
}

#[test]
fn a_song_that_was_open_before_the_window_drew_brings_its_kit() {
    alone("a_song_that_was_open_before_the_window_drew_brings_its_kit", file_and_null, |dir| {
        let bright = dir.join("kits/Bright");
        kit_at(&bright, 100);
        saved(dir, "Night", 2, Some(KitNote::Folder(bright)));
        // As when `isobrontctl song open` is quicker than the first picture of the window. It is the
        // first song of the engine, so its number is the smallest that a song can have.
        let bench = Bench::new(true);
        let (opened, moves) = library(dir).load("Night").unwrap();
        bench.change(SongCommand::Open {
            name: Some("Night".into()),
            song: opened.song,
            moves,
            confirmed: true,
        });
        assert_eq!(bench.state().session.since, 1);
        let mut room = Room::new(bench, own(Console::default(), dir));
        press(&mut room.w, Key::Num8);
        assert_eq!(room.value(KIT), "Bright");
    });
}

/// The field for the name of the song on the Tracker page. "Save" is beside it.
const NAME: &str = "Name";
/// What Save says when a sound was put on a lane since the kit was loaded.
const NOT_KEPT: &str = "The single sound on a lane is not kept.";

/// Another name in that field.
fn type_name(room: &mut Room, name: &str) {
    room.w.get_by_label(NAME).focus();
    room.w.run_steps(2);
    room.w.key_press_modifiers(egui::Modifiers::COMMAND, Key::A);
    room.w.run_steps(2);
    room.w.get_by_label(NAME).type_text(name);
    room.w.run_steps(2);
}

fn drop_on(room: &mut Room, path: &Path) {
    room.w.input_mut().dropped_files.push(Arc::new(DroppedSong(path.to_owned())));
}

#[test]
fn a_song_is_saved_on_the_tracker_page_with_its_kit() {
    alone("a_song_is_saved_on_the_tracker_page_with_its_kit", file_and_null, |dir| {
        let bright = dir.join("kits/Bright");
        kit_at(&bright, 100);
        for offline in [false, true] {
            _ = fs::remove_dir_all(dir.join("songs"));
            let mut room = if offline { Room::offline(dir) } else { Room::connected(dir) };
            room.click(KIT);
            room.click("Bright");
            room.until("the kit", |room| room.value(KIT) == "Bright");
            room.bench.kick(0, 0);
            room.step();
            // A song that has no name yet has none to be saved under.
            assert_eq!(room.value(NAME), "");
            assert!(!room.enabled("Save"));
            assert!(room.hint_of("Save", "Give the song a name first."));
            type_name(&mut room, " Night ");
            assert!(room.enabled("Save"));
            let folder = library(dir).folder().display().to_string();
            let hint = format!("Songs are MIDI files in {folder}. Arrange [6] has the same songs.");
            assert!(room.hint_of("Save", &hint), "offline {offline}");
            room.click("Save");
            room.until("the message", |room| room.shows("Saved Night."));
            let session = room.bench.state().session.clone();
            assert_eq!(
                (session.name.as_deref(), session.unsaved),
                (Some("Night"), false),
                "offline {offline}"
            );
            let (file, moves) = library(dir).load("Night").unwrap();
            assert_eq!((&file.song, moves), (&*session.song, session.moves));
            assert_eq!(library(dir).kit("Night"), Ok(Some(KitNote::Folder(bright.clone()))));
            assert_eq!(library(dir).names().unwrap(), ["Night"]);
            // The song has its name now, so it is saved again without a question.
            assert_eq!(room.value(NAME), "Night");
            room.click("Factory");
            room.bench.kick(0, 4);
            // A song that leaves the recorder's mixer alone is saved so.
            room.bench.change(SongCommand::Moves { on: false });
            room.step();
            room.click("Save");
            room.until("the note", |_| library(dir).kit("Night") == Ok(Some(KitNote::BuiltIn)));
            room.until("the song", |room| !room.bench.state().session.unsaved);
            assert!(!room.shows("Replace"));
            assert!(!library(dir).load("Night").unwrap().1, "the file lets the song move the mixer");
            // The field follows the song that is open.
            room.bench.change(SongCommand::New { confirmed: true });
            room.draw(40);
            assert_eq!(room.value(NAME), "");
            opened_from_outside(&mut room, dir, "Night");
            room.draw(40);
            assert_eq!(room.value(NAME), "Night");
        }
    });
}

#[test]
fn save_notes_a_changed_kit_without_the_single_sound_and_says_so() {
    alone("save_notes_a_changed_kit_without_the_single_sound_and_says_so", file_and_null, |dir| {
        let (bright, soft) = (dir.join("kits/Bright"), dir.join("kits/Soft"));
        kit_at(&bright, 100);
        kit_at(&soft, 37);
        let mut room = Room::connected(dir);
        room.click(KIT);
        room.click("Bright");
        drop_on(&mut room, &soft.join("01.wav"));
        room.until("the dropped file", |room| room.shows("Loaded 01.wav on Kick."));
        assert_eq!(room.value(KIT), "Bright (changed)");
        type_name(&mut room, "Night");
        room.click("Save");
        room.until("the message", |room| room.shows(&format!("Saved Night with the kit Bright. {NOT_KEPT}")));
        assert_eq!(library(dir).kit("Night"), Ok(Some(KitNote::Folder(bright.clone()))));
        // The same with the built-in kit.
        room.click("Factory");
        drop_on(&mut room, &soft.join("01.wav"));
        room.until("the dropped file", |room| room.shows("Loaded 01.wav on Kick."));
        room.click("Save");
        room.until("the message", |room| {
            room.shows(&format!("Saved Night with the Factory kit. {NOT_KEPT}"))
        });
        assert_eq!(library(dir).kit("Night"), Ok(Some(KitNote::BuiltIn)));
        // A kit as it was loaded is all that the song has: nothing to say.
        room.click("Factory");
        room.click("Save");
        room.until("the message", |room| room.shows("Saved Night."));
        assert!(!room.shows(NOT_KEPT));
    });
}

#[test]
fn save_asks_before_it_replaces_another_song_and_refuses_a_name_that_is_no_file() {
    alone(
        "save_asks_before_it_replaces_another_song_and_refuses_a_name_that_is_no_file",
        file_and_null,
        |dir| {
            let bright = dir.join("kits/Bright");
            kit_at(&bright, 100);
            let mut room = Room::offline(dir);
            let own = room.bench.state().session.song.bars();
            saved(dir, "Other", own + 1, Some(KitNote::BuiltIn));
            let bars = |name: &str| library(dir).load(name).unwrap().0.song.bars();
            room.click(KIT);
            room.click("Bright");
            room.bench.kick(0, 0);
            room.step();
            // A name that no file can have: said, and nothing is written.
            for bad in ["a/b", ".hidden"] {
                type_name(&mut room, bad);
                room.click("Save");
                room.until("the answer", |room| {
                    room.shows(&format!("\"{bad}\" cannot be the name of a file."))
                });
                let session = room.bench.state().session.clone();
                assert_eq!((session.name, session.unsaved), (None, true), "{bad}");
            }
            assert_eq!(library(dir).names().unwrap(), ["Other"]);
            // The file of another song: asked first.
            let question = "Replace \"Other\"?";
            type_name(&mut room, "Other");
            room.click("Save");
            room.until("the question", |room| room.shows(question));
            assert!(room.shows("Another song is saved under this name. It would be replaced."));
            room.click("Cancel");
            room.draw(40);
            assert!(!room.shows(question));
            assert_eq!((bars("Other"), library(dir).kit("Other")), (own + 1, Ok(Some(KitNote::BuiltIn))));
            assert!(room.bench.state().session.unsaved);
            // The window does not ask again by itself.
            room.draw(100);
            assert!(!room.shows(question));
            room.click("Save");
            room.until("the question", |room| room.shows(question));
            room.click("Replace");
            room.until("the message", |room| room.shows("Saved Other."));
            assert_eq!(
                (bars("Other"), library(dir).kit("Other")),
                (own, Ok(Some(KitNote::Folder(bright.clone()))))
            );
            assert_eq!(SongFiles::read(&dir.join("songs/Other.bak")).unwrap().song.bars(), own + 1);
            let session = room.bench.state().session.clone();
            assert_eq!((session.name.as_deref(), session.unsaved), (Some("Other"), false));
            assert!(!room.shows(question));
            // The question is about the song that was open. When another
            // song comes, from another program too, it is not asked of that one.
            saved(dir, "Third", own + 2, None);
            type_name(&mut room, "Third");
            room.click("Save");
            room.until("the question", |room| room.shows("Replace \"Third\"?"));
            opened_from_outside(&mut room, dir, "Third");
            room.draw(40);
            assert!(!room.shows("Replace \"Third\"?"));
            assert_eq!(bars("Third"), own + 2);
            assert!(!dir.join("songs/Third.bak").exists());
        },
    );
}

#[test]
fn a_kit_whose_folder_cannot_be_noted_is_said_at_save() {
    alone("a_kit_whose_folder_cannot_be_noted_is_said_at_save", file_and_null, |dir| {
        let odd = dir.join(OsStr::from_bytes(b"elsewhere/No\xfftext"));
        kit_at(&odd, 90);
        let mut room = Room::connected(dir);
        type_name(&mut room, "Night");
        room.click("Save");
        room.until("the note", |_| library(dir).kit("Night") == Ok(Some(KitNote::BuiltIn)));
        drop_on(&mut room, &odd);
        room.until("the dropped folder", |room| room.shows("Loaded kit No?text."));
        room.bench.kick(0, 0);
        room.step();
        room.click("Save");
        room.until("the message", |room| room.shows("Saved Night. The kit of \"Night\" is not noted: "));
        // A save that left something undone is an error of the page, so the
        // bar at the top says it too.
        assert_eq!(room.w.query_all_by_label_contains("is not noted: ").count(), 2);
        // The song is saved all the same. The note of the save before would
        // name a kit that the song does not have any more, so it went.
        let session = room.bench.state().session.clone();
        assert_eq!((session.name.as_deref(), session.unsaved), (Some("Night"), false));
        assert_eq!(library(dir).load("Night").unwrap().0.song, *session.song);
        assert_eq!(library(dir).kit("Night"), Ok(None));
        // What cannot be taken away either stays, and that is said.
        fs::create_dir(dir.join("songs/Night.kit")).unwrap();
        room.bench.kick(0, 4);
        room.step();
        room.click("Save");
        room.until("the message", |room| {
            room.shows("is not noted: ") && room.shows("The note that was there before stays.")
        });
        assert!(!room.bench.state().session.unsaved);
        assert!(library(dir).kit("Night").is_err());
    });
}

/// What the Atari cannot open is said at every Save, with whatever else
/// there is to say.
#[test]
fn save_on_the_tracker_page_says_what_the_atari_cannot_open() {
    alone("save_on_the_tracker_page_says_what_the_atari_cannot_open", file_and_null, |dir| {
        let odd = dir.join(OsStr::from_bytes(b"elsewhere/No\xfftext"));
        kit_at(&odd, 90);
        // More events than the Atari takes, on the channel of the keyboard.
        let events: Vec<[u32; 4]> = (0..4100).map(|tick| [tick, 0x90, 60, 100]).collect();
        let song = serde_json::json!({ "bars": 64, "bpm": 120, "events": events });
        let song: isobront_engine::Song = serde_json::from_value(song).unwrap();
        library(dir).save("Big", &song, true).unwrap();
        let atari = "The Atari opens songs of up to 4096 events. This one has 4100.";
        assert_eq!(song.too_big_for_atari().as_deref(), Some(atari));
        let mut room = Room::connected(dir);
        room.click(SONG);
        room.click("Big");
        room.until("the song", |room| room.bench.state().session.name.as_deref() == Some("Big"));
        room.draw(40);
        room.click("Save");
        room.until("what the Atari cannot open", |room| room.shows(&format!("Saved Big. {atari}")));
        // Also when the note of the kit was not written.
        drop_on(&mut room, &odd);
        room.until("the dropped folder", |room| room.shows("Loaded kit No?text."));
        room.click("Save");
        room.until("both reasons", |room| {
            room.shows("Saved Big. The kit of \"Big\" is not noted: ")
                && room.shows(&format!("is not one line of text. {atari}"))
        });
    });
}

#[test]
fn save_waits_while_the_song_plays() {
    alone("save_waits_while_the_song_plays", file_and_null, |dir| {
        saved(dir, "Other", 5, None);
        let mut room = Room::connected(dir);
        two_bars(&mut room);
        room.pads();
        type_name(&mut room, "Other");
        assert!(room.enabled("Save"));
        room.click("Save");
        room.until("the question", |room| room.shows("Replace \"Other\"?"));
        assert!(room.enabled("Replace"));
        // What plays is not saved over another song, and not at all.
        room.play();
        room.until("the song", |room| room.local().heard.is_some());
        room.draw(30);
        assert!(!room.enabled("Replace") && !room.enabled("Save"));
        assert!(room.shows("Stop the song first."));
        room.play();
        room.until("the rest", |room| room.local() == OPEN);
        room.draw(30);
        assert!(room.enabled("Replace") && room.enabled("Save"));
        room.click("Cancel");
        room.draw(30);
        assert_eq!(library(dir).load("Other").unwrap().0.song.bars(), 5);
    });
}

#[test]
fn save_in_arrange_notes_the_kit_of_a_tracker_that_is_in_use_and_keeps_the_note_otherwise() {
    alone(
        "save_in_arrange_notes_the_kit_of_a_tracker_that_is_in_use_and_keeps_the_note_otherwise",
        file_and_null,
        |dir| {
            let (bright, soft) = (dir.join("kits/Bright"), dir.join("kits/Soft"));
            kit_at(&bright, 100);
            kit_at(&soft, 37);
            let note = |name: &str| library(dir).kit(name);
            let ask = |room: &mut Room, name: &str| {
                room.w.get_by_label("Song").focus();
                room.w.run_steps(3);
                room.w.key_press_modifiers(egui::Modifiers::COMMAND, Key::A);
                room.w.run_steps(2);
                room.w.get_by_label("Song").type_text(name);
                room.w.run_steps(3);
                room.click("Save");
            };
            let done = |room: &mut Room, name: &str| {
                room.until("the song", |room| {
                    let session = room.bench.state().session.clone();
                    session.name.as_deref() == Some(name) && !session.unsaved
                });
                room.draw(40);
            };
            let save_as = |room: &mut Room, name: &str| {
                ask(room, name);
                done(room, name);
            };
            let replace = |room: &mut Room, name: &str| {
                ask(room, name);
                room.until("the question", |room| room.shows(&format!("Replace \"{name}\"?")));
                room.click("Replace");
                done(room, name);
            };
            // The Tracker is in use with a kit, and the song is saved on page 6.
            let mut room = Room::connected(dir);
            room.click(KIT);
            room.click("Bright");
            room.bench.kick(0, 0);
            press(&mut room.w, Key::Num6);
            save_as(&mut room, "Night");
            assert_eq!(note("Night"), Ok(Some(KitNote::Folder(bright.clone()))));
            assert!(!room.shows(NOT_KEPT));
            // With a sound of its own on a lane, that page says what is not kept.
            press(&mut room.w, Key::Num8);
            room.click("Factory");
            drop_on(&mut room, &soft.join("01.wav"));
            room.until("the dropped file", |room| room.shows("Loaded 01.wav on Kick."));
            room.bench.kick(0, 4);
            press(&mut room.w, Key::Num6);
            save_as(&mut room, "Night");
            assert!(room.shows(&format!("The song Night notes the Factory kit. {NOT_KEPT}")));
            assert_eq!(note("Night"), Ok(Some(KitNote::BuiltIn)));
            // A kit that cannot be noted: that page says so too, and the note
            // of the save before, which names another kit, went.
            let odd = dir.join(OsStr::from_bytes(b"elsewhere/No\xfftext"));
            kit_at(&odd, 90);
            press(&mut room.w, Key::Num8);
            drop_on(&mut room, &odd);
            room.until("the dropped folder", |room| room.shows("Loaded kit No?text."));
            room.bench.kick(0, 12);
            press(&mut room.w, Key::Num6);
            save_as(&mut room, "Night");
            assert!(room.shows("The kit of \"Night\" is not noted: "), "the page does not say it");
            assert_eq!(note("Night"), Ok(None));
            drop(room);

            // A window that did not use the Tracker has no kit to note. The
            // settings keep another kit: it is not the song's.
            library(dir).note_kit("Night", Some(&KitNote::Folder(bright.clone()))).unwrap();
            saved(dir, "Plain", 3, None);
            saved(dir, "Taken", 3, Some(KitNote::BuiltIn));
            kept_kit(dir, &soft);
            let mut room = Room::started(dir, false, false);
            press(&mut room.w, Key::Num6);
            opened_from_outside(&mut room, dir, "Night");
            room.bench.kick(0, 8);
            save_as(&mut room, "Night");
            assert_eq!(note("Night"), Ok(Some(KitNote::Folder(bright.clone()))), "left as it is");
            // Under another name the song keeps its kit.
            save_as(&mut room, "Copy");
            assert_eq!(note("Copy"), Ok(Some(KitNote::Folder(bright.clone()))));
            // A song without a note leaves none of the song that it replaces.
            opened_from_outside(&mut room, dir, "Plain");
            replace(&mut room, "Taken");
            assert_eq!(note("Taken"), Ok(None));
            // A note that cannot be read is not carried, and the page says so.
            // The file that the song replaces loses its own note: that names
            // a kit which this song does not have.
            saved(dir, "Odd", 3, None);
            fs::write(dir.join("songs/Odd.kit"), "what is this\n").unwrap();
            saved(dir, "Other", 3, Some(KitNote::BuiltIn));
            opened_from_outside(&mut room, dir, "Odd");
            replace(&mut room, "Other");
            assert!(room.shows("The kit of \"Other\" is not noted: "), "the page does not say why");
            assert!(room.shows("Odd.kit: This file does not say which kit the song has."));
            assert_eq!(note("Other"), Ok(None));
            // The song that is open when the Tracker comes into use has its kit.
            opened_from_outside(&mut room, dir, "Copy");
            press(&mut room.w, Key::Num8);
            assert_eq!(room.value(KIT), "Bright");
        },
    );
}

/// The list of the songs on the Tracker page.
const SONG: &str = "Song";
const JUNGLE_LINE: &str = "Jungle 172 (built-in)";
const TRIP_HOP_LINE: &str = "Trip hop 84 (built-in)";

#[test]
fn a_saved_song_is_opened_from_the_list_with_its_kit() {
    alone("a_saved_song_is_opened_from_the_list_with_its_kit", file_and_null, |dir| {
        let bright = dir.join("kits/Bright");
        kit_at(&bright, 100);
        saved(dir, "Night", 2, Some(KitNote::Folder(bright.clone())));
        saved(dir, "Plain", 3, None);
        for offline in [false, true] {
            let mut room = if offline { Room::offline(dir) } else { Room::connected(dir) };
            assert_eq!(room.value(SONG), "Untitled", "offline {offline}");
            room.click(SONG);
            // The saved songs by name, then the two that are built in.
            let lines = ["Night", "Plain", JUNGLE_LINE, TRIP_HOP_LINE];
            let places: Vec<_> = lines
                .iter()
                .map(|line| room.w.get_by_role_and_label(Role::Button, line).rect().center().y)
                .collect();
            assert!(places.is_sorted(), "{places:?}");
            room.click("Night");
            room.until("the song", |room| room.bench.state().session.name.as_deref() == Some("Night"));
            room.draw(40);
            let session = room.bench.state().session.clone();
            assert_eq!((session.song.bars(), session.unsaved, session.moves), (2, false, true));
            assert_eq!(
                (room.value(SONG), room.value(NAME), room.value(KIT)),
                ("Night".to_owned(), "Night".to_owned(), "Bright".to_owned())
            );
            assert!(room.shows("Opened Night."));
            assert!(room.w.query_by_label("Opened Night.").is_some(), "and no more than that");
            assert!(room.w.query_by_label("Plain").is_none(), "the list is closed");
            // A built-in song opens as its button opens it: without a name,
            // and with the kit that plays.
            room.click(SONG);
            room.click(TRIP_HOP_LINE);
            room.until("the built-in song", |room| room.bench.state().session.song.to_midi() == TRIP_HOP);
            room.draw(40);
            // It moves no mixer, as a MIDI file that is dropped on the page.
            let session = room.bench.state().session.clone();
            assert_eq!((session.name.as_deref(), session.moves), (None, false));
            assert!(room.w.query_by_label("Save keeps this song under a name.").is_some());
            assert_eq!((room.value(SONG), room.value(KIT)), ("Untitled".to_owned(), "Bright".to_owned()));
            room.click(SONG);
            room.click(JUNGLE_LINE);
            room.until("the other one", |room| room.bench.state().session.song.to_midi() == JUNGLE);
            // A song without a note leaves the kit as it is.
            room.click(SONG);
            room.click("Plain");
            room.until("the song", |room| room.bench.state().session.name.as_deref() == Some("Plain"));
            room.draw(40);
            let session = room.bench.state().session.clone();
            assert_eq!((session.song.bars(), session.moves), (3, true));
            assert_eq!((room.value(SONG), room.value(KIT)), ("Plain".to_owned(), "Bright".to_owned()));
            // The list marks the song that is open.
            room.click(SONG);
            assert!(room.lit("Plain") && !room.lit("Night"), "offline {offline}");
        }
    });
}

/// What Save says of a song whose kit does not play.
const KEEPS_NOTE: &str = "keeps the note of its kit, which was not loaded.";

#[test]
fn a_song_whose_kit_was_not_loaded_keeps_its_note_until_a_kit_is_chosen() {
    alone("a_song_whose_kit_was_not_loaded_keeps_its_note_until_a_kit_is_chosen", file_and_null, |dir| {
        let (gone, soft) = (dir.join("kits/Gone"), dir.join("kits/Soft"));
        kit_at(&soft, 37);
        let odd = dir.join("songs/Odd.kit");
        let note = |name: &str| library(dir).kit(name);
        let its_own = || Ok(Some(KitNote::Folder(gone.clone())));
        let open = |room: &mut Room, name: &str| {
            room.click(SONG);
            room.click(name);
            room.until("the song", |room| room.bench.state().session.name.as_deref() == Some(name));
            room.draw(40);
        };
        let save = |room: &mut Room, told: &str| {
            room.click("Save");
            room.until(told, |room| room.shows(told));
        };
        let saved_in_arrange = |room: &mut Room, name: &str| {
            press(&mut room.w, Key::Num6);
            room.w.get_by_label("Song").focus();
            room.w.run_steps(3);
            room.w.key_press_modifiers(egui::Modifiers::COMMAND, Key::A);
            room.w.run_steps(2);
            room.w.get_by_label("Song").type_text(name);
            room.w.run_steps(3);
            room.click("Save");
            room.until("the song", |room| {
                let session = room.bench.state().session.clone();
                session.name.as_deref() == Some(name) && !session.unsaved
            });
            room.draw(40);
        };
        for offline in [false, true] {
            _ = fs::remove_dir_all(dir.join("songs"));
            saved(dir, "Away", 2, Some(KitNote::Folder(gone.clone())));
            saved(dir, "Plain", 3, None);
            saved(dir, "Old", 3, None);
            saved(dir, "Odd", 2, None);
            fs::write(&odd, "what is this\n").unwrap();
            let mut room = if offline { Room::offline(dir) } else { Room::connected(dir) };
            open(&mut room, "Away");
            assert!(room.shows("of the song Away was not loaded, so the built-in sounds play."));
            assert_eq!(room.value(KIT), FACTORY_KIT);
            // The song is edited and saved. The built-in sounds are not its
            // kit: the note stays, and the page says so.
            room.bench.kick(0, 0);
            room.step();
            save(&mut room, &format!("Saved Away. The song {KEEPS_NOTE}"));
            assert_eq!(note("Away"), its_own(), "offline {offline}");
            // Under another name the song has that note too.
            type_name(&mut room, "Copy");
            save(&mut room, &format!("Saved Copy. The song {KEEPS_NOTE}"));
            assert_eq!(note("Copy"), its_own(), "offline {offline}");
            // Save in ARRANGE is the same Save.
            saved_in_arrange(&mut room, "Later");
            assert!(room.shows(&format!("The song Later {KEEPS_NOTE}")), "offline {offline}");
            assert_eq!(note("Later"), its_own(), "offline {offline}");
            // A sound of its own on a lane is not kept, as with every kit.
            press(&mut room.w, Key::Num8);
            drop_on(&mut room, &soft.join("01.wav"));
            room.until("the dropped file", |room| room.shows("Loaded 01.wav on Kick."));
            save(&mut room, &format!("Saved Later. The song {KEEPS_NOTE} {NOT_KEPT}"));
            assert_eq!(note("Later"), its_own(), "offline {offline}");
            // A note that cannot be read stays as it is. It cannot go to
            // another name, and the page says so.
            open(&mut room, "Odd");
            save(&mut room, &format!("Saved Odd. The song {KEEPS_NOTE}"));
            assert!(!room.shows(NOT_KEPT));
            assert_eq!(fs::read_to_string(&odd).unwrap(), "what is this\n");
            type_name(&mut room, "Bare");
            save(&mut room, "Saved Bare. The kit of \"Bare\" is not noted: ");
            assert_eq!(note("Bare"), Ok(None));
            // The song that comes next has no note. What plays is its kit
            // when it is saved: the note of the song before is not meant.
            open(&mut room, "Away");
            open(&mut room, "Plain");
            room.bench.kick(0, 8);
            room.step();
            room.click("Save");
            room.until("the note", |_| note("Plain") == Ok(Some(KitNote::BuiltIn)));
            assert!(!room.shows(KEEPS_NOTE));
            // In ARRANGE too.
            open(&mut room, "Away");
            open(&mut room, "Old");
            saved_in_arrange(&mut room, "Third");
            assert_eq!(note("Third"), Ok(Some(KitNote::BuiltIn)), "offline {offline}");
            assert!(!room.shows(KEEPS_NOTE));
            press(&mut room.w, Key::Num8);
            // The kit that the user chooses is the kit of the song from then on.
            open(&mut room, "Away");
            assert_eq!(note("Away"), its_own(), "offline {offline}");
            room.click("Factory");
            room.until("the kit", |room| !room.shows("was not loaded"));
            room.click("Save");
            room.until("the note", |_| note("Away") == Ok(Some(KitNote::BuiltIn)));
            assert!(!room.shows(KEEPS_NOTE));
        }

        // In a window that did not use the Tracker yet, the note that waits
        // is of a song before. It does not hold the Save of the song that
        // is open then.
        _ = fs::remove_dir_all(dir.join("songs"));
        saved(dir, "Away", 2, Some(KitNote::Folder(gone.clone())));
        saved(dir, "Plain", 3, None);
        let mut room = Room::started(dir, false, false);
        opened_from_outside(&mut room, dir, "Away");
        opened_from_outside(&mut room, dir, "Plain");
        press(&mut room.w, Key::Num8);
        room.until("the notice", |room| room.shows("of the song Away was not loaded"));
        assert_eq!(room.value(NAME), "Plain");
        room.click("Save");
        room.until("the note", |_| note("Plain") == Ok(Some(KitNote::BuiltIn)));
        assert!(!room.shows(KEEPS_NOTE));
        assert_eq!(note("Away"), its_own());
    });
}

/// A MIDI file of another program: 480 ticks in a beat, and a note that
/// ends between two of the steps that a song has here.
fn foreign_midi() -> Vec<u8> {
    let track: &[u8] = &[0, 0x90, 60, 100, 30, 0x80, 60, 0, 0, 0xFF, 0x2F, 0];
    let mut file = b"MThd\0\0\0\x06\0\0\0\x01\x01\xE0MTrk".to_vec();
    file.extend((track.len() as u32).to_be_bytes());
    file.extend(track);
    file
}

#[test]
fn a_song_of_the_list_says_what_was_changed_when_it_was_read() {
    alone("a_song_of_the_list_says_what_was_changed_when_it_was_read", file_and_null, |dir| {
        fs::create_dir_all(dir.join("songs")).unwrap();
        fs::write(dir.join("songs/Moved.mid"), foreign_midi()).unwrap();
        let changes = library(dir).load("Moved").unwrap().0.changes.join(" ");
        assert!(changes.contains("moved to the nearest of 24 steps in a beat."), "{changes}");
        let mut room = Room::offline(dir);
        room.click(SONG);
        room.click("Moved");
        room.until("the message", |room| room.shows(&format!("Opened Moved. {changes}")));
        assert_eq!(room.bench.state().session.name.as_deref(), Some("Moved"));
        // The same file, dropped on the page, is a song without a name, and
        // the page says the same of it.
        drop_on(&mut room, &dir.join("songs/Moved.mid"));
        room.until("the dropped file", |room| room.shows(&format!("MIDI import. {changes}")));
        let session = room.bench.state().session.clone();
        assert_eq!((session.name, session.moves), (None, false));
    });
}

#[test]
fn the_song_list_asks_before_unsaved_edits_are_lost() {
    alone("the_song_list_asks_before_unsaved_edits_are_lost", file_and_null, |dir| {
        saved(dir, "Night", 2, None);
        let mut room = Room::connected(dir);
        let own = room.bench.state().session.song.bars();
        assert!(!room.shows("Not saved."));
        room.bench.kick(0, 0);
        room.draw(40);
        assert!(room.shows("Not saved."));
        let question = "Discard the unsaved edits?";
        for line in ["Night", JUNGLE_LINE] {
            room.click(SONG);
            room.click(line);
            room.until("the question", |room| room.shows(question));
            assert!(room.shows("Cancel and save to keep this song."), "{line}");
            room.click("Cancel");
            room.draw(40);
            let session = room.bench.state().session.clone();
            assert_eq!((session.name, session.song.bars(), session.unsaved), (None, own, true), "{line}");
            assert!(!room.shows(question));
        }
        room.click(SONG);
        room.click("Night");
        room.until("the question", |room| room.shows(question));
        room.click("Discard and load");
        room.until("the song", |room| room.bench.state().session.name.as_deref() == Some("Night"));
        let session = room.bench.state().session.clone();
        assert_eq!((session.song.bars(), session.unsaved), (2, false));
        room.draw(40);
        assert!(!room.shows(question) && !room.shows("Not saved."));
    });
}

#[test]
fn the_song_list_is_read_when_it_opens_and_waits_while_the_song_plays() {
    alone("the_song_list_is_read_when_it_opens_and_waits_while_the_song_plays", file_and_null, |dir| {
        let mut room = Room::connected(dir);
        // No song is saved: the two built-in ones are all there is.
        room.click(SONG);
        assert!(room.w.query_by_label(JUNGLE_LINE).is_some() && room.w.query_by_label("Later").is_none());
        press(&mut room.w, Key::Escape);
        assert!(room.w.query_by_label(JUNGLE_LINE).is_none(), "the list is closed");
        // A song that was saved since, by another program too.
        saved(dir, "Later", 2, None);
        room.click(SONG);
        assert!(room.w.query_by_label("Later").is_some());
        // The list stays as it was read while it is open. A song that went
        // since says so, and the open song stays.
        fs::remove_file(dir.join("songs/Later.mid")).unwrap();
        room.draw(100);
        room.click("Later");
        room.until("the answer", |room| room.shows("Later.mid"));
        assert_eq!(room.bench.state().session.name, None);
        room.click(SONG);
        assert!(room.w.query_by_label("Later").is_none(), "read again");
        press(&mut room.w, Key::Escape);

        // What plays is not replaced by a song of the list. A list that is
        // open then closes, and does not open again by itself.
        saved(dir, "Later", 2, None);
        two_bars(&mut room);
        room.pads();
        assert!(room.enabled(SONG));
        room.click(SONG);
        assert!(room.w.query_by_label("Later").is_some());
        room.play();
        room.until("the song", |room| room.local().heard.is_some());
        room.draw(30);
        assert!(!room.enabled(SONG));
        assert!(room.w.query_by_label("Later").is_none(), "the list is open while the song plays");
        room.play();
        room.until("the rest", |room| room.local() == OPEN);
        room.draw(30);
        assert!(room.enabled(SONG));
        assert!(room.w.query_by_label("Later").is_none(), "the list opened by itself");
        assert_eq!(room.value(SONG), "Untitled");

        // While the song of ARRANGE plays on the recorder's side, the list
        // waits too and the output does not. So only the page's own list is
        // closed.
        room.click(SONG);
        assert!(room.w.query_by_label("Later").is_some());
        room.bench.seen(|s| {
            online(s);
            s.session.playback = Playback::Playing;
        });
        room.draw(100);
        assert!(!room.enabled(SONG) && !room.enabled("Save") && room.enabled("Sample rate"));
        assert!(room.w.query_by_label("Later").is_none(), "the list of the songs is open");
        room.click("Sample rate");
        room.draw(200);
        assert!(room.w.query_by_label("48000 Hz").is_some(), "the list of the rates was closed");
    });
}

#[test]
fn a_song_or_a_folder_of_songs_that_cannot_be_read_says_so() {
    alone("a_song_or_a_folder_of_songs_that_cannot_be_read_says_so", file_and_null, |dir| {
        saved(dir, "Night", 2, None);
        fs::write(dir.join("songs/Bad.mid"), "no song").unwrap();
        let mut room = Room::connected(dir);
        let own = room.bench.state().session.song.bars();
        room.click(SONG);
        room.click("Bad");
        room.until("the answer", |room| room.shows("Bad.mid"));
        let session = room.bench.state().session.clone();
        assert_eq!((session.name, session.song.bars()), (None, own));
        // The folder cannot be read: the list says why where the songs would
        // be. The built-in songs are still in it, and the page works.
        fs::remove_dir_all(dir.join("songs")).unwrap();
        fs::write(dir.join("songs"), "no folder").unwrap();
        let folder = format!("{}: ", dir.join("songs").display());
        room.click(SONG);
        assert!(room.shows(&folder), "the reason");
        assert!(room.w.query_by_label("Night").is_none());
        room.click(JUNGLE_LINE);
        room.until("the built-in song", |room| room.bench.state().session.song.bars() == 96);
        // Save says why too, and the song is not taken for saved.
        room.bench.kick(0, 0);
        room.step();
        assert!(!room.shows(&folder), "the list is closed");
        type_name(&mut room, "Night");
        room.click("Save");
        room.until("the answer", |room| room.shows(&folder));
        let session = room.bench.state().session.clone();
        assert_eq!((session.name, session.unsaved), (None, true));
    });
}

/// What stands on the Tracker page and in ARRANGE while something of the
/// song is not in its file.
const NOT_SAVED: &str = "Not saved.";
/// The question of the Tracker page when only the choice of the kit would be lost.
const DISCARD_KIT: &str = "Discard the choice of the kit?";
/// And what ARRANGE says then.
const KIT_LOST: &str = "The song is not saved with the kit that you chose for it.";
/// Something that the user does, with the folder of the test.
type Act = fn(&mut Room, &Path);

/// The user chooses this kit in the list.
fn choose_kit(room: &mut Room, kit: &str) {
    room.click(KIT);
    room.click(kit);
    room.until("the kit", |room| room.value(KIT) == kit);
    room.draw(40);
}

/// This line of the list of the songs, on the Tracker page.
fn from_list(room: &mut Room, line: &str) {
    room.click(SONG);
    room.click(line);
}

/// Whether the mark is on the Tracker page, and whether it is in ARRANGE.
/// The Tracker page is open before and after.
fn marks(room: &mut Room) -> [bool; 2] {
    let here = room.shows(NOT_SAVED);
    press(&mut room.w, Key::Num6);
    let arrange = room.shows(NOT_SAVED);
    press(&mut room.w, Key::Num8);
    [here, arrange]
}

/// The open song: its name, its length and its tempo.
fn open_song(room: &Room) -> (Option<String>, u16, u16) {
    let session = room.bench.state().session.clone();
    (session.name, session.song.bars(), session.song.bpm())
}

/// The page asks whether this kit is to be lost.
fn asks_about_kit(room: &mut Room, kit: &str) {
    room.until("the question", |room| room.w.query_by_label(DISCARD_KIT).is_some());
    let text = format!("This song is not saved with {kit}. Cancel and save to keep it.");
    assert!(room.w.query_by_label(&text).is_some(), "{text}");
    assert!(!room.shows("Discard the unsaved edits?") && !room.shows("to keep this song."));
}

/// Only the window knows of the choice: the song itself has no edits.
#[test]
fn a_kit_that_is_chosen_is_not_saved_until_the_first_one_plays_again() {
    alone("a_kit_that_is_chosen_is_not_saved_until_the_first_one_plays_again", file_and_null, |dir| {
        let (soft, away) = (dir.join("kits/Soft"), dir.join("elsewhere/Loud Room"));
        kit_at(&dir.join("kits/Bright"), 100);
        kit_at(&soft, 37);
        kit_at(&away, 70);
        // The list, a folder that is dropped, and both ways to the built-in kit.
        let ways: [(&str, Act); 4] = [
            ("Bright", |room, _| choose_kit(room, "Bright")),
            ("Loud Room", drop_on),
            (FACTORY_KIT, |room, _| room.click("Factory")),
            (FACTORY_KIT, |room, _| choose_kit(room, FACTORY_KIT)),
        ];
        for offline in [false, true] {
            // The kit of the last time is no choice of this time.
            kept_kit(dir, &soft);
            let mut room = Room::started(dir, offline, false);
            press(&mut room.w, Key::Num8);
            assert_eq!(room.value(KIT), "Soft", "offline {offline}");
            assert_eq!(marks(&mut room), [false, false], "offline {offline}");
            for (kit, choose) in ways {
                choose(&mut room, &away);
                room.until("the kit", |room| room.value(KIT) == kit);
                assert_eq!(marks(&mut room), [true, true], "{kit}, offline {offline}");
                assert!(!room.bench.state().session.unsaved);
                choose_kit(&mut room, "Soft");
                assert_eq!(marks(&mut room), [false, false], "after {kit}, offline {offline}");
            }
            // No save can keep a single sound on a lane.
            drop_on(&mut room, &away.join("01.wav"));
            room.until("the dropped file", |room| room.value(KIT) == "Soft (changed)");
            assert_eq!(marks(&mut room), [false, false], "a single sound, offline {offline}");
        }
    });
}

#[test]
fn save_on_both_pages_keeps_the_kit_that_was_chosen() {
    alone("save_on_both_pages_keeps_the_kit_that_was_chosen", file_and_null, |dir| {
        let (bright, soft) = (dir.join("kits/Bright"), dir.join("kits/Soft"));
        kit_at(&bright, 100);
        kit_at(&soft, 37);
        let noted = |folder: &Path| library(dir).kit("Night") == Ok(Some(KitNote::Folder(folder.into())));
        for offline in [false, true] {
            _ = fs::remove_dir_all(dir.join("songs"));
            let mut room = if offline { Room::offline(dir) } else { Room::connected(dir) };
            choose_kit(&mut room, "Bright");
            assert_eq!(marks(&mut room), [true, true], "offline {offline}");
            type_name(&mut room, "Night");
            room.click("Save");
            room.until("the note", |_| noted(&bright));
            room.draw(40);
            assert_eq!(marks(&mut room), [false, false], "offline {offline}");
            // Save in ARRANGE is the same Save.
            choose_kit(&mut room, "Soft");
            assert_eq!(marks(&mut room), [true, true], "offline {offline}");
            press(&mut room.w, Key::Num6);
            room.click("Save");
            room.until("the note", |_| noted(&soft));
            room.draw(40);
            assert!(!room.shows(NOT_SAVED), "offline {offline}");
            press(&mut room.w, Key::Num8);
            assert_eq!(marks(&mut room), [false, false], "offline {offline}");
            // The song has the kit of its last save, and not the one before.
            choose_kit(&mut room, "Bright");
            assert_eq!(marks(&mut room), [true, true], "offline {offline}");
            choose_kit(&mut room, "Soft");
            assert_eq!(marks(&mut room), [false, false], "offline {offline}");
        }
    });
}

/// "Cancel and save to keep it" has to be true: a save that did not note the
/// kit leaves the mark, and the page asks.
#[test]
fn a_kit_that_a_save_did_not_note_is_still_not_saved() {
    alone("a_kit_that_a_save_did_not_note_is_still_not_saved", file_and_null, |dir| {
        let bright = dir.join("kits/Bright");
        kit_at(&bright, 100);
        saved(dir, "Night", 2, None);
        let mut room = Room::connected(dir);
        from_list(&mut room, "Night");
        room.until("the song", |room| open_song(room).0.as_deref() == Some("Night"));
        choose_kit(&mut room, "Bright");
        // Something is in the place of the note.
        let note = dir.join("songs/Night.kit");
        fs::create_dir(&note).unwrap();
        let not_noted = "The kit of \"Night\" is not noted: ";
        room.click("Save");
        room.until("the reason", |room| room.shows(not_noted));
        room.draw(40);
        assert_eq!(marks(&mut room), [true, true]);
        press(&mut room.w, Key::Num6);
        room.click("Save");
        room.until("the reason", |room| room.shows(not_noted));
        room.draw(40);
        assert!(room.shows(NOT_SAVED));
        press(&mut room.w, Key::Num8);
        room.click("Jungle 172");
        asks_about_kit(&mut room, "the kit Bright");
        room.click("Cancel");
        room.draw(40);
        // The way is free again.
        fs::remove_dir(&note).unwrap();
        room.click("Save");
        room.until("the note", |_| library(dir).kit("Night") == Ok(Some(KitNote::Folder(bright.clone()))));
        room.draw(40);
        assert_eq!(marks(&mut room), [false, false]);
    });
}

/// A song that another program opens is not asked about. The kit that plays
/// when it has come is its own, and nobody chose it for this song.
#[test]
fn a_song_that_comes_has_the_kit_that_plays_then() {
    alone("a_song_that_comes_has_the_kit_that_plays_then", file_and_null, |dir| {
        let bright = dir.join("kits/Bright");
        kit_at(&bright, 100);
        kit_at(&dir.join("kits/Soft"), 37);
        saved(dir, "Night", 2, Some(KitNote::Folder(bright)));
        saved(dir, "Plain", 3, None);
        saved(dir, "Away", 2, Some(KitNote::Folder(dir.join("kits/Gone"))));
        for offline in [false, true] {
            let mut room = if offline { Room::offline(dir) } else { Room::connected(dir) };
            // The song, the kit that was chosen before it came, the one that
            // plays then, and another one.
            for (song, before, plays, other) in [
                (Some("Night"), "Soft", "Bright", "Soft"),
                // Without a note the kit goes on.
                (Some("Plain"), "Soft", "Soft", "Bright"),
                (None, "Bright", "Bright", "Soft"),
                // The built-in sounds play in place of a kit that is gone.
                (Some("Away"), "Soft", FACTORY_KIT, "Soft"),
            ] {
                let what = format!("{song:?}, offline {offline}");
                choose_kit(&mut room, before);
                assert_eq!(marks(&mut room), [true, true], "before {what}");
                match song {
                    Some(name) => opened_from_outside(&mut room, dir, name),
                    None => room.bench.change(SongCommand::New { confirmed: true }),
                }
                room.draw(40);
                assert!(!room.shows("Discard"), "{what}");
                assert_eq!((open_song(&room).0.as_deref(), room.value(KIT).as_str()), (song, plays));
                assert_eq!(marks(&mut room), [false, false], "{what}");
                choose_kit(&mut room, other);
                assert_eq!(marks(&mut room), [true, true], "another kit for {what}");
                choose_kit(&mut room, plays);
                // The kit of "Away" is gone, so none that can be chosen is its own.
                let gone = song == Some("Away");
                assert_eq!(marks(&mut room), [gone, gone], "the kit of {what} again");
            }
        }
    });
}

/// Its note names a kit that does not play, or cannot be read. The built-in
/// sounds that play then are nobody's choice, until the user chooses them.
#[test]
fn a_kit_that_is_chosen_in_place_of_a_missing_one_is_not_saved() {
    alone("a_kit_that_is_chosen_in_place_of_a_missing_one_is_not_saved", file_and_null, |dir| {
        let gone = dir.join("kits/Gone");
        kit_at(&dir.join("kits/Soft"), 100);
        saved(dir, "Away", 2, Some(KitNote::Folder(gone.clone())));
        saved(dir, "Odd", 3, None);
        fs::write(dir.join("songs/Odd.kit"), "what is this\n").unwrap();
        for offline in [false, true] {
            let mut room = if offline { Room::offline(dir) } else { Room::connected(dir) };
            for (song, bars) in [("Away", 2), ("Odd", 3)] {
                let what = format!("{song}, offline {offline}");
                from_list(&mut room, song);
                room.until("the song", |room| open_song(room).1 == bars);
                room.draw(40);
                assert_eq!(marks(&mut room), [false, false], "{what}");
                choose_kit(&mut room, FACTORY_KIT);
                assert_eq!(marks(&mut room), [true, true], "{what}");
                room.click("Jungle 172");
                asks_about_kit(&mut room, "the Factory kit");
                room.click("Discard and load");
                room.until("the song", |room| open_song(room).1 == 96);
                room.draw(40);
                assert_eq!(marks(&mut room), [false, false], "after {what}");
                // The next song has a kit of its own again: the one that plays.
                choose_kit(&mut room, "Soft");
                choose_kit(&mut room, FACTORY_KIT);
                assert_eq!(marks(&mut room), [false, false], "back after {what}");
            }
        }
        // The kit is there again, and it is the one of the note.
        let mut room = Room::connected(dir);
        from_list(&mut room, "Away");
        room.until("the song", |room| open_song(room).1 == 2);
        kit_at(&gone, 37);
        choose_kit(&mut room, "Gone");
        assert_eq!(marks(&mut room), [false, false]);
    });
}

/// The note of a song with a name still says the other kit, so the choice is
/// lost with every song that comes next.
#[test]
fn every_way_to_another_song_asks_before_the_choice_of_a_kit_is_lost() {
    alone("every_way_to_another_song_asks_before_the_choice_of_a_kit_is_lost", file_and_null, |dir| {
        let (bright, soft) = (dir.join("kits/Bright"), dir.join("kits/Soft"));
        kit_at(&bright, 100);
        kit_at(&soft, 37);
        saved(dir, "Night", 2, Some(KitNote::Folder(bright)));
        saved(dir, "Same", 4, Some(KitNote::Folder(soft.clone())));
        saved(dir, "Plain", 3, None);
        let (jungle, trip_hop) = ((None, 96, 172), (None, 96, 84));
        let ways: [(Act, _); 9] = [
            // Also one that brings the kit that plays.
            (|room, _| from_list(room, "Same"), (Some("Same"), 4, 120)),
            (|room, _| from_list(room, "Plain"), (Some("Plain"), 3, 120)),
            (|room, _| from_list(room, JUNGLE_LINE), jungle),
            (|room, _| from_list(room, TRIP_HOP_LINE), trip_hop),
            (|room, _| room.click("Jungle 172"), jungle),
            (|room, _| room.click("Trip hop 84"), trip_hop),
            (|room, _| press(&mut room.w, Key::J), jungle),
            (|room, _| press(&mut room.w, Key::H), trip_hop),
            (|room, dir| drop_on(room, &dir.join("songs/Plain.mid")), (None, 3, 120)),
        ];
        let mut room = Room::connected(dir);
        for (n, (way, (name, bars, bpm))) in ways.into_iter().enumerate() {
            opened_from_outside(&mut room, dir, "Night");
            room.draw(40);
            let (kit, named) =
                if n % 2 == 0 { ("Soft", "the kit Soft") } else { (FACTORY_KIT, "the Factory kit") };
            choose_kit(&mut room, kit);
            let night = open_song(&room);
            way(&mut room, dir);
            asks_about_kit(&mut room, named);
            room.click("Cancel");
            room.draw(40);
            assert!(!room.shows("Discard"), "way {n}");
            assert_eq!((open_song(&room), room.value(KIT).as_str()), (night, kit), "way {n}");
            assert_eq!(marks(&mut room), [true, true], "way {n}");
            way(&mut room, dir);
            asks_about_kit(&mut room, named);
            room.click("Discard and load");
            room.until("the song", |room| open_song(room) == (name.map(str::to_owned), bars, bpm));
            room.draw(40);
            assert!(!room.shows("Discard"), "way {n}");
            assert_eq!(marks(&mut room), [false, false], "way {n}");
        }
        // Cancel and save, as the question says: then nothing would be lost.
        opened_from_outside(&mut room, dir, "Night");
        choose_kit(&mut room, "Soft");
        press(&mut room.w, Key::J);
        asks_about_kit(&mut room, "the kit Soft");
        room.click("Cancel");
        room.click("Save");
        room.until("the note", |_| library(dir).kit("Night") == Ok(Some(KitNote::Folder(soft.clone()))));
        room.draw(40);
        press(&mut room.w, Key::J);
        room.until("the song", |room| open_song(room) == (None, 96, 172));
    });
}

/// A song without a name has no note that says another kit. A song that brings
/// no kit leaves the one that plays, so a kit is tried with one song after the
/// other, with one click each.
#[test]
fn a_song_without_a_name_asks_only_when_another_kit_comes() {
    alone("a_song_without_a_name_asks_only_when_another_kit_comes", file_and_null, |dir| {
        let soft = dir.join("kits/Soft");
        kit_at(&dir.join("kits/Bright"), 100);
        kit_at(&soft, 37);
        saved(dir, "Plain", 3, None);
        saved(dir, "Same", 4, Some(KitNote::Folder(soft)));
        saved(dir, "Stock", 5, Some(KitNote::BuiltIn));
        saved(dir, "Away", 6, Some(KitNote::Folder(dir.join("kits/Gone"))));
        saved(dir, "Odd", 7, None);
        fs::write(dir.join("songs/Odd.kit"), "what is this\n").unwrap();
        for offline in [false, true] {
            let mut room = if offline { Room::offline(dir) } else { Room::connected(dir) };
            // The kit is chosen for the song that is open, and goes on with the
            // next one. No song is saved with it, so the mark goes on too.
            let goes_on = |room: &mut Room, kit: &str, way: &str, bars: u16, mark: bool| {
                choose_kit(room, kit);
                assert_eq!(marks(room), [true, true], "before {way}, offline {offline}");
                if room.w.query_by_label(way).is_some() {
                    room.click(way)
                } else {
                    from_list(room, way)
                }
                room.until("the song", |room| open_song(room).1 == bars);
                room.draw(40);
                assert_eq!(room.value(KIT), kit, "{way}, offline {offline}");
                assert_eq!(marks(room), [mark, mark], "{way}, offline {offline}");
            };
            goes_on(&mut room, "Bright", "Jungle 172", 96, true);
            goes_on(&mut room, "Soft", "Trip hop 84", 96, true);
            assert_eq!(open_song(&room), (None, 96, 84));
            // It is lost to a song with another kit, two songs later too.
            press(&mut room.w, Key::J);
            room.until("the song", |room| open_song(room) == (None, 96, 172));
            from_list(&mut room, "Stock");
            asks_about_kit(&mut room, "the kit Soft");
            room.click("Cancel");
            room.draw(40);
            goes_on(&mut room, "Soft", "Plain", 3, true);
            // Nobody chose it for "Plain", so a song that leaves it comes at once.
            press(&mut room.w, Key::J);
            room.until("the song", |room| open_song(room) == (None, 96, 172));
            assert_eq!(room.value(KIT), "Soft");
            assert_eq!(marks(&mut room), [true, true], "offline {offline}");
            // But chosen for "Plain" it is asked about.
            from_list(&mut room, "Plain");
            room.until("the song", |room| open_song(room).1 == 3);
            choose_kit(&mut room, "Bright");
            press(&mut room.w, Key::J);
            asks_about_kit(&mut room, "the kit Bright");
            room.click("Discard and load");
            room.until("the song", |room| open_song(room) == (None, 96, 172));
            room.draw(40);
            assert_eq!(marks(&mut room), [false, false], "offline {offline}");
            // A song with another kit of its own takes the choice away. One
            // whose kit cannot be loaded or read has the built-in sounds.
            choose_kit(&mut room, "Soft");
            for song in ["Stock", "Away", "Odd"] {
                from_list(&mut room, song);
                asks_about_kit(&mut room, "the kit Soft");
                room.click("Cancel");
                room.draw(40);
                assert_eq!((open_song(&room).2, room.value(KIT).as_str()), (172, "Soft"), "{song}");
                assert_eq!(marks(&mut room), [true, true], "{song}, offline {offline}");
            }
            // One with the kit that plays leaves it.
            goes_on(&mut room, "Soft", "Same", 4, false);
            press(&mut room.w, Key::H);
            room.until("the song", |room| open_song(room) == (None, 96, 84));
            goes_on(&mut room, FACTORY_KIT, "Stock", 5, false);
            // The kit that was chosen last is lost only after a yes.
            press(&mut room.w, Key::J);
            room.until("the song", |room| open_song(room) == (None, 96, 172));
            choose_kit(&mut room, "Bright");
            from_list(&mut room, "Same");
            asks_about_kit(&mut room, "the kit Bright");
            room.click("Discard and load");
            room.until("the song", |room| open_song(room).1 == 4);
            room.draw(40);
            assert_eq!(room.value(KIT), "Soft", "offline {offline}");
            assert_eq!(marks(&mut room), [false, false], "offline {offline}");
        }
    });
}

/// Edits weigh more than a kit. The question is about what is not saved now:
/// another program can save the song while it is open.
#[test]
fn the_question_is_about_the_edits_while_there_are_any() {
    alone("the_question_is_about_the_edits_while_there_are_any", file_and_null, |dir| {
        let bright = dir.join("kits/Bright");
        kit_at(&bright, 100);
        kit_at(&dir.join("kits/Soft"), 37);
        saved(dir, "Night", 2, Some(KitNote::Folder(bright)));
        let mut room = Room::connected(dir);
        let about_edits = |room: &Room| {
            room.w.query_by_label("Discard the unsaved edits?").is_some()
                && room.w.query_by_label("Cancel and save to keep this song.").is_some()
                && !room.shows(DISCARD_KIT)
                && !room.shows("is not saved with")
        };
        let saved_from_outside = |room: &mut Room| {
            let revision = room.bench.state().session.revision;
            room.bench.change(SongCommand::Saved { name: "Night".into(), revision });
            assert!(!room.bench.state().session.unsaved);
            room.draw(40);
        };
        for chosen in [true, false] {
            opened_from_outside(&mut room, dir, "Night");
            room.draw(40);
            if chosen {
                choose_kit(&mut room, "Soft");
            }
            room.bench.kick(0, 0);
            room.draw(40);
            room.click("Jungle 172");
            assert!(about_edits(&room), "chosen {chosen}");
            saved_from_outside(&mut room);
            if chosen {
                asks_about_kit(&mut room, "the kit Soft");
            } else {
                // Nobody chose a kit, so nothing is said about one.
                assert!(about_edits(&room));
            }
            room.click("Cancel");
            room.draw(40);
            assert_eq!(marks(&mut room), [chosen, chosen]);
        }
    });
}

#[test]
fn arrange_asks_before_the_choice_of_a_kit_is_lost() {
    alone("arrange_asks_before_the_choice_of_a_kit_is_lost", file_and_null, |dir| {
        let (bright, soft) = (dir.join("kits/Bright"), dir.join("kits/Soft"));
        kit_at(&bright, 100);
        kit_at(&soft, 37);
        saved(dir, "Night", 2, Some(KitNote::Folder(bright)));
        saved(dir, "Plain", 3, None);
        saved(dir, "Same", 4, Some(KitNote::Folder(soft.clone())));
        // The way to another song, or without a name to a new one.
        let to = |room: &mut Room, song: Option<&str>| match song {
            Some(name) => {
                room.click("Open...");
                room.click(name);
            }
            None => room.click("New"),
        };
        let title = |song: Option<&str>| match song {
            Some(name) => format!("Open \"{name}\"?"),
            None => "Start a new song?".to_owned(),
        };
        let asked = |room: &Room, song: Option<&str>| room.w.query_by_label(&title(song)).is_some();
        // The number of the open song: another one came when it is another.
        let since = |room: &Room| room.bench.state().session.since;
        // This kit is chosen on the Tracker page. ARRANGE is open before and after.
        let choose = |room: &mut Room, kit: &str| {
            press(&mut room.w, Key::Num8);
            choose_kit(room, kit);
            press(&mut room.w, Key::Num6);
        };
        // Another song comes with one click, and with no question. The mark
        // stays while a kit goes on that no song is saved with.
        let comes = |room: &mut Room, song: Option<&str>, mark: bool| {
            let before = since(room);
            to(room, song);
            room.until("the song", |room| since(room) != before);
            room.draw(40);
            assert_eq!((asked(room, song), room.shows(NOT_SAVED)), (false, mark), "{song:?}");
        };
        for offline in [false, true] {
            if !offline {
                // A window that did not use the Tracker has no kit. The one of
                // the last time waits for that.
                kept_kit(dir, &soft);
                let mut room = Room::started(dir, false, false);
                press(&mut room.w, Key::Num6);
                opened_from_outside(&mut room, dir, "Night");
                room.draw(40);
                assert!(!room.shows(NOT_SAVED));
                comes(&mut room, None, false);
            }
            let mut room = if offline { Room::offline(dir) } else { Room::connected(dir) };
            // A song with a name: its note still says the other kit.
            opened_from_outside(&mut room, dir, "Night");
            choose(&mut room, "Soft");
            assert!(room.shows(NOT_SAVED), "offline {offline}");
            let night = open_song(&room);
            for song in [None, Some("Plain"), Some("Same")] {
                to(&mut room, song);
                room.until("the question", |room| asked(room, song));
                assert!(room.w.query_by_label(KIT_LOST).is_some(), "{song:?}, offline {offline}");
                assert!(!room.shows("They would be lost."), "{song:?}, offline {offline}");
                room.click("Cancel");
                room.draw(40);
                assert!(!asked(&room, song) && room.shows(NOT_SAVED), "{song:?}, offline {offline}");
                assert_eq!(open_song(&room), night, "{song:?}, offline {offline}");
            }
            for (kit, song) in [("Soft", Some("Plain")), ("Bright", None)] {
                choose(&mut room, kit);
                to(&mut room, song);
                room.until("the question", |room| asked(room, song));
                room.click("Discard the changes");
                room.until("the song", |room| open_song(room).0.as_deref() == song);
                room.draw(40);
                assert!(!room.shows(NOT_SAVED), "{song:?}, offline {offline}");
            }
            // Without a name nothing is lost while the kit goes on.
            for (kit, song) in [("Soft", None), (FACTORY_KIT, Some("Plain"))] {
                choose(&mut room, kit);
                assert!(room.shows(NOT_SAVED), "{song:?}, offline {offline}");
                comes(&mut room, song, true);
            }
            // It was not chosen for "Plain", so nothing is asked here either.
            comes(&mut room, None, true);
            // A song with a kit of its own takes the choice away, unless it is the one that plays.
            choose(&mut room, "Soft");
            to(&mut room, Some("Night"));
            room.until("the question", |room| asked(room, Some("Night")));
            assert!(room.w.query_by_label(KIT_LOST).is_some(), "offline {offline}");
            room.click("Cancel");
            room.draw(40);
            comes(&mut room, Some("Same"), false);
            // Edits weigh more than a kit. Another program can save the song
            // while the question is open: then the kit is left, if one was chosen.
            let edits = "The song has changes that are not saved. They would be lost.";
            for chosen in [false, true] {
                if chosen {
                    choose(&mut room, "Bright");
                }
                room.bench.kick(0, usize::from(chosen));
                room.draw(40);
                to(&mut room, None);
                room.until("the question", |room| asked(room, None));
                assert!(room.w.query_by_label(edits).is_some() && !room.shows(KIT_LOST), "chosen {chosen}");
                let revision = room.bench.state().session.revision;
                room.bench.change(SongCommand::Saved { name: "Same".into(), revision });
                room.draw(40);
                assert_eq!(room.w.query_by_label(KIT_LOST).is_some(), chosen, "offline {offline}");
                assert_eq!(room.w.query_by_label(edits).is_some(), !chosen, "offline {offline}");
                if !chosen {
                    room.click("Cancel");
                    room.draw(40);
                }
            }
            // What plays is not replaced.
            room.bench.change(SongCommand::Play);
            room.draw(40);
            assert!(room.shows("Stop the song first.") && !room.shows(KIT_LOST), "offline {offline}");
            assert!(!room.enabled("Discard the changes"), "offline {offline}");
            room.bench.change(SongCommand::Stop);
            room.draw(40);
            assert!(room.enabled("Discard the changes") && room.shows(KIT_LOST), "offline {offline}");
        }
    });
}

/// A page never changes a song by showing it. The field for the bars takes
/// what a song can have, as the one in ARRANGE does.
#[test]
fn a_song_of_many_bars_stays_as_it_is_when_the_page_shows_it() {
    alone("a_song_of_many_bars_stays_as_it_is_when_the_page_shows_it", file_and_null, |dir| {
        // Notes only in bar 1. The 199 others are empty.
        let events = [[0, 0x90, 60, 100], [6, 0x80, 60, 0]];
        let song = serde_json::json!({ "bars": 200, "bpm": 120, "events": events });
        let song: Song = serde_json::from_value(song).unwrap();
        library(dir).save("Long", &song, true).unwrap();
        for offline in [false, true] {
            let mut room = if offline { Room::offline(dir) } else { Room::connected(dir) };
            from_list(&mut room, "Long");
            room.until("the song", |room| open_song(room).0.as_deref() == Some("Long"));
            room.draw(200);
            let session = room.bench.state().session.clone();
            assert_eq!((session.song.bars(), &*session.song), (200, &song), "offline {offline}");
            assert!(!session.unsaved && !session.can_undo, "offline {offline}");
            assert_eq!(room.value("bars"), "200 bars");
            assert!(!room.shows(NOT_SAVED), "offline {offline}");
            for (typed, bars) in [("1000", MAX_BARS), ("0", 1)] {
                room.w.get_by_label("bars").focus();
                room.w.run_steps(2);
                room.w.key_press_modifiers(egui::Modifiers::COMMAND, Key::A);
                room.w.run_steps(2);
                room.w.get_by_label("bars").type_text(typed);
                room.w.run_steps(2);
                press(&mut room.w, Key::Enter);
                room.draw(40);
                assert_eq!(open_song(&room).1, bars, "{typed}, offline {offline}");
            }
            assert_eq!(MAX_BARS, 999);
        }
    });
}

/// The reader of the pipe. Until it is there, the output does not open.
struct Tap(fs::File);

impl Tap {
    fn make(dir: &Path) {
        let status = Process::new("mkfifo").args(["-m", "600"]).arg(dir.join("pipe")).status();
        assert!(status.unwrap().success());
    }
    fn open(dir: &Path) -> Self {
        let mut how = fs::OpenOptions::new();
        // Linux O_NONBLOCK. It writes only to hold the pipe open.
        how.read(true).write(true).custom_flags(0o4000);
        Self(how.open(dir.join("pipe")).unwrap())
    }
    /// Takes what is there, but no more than this. Returns how much it was.
    fn drain(&mut self, most: usize) -> usize {
        let mut bytes = [0; 1 << 16];
        match self.0.read(&mut bytes[..most]) {
            Ok(count) => count,
            Err(why) => {
                assert_eq!(why.kind(), ErrorKind::WouldBlock);
                0
            }
        }
    }
}

#[test]
fn a_start_that_waits_for_the_output_is_not_lost() {
    alone("a_start_that_waits_for_the_output_is_not_lost", pipe_and_null, |dir| {
        Tap::make(dir);
        let mut room = Room::connected(dir);
        room.bench.kick(0, 0);
        room.click("RCA line");
        room.bench.touch(Button::PadMode);
        room.draw(60);
        assert_eq!(room.local(), Local::default());
        for start in ["Loop bar", "Play mix", "Audition"] {
            // The output that opens is not wanted any more, and has to end first.
            room.click("S/PDIF");
            assert!(room.enabled(start));
            room.click(start);
            room.draw(100);
            assert_eq!(room.local(), Local::default());
            assert!(room.enabled("Stop audio") && !room.enabled(start) && room.shows("Opening"));
            // This counts for a song that waits. A bar goes round in any case,
            // and a single strike never does.
            room.click(LOOP_SONG);
            assert!(!room.shows("Preview ended."));
            let tap = Tap::open(dir);
            if start == "Loop bar" {
                room.until("the bar", |room| room.local().span == Some((0, 96)));
                assert!(!room.local().once);
                room.click("Stop audio");
                room.click(LOOP_SONG);
            }
            // The other output takes the whole song at once.
            room.until("its end", |room| room.shows("Preview ended."));
            room.until("the output for the pads", |room| room.local() == OPEN);
            // Without a reader the line output does not open again.
            drop(tap);
            press(&mut room.w, Key::Enter);
            press(&mut room.w, Key::ArrowDown);
            assert!(!room.shows("Preview ended."));
            room.click("RCA line");
            room.until("the end of the other output", |room| !room.local().open);
            room.draw(60);
        }
    });
}

#[test]
fn the_output_that_opens_takes_the_song_unless_it_has_to_end() {
    alone("the_output_that_opens_takes_the_song_unless_it_has_to_end", pipe_and_null, |dir| {
        Tap::make(dir);
        for ends in [false, true] {
            let mut room = Room::connected(dir);
            room.bench.kick(0, 0);
            room.click("RCA line");
            room.bench.touch(Button::PadMode);
            room.draw(60);
            room.click("Play mix");
            room.draw(60);
            assert!(room.enabled("Stop audio") && !room.enabled("Play mix"));
            if ends {
                // A recording ends the output, though it is not open yet, and the song with it.
                room.bench.record(Record::Sent);
                room.draw(30);
                assert!(!room.enabled("Stop audio"));
                // A click after that is not for the one that ends.
                room.bench.record(Record::Off);
                room.draw(30);
                room.click("Play mix");
                room.draw(60);
                assert!(room.enabled("Stop audio") && !room.enabled("Play mix"));
            }
            let mut tap = Tap::open(dir);
            room.until("the song", |room| {
                tap.drain(1 << 16);
                room.local().span == Some((0, 384))
            });
        }
    });
}

#[test]
fn a_start_that_waits_can_be_cancelled() {
    alone("a_start_that_waits_can_be_cancelled", pipe_and_null, |dir| {
        Tap::make(dir);
        for (offline, way) in [(false, "Stop audio"), (false, "Escape"), (false, "record"), (true, "Stop")] {
            let mut room = if offline { Room::offline(dir) } else { Room::connected(dir) };
            room.bench.kick(0, 0);
            room.click("RCA line");
            room.bench.touch(Button::PadMode);
            room.draw(60);
            // The output for the pads has to end before another one can begin.
            room.click(if way == "record" { "Cue pair" } else { "Solo lane" });
            room.draw(60);
            assert!(room.shows("Opening") && room.enabled("Stop audio"), "{way}");
            match way {
                "Escape" => {
                    // It is shown on every page.
                    press(&mut room.w, Key::Num1);
                    assert!(room.shows("Preview on RCA line") && room.enabled("Stop audio"));
                    press(&mut room.w, Key::Num8);
                    press(&mut room.w, Key::Escape);
                }
                "record" => {
                    // No second cue. The Mikro says who gets the output.
                    assert!(!room.enabled("Cue pair"));
                    assert_eq!(room.local().why.as_deref(), Some("A cue has the output."));
                    press(&mut room.w, Key::Num1);
                    assert!(room.shows("Stop audio") && !room.shows("Preview on"));
                    press(&mut room.w, Key::Num8);
                    room.bench.record(Record::Sent);
                    room.draw(30);
                    assert!(room.shows("Stop the current pass first."));
                }
                button => room.click(button),
            }
            assert!(!room.enabled("Stop audio"), "{way}");
            let mut tap = Tap::open(dir);
            let end = Instant::now() + Duration::from_millis(400);
            room.until("what comes", |room| {
                tap.drain(1 << 16);
                assert_eq!(room.local().span, None, "{way}");
                assert!(!room.shows("Carrier open"), "{way}");
                Instant::now() > end
            });
            if way == "record" {
                assert!(!room.local().open);
                room.bench.record(Record::Off);
            }
            room.until("the output for the pads", |room| {
                tap.drain(1 << 16);
                assert!(!room.shows("Carrier open"), "{way}");
                room.local() == OPEN
            });
            room.no_pads();
        }
    });
}

#[test]
fn a_stalled_output_is_given_up() {
    alone("a_stalled_output_is_given_up", pipe_and_null, |dir| {
        Tap::make(dir);
        let mut tap = Tap::open(dir);
        let mut room = Room::connected(dir);
        room.bench.kick(0, 0);
        room.click("RCA line");
        room.pads();
        // Nobody takes what it writes. It says so, and takes no strike.
        room.until("the stall", |room| room.local().why.is_some());
        let stalled = Local { why: Some("The output stalled.".into()), ..Local::default() };
        assert_eq!((room.local(), room.strike()), (stalled, false));
        // It goes on by itself when it can.
        room.until("the output", |room| {
            tap.drain(1 << 16);
            room.local() == OPEN
        });
        room.until("the stall", |room| room.local().why.is_some());
        // It cannot end now, and it is not waited for. What was to begin does not.
        room.w.input_mut().time = Some(100.0);
        room.click("Solo lane");
        room.draw(100);
        assert!(room.shows("The output stalled."));
        assert!(!room.enabled("Stop audio"));
        assert_eq!(room.local().why.as_deref(), Some("The output stalled."));
        // It is tried again as after a failure.
        room.w.input_mut().time = Some(101.9);
        let end = Instant::now() + Duration::from_millis(300);
        room.until("the time", |room| {
            tap.drain(1 << 16);
            assert!(!room.local().open);
            Instant::now() > end
        });
        // Another reason of the same output is told too.
        let pipe = dir.join("pipe");
        fs::remove_file(&pipe).unwrap();
        fs::create_dir(&pipe).unwrap();
        room.w.input_mut().time = Some(102.0);
        room.until("the other reason", |room| room.shows("The output stopped."));
        assert!(!room.shows("The output stalled."));
        fs::remove_dir(&pipe).unwrap();
        Tap::make(dir);
        let mut tap = Tap::open(dir);
        room.w.input_mut().time = Some(104.0);
        room.until("the output", |room| {
            tap.drain(1 << 16);
            assert_eq!(room.local().span, None);
            room.local() == OPEN
        });
    });
}

/// How many threads of this program have an output.
fn writers() -> usize {
    let name = |task: std::io::Result<fs::DirEntry>| fs::read_to_string(task.unwrap().path().join("comm"));
    // One can end meanwhile.
    fs::read_dir("/proc/self/task")
        .unwrap()
        .filter_map(|task| name(task).ok())
        .filter(|n| n == "tracker-output\n")
        .count()
}

/// How often this program has the file open.
fn opened(file: &Path) -> usize {
    let files = fs::read_dir("/proc/self/fd").unwrap();
    files.filter(|fd| fs::read_link(fd.as_ref().unwrap().path()).is_ok_and(|to| to == file)).count()
}

/// Ends what is heard in this way. Gives what was to be read from the pipe
/// until the output was closed, after it had ended for the window.
fn ends(room: &mut Room, tap: &mut Tap, pipe: &Path, way: &str) -> usize {
    match way {
        "Escape" => press(&mut room.w, Key::Escape),
        "PAD MODE" => room.bench.touch(Button::Mute),
        "Use it" => room.bench.use_mikro(false),
        button => room.click(button),
    }
    let asked = Instant::now();
    let stalled = "The output stalled.";
    room.until("the end", |room| !room.enabled("Stop audio") && room.shows(stalled));
    assert!(asked.elapsed() < Duration::from_millis(1800), "{way}: {:?}", asked.elapsed());
    // The next frame leaves the output alone. One that takes data before that
    // rests, and stays open for the pads.
    room.draw(30);
    assert!(["Play mix", "HDMI", "Export WAV + MIDI"].iter().all(|name| room.enabled(name)), "{way}");
    assert!(!room.shows("Playing") && !room.local().open, "{way}");
    // Its thread waits in the device. When that goes on, the thread ends.
    assert_eq!((writers(), opened(pipe)), (1, 2), "{way}");
    let mut rest = 0;
    room.until("the end of its thread", |_| {
        rest += tap.drain(1 << 16);
        writers() == 0
    });
    while let more @ 1.. = tap.drain(1 << 16) {
        rest += more;
    }
    assert_eq!(opened(pipe), 1, "{way}: the PCM is still open");
    rest
}

/// The output took a little until now. The pipe is full, and nobody knows it yet.
fn fills(room: &mut Room, tap: &mut Tap) {
    let (began, mut taken) = (Instant::now(), 0);
    room.until("a full pipe", |_| {
        // As much as the time asks for, not the frames: they are slow on a busy
        // computer, and the output would stall in the middle of it.
        let due = began.elapsed().as_millis() as usize * 128;
        taken += tap.drain(due.saturating_sub(taken).min(1 << 16));
        began.elapsed() > Duration::from_millis(900)
    });
    sleep(Duration::from_millis(40));
    assert!(room.shows("Playing") && !room.shows("The output stalled."));
}

/// What a pipe holds, and the block that waits for room in it with what the
/// PCM keeps back.
const HELD: usize = (1 << 16) + 2 * 8 * 1280;

#[test]
fn a_song_on_a_stalled_output_can_be_ended() {
    alone("a_song_on_a_stalled_output_can_be_ended", pipe_and_null, |dir| {
        Tap::make(dir);
        let pipe = dir.join("pipe");
        for (way, stalls) in [
            ("Stop audio", true),
            ("Stop audio", false),
            ("Stop", true),
            ("Escape", true),
            ("PAD MODE", true),
            ("PAD MODE", false),
            ("Use it", true),
        ] {
            let mut tap = Tap::open(dir);
            let mut room = if way == "Stop" { Room::offline(dir) } else { Room::connected(dir) };
            room.bench.kick(0, 0);
            room.click("RCA line");
            room.w.input_mut().time = Some(100.0);
            room.bench.touch(Button::PadMode);
            room.until("the output", |room| {
                tap.drain(1 << 16);
                room.local() == OPEN
            });
            for again in [true, false] {
                room.play();
                room.until("the song", |room| {
                    tap.drain(1 << 16);
                    room.local().heard.is_some() && room.shows("Playing")
                });
                assert!(!room.shows("The output stalled."));
                if again {
                    // As long as the device goes on, the song rests.
                    room.click("Stop audio");
                    room.until("the rest", |room| {
                        tap.drain(1 << 16);
                        room.local() == OPEN
                    });
                }
            }
            if stalls {
                // The window says so, on each page, and the song waits.
                room.until("the stall", |room| room.shows("The output stalled.") && !room.shows("Playing"));
                assert!(room.enabled("Stop audio") && !room.enabled("Play mix"), "{way}");
                if way != "Stop" {
                    press(&mut room.w, Key::Num1);
                    assert!(room.shows("The output stalled.") && !room.shows("Playing"));
                    press(&mut room.w, Key::Num8);
                }
            } else {
                fills(&mut room, &mut tap);
            }
            let rest = ends(&mut room, &mut tap, &pipe, way);
            assert!(rest <= HELD, "{rest} bytes of the old song");
            // It opens again for the pads as after a failure, and rests.
            room.w.input_mut().time = Some(102.0);
            let end = Instant::now() + Duration::from_millis(300);
            let pads = !matches!(way, "PAD MODE" | "Use it");
            room.until("the time", |room| {
                tap.drain(1 << 16);
                assert_eq!(room.local().span, None);
                Instant::now() > end && room.local().open == pads
            });
            assert_eq!(writers(), usize::from(pads));
            drop(room);
            let end = Instant::now() + Duration::from_secs(12);
            while writers() > 0 {
                tap.drain(1 << 16);
                assert!(Instant::now() < end, "the output outlives its window");
            }
        }
    });
}

#[test]
fn a_preview_on_a_stalled_output_can_be_ended() {
    alone("a_preview_on_a_stalled_output_can_be_ended", pipe_and_null, |dir| {
        Tap::make(dir);
        let (pipe, mut tap) = (dir.join("pipe"), Tap::open(dir));
        let mut room = Room::connected(dir);
        room.bench.kick(0, 0);
        room.click("RCA line");
        // The second time it is told again. A cue is released in the same way.
        for (start, shown, way, stalls) in [
            ("Play mix", "Playing", "Stop audio", true),
            ("Loop bar", "Playing", "Escape", true),
            ("Play mix", "Playing", "Stop audio", false),
            ("Cue mix", "Carrier open", "Release output", true),
        ] {
            if start == "Cue mix" {
                room.click("Stereo mix");
            }
            room.click(start);
            room.until(shown, |room| {
                tap.drain(1 << 15);
                room.shows(shown)
            });
            assert!(!room.shows("The output stalled."), "{start}");
            if stalls {
                room.until("the stall", |room| room.shows("The output stalled.") && !room.shows(shown));
                assert!(!room.enabled("Play mix"), "{start}");
            } else {
                fills(&mut room, &mut tap);
            }
            let rest = ends(&mut room, &mut tap, &pipe, way);
            assert!(rest <= HELD, "{rest} bytes after {start}");
            assert!(!room.shows("Release output"));
        }
        // One that ends while the window is not drawn did not stall.
        room.click("Play mix");
        room.until("the song", |room| {
            tap.drain(1 << 15);
            room.shows("Playing")
        });
        room.click("Stop audio");
        let end = Instant::now() + Duration::from_millis(1100);
        while Instant::now() < end {
            tap.drain(1 << 16);
            sleep(Duration::from_millis(5));
        }
        room.until("the end", |room| !room.enabled("Stop audio"));
        assert!(room.shows("Preview ended.") && !room.shows("The output stalled."));
    });
}

#[test]
fn an_output_that_does_not_open_can_be_left() {
    alone("an_output_that_does_not_open_can_be_left", pipe_and_null, |dir| {
        Tap::make(dir);
        let pipe = dir.join("pipe");
        for way in ["pads", "preview", "waits"] {
            let mut room = Room::connected(dir);
            room.bench.kick(0, 0);
            room.click("RCA line");
            room.w.input_mut().time = Some(100.0);
            if way != "preview" {
                room.bench.touch(Button::PadMode);
                room.draw(60);
                // No song is there to end. So it goes on to open.
                press(&mut room.w, Key::Escape);
                room.draw(1100);
                assert!(room.shows("Opening") && !room.shows("The output did not open."));
            }
            if way == "waits" {
                // The start is for another output. It waits as long as somebody wants it.
                room.click("S/PDIF");
                room.click("Play mix");
                room.draw(1500);
            } else {
                room.click("Play mix");
                room.draw(60);
            }
            assert!(
                room.enabled("Stop audio") && !room.enabled("Play mix") && room.shows("Opening"),
                "{way}"
            );
            assert!(!room.shows("The output did not open."), "{way}");
            room.click("Stop audio");
            let asked = Instant::now();
            room.until("the reason", |room| {
                // For the pads the output has to end too. The song is over at once.
                assert!(way == "preview" || !room.enabled("Stop audio") && room.enabled("Play mix"));
                // The other output opens for the pads, and then nothing is wrong any more.
                room.shows("The output did not open.") || way == "waits" && room.local() == OPEN
            });
            assert!(asked.elapsed() < Duration::from_millis(1800), "{way}: {:?}", asked.elapsed());
            assert!(!room.enabled("Stop audio") && room.enabled("Play mix") && room.enabled("HDMI"), "{way}");
            // Another output plays, and the old one does not when it opens after all.
            room.click("S/PDIF");
            room.click("Play mix");
            room.until("the song", |room| room.local().span == Some((0, 384)));
            assert_eq!((writers(), opened(&pipe)), (2, 0), "{way}");
            let (mut tap, mut rest) = (Tap::open(dir), 0);
            room.until("the end of the old one", |room| {
                rest += tap.drain(1 << 16);
                assert_eq!(room.local().span, Some((0, 384)), "{way}");
                writers() == 1
            });
            assert_eq!((rest + tap.drain(1 << 16), opened(&pipe)), (0, 1), "{way}");
            drop(room);
            let end = Instant::now() + Duration::from_secs(12);
            while writers() > 0 {
                assert!(Instant::now() < end, "the output outlives its window");
                sleep(Duration::from_millis(5));
            }
        }
    });
}

/// A strike just before the end of a song belongs to the next round, if there is one.
#[test]
fn the_sink_says_whether_what_plays_is_heard_once() {
    alone("the_sink_says_whether_what_plays_is_heard_once", file_and_null, |dir| {
        let mut room = Room::connected(dir);
        room.bench.kick(0, 0);
        room.click("RCA line");
        room.pads();
        // Last without LOOP SONG, and it stays so.
        for on in [true, false] {
            if !on {
                room.click(LOOP_SONG);
            }
            for (start, once) in
                [("Play mix", !on), ("Loop bar", false), ("Solo lane", false), ("Hear pair", !on)]
            {
                room.click(start);
                room.until(start, |room| room.local().heard.is_some());
                assert_eq!(room.local().once, once, "{start}, LOOP SONG {on}");
                room.click("Stop audio");
                room.until("the output for the pads", |room| room.local() == OPEN);
                // PLAY on the Mikro is the whole song after each of them.
                room.draw(30);
                room.play();
                room.until("the song", |room| room.local().heard.is_some());
                assert_eq!((room.local().once, room.local().span), (!on, Some((0, 384))), "{start}");
                room.play();
                room.until("the rest", |room| room.local() == OPEN);
            }
            room.play();
            room.until("the song", |room| room.local().heard.is_some());
            assert_eq!(room.local().once, !on);
            if on {
                room.play();
                room.until("the rest", |room| room.local() == OPEN);
            }
        }
        // The desk of the Mikro has it with the rest.
        room.click("Stop audio");
        room.until("the rest", |room| room.local() == OPEN);
        room.click("Play mix");
        room.until("the mix", |room| room.bench.state().mikro.local.once);
    });
}

#[test]
fn play_on_the_mikro_ends_a_preview() {
    alone("play_on_the_mikro_ends_a_preview", pipe_and_null, |dir| {
        Tap::make(dir);
        let mut room = Room::connected(dir);
        room.bench.change(SongCommand::Tempo { bpm: FAST });
        // S/PDIF takes everything at once. So one bar goes round until it is stopped.
        room.pads();
        // A start that waited says why it did not begin.
        room.bench.kick(0, 0);
        room.click("Hats row 1");
        room.click("Solo lane");
        room.until("the reason", |room| room.shows("No notes on this output in the chosen bars."));
        room.until("the output for the pads", |room| room.local() == OPEN);
        room.click("Kick row 1");
        room.click("Solo lane");
        room.until("the preview", |room| room.local().span == Some((0, 96)));
        room.play();
        room.until("the end of the preview", |room| room.shows("Preview ended."));
        assert_eq!(room.bench.message(), None);
        room.until("the output for the pads", |room| room.local() == OPEN);
        // The next PLAY is the song, and one more is its end.
        room.play();
        room.until("the song", |room| room.local().heard.is_some());
        assert_eq!(room.local().span, Some((0, 384)));
        room.play();
        room.until("the rest", |room| room.local() == OPEN);

        // A single strike is no song: it has no tick, and PLAY ends it as well.
        room.bench.change(SongCommand::Tempo { bpm: 30 });
        press(&mut room.w, Key::Enter);
        press(&mut room.w, Key::ArrowDown);
        assert!(!room.shows("Preview ended."));
        let mut tap = Tap::open(dir);
        room.click("RCA line");
        room.until("the output for the pads", |room| {
            tap.drain(1 << 16);
            room.local() == OPEN && room.shows("Open for the pads")
        });
        room.w.get_by_label("Audition").click();
        room.until("the strike", |room| {
            tap.drain(1 << 15);
            assert_eq!(room.local().span, None);
            room.local().open && room.shows("Playing")
        });
        assert!(room.strike());
        room.step();
        room.bench.touch(Button::Play);
        let mut rest = 0;
        room.until("its end", |room| {
            rest += tap.drain(4096);
            assert_eq!(room.local().span, None);
            room.shows("Preview ended.")
        });
        // Alone it lasts 1.2 seconds, which are 440 thousand bytes.
        assert!(rest < 150_000, "{rest} bytes after PLAY");
        assert_eq!(room.bench.message(), None);

        // Of a pair only its two lanes sound. A release is always taken.
        room.until("the output for the pads", |room| {
            tap.drain(1 << 16);
            room.local() == OPEN
        });
        room.w.get_by_label("Hear pair").click();
        room.until("the pair", |room| {
            tap.drain(1 << 15);
            room.local().span == Some((0, 384))
        });
        let strike = |lane, velocity| room.sounds.play(lane, Step::brush(usize::from(lane)).key, velocity);
        assert_eq!([0, 1, 2, 7].map(|lane| strike(lane, 100)), [true, true, false, false]);
        assert!(strike(2, 0));
    });
}

/// Without PAD MODE too, and also before anything of it is heard. The Mikro
/// says that PLAY ends it, as long as that is so.
#[test]
fn play_on_the_mikro_ends_a_preview_without_pad_mode() {
    alone("play_on_the_mikro_ends_a_preview_without_pad_mode", pipe_and_null, |dir| {
        Tap::make(dir);
        let mut room = Room::connected(dir);
        room.bench.change(SongCommand::Tempo { bpm: 30 });
        room.bench.kick(0, 0);
        room.click("RCA line");
        let ends = |room: &Room, what: &str| {
            let page = room.bench.state().page().text();
            page.ends_with(&format!("[PLAY stops the {what}]"))
        };
        assert!(!ends(&room, "song") && !ends(&room, "sound"));
        // Nobody reads from the pipe yet. So the output does not open.
        room.w.get_by_label("Loop bar").click();
        room.until("the output that opens", |room| room.shows("Opening"));
        room.step();
        assert_eq!(room.local(), Local { other: true, ..Local::default() });
        assert!(ends(&room, "sound"));
        room.play();
        let mut tap = Tap::open(dir);
        room.until("its end", |room| {
            assert_eq!(tap.drain(1 << 16), 0, "it sounds");
            room.shows("Preview ended.")
        });

        // One that plays, and one that stalls.
        for stalls in [false, true] {
            room.w.get_by_label("Loop bar").click();
            room.until("the preview", |room| {
                tap.drain(1 << 16);
                room.local().span == Some((0, 96))
            });
            assert!(!room.local().other, "it is the song");
            room.step();
            assert!(ends(&room, "song"));
            if stalls {
                room.until("the stall", |room| room.shows("The output stalled."));
                room.step();
                assert_eq!(room.local(), Local { other: true, ..room.local() });
                assert!(!room.local().open && ends(&room, "sound"));
            }
            room.play();
            room.until("its end", |room| {
                if !stalls {
                    tap.drain(1 << 16);
                }
                !room.enabled("Stop audio")
            });
            room.step();
            assert!(!ends(&room, "song") && !ends(&room, "sound"));
            assert_eq!(room.bench.message(), None);
        }
    });
}

#[test]
fn an_audition_ends_when_the_song_changes() {
    alone("an_audition_ends_when_the_song_changes", pipe_and_null, |dir| {
        Tap::make(dir);
        let mut tap = Tap::open(dir);
        let mut room = Room::connected(dir);
        room.bench.change(SongCommand::Tempo { bpm: FAST });
        room.bench.change(SongCommand::Bars { bars: 1 });
        room.click("RCA line");
        // With the longest gate it lasts one bar. So does the song.
        room.w.get_by_label("Gate").set_value_accesskit(95.0);
        room.draw(30);
        room.click("Audition");
        room.until("the strike", |room| {
            tap.drain(4096);
            room.shows("Playing")
        });
        // No song is heard. So it has no place, and no round. But it plays.
        assert_eq!(room.local(), Local { other: true, ..OPEN });
        room.bench.kick(0, 8);
        let mut rest = 0;
        room.until("its end", |room| {
            rest += tap.drain(4096);
            room.shows("Preview ended.")
        });
        // One bar and its end are 603 thousand bytes.
        assert!(rest < 200_000, "{rest} bytes after the change");
    });
}

#[test]
fn offline_the_song_keeps_its_place_and_ends_at_zero() {
    alone("offline_the_song_keeps_its_place_and_ends_at_zero", file_and_null, |dir| {
        let mut room = Room::offline(dir);
        room.bench.change(SongCommand::Tempo { bpm: FAST });
        room.bench.kick(0, 0);
        room.click("RCA line");
        room.pads();
        fs::rename(dir.join("analog.raw"), dir.join("pads.raw")).unwrap();
        assert!(room.enabled("Play") && room.shows("Stopped"));
        let place = |room: &Room| room.bench.state().session.position;
        // Stopped with the button, and with PLAY on the Mikro.
        for mikro in [false, true] {
            room.bench.change(SongCommand::Locate { tick: 0 });
            if mikro {
                room.play();
            } else {
                room.click("Play mix");
            }
            room.until("a part of the song", |room| room.local().heard.is_some_and(|tick| tick > 24));
            assert!(room.shows("Playing") && !room.enabled("Play"));
            assert_eq!(place(&room), 0);
            if mikro {
                room.play();
            } else {
                room.click("Stop");
            }
            room.until("the rest", |room| room.local() == OPEN);
            room.draw(30);
            assert!((24..384).contains(&place(&room)), "stopped at {}", place(&room));
            // It is told once. After that the ruler belongs to the user again.
            room.bench.change(SongCommand::Locate { tick: 5 });
            room.draw(60);
            assert_eq!(place(&room), 5);
        }
        // It ends by itself.
        room.click(LOOP_SONG);
        room.click("Play mix");
        room.until("the song", |room| room.local().heard.is_some());
        room.until("its end", |room| !room.shows("Playing"));
        room.draw(30);
        assert_eq!((place(&room), room.local()), (0, OPEN));
        // Another tempo stops it, and that is no place in the new song.
        room.bench.change(SongCommand::Locate { tick: 7 });
        room.play();
        room.until("the song", |room| room.local().heard.is_some_and(|tick| tick > 24));
        room.bench.change(SongCommand::Tempo { bpm: 240 });
        room.until("the rest", |room| room.local() == OPEN);
        room.draw(60);
        assert_eq!(place(&room), 7);
        // Nor is there one when the song changed before the window was drawn.
        room.play();
        room.until("the song", |room| room.local().heard.is_some_and(|tick| tick > 24));
        assert!(room.sounds.song(false));
        let end = Instant::now() + Duration::from_secs(5);
        while room.local().span.is_some() {
            assert!(Instant::now() < end, "the song goes on");
            sleep(Duration::from_millis(1));
        }
        room.bench.change(SongCommand::Tempo { bpm: 200 });
        room.draw(60);
        assert_eq!((place(&room), room.local()), (7, OPEN));
        room.bench.change(SongCommand::Tempo { bpm: 240 });
        room.draw(60);
        // Nor does one bar that goes round move the ruler.
        room.click("Loop bar");
        room.until("the bar", |room| room.local().heard.is_some_and(|tick| tick > 24));
        room.click("Stop");
        room.until("the rest", |room| room.local() == OPEN);
        room.draw(60);
        assert_eq!(place(&room), 7);
        // A song that is shorter now ends at zero too.
        room.bench.change(SongCommand::Bars { bars: 1 });
        room.draw(60);
        room.click("Play mix");
        room.until("the song", |room| room.local().heard.is_some());
        room.until("its end", |room| !room.shows("Playing"));
        room.draw(30);
        assert_eq!(place(&room), 0);
        assert!(!dir.join("analog.raw").exists(), "a second output was opened");
    });
}

#[test]
fn the_mikro_plays_the_whole_song_round_and_round() {
    alone("the_mikro_plays_the_whole_song_round_and_round", file_and_null, |dir| {
        let mut room = Room::offline(dir);
        room.bench.change(SongCommand::Tempo { bpm: FAST });
        room.bench.change(SongCommand::Bars { bars: 2 });
        room.bench.kick(0, 0);
        room.bench.kick(1, 0);
        room.click("RCA line");
        room.pads();
        fs::rename(dir.join("analog.raw"), dir.join("pads.raw")).unwrap();
        press(&mut room.w, Key::Num6);
        // While it rests, LOOP can be switched, and the ruler is the engine's alone.
        assert!(room.lit(LOOP));
        room.click(LOOP);
        assert!(!room.lit(LOOP));
        room.click(LOOP);
        room.click("Play from this bar");
        room.draw(30);
        assert!(!room.shows("Start a song preview first."));
        assert!(room.lit(LOOP));
        assert_eq!(room.bench.state().session.position, 96);

        // The song begins where the ruler is. Then LOOP goes off, and it ends.
        room.click("Play");
        room.until("the second bar", |room| room.local().heard.is_some_and(|tick| tick >= 96));
        room.click(LOOP);
        room.until("its end", |room| room.local().span.is_none());
        room.click(LOOP);
        round_and_round(&mut room);
        // The ruler moves the song that plays. Without LOOP it ends then.
        room.click(LOOP);
        room.play();
        room.until("the song", |room| room.local().heard.is_some());
        room.click("Play from this bar");
        room.until("the second bar", |room| room.local().heard.is_some_and(|tick| tick >= 96));
        room.until("its end", |room| room.local().span.is_none());
        room.click(LOOP);
        round_and_round(&mut room);
        // So it is after a mix that was heard once.
        press(&mut room.w, Key::Num8);
        room.click(LOOP_SONG);
        room.click("Play mix");
        room.until("the song", |room| room.local().heard.is_some());
        room.until("its end", |room| room.local().span.is_none());
        room.click(LOOP_SONG);
        round_and_round(&mut room);
        assert!(!dir.join("analog.raw").exists(), "a second output was opened");
    });
}

/// The switch on the page of the Tracker, and the one of ARRANGE.
const LOOP_SONG: &str = "Loop song: at its end the song starts again";
const LOOP: &str = "Loop: at its end the song starts again";

/// Two bars with a Kick in each one.
fn two_bars(room: &mut Room) {
    room.bench.change(SongCommand::Tempo { bpm: FAST });
    room.bench.change(SongCommand::Bars { bars: 2 });
    room.bench.kick(0, 0);
    room.bench.kick(1, 0);
    room.click("RCA line");
}

/// Waits for the second bar of what plays, and then for the first one of the
/// next round. `read` lets the output go on.
fn goes_round(room: &mut Room, mut read: impl FnMut()) {
    room.until("the second bar", |room| {
        read();
        room.local().heard.is_some_and(|tick| tick >= 96)
    });
    room.until("the first bar again", |room| {
        read();
        room.local().heard.expect("the song ended") < 48
    });
}

/// Waits for the end of the song. It does not begin again.
fn is_over(room: &mut Room, mut read: impl FnMut()) {
    room.until("the second bar", |room| {
        read();
        room.local().heard.is_some_and(|tick| tick >= 96)
    });
    room.until("its end", |room| {
        read();
        room.local().span.is_none() && room.enabled("Play mix")
    });
    room.draw(300);
    assert!(room.local().span.is_none() && !room.shows("Playing"));
}

/// Without PAD MODE each start opens an output of its own. Here it plays only
/// as fast as somebody reads.
#[test]
fn the_song_begins_again_at_its_end_unless_loop_song_is_off() {
    alone("the_song_begins_again_at_its_end_unless_loop_song_is_off", pipe_and_null, |dir| {
        Tap::make(dir);
        for offline in [false, true] {
            let mut tap = Tap::open(dir);
            let mut read = || _ = tap.drain(1 << 14);
            let mut room = if offline { Room::offline(dir) } else { Room::connected(dir) };
            two_bars(&mut room);
            for start in ["Play mix", "Hear pair"] {
                // Nobody chose anything: it goes round, and the switch says so.
                assert!(room.lit(LOOP_SONG), "{start}, offline {offline}");
                room.click(start);
                goes_round(&mut room, &mut read);
                goes_round(&mut room, &mut read);
                // Switched off while it plays, it ends at its end.
                room.click(LOOP_SONG);
                assert!(!room.lit(LOOP_SONG));
                is_over(&mut room, &mut read);
                assert!(room.shows("Preview ended."));
                // So does the next one, unless it is switched on meanwhile.
                room.click(start);
                is_over(&mut room, &mut read);
                room.click(start);
                room.until("the song", |room| {
                    read();
                    room.local().heard.is_some()
                });
                room.click(LOOP_SONG);
                goes_round(&mut room, &mut read);
                room.click("Stop audio");
                room.until("the end", |room| {
                    read();
                    room.enabled("Play mix")
                });
            }
        }
    });
}

/// What a test lets the window see of the recorder.
type Seen = fn(&mut State);

/// The recorder answers, and it showed that it stands still.
fn online(state: &mut State) {
    (state.link, state.motion, state.motion_reported) = (Status::Online, Motion::Stopped, true);
}

fn transport(action: Mmc) -> Command {
    Command::Transport { action, confirmed: false }
}

/// On the page of the Tracker the bar at the top is the Tracker's, also in the
/// window with the recorder: its Play and Stop, and the keys for them, start
/// and stop the song here. Nothing of it goes to the recorder.
#[test]
fn on_its_page_the_tracker_has_the_bar_at_the_top() {
    alone("on_its_page_the_tracker_has_the_bar_at_the_top", pipe_and_null, |dir| {
        Tap::make(dir);
        let mut tap = Tap::open(dir);
        let mut read = || _ = tap.drain(1 << 14);
        let mut room = Room::connected(dir);
        room.bench.seen(online);
        two_bars(&mut room);
        room.draw(30);
        assert!(room.has_bar() && room.shows("Stopped"));
        for name in ["Return to zero", "Rewind", "Fast forward", "Record", "Punch out"] {
            assert!(room.w.query_by_label(name).is_none(), "{name} is a button of the recorder");
        }
        // The window still says that the recorder is there.
        assert!(room.shows("VS-1680, Device ID 17"));
        room.bench.change(SongCommand::Locate { tick: 96 });
        room.bench.moves();
        for (start, stop) in [("the button", "the button"), ("P", "S"), ("Space", "Space")] {
            assert!(room.enabled("Play") && !room.enabled("Stop"), "{start}");
            match start {
                "P" => press(&mut room.w, Key::P),
                "Space" => press(&mut room.w, Key::Space),
                _ => room.click("Play"),
            }
            // It is the song of "Play mix": from its beginning, wherever the
            // ruler of ARRANGE stands, and round and round, as LOOP SONG says.
            room.until("the song", |room| {
                read();
                room.local().heard.is_some()
            });
            assert!(room.local().heard.is_some_and(|tick| tick < 48), "{start}: {:?}", room.local());
            goes_round(&mut room, &mut read);
            assert!(room.shows("Playing") && !room.enabled("Play") && !room.enabled("Play mix"), "{start}");
            match stop {
                "S" => press(&mut room.w, Key::S),
                "Space" => press(&mut room.w, Key::Space),
                _ => room.click("Stop"),
            }
            room.until("the end", |room| {
                read();
                room.enabled("Play mix")
            });
            assert!(room.shows("Stopped"), "{stop}");
            assert_eq!(room.bench.moves(), [], "{start} and {stop}");
        }
        // The other keys of the transport are not the Tracker's, and they do nothing.
        room.bench.asked();
        for key in [Key::Z, Key::W, Key::F, Key::R, Key::O] {
            press(&mut room.w, key);
        }
        assert_eq!((room.bench.moves(), room.bench.asked()), (vec![], vec![]));
        assert!(room.enabled("Play"));
        // On every other page the bar is the recorder's, as it was.
        press(&mut room.w, Key::Num1);
        assert!(!room.has_bar() && room.enabled("Record"));
        press(&mut room.w, Key::P);
        assert_eq!(room.bench.moves(), [transport(Mmc::Play)]);
        assert!(!room.shows("Preview on"), "the Tracker stays silent there");
        press(&mut room.w, Key::R);
        assert_eq!(room.bench.asked(), [Control::Ask]);
    });
}

/// A key in the same frame in which the page opens is the Tracker's already.
/// The window did not draw that page before.
#[test]
fn a_key_in_the_frame_that_opens_the_page_is_the_trackers() {
    alone("a_key_in_the_frame_that_opens_the_page_is_the_trackers", file_and_null, |dir| {
        let mut room = Room::new(Bench::new(true), own(Console::default(), dir));
        room.bench.seen(online);
        room.bench.kick(0, 0);
        room.draw(30);
        assert!(room.enabled("Record") && !room.has_bar());
        // Both keys go down in one frame: the page was never drawn when Play
        // comes. The harness gives each event of its queue a frame of its
        // own, so these two go straight into the input of the next frame.
        for pressed in [true, false] {
            for key in [Key::Num8, Key::Space] {
                let (physical_key, repeat, modifiers) = (None, false, Modifiers::NONE);
                room.w.input_mut().events.push(Event::Key { key, physical_key, pressed, repeat, modifiers });
            }
            room.step();
        }
        room.draw(30);
        // The song plays on the output that this window begins with, S/PDIF.
        assert!(room.has_bar() && !room.enabled("Play") && room.enabled("Stop"));
        assert_eq!(room.bench.moves(), []);
        press(&mut room.w, Key::Space);
        room.until("the end", |room| room.enabled("Play"));
        assert_eq!(room.bench.moves(), []);
    });
}

/// The recorder keeps the bar on the page of the Tracker while Stop has to
/// reach it: it runs, the song of ARRANGE runs with it, it records, it asks
/// before recording, or a pass to it is cued.
#[test]
fn the_recorder_keeps_the_bar_while_stop_has_to_reach_it() {
    alone("the_recorder_keeps_the_bar_while_stop_has_to_reach_it", file_and_null, |dir| {
        let mut room = Room::connected(dir);
        room.bench.kick(0, 0);
        room.click("RCA line");
        let runs: [(&str, Seen); 5] = [
            ("it plays", |s| (s.link, s.motion) = (Status::Online, Motion::Playing)),
            ("it winds", |s| (s.link, s.motion) = (Status::Online, Motion::Shuttling)),
            ("the song of ARRANGE", |s| {
                online(s);
                s.session.playback = Playback::Playing;
            }),
            ("it records", |s| {
                online(s);
                s.record = Record::Sent;
            }),
            // It does not answer, and Stop goes out all the same.
            ("it is silent, and its clock said that it plays", |s| {
                (s.link, s.device_known, s.motion) = (Status::Silent, true, Motion::Playing)
            }),
        ];
        for (what, seen) in runs {
            room.bench.seen(online);
            room.draw(30);
            assert!(room.has_bar(), "before {what}");
            room.bench.seen(seen);
            room.draw(30);
            room.bench.moves();
            assert!(!room.has_bar() && room.enabled("Stop"), "{what}");
            // While the recorder records, the page lets no song start at all.
            let free = room.enabled("Play mix");
            assert_eq!(free, what != "it records", "{what}");
            press(&mut room.w, Key::S);
            assert_eq!(room.bench.moves(), [transport(Mmc::Stop)], "{what}");
            room.draw(10);
            let silent = room.enabled("Play mix") == free && room.local().heard.is_none();
            assert!(silent, "{what}: the Tracker does not start");
        }
        // The question before recording is asked in the bar of the recorder.
        room.bench.seen(|state| {
            let (number, pass, held) = (1, None, None);
            online(state);
            state.question = Some(Question { number, pass, held, checking: false, answered: false });
        });
        room.until("the question", |room| room.shows("Reading from the recorder which tracks are armed."));
        assert!(!room.has_bar() && room.shows("Cancel"));
        // So is the pass that is cued: Play and Stop are the recorder's then.
        room.bench.seen(online);
        room.draw(30);
        assert!(room.has_bar());
        room.click("Cue pair");
        room.draw(60);
        room.bench.moves();
        assert!(!room.has_bar() && room.enabled("Record"));
        press(&mut room.w, Key::P);
        assert_eq!(room.bench.moves(), [transport(Mmc::Play)]);
        room.click("Release output");
        room.until("the end of the cue", |room| room.has_bar());
        press(&mut room.w, Key::S);
        assert_eq!(room.bench.moves(), []);
    });
}

/// A recorder that did not show that it stands still may run. The bar is the
/// Tracker's then too, and Play plays here. But Stop is for the recorder as
/// well, as long as a Stop can reach it.
#[test]
fn stop_reaches_a_recorder_that_may_run() {
    alone("stop_reaches_a_recorder_that_may_run", pipe_and_null, |dir| {
        Tap::make(dir);
        let mut tap = Tap::open(dir);
        let mut read = || _ = tap.drain(1 << 14);
        let mut room = Room::connected(dir);
        room.bench.seen(online);
        two_bars(&mut room);
        let stop = [transport(Mmc::Stop)];
        let unsure: [(&str, Seen); 5] = [
            // Nobody asks where it is while other reads wait.
            ("it stood still, and its settings are read now", |s| {
                online(s);
                s.reading = true;
            }),
            ("it does not answer", |s| (s.link, s.device_known) = (Status::Silent, true)),
            ("it did not say yet whether it moves", |s| s.link = Status::Online),
            ("Stop was sent, and it did not show that it obeyed", |s| {
                (s.link, s.motion) = (Status::Online, Motion::Stopped)
            }),
            ("punch out was sent, and it does not answer", |s| {
                (s.link, s.device_known, s.record) = (Status::Silent, true, Record::OutSent)
            }),
        ];
        for (what, seen) in unsure {
            // It stands still for sure: Stop has nothing to do while no song plays here.
            room.bench.seen(online);
            room.draw(30);
            assert!(room.has_bar() && !room.enabled("Stop"), "{what}");
            press(&mut room.w, Key::S);
            assert_eq!(room.bench.moves(), [], "{what}");
            room.bench.seen(seen);
            room.draw(30);
            assert!(room.has_bar() && room.enabled("Stop") && room.enabled("Play"), "{what}");
            press(&mut room.w, Key::S);
            assert_eq!(room.bench.moves(), stop, "{what}: S");
            room.click("Stop");
            assert_eq!(room.bench.moves(), stop, "{what}: the button");
            // Play is the Tracker's all the same. Stop ends the song here too.
            press(&mut room.w, Key::Space);
            room.until("the song", |room| {
                read();
                room.local().heard.is_some()
            });
            assert_eq!(room.bench.moves(), [], "{what}: Play");
            press(&mut room.w, Key::Space);
            room.until("the end", |room| {
                read();
                room.enabled("Play mix")
            });
            assert_eq!(room.bench.moves(), stop, "{what}: Stop with the song");
        }
        // Without a connection no Stop reaches it. The bar is the Tracker's
        // then, whatever was known before, and it sends nothing.
        let lost: [(&str, Seen); 2] = [
            ("the song of ARRANGE", |s| (s.link, s.session.playback) = (Status::Lost, Playback::Playing)),
            ("a recorder that played", |s| {
                (s.link, s.device_known, s.motion) = (Status::Lost, true, Motion::Playing)
            }),
        ];
        for (what, seen) in lost {
            room.bench.seen(seen);
            room.draw(30);
            assert!(room.has_bar() && room.enabled("Play") && !room.enabled("Stop"), "{what}");
            press(&mut room.w, Key::S);
            assert_eq!(room.bench.moves(), [], "{what}");
        }
    });
}

/// The two bars change places while the mouse is down. A press that began on
/// a button of one bar is no click on a button of the other.
#[test]
fn a_press_in_one_bar_is_no_click_in_the_other() {
    alone("a_press_in_one_bar_is_no_click_in_the_other", file_and_null, |dir| {
        let mut room = Room::connected(dir);
        room.bench.kick(0, 0);
        room.click("RCA line");
        let plays: Seen = |s| (s.link, s.motion) = (Status::Online, Motion::Playing);
        // Stop of the Tracker can be pressed while the recorder may run.
        let may_run: Seen = |s| s.link = Status::Online;
        let cases: [(&str, Seen, Seen); 4] = [
            ("Play", online, plays),
            ("Stop", may_run, plays),
            ("Fast forward", plays, online),
            ("Rewind", plays, may_run),
        ];
        for (name, before, after) in cases {
            room.bench.seen(before);
            room.draw(30);
            let pos = room.w.get_by_label(name).rect().center();
            let button = |pressed| {
                let (button, modifiers) = (PointerButton::Primary, Modifiers::NONE);
                Event::PointerButton { pos, button, pressed, modifiers }
            };
            room.w.event(Event::PointerMoved(pos));
            room.w.event(button(true));
            room.step();
            room.bench.moves();
            room.bench.seen(after);
            room.step();
            room.step();
            room.w.event(button(false));
            room.draw(40);
            assert_eq!(room.bench.moves(), [], "a press on {name}");
            assert!(!room.shows("Preview on") && room.enabled("Play mix"), "a press on {name}");
        }
    });
}

/// The gamepad follows the bar. On the page of the Tracker its Play / Stop
/// starts and stops the song here, and its locators move no recorder.
#[test]
fn the_gamepad_follows_the_bar_of_the_tracker() {
    alone("the_gamepad_follows_the_bar_of_the_tracker", pipe_and_null, |dir| {
        Tap::make(dir);
        let mut tap = Tap::open(dir);
        let mut read = || _ = tap.drain(1 << 14);
        // Up is Locator 1, down Stop, left Rewind, right Fast forward, and the button Play / Stop.
        fs::write(dir.join("joymap.cfg"), "[1,16,10,11,12,8]\r\n").unwrap();
        // What the kernel gives: a time, a value, a kind and a number.
        let pad = dir.join("gamepad");
        let push = |room: &mut Room, kind: u8, number: u8, value: i16| {
            let mut file = fs::OpenOptions::new().append(true).open(&pad).unwrap();
            for value in [value, 0] {
                let value = value.to_ne_bytes();
                file.write_all(&[0, 0, 0, 0, value[0], value[1], kind, number]).unwrap();
            }
            room.draw(40);
        };
        fs::File::create(&pad).unwrap();
        let mut room = Room::connected(dir);
        room.bench.seen(online);
        two_bars(&mut room);
        room.draw(30);
        room.bench.moves();
        for _ in 0..2 {
            push(&mut room, 1, 0, 1);
            goes_round(&mut room, &mut read);
            assert!(room.shows("Playing"));
            push(&mut room, 1, 0, 1);
            room.until("the end", |room| {
                read();
                room.enabled("Play mix")
            });
        }
        // Locator 1, Rewind and Fast forward.
        for (number, value) in [(1, -32_767), (0, -32_767), (0, 32_767)] {
            push(&mut room, 2, number, value);
        }
        assert_eq!(room.bench.moves(), []);
        // On the other pages they are the recorder's.
        press(&mut room.w, Key::Num1);
        push(&mut room, 2, 1, -32_767);
        push(&mut room, 1, 0, 1);
        assert_eq!(room.bench.moves(), [transport(Mmc::Recall(0)), transport(Mmc::Play)]);
        // The offline window is as it was. Its bar is the Tracker's on every
        // page, and what its gamepad sends is not changed.
        drop(room);
        fs::File::create(&pad).unwrap();
        let mut room = Room::offline(dir);
        room.draw(30);
        room.bench.moves();
        // It has no recorder that may run: Stop is for a song that plays here.
        assert!(room.has_bar() && !room.enabled("Stop"));
        push(&mut room, 2, 1, -32_767);
        assert_eq!(room.bench.moves(), [transport(Mmc::Recall(0))]);
    });
}

/// On the output that stays open for the pads the switch counts for PLAY on
/// the Mikro and for "Play mix", also when it is changed while the song rests.
#[test]
fn loop_song_counts_for_play_on_the_mikro() {
    alone("loop_song_counts_for_play_on_the_mikro", file_and_null, |dir| {
        for offline in [false, true] {
            let mut room = if offline { Room::offline(dir) } else { Room::connected(dir) };
            two_bars(&mut room);
            room.pads();
            fs::rename(dir.join("analog.raw"), dir.join("pads.raw")).unwrap();
            for (turn, mikro) in [true, false, true].into_iter().enumerate() {
                let start = |room: &mut Room| if mikro { room.play() } else { room.click("Play mix") };
                start(&mut room);
                goes_round(&mut room, || ());
                goes_round(&mut room, || ());
                assert!(!room.local().once);
                room.click("Stop audio");
                room.until("the rest", |room| room.local() == OPEN);
                room.click(LOOP_SONG);
                start(&mut room);
                is_over(&mut room, || ());
                assert_eq!(room.local(), OPEN);
                // An edit while it rests, and one while it plays, change nothing about that.
                room.bench.kick(0, 2 + 4 * turn);
                room.draw(30);
                start(&mut room);
                room.until("the song", |room| room.local().heard.is_some());
                room.bench.kick(0, 4 + 4 * turn);
                is_over(&mut room, || ());
                room.click(LOOP_SONG);
            }
            assert!(!dir.join("analog.raw").exists(), "a second output was opened");
        }
    });
}

/// A bar goes round in any case. A single strike and a cue never do.
#[test]
fn loop_song_leaves_a_bar_a_strike_and_a_cue_alone() {
    alone("loop_song_leaves_a_bar_a_strike_and_a_cue_alone", pipe_and_null, |dir| {
        Tap::make(dir);
        let mut tap = Tap::open(dir);
        let mut room = Room::connected(dir);
        two_bars(&mut room);
        room.click("Loop bar");
        for on in [false, true, false] {
            room.click(LOOP_SONG);
            assert_eq!(room.lit(LOOP_SONG), on);
            for (what, half) in [("the second half", true), ("the first half", false)] {
                room.until(what, |room| {
                    tap.drain(1 << 14);
                    room.local().heard.is_some_and(|tick| (tick >= 48) == half)
                });
            }
            assert!(!room.local().once);
        }
        room.click("Stop audio");
        let over = |room: &mut Room, tap: &mut Tap| {
            room.until("the end", |room| {
                tap.drain(1 << 14);
                room.enabled("Play mix")
            });
        };
        over(&mut room, &mut tap);
        room.click("Audition");
        room.until("the strike", |room| {
            tap.drain(1024);
            room.shows("Playing")
        });
        room.click(LOOP_SONG);
        assert!(room.lit(LOOP_SONG));
        over(&mut room, &mut tap);
        room.click("Stereo mix");
        room.click("Cue mix");
        room.until("the cue", |room| {
            tap.drain(1 << 15);
            room.shows("Carrier open")
        });
        for _ in 0..2 {
            room.click(LOOP_SONG);
            tap.drain(1 << 15);
            assert!(!room.shows("A recording pass plays its song once."));
        }
        room.click("Release output");
        over(&mut room, &mut tap);
    });
}

/// Without the recorder ARRANGE plays the Tracker's sounds, so there it is the
/// same switch. With the recorder LOOP belongs to the MIDI song. A connection
/// takes the flag of that one over, so the window without it leaves it off: a
/// MIDI song that goes round does not stop the recorder at its end.
#[test]
fn loop_in_arrange_is_the_same_switch_only_without_the_recorder() {
    alone("loop_in_arrange_is_the_same_switch_only_without_the_recorder", file_and_null, |dir| {
        for offline in [false, true] {
            let mut room = if offline { Room::offline(dir) } else { Room::connected(dir) };
            let midi = |room: &Room| room.bench.state().session.looping;
            assert!(room.lit(LOOP_SONG) && !midi(&room));
            press(&mut room.w, Key::Num6);
            assert_eq!(room.lit(LOOP), offline);
            room.click(LOOP);
            assert_eq!((room.lit(LOOP), midi(&room)), (!offline, !offline));
            press(&mut room.w, Key::Num8);
            assert_eq!(room.lit(LOOP_SONG), !offline);
            room.click(LOOP_SONG);
            assert_eq!((room.lit(LOOP_SONG), midi(&room)), (offline, !offline));
            press(&mut room.w, Key::Num6);
            assert!(room.lit(LOOP));
            for on in [false, true] {
                room.click(LOOP);
                assert_eq!((room.lit(LOOP), midi(&room)), (on, on && !offline));
            }
        }
    });
}

#[test]
fn loop_song_is_kept_for_the_next_start() {
    alone("loop_song_is_kept_for_the_next_start", file_and_null, |dir| {
        let file = dir.join("settings.json");
        let kept = || -> serde_json::Value {
            fs::read(&file).map_or(serde_json::Value::Null, |text| serde_json::from_slice(&text).unwrap())
        };
        for offline in [false, true] {
            _ = fs::remove_file(&file);
            for on in [true, false, true] {
                let mut room = Room::started(dir, offline, false);
                press(&mut room.w, Key::Num8);
                room.draw(30);
                assert_eq!(room.lit(LOOP_SONG), on, "offline {offline}");
                room.click(LOOP_SONG);
                room.until("the settings", |_| kept()["tracker_loop"] == !on);
                // It is no choice of an output.
                assert_eq!(kept()["output"]["route"], serde_json::Value::Null);
            }
        }
        // The switch of ARRANGE is kept too where it is the same one.
        let mut room = Room::started(dir, true, false);
        press(&mut room.w, Key::Num6);
        room.draw(30);
        assert!(!room.lit(LOOP));
        room.click(LOOP);
        room.until("the settings", |_| kept()["tracker_loop"] == true);
    });
}

/// PLAY on the Mikro: the song from its first step, and again after its end.
fn round_and_round(room: &mut Room) {
    room.draw(30);
    assert_eq!(room.local(), OPEN);
    room.play();
    room.until("the first bar", |room| room.local().heard.is_some_and(|tick| tick < 48));
    assert_eq!(room.local().span, Some((0, 192)));
    room.until("the second bar", |room| room.local().heard.expect("the song ended") >= 96);
    room.until("the first bar again", |room| room.local().heard.expect("the song ended") < 48);
    room.play();
    room.until("the rest", |room| room.local() == OPEN);
    room.draw(30);
}

/// Three line outputs. The name of each one begins with the one before.
fn three_names(dir: &Path) -> String {
    format!(
        "{}pcm.defaultx {{ {} }}\npcm.defaultxy {{ {} }}\n",
        file_and_null(dir),
        into(&dir.join("x.raw")),
        into(&dir.join("xy.raw"))
    )
}

#[test]
fn a_name_that_is_typed_opens_nothing_until_it_is_done() {
    alone("a_name_that_is_typed_opens_nothing_until_it_is_done", three_names, |dir| {
        let (analog, x, xy) = (dir.join("analog.raw"), dir.join("x.raw"), dir.join("xy.raw"));
        let mut room = Room::connected(dir);
        room.bench.kick(0, 0);
        room.click("RCA line");
        room.pads();
        room.w.get_by_label("PCM name").focus();
        room.w.run_steps(2);
        room.w.get_by_label("PCM name").type_text("x");
        // The open output stays, and the one with half of the name does not open.
        assert!(room.grows(&analog) && room.local().open && !x.exists());
        room.w.get_by_label("PCM name").type_text("y");
        assert!(room.grows(&analog) && !xy.exists());
        press(&mut room.w, Key::Enter);
        room.until("the output", |room| room.local().open && xy.exists());
        assert!(!room.grows(&analog) && !x.exists());

        // A click on a start means the name as it is now.
        room.w.get_by_label("PCM name").focus();
        room.w.run_steps(2);
        press(&mut room.w, Key::Backspace);
        assert!(room.grows(&xy) && !x.exists());
        room.w.get_by_label("Loop bar").click_accesskit();
        room.until("the bar", |room| room.local().span == Some((0, 96)));
        assert!(x.exists());
        room.click("Stop audio");
        room.until("the output for the pads", |room| room.local() == OPEN);

        // Nothing is open, and half of a name opens nothing.
        room.no_pads();
        room.name("defaultx");
        fs::remove_file(&x).unwrap();
        room.bench.touch(Button::PadMode);
        room.draw(100);
        assert!(!x.exists() && !room.local().open);
        // The field is gone with its page, and nobody types any more.
        room.w.get_by_label_contains("ARRANGE").click_accesskit();
        room.until("the output", |room| room.local().open);
        assert!(x.exists());
    });
}

#[test]
fn the_sink_never_waits_and_loses_nothing() {
    alone("the_sink_never_waits_and_loses_nothing", file_and_null, |dir| {
        let analog = dir.join("analog.raw");
        let mut room = Room::connected(dir);
        room.click("RCA line");
        room.pads();
        room.draw(60);
        let expected = strike_with(&Kit::default());
        let from = size(&analog);
        // The link has the engine, and no window is drawn meanwhile.
        let (sounds, (done, told)) = (room.sounds.clone(), mpsc::channel());
        let table = room.bench.0.lock().unwrap();
        let hand = spawn(move || {
            assert!(sounds.play(0, Step::brush(0).key, 100));
            // The link says this at every look. Another desk lets go of what
            // this output never had.
            for _ in 0..50 {
                assert!(sounds.song(false));
                assert!(sounds.play(5, 41, 0));
                assert_eq!(sounds.at(Instant::now()), OPEN);
                sleep(Duration::from_millis(5));
            }
            assert!(sounds.song(true));
            done.send(()).unwrap();
        });
        told.recv_timeout(Duration::from_secs(5)).expect("the sink waits for the engine or the window");
        drop(table);
        hand.join().unwrap();
        room.until("the strike", |_| sound(&samples(&analog, from)).len() > expected.len());
        assert!(sound(&samples(&analog, from)).starts_with(&expected), "the strike changed");
        // The song was told to play after all of that, and it plays.
        room.until("the song", |room| room.local().heard.is_some());
        // The window is gone, and the link still has the sink.
        drop(room.w);
        let end = Instant::now() + Duration::from_secs(5);
        while room.sounds.at(Instant::now()).open {
            assert!(Instant::now() < end, "the output outlives its window");
            sleep(Duration::from_millis(5));
        }
        assert!(!room.sounds.play(0, Step::brush(0).key, 100));
        room.sounds.play(0, Step::brush(0).key, 0);
        room.sounds.song(false);
        assert_eq!(room.sounds.at(Instant::now()).span, None);
    });
}

/// Two S/PDIF outputs, a line output with another name, and the desktop with
/// its screens. Each writes to a file of its own.
fn all_outputs(dir: &Path) -> String {
    let desktop = format!(
        "@args [ NODE PERIOD_BYTES BUFFER_BYTES ] @args.NODE {{ type string default \"none\" }} \
        @args.PERIOD_BYTES {{ type integer default 0 }} @args.BUFFER_BYTES {{ type integer default 0 }} \
        type file slave.pcm \"null\" format \"raw\" file {{ @func concat strings [ \"{}/\" $NODE \".raw\" ] }}",
        dir.display()
    );
    let more = [
        ("spdif", into(&dir.join("spdif.raw"))),
        ("other", into(&dir.join("other.raw"))),
        ("pipewire", desktop),
    ];
    let more =
        more.map(|(name, pcm)| format!("pcm.{name} {{ {pcm} hint {{ show on description \"{name}\" }} }}\n"));
    two_files(dir) + &more.concat()
}

/// The same with one S/PDIF output.
fn one_of_each(dir: &Path) -> String {
    all_outputs(dir).replace("pcm.spdif", "pcm.another")
}

/// The desktop has these screens from now on. A scan of them lasts so long, and
/// the file `scans` is there meanwhile. The file `count` has a line for each.
fn screens(dir: &Path, names: &[&str], seconds: f32) {
    let nodes = names.iter().map(|name| {
        serde_json::json!({ "type": "PipeWire:Interface:Node", "info": { "state": "idle", "props": {
            "media.class": "Audio/Sink",
            "node.name": format!("out.hdmi-{name}"),
            "node.nick": format!("Screen {name}"),
        } } })
    });
    let bin = dir.join("bin");
    fs::create_dir_all(&bin).unwrap();
    // A scan that runs just now goes on with the files that it has.
    let place = |name: &str, text: String| {
        let new = bin.join("new");
        fs::write(&new, text).unwrap();
        fs::set_permissions(&new, fs::Permissions::from_mode(0o755)).unwrap();
        fs::rename(new, bin.join(name)).unwrap();
    };
    place("graph.json", serde_json::Value::from_iter(nodes).to_string());
    let [graph, scans, count] = ["graph.json", "scans", "count"].map(|name| bin.join(name));
    let (graph, scans, count) = (graph.display(), scans.display(), count.display());
    // Two can run at once: one for the window, and one before a screen opens.
    let text = format!(
        "#!/bin/sh\n: > '{scans}'; echo >> '{count}'; sleep {seconds}; cat '{graph}'; rm -f '{scans}'\n"
    );
    place("pw-dump", text);
}

/// What is kept of the output. Null: nothing was written yet.
fn output(dir: &Path) -> serde_json::Value {
    let Ok(text) = fs::read(dir.join("settings.json")) else { return serde_json::Value::Null };
    serde_json::from_slice::<serde_json::Value>(&text).unwrap()["output"].take()
}

/// These choices, and none beside them.
fn chosen(parts: serde_json::Value) -> serde_json::Value {
    let mut all = serde_json::json!({
        "route": null, "spdif": null, "line": null, "rate": null, "display": null, "hdmi_rate": null
    });
    all.as_object_mut().unwrap().extend(parts.as_object().unwrap().clone());
    all
}

fn screen(name: &str) -> serde_json::Value {
    let pcm = format!("pipewire:NODE=out.hdmi-{name},PERIOD_BYTES=16384,BUFFER_BYTES=81920");
    serde_json::json!({ "label": format!("Screen {name}"), "pcm": pcm })
}

/// In both windows the pads sound through the output that was chosen in the
/// window before. Nobody touches anything for that.
#[test]
fn the_output_that_was_chosen_is_used_after_a_restart() {
    alone("the_output_that_was_chosen_is_used_after_a_restart", all_outputs, |dir| {
        screens(dir, &["a", "b"], 0.0);
        let (pcm, hdmi) = ("PCM name", "HDMI output");
        let ways: [(&[&str], _, _, _, _); 6] = [
            (
                &["RCA line"],
                "analog",
                (pcm, "default"),
                "44100 Hz",
                serde_json::json!({ "route": "line", "line": "default" }),
            ),
            (
                &["RCA line", "Sample rate", "48000 Hz", "ALSA output", "other"],
                "other",
                (pcm, "other"),
                "48000 Hz",
                serde_json::json!({ "route": "line", "line": "other", "rate": 48000 }),
            ),
            (
                &["S/PDIF", "ALSA output", "spdif", "Sample rate", "32000 Hz"],
                "spdif",
                (pcm, "spdif"),
                "32000 Hz",
                serde_json::json!({ "route": "spdif", "spdif": "spdif", "rate": 32000 }),
            ),
            // Each way has a name of its own, in the file as in the window.
            (
                &["S/PDIF", "ALSA output", "iec958", "RCA line"],
                "analog",
                (pcm, "default"),
                "44100 Hz",
                serde_json::json!({ "route": "line", "spdif": "iec958", "line": "default" }),
            ),
            (
                &["HDMI", hdmi, "Screen b"],
                "out.hdmi-b",
                (hdmi, "Screen b"),
                "48000 Hz",
                serde_json::json!({ "route": "hdmi", "display": screen("b") }),
            ),
            (
                &["HDMI", hdmi, "Screen a", "Sample rate", "44100 Hz"],
                "out.hdmi-a",
                (hdmi, "Screen a"),
                "44100 Hz",
                serde_json::json!({ "route": "hdmi", "display": screen("a"), "hdmi_rate": 44100 }),
            ),
        ];
        for offline in [false, true] {
            for (clicks, file, (field, name), rate, parts) in &ways {
                let what = format!("{clicks:?}, offline {offline}");
                let mut room = Room::started(dir, offline, false);
                press(&mut room.w, Key::Num8);
                for click in *clicks {
                    room.until("end of the scan", |room| !room.shows("Scanning"));
                    if *click == "HDMI" {
                        room.way(click);
                    } else {
                        room.click(click);
                    }
                }
                let parts = chosen(parts.clone());
                room.until(&what, |_| output(dir) == parts);
                drop(room);

                let file = dir.join(format!("{file}.raw"));
                // The other window goes on with it too.
                for offline in [offline, !offline] {
                    _ = fs::remove_file(&file);
                    let mut room = Room::started(dir, offline, true);
                    room.until(&what, |room| room.local().open && file.exists());
                    let from = size(&file);
                    assert!(room.strike());
                    room.until("the strike", |_| loud(&file, from));
                    press(&mut room.w, Key::Num8);
                    let has = (room.value(field), room.value("Sample rate"));
                    assert_eq!(has, ((*name).into(), (*rate).into()), "{what}");
                    assert_eq!(output(dir), parts, "{what}: nothing was chosen");
                }
                fs::remove_file(dir.join("settings.json")).unwrap();
            }
        }

        // Without an S/PDIF output the window takes HDMI, unless it has a choice.
        sleep(Duration::from_millis(1100));
        let config = all_outputs(dir).replace("pcm.iec958", "pcm.one").replace("pcm.spdif", "pcm.two");
        fs::write(dir.join("alsa.conf"), config).unwrap();
        let mut room = Room::started(dir, false, false);
        press(&mut room.w, Key::Num8);
        room.until("HDMI", |room| room.local().why.as_deref() == Some("Select a display under Stereo out"));
        drop(room);
        fs::write(dir.join("settings.json"), r#"{"output": {"route": "line"}}"#).unwrap();
        let analog = dir.join("analog.raw");
        fs::remove_file(&analog).unwrap();
        let mut room = Room::started(dir, false, true);
        room.until("the line output", |room| room.local().open && analog.exists());
    });
}

/// It uses the only S/PDIF output, or the only screen. That is no choice of
/// the user.
#[test]
fn what_the_window_chose_by_itself_is_not_kept() {
    alone("what_the_window_chose_by_itself_is_not_kept", one_of_each, |dir| {
        screens(dir, &["a"], 0.0);
        for (offline, file, click, rate, kept) in [
            (
                false,
                "digital.raw",
                "S/PDIF",
                "rate",
                serde_json::json!({ "route": "spdif", "spdif": "iec958" }),
            ),
            (
                true,
                "out.hdmi-a.raw",
                "HDMI",
                "hdmi_rate",
                serde_json::json!({ "route": "hdmi", "display": screen("a") }),
            ),
        ] {
            let mut room = Room::started(dir, offline, true);
            room.until("the output", |room| room.local().open && dir.join(file).exists());
            press(&mut room.w, Key::Num8);
            room.click("Scan");
            if !offline {
                // Somebody is in the field, and changes nothing.
                room.w.get_by_label("PCM name").focus();
                room.w.run_steps(2);
                press(&mut room.w, Key::Enter);
            }
            room.draw(200);
            assert!(!dir.join("settings.json").exists(), "{file}: {}", output(dir));
            // The rate is a choice for itself.
            room.click("Sample rate");
            room.click("48000 Hz");
            room.until("the rate", |_| output(dir) == chosen(serde_json::json!({ rate: 48000 })));
            // With a click it is the output of the user, as it is shown there.
            room.click(click);
            let mut all = chosen(kept);
            all[rate] = 48000.into();
            room.until("the choice", |_| output(dir) == all);
            drop(room);
            fs::remove_file(dir.join("settings.json")).unwrap();
        }

        // Who empties the field leaves the name to the window. What it finds
        // then is not the user's, also when somebody is in the field again.
        let mut room = Room::started(dir, false, false);
        press(&mut room.w, Key::Num8);
        room.name("");
        press(&mut room.w, Key::Backspace);
        press(&mut room.w, Key::Enter);
        let none = chosen(serde_json::json!({ "route": "spdif" }));
        room.until("no name", |_| output(dir) == none);
        room.click("Scan");
        assert_eq!(room.value("PCM name"), "iec958");
        room.w.get_by_label("PCM name").focus();
        room.w.run_steps(2);
        press(&mut room.w, Key::Enter);
        room.draw(200);
        assert_eq!(output(dir), none);
        drop(room);
        fs::remove_file(dir.join("settings.json")).unwrap();

        // The click looks for the screens, and what it finds belongs to it.
        let mut room = Room::started(dir, false, false);
        press(&mut room.w, Key::Num8);
        room.click("HDMI");
        let all = chosen(serde_json::json!({ "route": "hdmi", "display": screen("a") }));
        room.until("the screen", |_| output(dir) == all);
        drop(room);

        // With no screen it is HDMI alone. One that comes later is used, and it
        // is not written down: the window found it.
        let only = chosen(serde_json::json!({ "route": "hdmi" }));
        for twice in [false, true] {
            fs::remove_file(dir.join("settings.json")).unwrap();
            screens(dir, &[], 0.0);
            let mut room = Room::started(dir, false, false);
            press(&mut room.w, Key::Num8);
            room.click("HDMI");
            room.until("HDMI", |_| output(dir) == only);
            room.until("a window at rest", |room| repaint(room) > Duration::from_secs(60));
            if twice {
                room.click("HDMI");
            }
            screens(dir, &["a"], 0.0);
            room.click("Scan");
            room.until("the screen", |room| room.value("HDMI output") == "Screen a");
            room.draw(100);
            assert_eq!(output(dir), only, "twice {twice}");
            drop(room);
            let mut room = Room::started(dir, false, false);
            press(&mut room.w, Key::Num8);
            room.until("the screen", |room| room.value("HDMI output") == "Screen a");
            assert_eq!(output(dir), only);
        }
    });
}

#[test]
fn half_of_a_name_is_not_kept() {
    alone("half_of_a_name_is_not_kept", three_names, |dir| {
        let line = |name: &str| chosen(serde_json::json!({ "route": "line", "line": name }));
        let mut room = Room::started(dir, false, false);
        press(&mut room.w, Key::Num8);
        room.click("RCA line");
        room.until("the line output", |_| output(dir) == line("default"));
        // ALSA lists none of these names. Only a whole one is missed, and
        // `default` never.
        let missed = |room: &Room| room.shows("ALSA does not list");
        assert!(!missed(&room));
        room.name("defaultx");
        room.draw(200);
        assert!(!missed(&room));
        assert_eq!(output(dir), line("default"));
        // The window ends, and the half of the name with it.
        drop(room);
        assert_eq!(output(dir), line("default"));
        let mut room = Room::started(dir, false, false);
        press(&mut room.w, Key::Num8);
        room.name(" defaultxy ");
        press(&mut room.w, Key::Enter);
        room.until("the whole name", |_| output(dir) == line("defaultxy"));
        // Escape and a click beside the field leave the name as it is shown.
        room.name("one");
        press(&mut room.w, Key::Escape);
        room.until("the name before Escape", |_| output(dir) == line("one"));
        assert_eq!(room.value("PCM name"), "one");
        room.name("two");
        room.click("Kick row 1");
        room.until("the name before a click", |_| output(dir) == line("two"));
        // Who goes to another page meanwhile did not end it.
        room.name("three");
        room.click("MIXER page (1)");
        room.draw(200);
        assert_eq!(output(dir), line("two"));
        press(&mut room.w, Key::Num8);
        room.name(" defaultxy ");
        press(&mut room.w, Key::Enter);
        room.until("the whole name", |_| output(dir) == line("defaultxy"));
        assert!(room.shows("ALSA does not list defaultxy now. It is used as soon as it opens."));
        // An empty field names nothing. Then the program has its own again.
        room.name(" ");
        press(&mut room.w, Key::Enter);
        room.until("no name", |_| output(dir) == chosen(serde_json::json!({ "route": "line" })));
        assert!(!missed(&room));
        drop(room);
        let mut room = Room::started(dir, false, false);
        press(&mut room.w, Key::Num8);
        assert_eq!(room.value("PCM name"), "default");
        drop(room);

        // None of these can be chosen in the window, so it does not use them.
        let odd = r#"{"output": {"line": " ", "spdif": "", "rate": 12345, "hdmi_rate": 1}}"#;
        for (offline, rate) in [(false, "44100 Hz"), (true, "48000 Hz")] {
            fs::write(dir.join("settings.json"), odd).unwrap();
            let mut room = Room::started(dir, offline, false);
            press(&mut room.w, Key::Num8);
            assert_eq!(room.value("Sample rate"), rate);
            room.click("S/PDIF");
            assert_eq!(
                (room.value("PCM name"), room.value("Sample rate")),
                ("iec958".into(), "44100 Hz".into())
            );
            room.click("RCA line");
            assert_eq!(room.value("PCM name"), "default");
        }
    });
}

/// The keyboard with the S/PDIF output was unplugged. The other one that is
/// there is not used instead of it.
#[test]
fn an_output_that_is_gone_is_named_and_used_when_it_is_back() {
    alone("an_output_that_is_gone_is_named_and_used_when_it_is_back", all_outputs, |dir| {
        let (gone, other) = (dir.join("spdif.raw"), dir.join("digital.raw"));
        let config = all_outputs(dir);
        let kept = r#"{"output": {"route": "spdif", "spdif": "spdif"}}"#;
        fs::write(dir.join("settings.json"), kept).unwrap();
        for offline in [false, true] {
            // ALSA reads the file again when it has another time.
            sleep(Duration::from_millis(1100));
            fs::write(dir.join("alsa.conf"), config.replace("pcm.spdif", "pcm.nothing")).unwrap();
            let mut room = Room::started(dir, offline, true);
            room.until("the reason", |room| room.local().why.is_some());
            let why = room.local().why.unwrap();
            assert!(why.starts_with("spdif is not listed now. "), "{why}");
            room.play();
            assert_eq!(room.bench.message(), Some(why.clone()));
            press(&mut room.w, Key::Num8);
            let line = "ALSA does not list spdif now. It is used as soon as it opens.";
            assert!(room.shows(line) && room.shows(&why));
            room.draw(300);
            assert!(!room.local().open && !gone.exists() && !other.exists(), "offline {offline}");

            // It is plugged in again.
            sleep(Duration::from_millis(1100));
            fs::write(dir.join("alsa.conf"), &config).unwrap();
            room.until("the output", |room| room.local().open && gone.exists());
            room.until("end of the complaint", |room| !room.shows(line) && !room.shows(&why));
            assert!(!other.exists());
            assert_eq!(fs::read_to_string(dir.join("settings.json")).unwrap(), kept, "nothing was chosen");
            drop(room);
            fs::remove_file(&gone).unwrap();
        }

        // Without PAD MODE nothing opens it. The window sees that it is back.
        sleep(Duration::from_millis(1100));
        fs::write(dir.join("alsa.conf"), config.replace("pcm.spdif", "pcm.nothing")).unwrap();
        let mut room = Room::started(dir, false, false);
        press(&mut room.w, Key::Num8);
        room.until("the complaint", |room| room.shows("ALSA does not list spdif now."));
        // Between two looks the window rests, and wakes for the next one. When
        // it looks it does not wait that long.
        let mut rests = 0;
        room.until("a rest between two looks", |room| {
            let rest = (Duration::from_secs(1)..Duration::from_secs(5)).contains(&repaint(room));
            rests = if rest { rests + 1 } else { 0 };
            rests == 3
        });
        room.until("the next look", |room| repaint(room) <= Duration::from_millis(40));
        // A look that fails is told, and it is not the last one.
        sleep(Duration::from_millis(1100));
        fs::write(dir.join("alsa.conf"), "pcm.default {").unwrap();
        room.until("the fault", |room| room.shows("snd_device_name_hint"));
        sleep(Duration::from_millis(1100));
        fs::write(dir.join("alsa.conf"), &config).unwrap();
        room.until("end of the complaint", |room| !room.shows("ALSA does not list"));
        assert!(!gone.exists() && !other.exists());

        // It goes while the program runs. The pads want it then.
        sleep(Duration::from_millis(1100));
        fs::write(dir.join("alsa.conf"), config.replace("pcm.spdif", "pcm.nothing")).unwrap();
        room.bench.touch(Button::PadMode);
        room.until("the reason", |room| room.local().why.is_some());
        // The name is there from the first time on.
        let why = room.local().why.unwrap();
        assert!(why.starts_with("spdif is not listed now. "), "{why}");
        assert!(!gone.exists() && !other.exists());
    });
}

/// ALSA does not list each output that it can open. While such a one is open the
/// window does not say that it is missed.
#[test]
fn an_output_that_is_open_is_not_missed() {
    let hidden =
        |dir: &Path| all_outputs(dir) + &format!("pcm.hidden {{ {} }}\n", into(&dir.join("hidden.raw")));
    alone("an_output_that_is_open_is_not_missed", hidden, |dir| {
        let kept = r#"{"output": {"route": "line", "line": "hidden"}}"#;
        fs::write(dir.join("settings.json"), kept).unwrap();
        for offline in [false, true] {
            let mut room = Room::started(dir, offline, false);
            press(&mut room.w, Key::Num8);
            let line = "ALSA does not list hidden now. It is used as soon as it opens.";
            assert!(room.shows(line));
            room.bench.touch(Button::PadMode);
            room.until("the output", |room| room.local().open);
            room.draw(100);
            assert!(!room.shows("ALSA does not list"), "offline {offline}");
            room.bench.touch(Button::PadMode);
            room.bench.touch(Button::Select);
            room.until("its end", |room| !room.local().open);
            room.until("the line", |room| room.shows(line));
        }
    });
}

/// So it is with a screen. The window looks for it from time to time, and
/// nobody has to wait for that.
#[test]
fn a_screen_that_is_gone_is_named_and_used_when_it_is_back() {
    alone("a_screen_that_is_gone_is_named_and_used_when_it_is_back", all_outputs, |dir| {
        let (gone, other) = (dir.join("out.hdmi-b.raw"), dir.join("out.hdmi-a.raw"));
        let kept = serde_json::json!({ "output": { "route": "hdmi", "display": screen("b") } }).to_string();
        let why = "Screen b is not connected";
        let line = "Screen b is not connected. It is used as soon as it is back.";
        let names = |room: &Room| room.local().why.as_deref() == Some(why);
        for offline in [false, true] {
            fs::write(dir.join("settings.json"), &kept).unwrap();
            screens(dir, &["a"], 0.0);
            let mut room = Room::started(dir, offline, true);
            room.bench.kick(0, 0);
            room.until("the reason", names);
            press(&mut room.w, Key::Num8);
            assert!(room.shows(line), "offline {offline}");
            // A look takes a while. The reason stays the same meanwhile, and
            // the list of the screens can be used.
            screens(dir, &["a"], 0.5);
            let looks = |_: &Room| dir.join("bin/scans").exists();
            let end = Instant::now() + Duration::from_millis(1500);
            while Instant::now() < end {
                room.step();
                assert!(names(&room) && room.shows(line));
                assert!(room.enabled("HDMI output") && room.enabled("Scan"));
                assert_eq!(room.value("HDMI output"), "Choose HDMI display");
            }
            room.until("the end of a look", |room| !looks(room));
            room.until("the next look", looks);
            room.click("Play mix");
            room.until("the answer", |room| {
                room.w.query_all_by_label("Screen b is not connected.").next().is_some()
            });
            // Who clicks Scan meanwhile waits for it, and sees that.
            room.until("the end of a look", |room| !looks(room));
            room.until("the next look", looks);
            room.click("Scan");
            assert_eq!(room.local().why.as_deref(), Some("Scanning for HDMI…"));
            assert!(!room.enabled("HDMI output") && !room.enabled("Scan"));
            room.until("the reason", names);
            assert!(!room.local().open && !other.exists());
            screens(dir, &["a", "b"], 0.0);
            room.until("the screen", |room| room.local().open && gone.exists());
            assert!(!room.shows(why) && !other.exists());
            assert_eq!(fs::read_to_string(dir.join("settings.json")).unwrap(), kept, "nothing was chosen");

            // Who clicks HDMI now means the screen that is shown as missing.
            screens(dir, &["a"], 0.0);
            room.click("Scan");
            room.until("the reason", names);
            let only = r#"{"output": {"route": "line", "line": "default"}}"#;
            fs::write(dir.join("settings.json"), only).unwrap();
            room.way("HDMI");
            let all = serde_json::json!({ "route": "hdmi", "line": "default", "display": screen("b") });
            room.until("the choice", |_| output(dir) == chosen(all.clone()));
            assert!(names(&room) && !other.exists());
            // The sample rate of HDMI is a choice for itself.
            fs::write(dir.join("settings.json"), only).unwrap();
            room.click("Sample rate");
            room.click("44100 Hz");
            let all = serde_json::json!({ "route": "line", "line": "default", "hdmi_rate": 44100 });
            room.until("the rate", |_| output(dir) == chosen(all.clone()));
            screens(dir, &["a", "b"], 0.0);
            room.until("the screen", |room| room.local().open);

            // It goes away while the program runs, and comes back. For the
            // pads the window looks for it on each page.
            screens(dir, &["a"], 0.0);
            room.click("Scan");
            room.until("the reason", names);
            assert!(room.shows(line) && !room.shows("Choose an output"));
            press(&mut room.w, Key::Num1);
            screens(dir, &["a", "b"], 0.0);
            room.until("the screen", |room| room.local().open);
            assert!(!other.exists());
            press(&mut room.w, Key::Num8);

            // Another one is chosen instead of it, also while the window looks.
            screens(dir, &["a"], 0.5);
            room.click("Scan");
            room.until("the reason", names);
            room.until("the next look", looks);
            room.click("HDMI output");
            room.click("Screen a");
            assert!(!room.shows(why));
            room.until("the other screen", |room| room.local().open && other.exists());
            room.until("the choice", |_| output(dir)["display"] == screen("a"));
            drop(room);
            fs::remove_file(&gone).unwrap();
            fs::remove_file(&other).unwrap();
        }

        // Without PAD MODE, and on another page, nobody looks for a screen.
        fs::write(dir.join("settings.json"), &kept).unwrap();
        screens(dir, &["a"], 0.0);
        let mut room = Room::started(dir, true, false);
        room.until("the reason", names);
        press(&mut room.w, Key::Num1);
        room.until("a window at rest", |room| repaint(room) > Duration::from_secs(60));
        // A scan that fails is told, and the next one can find the screen.
        press(&mut room.w, Key::Num8);
        fs::write(dir.join("bin/graph.json"), "nothing").unwrap();
        room.until("the fault", |room| room.shows("PipeWire scan failed."));
        assert!(!room.shows(why) && !names(&room), "nobody knows that");
        screens(dir, &["b"], 0.0);
        room.until("the screen", |room| room.value("HDMI output") == "Screen b");
        assert!(!room.shows("PipeWire scan failed."));
        room.draw(100);
        assert!(!gone.exists() && !other.exists(), "nothing opened it");
        // It is there, and does not open. ALSA has no list of the screens.
        fs::create_dir(&gone).unwrap();
        room.bench.touch(Button::PadMode);
        room.until("the reason", |room| room.local().why.is_some());
        let why = room.local().why.unwrap();
        assert!(!why.contains("listed") && !why.contains("connected"), "{why}");
    });
}

/// Nobody clicks Scan. The window sees by itself that the screen went, when
/// something was to sound there.
#[test]
fn a_screen_that_goes_while_the_program_runs_is_named() {
    alone("a_screen_that_goes_while_the_program_runs_is_named", all_outputs, |dir| {
        let (gone, other) = (dir.join("out.hdmi-b.raw"), dir.join("out.hdmi-a.raw"));
        let file = dir.join("settings.json");
        let output = serde_json::json!({ "route": "hdmi", "display": screen("b") });
        let kept = serde_json::json!({ "output": output, "tracker_loop": false }).to_string();
        let why = "Screen b is not connected";
        let line = "Screen b is not connected. It is used as soon as it is back.";
        // Nobody asked for a scan, so nobody waits for one.
        let scans_for_user = |room: &Room| room.value("HDMI output") == "Scanning…";
        // It is chosen already. So nobody is told to do that again.
        let named = |room: &Room| {
            assert!(!room.shows("Choose an output") && !room.shows("choose the output"));
            assert!(!scans_for_user(room));
            room.shows(line)
        };
        let there = |room: &Room| room.value("HDMI output") == "Screen b";
        let scans = || size(&dir.join("bin/count"));
        // The window looks every five seconds, and for this it does not wait.
        let soon = Duration::from_secs(2);
        for offline in [false, true] {
            fs::write(&file, &kept).unwrap();
            screens(dir, &["a"], 0.0);
            let mut room = Room::started(dir, offline, false);
            room.bench.kick(0, 0);
            press(&mut room.w, Key::Num8);
            room.until("its name", |room| room.shows(line));
            screens(dir, &["a", "b"], 0.0);
            room.until("the screen", there);

            // It looked just now. A preview wants the screen, and it is not
            // there any more.
            screens(dir, &["a"], 0.0);
            room.click("Play mix");
            let took = room.wakes("its name", named);
            assert!(took < soon, "{took:?}, offline {offline}");
            assert!(room.w.query_all_by_label("Screen b is not connected.").next().is_some());
            assert_eq!(room.value("HDMI output"), "Choose HDMI display");
            // It is back, and the window did not look yet. Play finds it all
            // the same, and then the window does not name it any more.
            screens(dir, &["a", "b"], 0.3);
            room.click("Play mix");
            room.until("the song", |room| {
                assert!(!scans_for_user(room));
                room.shows("Preview ended.") && loud(&gone, 0)
            });
            room.until("the screen", there);
            assert!(!room.shows(why));
            // Now it is known to be there. So it is looked for only once, before it opens.
            screens(dir, &["a", "b"], 0.0);
            room.until("the end of the scans", |_| !dir.join("bin/scans").exists());
            let before = scans();
            fs::remove_file(&gone).unwrap();
            room.click("Play mix");
            room.until("the song", |room| room.shows("Preview ended.") && loud(&gone, 0));
            room.draw(200);
            assert_eq!(scans(), before + 1);
            // It is there, and fails. The window looks once and rests again.
            fs::remove_file(&gone).unwrap();
            fs::create_dir(&gone).unwrap();
            room.click("Play mix");
            room.until("a window at rest", |room| {
                !room.shows("Preview ended.") && repaint(room) > Duration::from_secs(60)
            });
            assert_eq!(scans(), before + 3);
            assert!(there(&room) && !room.shows(why));
            fs::remove_dir(&gone).unwrap();
            if offline {
                // The top of this window plays on each page.
                screens(dir, &["a"], 0.0);
                room.click("Play mix");
                room.until("its name", named);
                press(&mut room.w, Key::Num1);
                screens(dir, &["a", "b"], 0.0);
                room.click("Play");
                room.until("the song", |_| gone.exists() && loud(&gone, 0));
                // It was seen to be back, so nothing is complained about.
                room.until("its end", |room| room.shows("Stopped"));
                press(&mut room.w, Key::Num8);
                fs::remove_file(&gone).unwrap();
            }

            // The pads want it. The Mikro names it at once.
            screens(dir, &["a"], 0.0);
            room.click("Scan");
            room.until("its name", |room| room.shows(line));
            screens(dir, &["a", "b"], 0.0);
            room.until("the screen", there);
            screens(dir, &["a"], 0.0);
            room.bench.touch(Button::PadMode);
            let took = room.wakes("its name", |room| {
                let says = room.local().why;
                assert!(says.as_ref().is_none_or(|says| says.starts_with(why)), "{says:?}");
                named(room)
            });
            assert!(took < soon, "{took:?}, offline {offline}");
            assert_eq!(room.local().why.as_deref(), Some(why));
            assert_eq!(room.value("HDMI output"), "Choose HDMI display");
            assert!(!room.local().open && !gone.exists() && !other.exists());
            screens(dir, &["a", "b"], 0.0);
            // What a look found is seen at once.
            let took = room.wakes("the screen", |room| room.local().open && gone.exists());
            assert!(took < Duration::from_secs(5) + soon, "{took:?}, offline {offline}");
            assert!(!room.shows(why) && there(&room) && !other.exists());
            assert_eq!(fs::read_to_string(&file).unwrap(), kept, "nothing was chosen");
            drop(room);
            fs::remove_file(&gone).unwrap();
        }

        // It goes while the output is open. That one takes nothing any more.
        Tap::make(dir);
        std::os::unix::fs::symlink(dir.join("pipe"), &gone).unwrap();
        let mut tap = Tap::open(dir);
        let mut room = Room::started(dir, false, true);
        press(&mut room.w, Key::Num8);
        room.until("the output", |room| {
            tap.drain(1 << 16);
            room.local().open
        });
        let stalls = |room: &Room| room.local().why.as_deref() == Some("The output stalled.");
        room.until("the stall", stalls);
        // The screen is still there, so nothing else is said. The window looks
        // from time to time, and not all the time.
        room.draw(200);
        let (before, end) = (scans(), Instant::now() + Duration::from_secs(1));
        room.wakes("a second", |_| Instant::now() >= end);
        assert!(scans() <= before + 1);
        assert!(stalls(&room) && there(&room) && !room.shows(why));
        screens(dir, &["a"], 0.0);
        room.until("its name", |room| named(room) && room.local().why.as_deref() == Some(why));
        screens(dir, &["a", "b"], 0.0);
        room.until("the output", |room| {
            tap.drain(1 << 16);
            room.local().open
        });
        assert!(!other.exists());
    });
}

/// The same for a name of ALSA, when no pads want it.
#[test]
fn a_name_that_goes_while_the_program_runs_is_named() {
    alone("a_name_that_goes_while_the_program_runs_is_named", all_outputs, |dir| {
        let config = all_outputs(dir);
        let line = "ALSA does not list spdif now. It is used as soon as it opens.";
        fs::write(
            dir.join("settings.json"),
            r#"{"output": {"route": "spdif", "spdif": "spdif"}, "tracker_loop": false}"#,
        )
        .unwrap();
        for offline in [false, true] {
            let mut room = Room::started(dir, offline, false);
            room.bench.kick(0, 0);
            press(&mut room.w, Key::Num8);
            room.draw(60);
            assert!(!room.shows("ALSA does not list"));
            // ALSA reads the file again when it has another time.
            sleep(Duration::from_millis(1100));
            fs::write(dir.join("alsa.conf"), config.replace("pcm.spdif", "pcm.nothing")).unwrap();
            room.click("Play mix");
            room.until("its name", |room| room.shows(line));
            sleep(Duration::from_millis(1100));
            fs::write(dir.join("alsa.conf"), &config).unwrap();
            room.until("end of the complaint", |room| !room.shows(line));
            room.click("Play mix");
            room.until("the song", |room| room.shows("Preview ended.") && loud(&dir.join("spdif.raw"), 0));
            assert!(!dir.join("digital.raw").exists());
            drop(room);
            fs::remove_file(dir.join("spdif.raw")).unwrap();
        }
    });
}

/// Two windows have the same file, and so has an older program that does not
/// know of the output. What was clicked last is what counts after a restart,
/// also when this window had the same choice before.
#[test]
fn the_last_click_is_kept_whoever_wrote_the_file_before() {
    alone("the_last_click_is_kept_whoever_wrote_the_file_before", two_files, |dir| {
        let file = dir.join("settings.json");
        let mut rooms = [false, true].map(|offline| Room::started(dir, offline, false));
        for turn in 0..2 {
            let (first, second) = rooms.split_at_mut(1);
            let (first, second) = (&mut first[0], &mut second[0]);
            let (first, second) = if turn == 0 { (first, second) } else { (second, first) };
            press(&mut first.w, Key::Num8);
            press(&mut second.w, Key::Num8);
            _ = fs::remove_file(&file);
            first.way("RCA line");
            first.until("the line output", |_| output(dir)["route"] == "line");
            second.way("S/PDIF");
            second.until("S/PDIF", |_| output(dir)["route"] == "spdif");
            // The first window shows RCA line all the time. It is clicked again.
            first.way("RCA line");
            first.until("the line output again", |_| output(dir)["route"] == "line");
            assert_eq!(output(dir)["line"], "default");
            assert_eq!(output(dir)["spdif"], "iec958", "the choice of the other window");
            // A rate is no choice of the way out.
            second.click("Sample rate");
            second.click("48000 Hz");
            second.until("the rate", |_| output(dir)["rate"] == 48000);
            assert_eq!(output(dir)["route"], "line");
            // It is the same one in the other window.
            first.click("Sample rate");
            first.click("32000 Hz");
            first.until("the other rate", |_| output(dir)["rate"] == 32000);
            second.click("Sample rate");
            second.click("48000 Hz");
            second.until("the rate again", |_| output(dir)["rate"] == 48000);

            // An older program leaves the output out when it writes. The next
            // click brings back what was chosen in this window.
            for (clicks, rate) in [(&["RCA line"][..], 32000), (&["Sample rate", "44100 Hz"], 44100)] {
                fs::write(&file, r#"{"keyboard": "Keys"}"#).unwrap();
                for click in clicks {
                    if *click == "RCA line" { first.way(click) } else { first.click(click) }
                }
                let mut parts = serde_json::json!({ "route": "line", "line": "default", "rate": rate });
                if turn == 1 {
                    // That window chose S/PDIF too, some time ago.
                    parts["spdif"] = "iec958".into();
                }
                first.until("all of it", |_| output(dir) == chosen(parts.clone()));
                let text = fs::read_to_string(&file).unwrap();
                assert!(text.contains(r#""keyboard": "Keys""#), "{text}");
            }
        }
        // Nor is the rate of HDMI a choice of the way out.
        let [first, second] = &mut rooms;
        first.way("HDMI");
        first.until("HDMI", |_| output(dir)["route"] == "hdmi");
        second.way("S/PDIF");
        second.until("S/PDIF", |_| output(dir)["route"] == "spdif");
        first.click("Sample rate");
        first.click("44100 Hz");
        first.until("the rate of HDMI", |_| output(dir)["hdmi_rate"] == 44100);
        assert_eq!(output(dir)["route"], "spdif");
    });
}

/// S/PDIF is the digital input of a recorder. The kept output is open for the
/// pads there, and nothing else begins by itself.
#[test]
fn a_kept_spdif_output_begins_no_cue_and_no_recording() {
    alone("a_kept_spdif_output_begins_no_cue_and_no_recording", two_files, |dir| {
        let digital = dir.join("digital.raw");
        let kept = r#"{"output": {"route": "spdif", "spdif": "iec958", "rate": 48000}}"#;
        fs::write(dir.join("settings.json"), kept).unwrap();
        // Without PAD MODE it stays closed, on each page.
        let mut room = Room::started(dir, false, false);
        for page in [Key::Num8, Key::Num6, Key::Num1] {
            press(&mut room.w, page);
            room.draw(100);
        }
        assert!(!digital.exists());
        assert_eq!(room.local(), Local::default());
        drop(room);

        let mut room = Room::started(dir, false, true);
        let song = Song::from_midi(JUNGLE).unwrap().song;
        room.bench.change(SongCommand::Open { name: None, song, moves: false, confirmed: true });
        room.until("the output", |room| room.local() == OPEN && digital.exists());
        let end = Instant::now() + Duration::from_secs(1);
        while Instant::now() < end {
            room.step();
            assert_eq!(room.local(), OPEN, "the song plays, or a cue has the output");
            assert_eq!(room.bench.0.lock().unwrap().pass, Pass::Free);
        }
        let state = room.bench.state();
        assert_eq!((state.record, state.print.is_some()), (Record::Off, false));
        assert!(!loud(&digital, 0), "the recorder got something");
        press(&mut room.w, Key::Num8);
        assert!(room.shows("Open for the pads") && !room.shows("Release output"));
        assert_eq!(room.value("Sample rate"), "48000 Hz", "it is the kept one");
    });
}

#[test]
fn the_window_says_when_the_output_is_not_kept() {
    alone("the_window_says_when_the_output_is_not_kept", two_files, |dir| {
        let file = dir.join("settings.json");
        fs::write(&file, "{ not json").unwrap();
        let why = format!("The choice is not kept: The settings in {} cannot be read: ", file.display());
        for offline in [false, true] {
            let mut room = Room::started(dir, offline, false);
            press(&mut room.w, Key::Num8);
            assert!(room.shows(&why), "offline {offline}");
            room.click("RCA line");
            room.draw(100);
            assert!(room.shows(&why) && room.value("PCM name") == "default");
            assert_eq!(fs::read_to_string(&file).unwrap(), "{ not json", "left for the user to mend");
        }

        // The file breaks while the program runs. The window is drawn again
        // for that, when the write is over.
        fs::remove_file(&file).unwrap();
        let ctx = egui::Context::default();
        let (told, hears) = mpsc::channel();
        ctx.set_request_repaint_callback(move |_| _ = told.send(()));
        let mut room = Room::started_with(&ctx, dir, false, false);
        press(&mut room.w, Key::Num8);
        assert!(!room.shows("The choice is not kept"));
        fs::write(&file, "{ not json").unwrap();
        room.click("RCA line");
        hears.recv_timeout(Duration::from_secs(5)).expect("nobody draws the window");
        room.step();
        assert!(room.shows(&why));
    });
}

/// An instrument on a pipe. Its path is the name of its MIDI port.
struct Synth {
    port: String,
    end: fs::File,
}

impl Synth {
    fn new(dir: &Path) -> Self {
        let path = dir.join("synth");
        assert!(Process::new("mkfifo").args(["-m", "600"]).arg(&path).status().unwrap().success());
        // Linux O_NONBLOCK. It writes only to hold the pipe open.
        let end = fs::OpenOptions::new().read(true).write(true).custom_flags(0o4000).open(&path).unwrap();
        Self { port: path.to_str().unwrap().into(), end }
    }
    /// What it was told since the last call.
    fn heard(&mut self) -> Vec<[u8; 3]> {
        let mut bytes = Vec::new();
        // The pipe never ends. So this stops when it is empty.
        let _ = self.end.read_to_end(&mut bytes);
        // The sign of life that an instrument gets is no note.
        bytes.retain(|&byte| byte != 0xfe);
        bytes.as_chunks().0.to_vec()
    }
    /// Draws the window until it was told so many messages.
    fn next(&mut self, room: &mut Room, count: usize) -> Vec<[u8; 3]> {
        let mut notes = Vec::new();
        let end = Instant::now() + Duration::from_secs(12);
        while notes.len() < count {
            assert!(Instant::now() < end, "it was told only {notes:?}");
            room.step();
            notes.extend(self.heard());
        }
        notes
    }
    /// Draws the window until this key is struck there, and then released.
    fn plays(&mut self, room: &mut Room, channel: u8, key: u8) {
        let note = [[0x90 + channel, key, 104], [0x80 + channel, key, 0]];
        let mut notes = Vec::new();
        room.until("the note", |_| {
            notes.extend(self.heard());
            notes.windows(2).any(|two| two == note)
        });
    }
}

/// The settings before the program starts: the line output, and these tracks.
fn plays_on(dir: &Path, tracks: serde_json::Value) {
    let kept = serde_json::json!({ "output": { "route": "line" }, "tracker_tracks": tracks });
    fs::write(dir.join("settings.json"), kept.to_string()).unwrap();
}

/// What the note of the brush is on this lane, in this row of the first bar.
fn note(room: &Room, row: usize, lane: usize, gate: u8) {
    let step = Step { gate, ..Step::brush(lane) };
    room.bench.change(edit(&room.bench.state().session.song, 0, row, lane, Some(step)).unwrap());
}

/// Opens the menu of this track, chooses this in it, and closes it.
fn switch(room: &mut Room, track: &str, from: &str, to: &str) {
    room.click(&format!("{track} plays on: {from}"));
    room.click(to);
    press(&mut room.w, Key::Escape);
    assert!(room.w.query_by_label("MIDI port of the instrument").is_none(), "the menu is still open");
    assert!(room.w.query_by_label(&format!("{track} plays on: {to}")).is_some());
}

#[test]
fn a_track_goes_to_an_instrument_and_back_while_the_song_plays() {
    alone("a_track_goes_to_an_instrument_and_back_while_the_song_plays", two_files, |dir| {
        let analog = dir.join("analog.raw");
        let mut synth = Synth::new(dir);
        // The Sub knows the instrument, and plays its samples.
        let sub = serde_json::json!({ "port": synth.port });
        plays_on(dir, serde_json::json!([null, null, null, null, sub]));
        let mut room = Room::started(dir, true, false);
        room.draw(30);
        for name in LANES {
            assert!(room.w.query_by_label(&format!("{name} plays on: Samples")).is_some(), "{name}");
        }
        for row in [0, 4, 8, 12] {
            room.bench.kick(0, row);
        }
        room.click("Loop bar");
        room.until("the samples", |_| loud(&analog, 0));
        assert_eq!(synth.heard(), Vec::<[u8; 3]>::new());

        // It takes the port that the Sub has, and is silent here. The song goes on.
        switch(&mut room, "Kick", "Samples", "Instrument");
        synth.plays(&mut room, 9, 36);
        let from = size(&analog);
        synth.plays(&mut room, 9, 36);
        assert!(size(&analog) > from && !loud(&analog, from));
        let kick = |on| serde_json::json!({ "on": on, "port": synth_port(dir), "channel": 9, "key": 36 });
        room.until("the settings", |_| settings(dir)["tracker_tracks"][0] == kick("instrument"));
        assert_eq!(settings(dir)["tracker_tracks"][4]["port"], synth_port(dir));

        // Both, on another channel and with another drum.
        switch(&mut room, "Kick", "Instrument", "Both");
        let from = size(&analog);
        synth.plays(&mut room, 9, 36);
        room.until("the samples", |_| loud(&analog, from));
        room.click("Kick plays on: Both");
        room.w.get_by_label("Channel").set_value_accesskit(3.0);
        room.w.run_steps(3);
        room.w.get_by_label("Drum key").set_value_accesskit(35.0);
        room.w.run_steps(3);
        press(&mut room.w, Key::Escape);
        synth.plays(&mut room, 2, 35);

        // Only its samples again.
        switch(&mut room, "Kick", "Both", "Samples");
        room.draw(50);
        synth.heard();
        let from = size(&analog);
        room.draw(1200);
        assert_eq!(synth.heard(), Vec::<[u8; 3]>::new());
        assert!(loud(&analog, from) && room.shows("Playing"));

        // The next start has it as it was left.
        switch(&mut room, "Kick", "Samples", "Both");
        let left = serde_json::json!({ "on": "both", "port": synth.port, "channel": 2, "key": 35 });
        room.until("the settings", |_| settings(dir)["tracker_tracks"][0] == left);
        drop(room);
        synth.heard();
        let mut room = Room::started(dir, true, false);
        room.draw(30);
        assert!(room.w.query_by_label("Kick plays on: Both").is_some());
        note(&room, 0, 0, 5);
        room.click("Play mix");
        synth.plays(&mut room, 2, 35);
    });
}

/// The port of [`Synth`] in this folder.
fn synth_port(dir: &Path) -> String {
    dir.join("synth").to_str().unwrap().into()
}

/// Whoever chooses a port wants to hear what is there. It counts too when the
/// track had that port already.
#[test]
fn a_port_that_is_chosen_takes_a_track_off_its_samples() {
    alone("a_port_that_is_chosen_takes_a_track_off_its_samples", two_files, |dir| {
        let mut synth = Synth::new(dir);
        let track = |on: &str| serde_json::json!({ "on": on, "port": synth_port(dir) });
        plays_on(dir, serde_json::json!([null, track("both"), null, null, track("samples")]));
        let mut room = Room::started(dir, true, false);
        room.draw(30);
        for (name, from, to) in
            [("Kick", "Samples", "Instrument"), ("Sub", "Samples", "Instrument"), ("Snare", "Both", "Both")]
        {
            room.click(&format!("{name} plays on: {from}"));
            room.click(&synth_port(dir));
            press(&mut room.w, Key::Escape);
            assert!(room.w.query_by_label(&format!("{name} plays on: {to}")).is_some(), "{name}");
        }
        let kick =
            serde_json::json!({ "on": "instrument", "port": synth_port(dir), "channel": 9, "key": 36 });
        room.until("the settings", |_| settings(dir)["tracker_tracks"][0] == kick);
        room.bench.kick(0, 0);
        room.click("Loop bar");
        synth.plays(&mut room, 9, 36);
    });
}

#[test]
fn each_way_to_hear_a_track_strikes_its_instrument() {
    alone("each_way_to_hear_a_track_strikes_its_instrument", two_files, |dir| {
        let mut synth = Synth::new(dir);
        let track = |on: &str| serde_json::json!({ "on": on, "port": synth_port(dir) });
        plays_on(
            dir,
            serde_json::json!([track("both"), track("instrument"), null, null, null, track("both")]),
        );
        let (kick, snare) = ([[0x99, 36, 104], [0x89, 36, 0]], [[0x99, 38, 104], [0x89, 38, 0]]);
        let mut room = Room::started(dir, true, false);
        for (row, lane) in [(0, 0), (2, 1)] {
            note(&room, row, lane, 5);
        }
        for (way, notes) in [
            ("Play mix", [kick, snare].concat()),
            ("Loop bar", [kick, snare].concat()),
            ("Hear pair", [kick, snare].concat()),
            ("Solo lane", kick.to_vec()),
            ("Audition", kick.to_vec()),
        ] {
            // The page follows the song, and the other bars are empty.
            room.w.get_by_label("BAR").set_value_accesskit(1.0);
            room.w.run_steps(3);
            room.click(way);
            assert_eq!(synth.next(&mut room, notes.len()), notes, "{way}");
            room.draw(100);
            if room.enabled("Stop audio") {
                room.click("Stop audio");
            }
            room.until("the end", |room| !room.enabled("Stop audio"));
            // What was struck again meanwhile is released, and nothing comes any more.
            room.draw(50);
            assert!(synth.heard().last().is_none_or(|last| last[0] == 0x89), "{way}");
            room.draw(100);
            assert_eq!(synth.heard(), Vec::<[u8; 3]>::new(), "{way}");
        }
        drop(room);

        // The pads, on the output that stays open for them, and PLAY on the Mikro.
        let mut room = Room::started(dir, false, true);
        press(&mut room.w, Key::Num8);
        room.until("the output", |room| room.local().open);
        assert!(room.strike());
        assert_eq!(synth.next(&mut room, 2), [[0x99, 36, 100], [0x89, 36, 0]]);
        note(&room, 0, 5, 90);
        room.play();
        assert_eq!(synth.next(&mut room, 1), [[0x95, 41, 104]]);
        room.play();
        assert_eq!(synth.next(&mut room, 1), [[0x85, 41, 0]], "the song rests");
        // The window is closed while a note sounds.
        room.play();
        assert_eq!(synth.next(&mut room, 1), [[0x95, 41, 104]]);
        drop(room);
        assert_eq!(synth.heard(), [[0x85, 41, 0]]);
    });
}

#[test]
fn the_page_says_why_no_instrument_plays() {
    alone("the_page_says_why_no_instrument_plays", two_files, |dir| {
        let analog = dir.join("analog.raw");
        // Nobody chose a port yet: the samples play on.
        plays_on(dir, serde_json::Value::Null);
        let mut room = Room::started(dir, true, false);
        room.bench.kick(0, 0);
        room.draw(30);
        let none = "Kick: No MIDI port is chosen, so the samples play.";
        assert!(!room.shows(none));
        switch(&mut room, "Kick", "Samples", "Instrument");
        assert!(room.w.query_by_label(none).is_some());
        room.click("Play mix");
        room.until("the samples", |_| loud(&analog, 0));
        drop(room);

        // A port that is not there. The others are named with it.
        let missing = "Keys that are not there";
        let track = |on: &str| serde_json::json!({ "on": on, "port": missing });
        plays_on(dir, serde_json::json!([track("instrument"), track("both"), track("samples")]));
        let mut room = Room::started(dir, true, false);
        let why = |tracks: &str| format!("{tracks}: {missing} is not plugged in.");
        room.until("the reason", |room| room.w.query_by_label(&why("Kick, Snare")).is_some());
        room.click("Hats plays on: Samples");
        let line = format!("{missing}, not ready");
        assert!(room.w.query_by_role_and_label(Role::Button, &line).is_some(), "it is in the list");
        press(&mut room.w, Key::Escape);
        switch(&mut room, "Hats", "Samples", "Both");
        room.until("the reason", |room| room.w.query_by_label(&why("Kick, Snare, Hats")).is_some());
        // It hides nothing that is said meanwhile.
        room.w.input_mut().dropped_files.push(Arc::new(DroppedSong(dir.join("nothing.mid"))));
        room.w.run_steps(3);
        assert!(room.shows("No such file") && room.shows(&why("Kick, Snare, Hats")));
        room.click("Factory");
        room.w.run_steps(3);
        assert!(room.shows("Factory kit restored.") && room.shows(&why("Kick, Snare, Hats")));
        // While a recorder is looked for, this is each port in turn.
        let sees = |state: &mut State| state.ports.recorder = Some("Keys that are not there".into());
        room.bench.seen(sees);
        room.draw(4);
        assert!(room.shows(&why("Kick, Snare, Hats")));
        room.bench.seen(|state| {
            online(state);
            state.ports.recorder = Some("Keys that are not there".into());
        });
        room.draw(4);
        let taken = "Kick, Snare, Hats: The recorder answers on this MIDI port, so the samples play.";
        assert!(room.shows(taken));
        room.bench.seen(|_| {});
        room.until("the reason", |room| room.w.query_by_label(&why("Kick, Snare, Hats")).is_some());
        for name in ["Kick", "Snare", "Hats"] {
            let on = if name == "Kick" { "Instrument" } else { "Both" };
            switch(&mut room, name, on, "Samples");
        }
        assert!(!room.shows(missing));
    });
}

#[test]
fn an_output_that_hangs_does_not_hold_a_key_of_an_instrument() {
    alone("an_output_that_hangs_does_not_hold_a_key_of_an_instrument", pipe_and_null, |dir| {
        Tap::make(dir);
        let (mut tap, mut synth) = (Tap::open(dir), Synth::new(dir));
        let reese = serde_json::json!({ "on": "both", "port": synth.port });
        plays_on(dir, serde_json::json!([null, null, null, null, null, reese]));
        let mut room = Room::started(dir, true, false);
        note(&room, 0, 5, 90);
        room.w.input_mut().time = Some(100.0);
        room.click("Play mix");
        let mut notes = Vec::new();
        room.until("the note", |_| {
            tap.drain(1 << 16);
            notes.extend(synth.heard());
            !notes.is_empty()
        });
        assert_eq!(notes, [[0x95, 41, 104]]);
        // Nobody takes the sound any more, and the note is held.
        room.until("the stall", |room| room.shows("The output stalled."));
        assert_eq!(synth.next(&mut room, 1), [[0x85, 41, 0]]);
        assert!(writers() == 1 && room.enabled("Stop audio"), "it waits in the device");
        // It goes on, and so does the instrument with the next round.
        notes.clear();
        room.until("the note", |_| {
            tap.drain(1 << 16);
            notes.extend(synth.heard());
            !notes.is_empty()
        });
        assert_eq!(notes, [[0x95, 41, 104]]);
        room.click("Stop audio");
        room.until("the end of its thread", |_| {
            tap.drain(1 << 16);
            writers() == 0
        });
        assert_eq!(synth.next(&mut room, 1), [[0x85, 41, 0]]);
    });
}
