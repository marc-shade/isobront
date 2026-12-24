//! Real VS Studio window, engine, MIDI link and Python VS-1680. The only PCM
//! available to this subprocess is a file. No settings or physical ports.
use egui::{Key, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use std::{
    env, fs,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command as Process, Stdio},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    thread::{sleep, spawn},
    time::{Duration, Instant},
};
use vs_engine::{
    Command, Link as Status, Playback, PrintPlan, PrintTarget, Record, Refusal, Song, SongCommand, State,
    Value,
};
use vs_link::{Desk, Link, Options, RouteFiles, SendError, SongFiles, Target};
use vs_proto::{Mmc, Param, Setup, Strip, TrackStatus};
use vs_studio::{console::Console, theme};
use vs_tracker::{Bus, Cell, JUNGLE, Kit, Pattern, Render, TRIP_HOP};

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

fn click(window: &mut Harness<'_, Console>, name: &str) {
    window.get_by_label(name).click();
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
    if let Some(dir) = env::var_os("VS_TEST_TRACKER_CHILD") {
        let dir = PathBuf::from(dir);
        assert_eq!(env::var_os("ALSA_CONFIG_PATH").unwrap(), dir.join("alsa.conf"));
        assert_eq!(fs::read_to_string(dir.join("alsa.conf")).unwrap(), config(&dir));
        exercise(&dir, dir.ends_with("digital"));
        return;
    }
    let root = env::temp_dir().join(format!("vs-tracker-ui-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    for output in ["analog", "digital"] {
        let dir = root.join(output);
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("alsa.conf"), config(&dir)).unwrap();
        let status = Process::new(&exe)
            .args(["--exact", "tracker_to_recorder", "--nocapture"])
            .env("ALSA_CONFIG_PATH", dir.join("alsa.conf"))
            .env("VS_TEST_TRACKER_CHILD", &dir)
            .env("VS_STUDIO_DATA_DIR", dir.join("private"))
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
    let mut console =
        Console::with_files(RouteFiles::at(dir.join("routes"))).with_songs(SongFiles::at(dir.join("songs")));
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
    if let Some(atari) = env::var_os("VS_TRACKER_COMPARE_MIDI") {
        assert_eq!(fs::read(atari).unwrap(), fs::read(dir.join("songs/SONG2.mid")).unwrap());
        eprintln!("PASS Linux save matches the Hatari save byte for byte");
    }
    press(&mut w, Key::Num8);
    click(&mut w, "Trip hop 84");
    assert_eq!(link.state().session.song.to_midi(), TRIP_HOP);
    let saved = env::var_os("VS_TRACKER_COMPARE_MIDI")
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
