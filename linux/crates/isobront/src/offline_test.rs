//! The real offline window and renderer. An isolated ALSA file PCM makes
//! the exact frames from each button observable without using any speakers.
use super::*;
use egui::{Key, Modifiers, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use isobront::gamepad::{Axes, Pad};
use isobront_engine::TICKS_PER_BAR;
use isobront_link::JoyFile;
use isobront_tracker::{Bus, JUNGLE, Kit, Render};
use std::{env, fs, process, thread::sleep};

fn configuration(dir: &std::path::Path) -> String {
    format!(
        "ctl.hw {{ @args [ CARD ] @args.CARD {{ type string default \"0\" }} type hw card $CARD }}\n\
         pcm.null {{ type null }}\n\
         pcm.hdmi {{ type file slave.pcm \"null\" file \"{}\" format \"raw\" hint {{ show on description \"HDMI\" }} }}\n",
        dir.join("display.raw").display()
    )
}

#[test]
fn offline_buttons_and_keys() {
    let Some(dir) = env::var_os("ISOBRONT_TEST_OFFLINE_AUDIO").map(PathBuf::from) else {
        let dir = env::temp_dir().join(format!("isobront-hdmi-{}", process::id()));
        fs::create_dir(&dir).unwrap();
        let config = dir.join("alsa.conf");
        fs::write(&config, configuration(&dir)).unwrap();
        let status = process::Command::new(env::current_exe().unwrap())
            .args(["--exact", "offline_test::offline_buttons_and_keys", "--nocapture"])
            .env("ISOBRONT_TEST_OFFLINE_AUDIO", &dir)
            .env("ISOBRONT_DATA_DIR", dir.join("data"))
            .env("ISOBRONT_CONFIG_DIR", dir.join("config"))
            .env("ALSA_CONFIG_PATH", &config)
            .status()
            .unwrap();
        assert!(status.success(), "Offline Tracker failed. Evidence {}", dir.display());
        fs::remove_dir_all(dir).unwrap();
        return;
    };
    assert_eq!(env::var_os("ALSA_CONFIG_PATH").unwrap(), dir.join("alsa.conf"));
    assert_eq!(fs::read_to_string(dir.join("alsa.conf")).unwrap(), configuration(&dir));
    let pcm = dir.join("display.raw");
    let mut app = App::new(&egui::Context::default(), Target::Auto, true, false);
    let pad = Pad::at(dir.join("pad"), Axes::default());
    app.console = app.console.with_gamepad(pad, JoyFile::at(dir.join("joymap.cfg")));
    let mut w = Harness::builder()
        .with_size(vec2(1600.0, 900.0))
        .with_context_setup(theme::install)
        .build_ui_state(move |ui, app: &mut App| app.console.ui(ui, &*app.desk), app);
    w.run_steps(5);
    assert!(w.query_by_label_contains("Choose Jungle").is_some());
    w.get_by_label("Jungle 172").click();
    w.run_steps(5);
    assert_eq!(w.state().desk.state().session.song.to_midi(), JUNGLE);
    assert!(w.query_by_label("Cue pair").is_none());
    assert!(w.query_by_label("Record").is_none());
    w.get_by_label("Play").click();
    w.run_steps(4);
    assert!(w.query_by_label_contains("Choose an HDMI display").is_some());
    assert!(!pcm.exists(), "direct hardware should require a choice");
    w.get_by_label("HDMI output").click();
    w.run_steps(4);
    w.get_by_label("ALSA  hdmi").click();
    w.run_steps(4);
    assert!(w.query_by_label("Stopped").is_some());
    assert!(w.query_by_label_contains("Choose an HDMI display").is_none());
    let song = w.state().desk.state().session.song.clone();
    let mut render = Render::new(&song, Kit::default(), 48000, None, false).unwrap();
    let mut expected = Vec::new();
    for _ in 0..4096 {
        for x in Bus::Mix.stereo(render.next_parts().unwrap()) {
            expected.extend_from_slice(&(((x * 8388607.0).round() as i32) << 8).to_ne_bytes());
        }
    }
    assert!(expected.iter().any(|&b| b != 0));
    let arrange_play = "Play the song without the recorder";
    for (start, stop) in [
        ("Play", "Stop audio"),
        ("Play mix", "Stop"),
        ("P", "S"),
        ("Space", "Space"),
        ("V-Tracks", "Stop"),
        ("Play song", "Stop song"),
        ("Shift+Space", "Space"),
    ] {
        if matches!(start, "Play song" | "Shift+Space") {
            for key in [Key::Num6, Key::Home, Key::L] {
                w.key_press(key);
                w.run_steps(3);
            }
            assert_eq!(w.state().desk.state().session.position, 0);
        }
        match start {
            "P" => w.key_press(Key::P),
            "Space" => w.key_press(Key::Space),
            "V-Tracks" => {
                w.key_press(Key::Num3);
                w.run_steps(4);
                assert!(w.query_by_label("No connection").is_some());
                w.get_by_label("Play").click();
            }
            "Play song" => w.get_by_label_contains(arrange_play).click(),
            "Shift+Space" => w.key_press_modifiers(Modifiers::SHIFT, Key::Space),
            button => w.get_by_label(button).click(),
        }
        w.run_steps(4);
        let until = Instant::now() + Duration::from_secs(5);
        while !pcm.metadata().is_ok_and(|m| m.len() >= expected.len() as u64)
            || w.query_by_label("Playing").is_none()
        {
            assert!(Instant::now() < until, "{start} did not write audio");
            sleep(Duration::from_millis(10));
            w.step();
        }
        match stop {
            "S" => w.key_press(Key::S),
            "Space" => w.key_press(Key::Space),
            "Stop song" => w.get_by_label_contains(arrange_play).click(),
            button => w.get_by_label(button).click(),
        }
        w.run_steps(4);
        while w.query_by_label("Stopped").is_none() {
            assert!(Instant::now() < until, "{stop} did not stop the preview");
            sleep(Duration::from_millis(10));
            w.step();
        }
        let capture = dir.join(format!("{start}.raw"));
        fs::rename(&pcm, &capture).unwrap();
        let audio = fs::read(&capture).unwrap();
        assert!(audio.starts_with(&expected), "{start} wrote the wrong stereo samples");
        assert!(audio.len() < render.frames() as usize * 8, "{stop} let the whole song run");
        eprintln!("PASS {start} wrote the expected stereo mix at 48 kHz. {stop} stopped playback.");
    }
    // Locate at bar five in Arrange. Starting there must not replay bar one.
    for key in [Key::Home, Key::ArrowRight, Key::ArrowRight, Key::ArrowRight, Key::ArrowRight, Key::L] {
        w.key_press(key);
        w.run_steps(3);
    }
    assert_eq!(w.state().desk.state().session.position, 4 * TICKS_PER_BAR);
    w.key_press(Key::Space);
    w.run_steps(4);
    let until = Instant::now() + Duration::from_secs(5);
    while !pcm.metadata().is_ok_and(|m| m.len() >= 8192) || w.query_by_label("Playing").is_none() {
        assert!(Instant::now() < until, "Arrange ruler did not start the sampler");
        sleep(Duration::from_millis(10));
        w.step();
    }
    w.get_by_label("Stop").click();
    w.run_steps(4);
    while w.query_by_label("Stopped").is_none() {
        assert!(Instant::now() < until, "Top Stop did not stop Arrange");
        w.step();
    }
    let mut bar = Render::new(&song, Kit::default(), 48000, Some(4), false).unwrap();
    let mut start = Vec::new();
    for _ in 0..1024 {
        for x in Bus::Mix.stereo(bar.next_parts().unwrap()) {
            start.extend_from_slice(&(((x * 8388607.0).round() as i32) << 8).to_ne_bytes());
        }
    }
    assert!(!expected.starts_with(&start));
    assert!(fs::read(&pcm).unwrap().starts_with(&start));
    assert!(w.state().desk.state().session.position >= 4 * TICKS_PER_BAR);
    fs::rename(&pcm, dir.join("ruler.raw")).unwrap();
    eprintln!("PASS Arrange started at bar five and the top Stop kept the position.");
    w.key_press(Key::Num8);
    w.run_steps(4);
    w.get_by_label("RCA line").click();
    w.run_steps(4);
    assert!(w.query_by_label("PCM name").is_some());
    w.get_by_label("HDMI").click();
    w.run_steps(4);
    let until = Instant::now() + Duration::from_secs(5);
    while w.query_by_label("Stopped").is_none() {
        assert!(Instant::now() < until, "Selected HDMI output was lost");
        sleep(Duration::from_millis(10));
        w.step();
    }
    assert!(w.query_by_label("PCM name").is_none());
    w.get_by_label("Loop bar").click();
    w.run_steps(4);
    while w.query_by_label("Playing").is_none() {
        assert!(Instant::now() < until, "Loop bar did not start on the same display");
        sleep(Duration::from_millis(10));
        w.step();
    }
    w.key_press(Key::Num6);
    w.run_steps(4);
    w.key_press(Key::Space);
    w.run_steps(5);
    assert_eq!(w.state().desk.state().session.playback, isobront_engine::Playback::Stopped);
    w.key_press(Key::Num8);
    w.run_steps(5);
    assert!(w.query_by_label("Stopped").is_some());
    assert!(fs::read(pcm).unwrap().iter().any(|&b| b != 0));
    eprintln!("PASS Loop bar kept the HDMI choice and Space stopped it from Arrange.");
}
