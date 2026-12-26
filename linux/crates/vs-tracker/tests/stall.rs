//! Stop draining a real ALSA file PCM, first while cued and then during the
//! recording lead. No sequencer, sound card or user configuration is opened.
use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::Command,
    thread::sleep,
    time::{Duration, Instant},
};
use vs_engine::Song;
use vs_tracker::{Bus, Device, JUNGLE, Kit, Playback, Progress, Render, Stage};

fn config(dir: &Path) -> String {
    format!(
        "pcm.null {{ type null }}\npcm.iec958 {{ type file slave.pcm \"null\" file \"{}\" format \"raw\" }}\n",
        dir.join("drain").display()
    )
}

#[test]
fn stalled_output() {
    // libasound caches its configuration. Isolate the file PCM at process start.
    if let Some(dir) = env::var_os("VS_STALL_TEST_DIR") {
        let dir = PathBuf::from(dir);
        assert_eq!(env::var_os("ALSA_CONFIG_PATH").unwrap(), dir.join("alsa.conf"));
        assert_eq!(fs::read_to_string(dir.join("alsa.conf")).unwrap(), config(&dir));
        exercise(&dir);
        return;
    }
    let dir = env::temp_dir().join(format!("vs-tracker-stall-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    fs::write(dir.join("alsa.conf"), config(&dir)).unwrap();
    assert!(Command::new("mkfifo").arg(dir.join("drain")).status().unwrap().success());
    let status = Command::new(env::current_exe().unwrap())
        .args(["--exact", "stalled_output", "--nocapture"])
        .env("VS_STALL_TEST_DIR", &dir)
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

fn exercise(dir: &Path) {
    let mut drain = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(0o4000) // Linux O_NONBLOCK
        .open(dir.join("drain"))
        .unwrap();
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
