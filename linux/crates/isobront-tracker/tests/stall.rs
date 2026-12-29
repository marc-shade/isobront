//! Stop draining a real ALSA file PCM, first while cued and then during the
//! recording lead, and then while a song plays on an instrument, here a pipe.
//! No sound card, MIDI port or user configuration is opened.
use isobront_engine::{Command as Edit, Engine, Song};
use isobront_link::{Instruments, Part, Track};
use isobront_tracker::{Bus, Device, JUNGLE, Kit, Playback, Progress, Render, Stage, Step, edit};
use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicBool, Ordering},
    thread::{scope, sleep},
    time::{Duration, Instant},
};

fn config(dir: &Path) -> String {
    format!(
        "pcm.null {{ type null }}\npcm.iec958 {{ type file slave.pcm \"null\" file \"{}\" format \"raw\" }}\n",
        dir.join("drain").display()
    )
}

#[test]
fn stalled_output() {
    alone("stalled_output", exercise);
}

/// No window is there, as when it is minimized.
#[test]
fn an_output_that_hangs_lets_the_keys_of_an_instrument_go() {
    alone("an_output_that_hangs_lets_the_keys_of_an_instrument_go", instrument);
}

fn alone(test: &str, exercise: fn(&Path)) {
    // libasound caches its configuration. Isolate the file PCM at process start.
    if let Some(dir) = env::var_os("ISOBRONT_STALL_TEST_DIR") {
        let dir = PathBuf::from(dir);
        assert_eq!(env::var_os("ALSA_CONFIG_PATH").unwrap(), dir.join("alsa.conf"));
        assert_eq!(fs::read_to_string(dir.join("alsa.conf")).unwrap(), config(&dir));
        exercise(&dir);
        return;
    }
    let dir = env::temp_dir().join(format!("isobront-tracker-stall-{}-{test}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    fs::write(dir.join("alsa.conf"), config(&dir)).unwrap();
    assert!(Command::new("mkfifo").arg(dir.join("drain")).status().unwrap().success());
    let status = Command::new(env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture"])
        .env("ISOBRONT_STALL_TEST_DIR", &dir)
        .env("ALSA_CONFIG_PATH", dir.join("alsa.conf"))
        .status()
        .unwrap();
    assert!(status.success(), "File PCM check failed in {}", dir.display());
    fs::remove_dir_all(dir).unwrap();
}

fn wait(player: &Playback, mut reader: Option<&mut File>, check: impl Fn(&Progress) -> bool) {
    let until = Instant::now() + Duration::from_secs(8);
    loop {
        let progress = player.progress();
        if check(&progress) {
            return;
        }
        assert!(Instant::now() < until, "Unexpected output state {progress:?}");
        if let Some(drain) = &mut reader
            && let Err(e) = drain.read(&mut [0; 8192])
        {
            assert_eq!(e.kind(), ErrorKind::WouldBlock);
        }
        sleep(Duration::from_millis(4));
    }
}

/// The end of a pipe that takes what is written.
fn end(path: PathBuf) -> File {
    let nonblock = 0o4000; // Linux O_NONBLOCK
    OpenOptions::new().read(true).write(true).custom_flags(nonblock).open(path).unwrap()
}

fn instrument(dir: &Path) {
    let port = dir.join("port");
    assert!(Command::new("mkfifo").arg(&port).status().unwrap().success());
    let (mut drain, mut synth) = (end(dir.join("drain")), end(port.clone()));
    let mut heard = move || {
        let mut bytes = Vec::new();
        let _ = synth.read_to_end(&mut bytes);
        // The sign of life is no note.
        bytes.retain(|&byte| byte != 0xfe);
        bytes
    };
    let mut band = Instruments::default();
    let part = Part { port: port.to_str().unwrap().into(), channel: 5, key: None };
    band.choose(std::array::from_fn(|lane| match lane {
        5 => Track { samples: true, part: Some(part.clone()) },
        _ => Track::default(),
    }))
    .unwrap();
    // The port is open after the first look.
    let mut probe = band.feed();
    let until = Instant::now() + Duration::from_secs(8);
    while heard().is_empty() {
        assert!(Instant::now() < until);
        probe.note(Instant::now(), 5, 1, 1);
        sleep(Duration::from_millis(20));
    }
    drop(probe);
    sleep(Duration::from_millis(40));
    heard();
    // A note from the first step of a bar to its end, which is two seconds.
    let mut engine = Engine::new(16);
    let step = Step { velocity: 100, gate: 90, ..Step::brush(5) };
    let cell = edit(&engine.state().session.song, 0, 0, 5, Some(step)).unwrap();
    engine.command(Edit::Song(cell), Duration::ZERO).unwrap();
    let render = Render::live(&engine.state().session.song, Kit::default(), 44100, Some(0)).unwrap();
    let output = Device { name: "iec958".into(), digital: true };
    let render = render.with_instruments(band.feed(), Bus::Mix);
    let player = Playback::live(output, render, Bus::Mix).unwrap();
    let mut plays = false;
    let mut notes = Vec::new();
    while notes.is_empty() {
        assert!(Instant::now() < until, "{:?}", player.progress());
        plays = plays || player.handle().unwrap().song(true);
        let _ = drain.read(&mut [0; 8192]);
        notes = heard();
        sleep(Duration::from_millis(1));
    }
    assert_eq!(notes, [0x95, 41, 100]);
    // Nobody takes the sound any more. The pipe is full soon.
    let began = Instant::now();
    let mut notes = Vec::new();
    while notes.is_empty() {
        assert!(began.elapsed() < Duration::from_millis(1600), "the key is held");
        sleep(Duration::from_millis(1));
        notes = heard();
    }
    assert_eq!(notes, [0x85, 41, 0]);
    assert!(player.progress().stalled(), "the song itself did not end the note");
    // The output ends when somebody takes the sound again.
    let over = AtomicBool::new(false);
    scope(|threads| {
        threads.spawn(|| {
            while !over.load(Ordering::Relaxed) {
                let _ = drain.read(&mut [0; 8192]);
                sleep(Duration::from_millis(1));
            }
        });
        drop(player);
        over.store(true, Ordering::Relaxed);
    });
}

fn exercise(dir: &Path) {
    let mut drain = end(dir.join("drain"));
    let render =
        Render::new(&Song::from_midi(JUNGLE).unwrap().song, Kit::default(), 44100, None, false).unwrap();
    let output = Device { name: "iec958".into(), digital: true };
    let player = Playback::start(output, render, Bus::Pair(0), true).unwrap();
    wait(&player, None, |p| p.stage == Stage::Ready && p.stalled());
    assert!(player.arrange(Some(0), true).is_err(), "Arrange cannot seek a recording pass");
    assert!(player.set_looping(true).is_err(), "A recording pass is played once");
    let at = || Instant::now() + Duration::from_secs(2);
    assert!(player.trigger(at()).unwrap_err().contains("stalled"));
    wait(&player, Some(&mut drain), |p| p.stage == Stage::Ready && !p.stalled());
    player.trigger(at()).unwrap();
    wait(&player, Some(&mut drain), |p| p.stage == Stage::Lead);
    wait(&player, None, Progress::stalled);
    wait(&player, Some(&mut drain), |p| p.stage == Stage::Failed);
    assert!(player.finish().unwrap_err().contains("fell behind"));
}
