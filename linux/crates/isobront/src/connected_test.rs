//! Connected Tracker with a live VS-1680 model, isolated control socket,
//! real ALSA file PCM and a second controller. No physical MIDI or audio.
use super::*;
use egui::{Key, vec2};
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};
use isobront_engine::{PrintPlan, PrintSetup, PrintTarget, Record, Refusal, Song, SongCommand, Value};
use isobront_proto::{Mmc, Param, Setup, Strip, SyncGen, TrackStatus};
use isobront_tracker::{Bus, JUNGLE, Kit, Render};
use std::{
    env, fs,
    io::{BufRead, BufReader},
    path::Path,
    process::{self, Child, Stdio},
    thread::sleep,
};

struct Model(Child);
impl Drop for Model {
    fn drop(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

/// Buttons of a Maschine Mikro, as bits of its first report. The real one
/// sent these on 2026-12-24.
const ENTER: u32 = 1 << 16;
const REC: u32 = 1 << 2;

/// The dots of a Mikro's display, as the parts that it was sent left them.
type Display = Arc<Mutex<Vec<u8>>>;

/// A Mikro that holds the buttons it is told to, and has a display.
struct Fingers(Receiver<u32>, Display);

impl isobront_link::Wire for Fingers {
    fn read(&mut self, report: &mut [u8], limit: Duration) -> std::io::Result<usize> {
        let Ok(held) = self.0.recv_timeout(limit) else { return Ok(0) };
        report[0] = 1;
        report[1..5].copy_from_slice(&held.to_le_bytes());
        report[5] = 0;
        Ok(6)
    }
    fn write(&mut self, report: &[u8]) -> std::io::Result<()> {
        // A part of the picture: the row where it begins, then two rows of dots.
        if let [0xE0, 0, 0, row, 0, 128, 0, 2, 0, dots @ ..] = report {
            self.1.lock().unwrap()[usize::from(*row) * 128..][..256].copy_from_slice(dots);
        }
        Ok(())
    }
    fn light(&mut self, _: bool) -> std::io::Result<()> {
        Ok(())
    }
}

/// The hands on a Mikro, and what its display shows.
struct Mikro {
    held: mpsc::Sender<u32>,
    display: Display,
}

impl Mikro {
    fn tap(&self, button: u32) {
        for held in [button, 0] {
            self.held.send(held).unwrap();
        }
    }

    /// Its display has exactly the dots of this page.
    fn shows(&self, page: &isobront_engine::Page) -> bool {
        *self.display.lock().unwrap() == isobront_link::mikro_picture(page)
    }

    /// Its display as text: two rows of dots in a line, as the pictures that
    /// were looked at once are kept.
    fn dots(&self) -> String {
        let display = self.display.lock().unwrap();
        let set = |x: usize, y: usize| display[y / 8 * 128 + x] >> (y % 8) & 1 != 0;
        let mut text = String::new();
        for y in (0..64).step_by(2) {
            let line: String = (0..128)
                .map(|x| match (set(x, y), set(x, y + 1)) {
                    (false, false) => '.',
                    (true, false) => '▀',
                    (false, true) => '▄',
                    (true, true) => '█',
                })
                .collect();
            text += line.trim_end_matches('.');
            text.push('\n');
        }
        text
    }
}

type Window<'a> = Harness<'a, App>;

fn click(w: &mut Window, name: &str) {
    let button = w.get_by_label(name);
    assert!(!button.accesskit_node().is_disabled(), "{name} disabled");
    button.click();
    w.run_steps(5);
}

fn wait(w: &mut Window, label: &str, ready: impl Fn(&Window, &State) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(18);
    loop {
        w.step();
        let s = w.state().desk.state();
        if ready(w, &s) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{label}: {} {:?} {:?} armed {:x} checked {} {:?}",
            s.notice,
            s.link,
            s.motion,
            s.armed(),
            s.tracks_checked,
            s.print
        );
        sleep(Duration::from_millis(12));
    }
}

fn alsa(dir: &Path) -> String {
    format!(
        "ctl.hw {{ @args [ CARD ] @args.CARD {{ type string default \"0\" }} type hw card $CARD }}\n\
         pcm.null {{ type null }}\n\
         pcm.{} {{ type file slave.pcm \"null\" file \"{}\" format \"raw\" }}\n",
        if dir.ends_with("digital") { "iec958" } else { "default" },
        dir.join("audio.raw").display()
    )
}

#[test]
fn connected_transfer() {
    let Some(root) = env::var_os("ISOBRONT_TEST_CONNECTED") else {
        let dir = env::temp_dir().join(format!("isobront-transfer-{}", process::id()));
        fs::create_dir(&dir).unwrap();
        for port in ["analog", "digital"] {
            let dir = dir.join(port);
            fs::create_dir(&dir).unwrap();
            fs::write(dir.join("alsa.conf"), alsa(&dir)).unwrap();
            let status = process::Command::new(env::current_exe().unwrap())
                .args(["--exact", "connected_test::connected_transfer", "--nocapture"])
                .env("ISOBRONT_TEST_CONNECTED", &dir)
                .env("ISOBRONT_RUNTIME_DIR", dir.join("run"))
                .env("ISOBRONT_CONFIG_DIR", dir.join("config"))
                .env("ISOBRONT_DATA_DIR", dir.join("data"))
                .env("ALSA_CONFIG_PATH", dir.join("alsa.conf"))
                .status()
                .unwrap();
            assert!(status.success(), "Connected test evidence {}", dir.display());
        }
        fs::remove_dir_all(dir).unwrap();
        return;
    };
    let dir = PathBuf::from(root);
    let digital = dir.ends_with("digital");
    eprintln!("{} UI transfer", if digital { "S/PDIF" } else { "RCA line" });
    assert_eq!(env::var_os("ISOBRONT_RUNTIME_DIR").unwrap(), dir.join("run"));
    assert_eq!(env::var_os("ALSA_CONFIG_PATH").unwrap(), dir.join("alsa.conf"));
    assert_eq!(fs::read_to_string(dir.join("alsa.conf")).unwrap(), alsa(&dir));
    let rx = dir.join("from-recorder");
    let tx = dir.join("to-recorder");
    // Put real music on the first two V-Tracks. Later, the sparse song
    // targets just the right side of this occupied pair.
    let jungle = Song::from_midi(JUNGLE).unwrap().song;
    let existing = dir.join("existing.wav");
    let mut music = Render::new(&jungle, Kit::default(), 44100, Some(4), false).unwrap();
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: 44100,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut wav = hound::WavWriter::create(&existing, spec).unwrap();
    while let Some(parts) = music.next_parts() {
        for sample in Bus::Mix.stereo(parts) {
            wav.write_sample((sample * 32767.0).round() as i16).unwrap();
        }
    }
    wav.finalize().unwrap();
    let mut model = Model(
        process::Command::new("python3")
            .arg("-B")
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../conformance/recorder_pipe.py"))
            .arg("--tx")
            .arg(&rx)
            .arg("--rx")
            .arg(&tx)
            .arg("--meter-wav")
            .arg(&existing)
            .args(["--sync", "MTC"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut ready = String::new();
    BufReader::new(model.0.stdout.take().unwrap()).read_line(&mut ready).unwrap();
    assert_eq!(ready, "ready\n");

    let target = Target::Pipes { rx, tx };
    let mut app = App::new(&egui::Context::default(), target.clone(), true, true);
    let (hands, held) = mpsc::channel();
    let mikro = Mikro { held: hands, display: Arc::new(Mutex::new(vec![0; 128 * 8])) };
    let display = mikro.display.clone();
    let mut held = Some(held);
    app.mikro = Some(Box::new(move || {
        let (mut held, display) = (held.take(), display.clone());
        MikroAt::Model(Box::new(move || Some(Box::new(Fingers(held.take()?, display.clone())))))
    }));
    let mut w =
        Harness::builder().with_size(vec2(1600.0, 900.0)).with_context_setup(theme::install).build_ui_state(
            move |ui, app: &mut App| {
                app.update_connection(ui.ctx());
                app.console.ui(ui, &*app.desk);
            },
            app,
        );
    w.run_steps(5);
    for change in [
        SongCommand::Bars { bars: 1 },
        SongCommand::Moves { on: false },
        SongCommand::Tempo { bpm: 172 },
        SongCommand::Paste { bar: 0, clip: jungle.copy_bar(4, false) },
    ] {
        w.state().desk.send(Command::Song(change)).unwrap();
    }
    w.run_steps(5);
    let before = w.state().desk.state().session.clone();
    assert!(before.unsaved && before.can_undo);
    assert!((0..8).all(|n| !before.song.notes(n, 0, before.song.end()).is_empty()));
    // An already occupied connection cannot consume the offline song.
    let busy = Link::start(target).unwrap();
    click(&mut w, "Connect VS-1680");
    wait(&mut w, "ownership conflict", |w, _| w.query_by_label_contains("VS is already in use").is_some());
    assert_eq!(w.state().desk.state().session, before);
    assert!(busy.state().session.song.events().is_empty());
    drop(busy);
    click(&mut w, "Connect VS-1680");
    wait(&mut w, "online", |_, s| s.link == Status::Online && s.at_rest() && s.routes().is_some());
    assert_eq!(w.state().desk.state().session, before);
    click(&mut w, "Undo");
    assert!(w.state().desk.state().session.song.events().is_empty());
    click(&mut w, "Redo");
    assert_eq!(w.state().desk.state().session.song, before.song);
    let client = Client::connect(None, None).unwrap().unwrap();
    assert_eq!(client.state().session.song, before.song);
    assert!(client.clock_origin().is_none());
    w.key_press(Key::Num1);
    w.run_steps(4);
    assert!(w.query_by_label("Track 3 level").is_some());
    assert!(client.show_tracker().unwrap());
    w.run_steps(4);
    assert!(w.query_by_label("Cue pair").is_none());
    if digital {
        click(&mut w, "S/PDIF");
        w.get_by_label("PCM name").focus();
        w.run_steps(3);
        w.get_by_label("PCM name").type_text("iec958");
        w.run_steps(3);
        w.key_press(Key::Escape);
        w.run_steps(3);
    } else {
        click(&mut w, "RCA line");
    }
    click(&mut w, "Read VS");
    wait(&mut w, "occupied V-Tracks", |w, s| {
        s.armed() == 0
            && w.query_by_label_contains("T01 V01  1 piece").is_some()
            && w.query_by_label_contains("T02 V01  1 piece").is_some()
    });
    eprintln!("PASS Tracker reported the existing recording on both sides before arming.");
    wait(&mut w, "read sync", |w, s| {
        s.setup(Setup::Sync) == Value::Reported(SyncGen::Mtc as u8)
            && w.query_by_label("Set MIDI clock…").is_some()
    });
    click(&mut w, "Set MIDI clock…");
    click(&mut w, "Cancel");
    assert_eq!(w.state().desk.state().setup(Setup::Sync), Value::Reported(SyncGen::Mtc as u8));
    click(&mut w, "Set MIDI clock…");
    click(&mut w, "Change sync");
    wait(&mut w, "MIDI clock", |_, s| s.setup(Setup::Sync) == Value::Reported(SyncGen::Clock as u8));
    assert!(w.state().desk.state().at_rest());
    eprintln!("PASS Cancel kept MTC. Confirmed MIDI clock change read back while stopped.");
    eprintln!(
        "PASS kept edited song and undo through owner conflict and connection. Shared controller brought Tracker into the owner."
    );

    client.send(Command::Set { strip: Strip::Input(2), param: Param::Route(4), value: 1 }).unwrap();
    wait(&mut w, "pre-existing route", |_, s| s.routes().is_some_and(|r| r.get(4, Strip::Input(2))));
    let backups = isobront_link::RouteFiles::open().unwrap();
    assert!(backups.names().unwrap().is_empty());
    wait(&mut w, "Mikro", |_, s| s.mikro.open);
    transfer_passes(&mut w, &client, &mikro, &dir, digital, false);
    // Keep just the Snare and Keys. This needs a right-only pass, a jump
    // over two empty pairs and a left-only pass, with no partner erased.
    let remove =
        [0, 2, 3, 4, 5, 7].into_iter().flat_map(|i| before.song.notes(i, 0, before.song.end())).collect();
    w.state().desk.send(Command::Song(SongCommand::Notes { remove, add: vec![] })).unwrap();
    w.run_steps(4);
    transfer_passes(&mut w, &client, &mikro, &dir, digital, true);
}

fn transfer_passes(w: &mut Window, client: &Client, mikro: &Mikro, dir: &Path, digital: bool, sparse: bool) {
    let song = w.state().desk.state().session.song.clone();
    let backups = isobront_link::RouteFiles::open().unwrap();
    let mut passes = Vec::new();
    let plans: &[PrintPlan] = if sparse {
        &[PrintPlan::Individual { pair: 0, bank: 0 }, PrintPlan::Individual { pair: 3, bank: 0 }]
    } else {
        &[
            PrintPlan::Mono { track: 4 },
            PrintPlan::Stereo { pair: 3 },
            PrintPlan::Individual { pair: 0, bank: 1 },
            PrintPlan::Individual { pair: 1, bank: 1 },
            PrintPlan::Individual { pair: 2, bank: 1 },
            PrintPlan::Individual { pair: 3, bank: 1 },
        ]
    };
    for (n, &plan) in plans.iter().enumerate() {
        if n > 0 || sparse {
            if n >= 3 || (sparse && n > 0) {
                click(w, "Next pair + zero");
            } else if sparse {
                // No pass is cued, so the bar on this page is the Tracker's.
                // The recorder goes back to zero from another page.
                for key in [Key::Num1, Key::Z, Key::Num8] {
                    w.key_press(key);
                    w.run_steps(4);
                }
            } else {
                w.key_press(Key::Z);
                w.run_steps(4);
            }
            wait(w, "locate zero", |_, s| {
                s.at_rest() && s.position.is_some_and(|p| p.blocks == 0) && !s.position_counted
            });
        }
        match (sparse, n) {
            (true, 0) => {
                click(w, "VS destination");
                click(w, "T1 to T8");
                click(w, "1 + 2");
            }
            (false, 0) => {
                click(w, "Mono mix");
                click(w, "VS destination");
                click(w, "T5");
            }
            (false, 1) => {
                click(w, "Stereo mix");
                click(w, "VS destination");
                click(w, "T7 + T8");
            }
            (false, 2) => {
                click(w, "Individual");
                click(w, "VS destination");
                click(w, "T9 to T16");
            }
            _ => assert!(w.query_by_label_contains("Carrier open").is_some()),
        }
        wait(w, "route button available after locate", |w, s| {
            PrintSetup::read(s, plan, digital).is_ok_and(|setup| !setup.ready())
                && w.query_by_label("Route & arm…").is_some_and(|b| !b.accesskit_node().is_disabled())
        });
        let previous = w.state().desk.state();
        let routes = previous.routes().unwrap();
        click(w, "Route & arm…");
        wait(w, "route confirmation", |w, _| {
            w.query_by_label("Apply routing and arms").is_some_and(|b| !b.accesskit_node().is_disabled())
        });
        if sparse && n == 0 {
            wait(w, "occupied right side in routing review", |w, _| {
                w.query_by_label_contains("only  >  T02 V01  1 piece").is_some()
            });
            assert!(w.query_by_label_contains("only  >  T01 V01").is_none());
        }
        if n == 0 && !sparse {
            click(w, "Cancel");
            assert_eq!(w.state().desk.state().armed(), 0);
            assert_eq!(w.state().desk.state().routes(), Some(routes));
            click(w, "Route & arm…");
            wait(w, "review setup", |w, _| {
                w.query_by_label("Apply routing and arms").is_some_and(|b| !b.accesskit_node().is_disabled())
            });
            let old = PrintSetup::read(&w.state().desk.state(), plan, digital).unwrap();
            client.send(Command::Set { strip: Strip::Track(4), param: Param::Take, value: 2 }).unwrap();
            wait(w, "changed take", |w, s| {
                s.strip(Strip::Track(4))[Param::Take] == Value::Reported(2)
                    && w.query_by_label_contains("Setup changed").is_some()
            });
            assert!(w.get_by_label("Apply routing and arms").accesskit_node().is_disabled());
            assert!(w.state().desk.prepare_print(old).is_err());
            click(w, "Cancel");
            assert_eq!(w.state().desk.state().armed(), 0);
            assert_eq!(w.state().desk.state().routes(), Some(routes));
            click(w, "Route & arm…");
            wait(w, "review changed take", |w, _| {
                w.query_by_label("Apply routing and arms").is_some_and(|b| !b.accesskit_node().is_disabled())
            });
        }
        click(w, "Apply routing and arms");
        wait(w, "reported destinations", |_, s| PrintTarget::read(s, plan, digital, 44100).is_ok());
        let prepared = w.state().desk.state();
        let mask = if sparse { [1 << 1, 1 << 6][n] } else { plan.mask() };
        assert_eq!(prepared.armed(), mask);
        assert_eq!(prepared.record, Record::Off);
        let mut expected = routes;
        for (track, input) in plan.feeds(digital).filter(|(t, _)| mask & (1 << t) != 0) {
            for strip in Strip::all() {
                expected.set(track, strip, strip == input);
            }
        }
        assert_eq!(prepared.routes(), Some(expected));
        if routes != expected {
            let names = backups.names().unwrap();
            assert!(names.iter().any(|name| backups.load(name) == Ok(routes)));
        }
        let reviewed = PrintTarget::read(&prepared, plan, digital, 44100).unwrap();
        let reported = |param| {
            (0..16)
                .map(|i| {
                    let Value::Reported(value) = prepared.strip(Strip::Track(i))[param] else {
                        panic!("unconfirmed track {}", i + 1)
                    };
                    value
                })
                .collect::<Vec<_>>()
        };
        passes.push(serde_json::json!({
            "rate": reviewed.rate, "routes": prepared.routes().unwrap(),
            "status": reported(Param::Status), "takes": reported(Param::Take)
        }));
        // A second program starts no pass, whatever question it names.
        let refused = client.record_tracker(reviewed, 0);
        assert!(matches!(refused, Err(SendError::Refused(Refusal::NotConnected))), "{refused:?}");
        assert!(PrintTarget::read(&prepared, plan, !digital, 44100).is_err());
        match (sparse, n) {
            (true, 0) => click(w, "Cue pair"),
            (false, 0) => click(w, "Cue mix"),
            (false, 1 | 2) => click(w, "Re-cue"),
            _ => {}
        }
        wait(w, "output ready", |w, _| w.query_by_label("Review…").is_some());
        // One pass is asked for and started on the Mikro.
        let there = !sparse && n == 3;
        if there {
            mikro.tap(REC);
        } else {
            click(w, "Review…");
        }
        wait(w, "fresh arm check", |w, _| w.query_by_label("Start recording").is_some());
        if there {
            let state = w.state().desk.state();
            let pass = state.question.as_ref().and_then(|question| question.pass.clone());
            assert!(pass.is_some_and(|pass| state.page().text().contains(&pass[..4])));
            // The whole pass, written here from the plan and its two tracks:
            // the fourth one sends the second pair to tracks 11 and 12.
            assert_eq!(plan, PrintPlan::Individual { pair: 1, bank: 1 });
            let pass = state.question.as_ref().and_then(|question| question.pass.as_deref());
            assert_eq!(pass, Some("Individual   pair 2 of 4   to T11 + T12"));
        }
        if sparse {
            let track = [2, 7][n];
            assert!(w.query_by_label(&format!("Record on track {track}?")).is_some());
            // The stereo source preloads T2 and feeds IN 1/2. The earlier
            // stereo pass wrote T7 only on the analog model. Its IN 9/10
            // have no WAV channels, so the digital model still reports 0.
            let pieces = if n == 0 || !digital { "1 piece" } else { "0 pieces" };
            wait(w, "piece count in single-track review", |w, _| {
                w.query_by_label_contains(&format!("T{track} V1  {pieces}")).is_some()
            });
        } else if n == 1 {
            wait(w, "unused stereo destinations", |w, _| {
                w.query_by_label_contains("T7 V1  0 pieces").is_some()
                    && w.query_by_label_contains("T8 V1  0 pieces").is_some()
            });
        } else if n == 0 {
            assert!(w.query_by_label("Record on track 5?").is_some());
            wait(w, "changed V-Track in record review", |w, _| {
                w.query_by_label_contains("T5 V3  0 pieces").is_some()
            });
        }
        assert_eq!(w.state().desk.state().record, Record::Off);
        if there {
            // Its display has to name the tracks for a moment, with every
            // dot of the page that asks.
            let asked = w.state().desk.state().page();
            let text = asked.text();
            assert!(text.starts_with("Record on") && text.ends_with("[ENTER starts it]"), "{text}");
            // Every line of it, written here and not taken from the program.
            let lines = ["Record on tracks 11", "and 12?", "Individual pair 2 of", "4 to T11 + T12"];
            let wanted = isobront_engine::Page::Text {
                lines: lines.map(Into::into).into(),
                foot: Some("ENTER starts it".into()),
            };
            assert_eq!(asked, wanted);
            wait(w, "the question on its display", |_, s| s.page() == asked && mikro.shows(&asked));
            let named = Instant::now();
            wait(w, "time to read", |_, _| named.elapsed() > Duration::from_millis(800));
            assert!(mikro.shows(&asked), "it still asks that");
            // Its dots are those of the kept picture. No program draws this one.
            let picture = include_str!("../../isobront-link/src/mikro/pages/tracker.txt");
            assert!(mikro.dots() == picture, "the display shows\n{}", mikro.dots());
            mikro.tap(ENTER);
        } else {
            click(w, "Start recording");
        }
        // The window takes the question away in the frame after the state has
        // none. Its button goes sooner: while the recorder is asked once more.
        wait(w, "MIDI Start", |w, s| {
            s.print.is_some_and(|run| run.started.is_some())
                && w.query_by_label("Start recording").is_none()
                && w.query_by_label_contains("Record on track").is_none()
        });
        assert!(w.state().desk.state().question.is_none());
        assert_eq!(w.state().desk.state().print.unwrap().target, reviewed);
        w.key_press(Key::Num1);
        w.run_steps(4);
        w.get_by_label("Track 3 level").set_value_accesskit(71.0 + n as f64);
        w.run_steps(3);
        client.send(Command::Set { strip: Strip::Track(1), param: Param::Pan, value: 51 + n as u8 }).unwrap();
        for blocked in [
            Command::Track { track: 0, status: TrackStatus::Arm },
            Command::Set { strip: Strip::Input(0), param: Param::Level, value: 19 },
            Command::Set { strip: Strip::Input(0), param: Param::Route(0), value: 1 },
            Command::Set { strip: Strip::Track(4), param: Param::Take, value: 4 },
            Command::Transport { action: Mmc::Play, confirmed: false },
            Command::Song(SongCommand::Tempo { bpm: 98 }),
        ] {
            assert!(matches!(client.send(blocked), Err(SendError::Refused(Refusal::Recording))));
        }
        assert_eq!(w.state().desk.state().strip(Strip::Track(2))[Param::Level].get(), Some(71 + n as u8));
        assert!(w.query_by_label("Tracker (8)").is_some());
        wait(w, "auto-stop", |_, s| s.at_rest() && s.print.is_none());
        wait(w, "fader readback", |_, s| {
            s.strip(Strip::Track(2))[Param::Level] == Value::Reported(71 + n as u8)
                && s.strip(Strip::Track(1))[Param::Pan] == Value::Reported(51 + n as u8)
        });
        click(w, "Tracker (8)");
        assert!(w.query_by_label_contains("Holding silence").is_some());
        eprintln!(
            "PASS {plan:?} automatic Stop, exact routes and arms, live mixer and shared pan read back, other recording controls locked"
        );
    }
    assert!(w.query_by_label("Next pair + zero").is_none());
    click(w, "Release output");
    wait(w, "PCM closed", |w, _| w.query_by_label("Cue pair").is_some());
    let raw = fs::read(dir.join("audio.raw")).unwrap();
    let (chunks, rest) = raw.as_chunks::<8>();
    assert!(rest.is_empty());
    let mut from = 0;
    for (&plan, snapshot) in plans.iter().zip(&mut passes) {
        let mut render = Render::new(&song, Kit::default(), 44100, None, false).unwrap();
        let mut expected = Vec::new();
        while let Some(parts) = render.next_parts() {
            let [left, right] = Bus::Mix.stereo(parts);
            let pair = match plan {
                PrintPlan::Mono { .. } => [(left + right) / 2.0, 0.0],
                PrintPlan::Stereo { .. } => [left, right],
                PrintPlan::Individual { pair, .. } => {
                    [parts[2 * pair as usize], parts[2 * pair as usize + 1]]
                }
            };
            let mut frame = [0u8; 8];
            for (dst, sample) in frame.as_chunks_mut::<4>().0.iter_mut().zip(pair) {
                dst.copy_from_slice(&(((sample * 8388607.0).round() as i32) << 8).to_ne_bytes());
            }
            expected.push(frame);
        }
        let first = expected.iter().position(|v| *v != [0; 8]).unwrap();
        let start = from + chunks[from..].iter().position(|v| *v != [0; 8]).unwrap() - first;
        assert!(start - from > 44100, "missing lead");
        assert!(chunks[start..].starts_with(&expected), "{plan:?} differed from the rendered reference");
        snapshot["offset"] = start.into();
        snapshot["frames"] = expected.len().into();
        from = start + expected.len();
        eprintln!("PASS {plan:?} all {} stereo frames matched", expected.len());
    }
    assert!(chunks[from..].iter().all(|v| *v == [0; 8]));
    fs::write(dir.join("passes.json"), serde_json::to_vec(&passes).unwrap()).unwrap();
    let status = process::Command::new("python3")
        .arg("-B")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../tracker/check_takes.py"))
        .arg(dir)
        .arg(if sparse { "sparse" } else { "full" })
        .status()
        .unwrap();
    assert!(status.success(), "virtual recorder audio comparison failed");
}
