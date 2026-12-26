//! What the pads of the Maschine Mikro and its PLAY reach: the output that
//! the Tracker has open. The window says which one it is. The link asks from
//! its own threads, also while it has the engine. So nothing here waits for
//! the window or for the engine, and no panic gets out to those threads.
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Mutex, MutexGuard, PoisonError},
    time::Instant,
};
use vs_engine::Local;
use vs_link::Sounds;
use vs_tracker::{Bus, Live, MISTAKE};

/// The output that the Tracker has open.
pub(super) struct Open {
    pub(super) live: Live,
    /// Which lanes it plays.
    pub(super) bus: Bus,
    /// It plays the song. The ticks of a single strike are not those of the song.
    pub(super) song: bool,
}

impl Sounds for Open {
    /// A strike that nobody can hear was not taken. A release always goes on.
    fn play(&self, lane: u8, key: u8, velocity: u8) -> bool {
        let sounds = match self.bus {
            Bus::Pair(pair) => lane / 2 == pair,
            Bus::Solo(only) => lane == only,
            _ => true,
        };
        (sounds || velocity == 0) && self.live.play(lane, key, velocity)
    }

    /// A preview has no song that begins or rests. It ends instead.
    fn song(&self, play: bool) -> bool {
        self.live.song(play) || self.live.end()
    }

    fn at(&self, time: Instant) -> Local {
        // It is there from the click on. A song says itself where it is.
        let other = self.live.preview();
        if !self.live.open() {
            return Local { other, ..Local::default() };
        }
        let song = self.song.then_some(&self.live);
        let span = song.and_then(Live::span);
        Local {
            open: true,
            heard: song.and_then(|live| live.heard(time)),
            span,
            once: song.is_some_and(Live::once),
            other: other && span.is_none(),
            why: None,
        }
    }
}

/// The open output, or why there is none.
#[derive(Default)]
struct Output {
    open: Option<Box<dyn Sounds>>,
    why: Option<String>,
    /// A panic below took it away. The window has not heard of it yet.
    broke: bool,
}

impl Output {
    /// Asks the open output. One that panics is not asked again.
    fn ask<T>(&mut self, question: impl FnOnce(&dyn Sounds) -> T) -> Option<T> {
        let open = self.open.as_deref()?;
        let answer = catch_unwind(AssertUnwindSafe(|| question(open))).ok();
        if answer.is_none() {
            *self = Self { open: None, why: Some(MISTAKE.into()), broke: true };
        }
        answer
    }
}

/// The sink of the link and of the offline window. It stays the same while
/// outputs come and go.
#[derive(Default)]
pub(super) struct Pads(Mutex<Output>);

impl Pads {
    pub(super) fn set(&self, open: Option<Box<dyn Sounds>>, why: Option<String>) {
        *self.output() = Output { open, why, broke: false };
    }

    /// The output that was set last ended in a panic.
    pub(super) fn broke(&self) -> bool {
        self.output().broke
    }

    fn output(&self) -> MutexGuard<'_, Output> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Sounds for Pads {
    fn play(&self, lane: u8, key: u8, velocity: u8) -> bool {
        self.output().ask(|open| open.play(lane, key, velocity)).unwrap_or(false)
    }

    fn song(&self, play: bool) -> bool {
        self.output().ask(|open| open.song(play)).unwrap_or(false)
    }

    fn at(&self, time: Instant) -> Local {
        let mut output = self.output();
        match output.ask(|open| open.at(time)) {
            Some(local) if local.open => local,
            local => Local { why: output.why.clone(), ..local.unwrap_or_default() },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::Tracker;
    use super::*;
    use crate::{console::Offline, theme};
    use egui::vec2;
    use egui_kittest::{Harness, kittest::Queryable};
    use std::{
        env, fs, io,
        panic::resume_unwind,
        path::{Path, PathBuf},
        process::{self, Command},
        sync::Arc,
        thread::sleep,
        time::Duration,
    };
    use vs_engine::{MikroMode, State};
    use vs_link::{Desk, Link, MikroAt, Options, Target, Wire};

    /// Buttons of the Mikro, as bits of its first report.
    const PLAY: u32 = 1 << 3;
    const PAD_MODE: u32 = 1 << 29;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Question {
        Play,
        Song,
        At,
    }

    /// An open output with a fault. One of the questions ends in a panic,
    /// here without a report of it.
    struct Faulty(Question);

    impl Faulty {
        fn asked(&self, question: Question) {
            if question == self.0 {
                resume_unwind(Box::new("elsewhere"));
            }
        }
    }

    impl Sounds for Faulty {
        fn play(&self, _lane: u8, _key: u8, _velocity: u8) -> bool {
            self.asked(Question::Play);
            true
        }
        fn song(&self, _play: bool) -> bool {
            self.asked(Question::Song);
            true
        }
        fn at(&self, _time: Instant) -> Local {
            self.asked(Question::At);
            Local { open: true, ..Local::default() }
        }
    }

    #[test]
    fn a_lock_that_a_panic_left_behind_is_still_good() {
        let pads = Pads::default();
        let panics = || {
            let _held = pads.0.lock();
            resume_unwind(Box::new("elsewhere"))
        };
        let Err(_) = catch_unwind(AssertUnwindSafe(panics));
        assert!(pads.0.is_poisoned());
        pads.set(None, Some("Choose one.".into()));
        assert_eq!((pads.play(0, 60, 90), pads.song(true)), (false, false));
        assert_eq!(pads.at(Instant::now()).why.as_deref(), Some("Choose one."));
    }

    /// What is pressed on the Mikro now, and how often it was opened.
    #[derive(Clone, Default)]
    struct Hands(Arc<Mutex<(u32, u16, usize)>>);

    impl Hands {
        fn at(&self) -> MikroAt {
            let hands = self.clone();
            MikroAt::Model(Box::new(move || {
                hands.0.lock().unwrap().2 += 1;
                Some(Box::new(Model { hands: hands.clone(), held: 0 }))
            }))
        }

        /// A button for a moment, or the pad 1.
        fn press(&self, button: u32, pressure: u16) {
            *self.0.lock().unwrap() = (button, pressure, self.opened());
        }

        fn opened(&self) -> usize {
            self.0.lock().unwrap().2
        }
    }

    struct Model {
        hands: Hands,
        held: u32,
    }

    impl Wire for Model {
        fn read(&mut self, report: &mut [u8], _limit: Duration) -> io::Result<usize> {
            sleep(Duration::from_millis(2));
            let (button, pressure, _) = *self.hands.0.lock().unwrap();
            if self.held != button {
                self.held = button;
                (report[0], report[5]) = (1, 0);
                report[1..5].copy_from_slice(&button.to_le_bytes());
                return Ok(6);
            }
            report[0] = 0x20;
            for (i, word) in report[1..65].as_chunks_mut::<2>().0.iter_mut().enumerate() {
                let i = i as u16 % 16;
                *word = (i << 12 | if i == 12 { pressure } else { 0 }).to_le_bytes();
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

    /// Runs a test in a process of its own, where the line output is no
    /// sound device.
    fn alone(name: &str, run: fn(&Path)) {
        if let Some(dir) = env::var_os("VS_TEST_FAULT").map(PathBuf::from) {
            assert_eq!(env::var_os("ALSA_CONFIG_PATH").unwrap(), dir.join("alsa.conf"));
            return run(&dir);
        }
        let dir = env::temp_dir().join(format!("vs-fault-{}", process::id()));
        fs::create_dir(&dir).unwrap();
        let nothing = "pcm.null { type null }\npcm.default { type null }\n";
        fs::write(dir.join("alsa.conf"), nothing).unwrap();
        let status = Command::new(env::current_exe().unwrap())
            .args(["--exact", &format!("tracker::pads::tests::{name}"), "--nocapture"])
            .env("VS_TEST_FAULT", &dir)
            .env("ALSA_CONFIG_PATH", dir.join("alsa.conf"))
            .status()
            .unwrap();
        fs::remove_dir_all(dir).unwrap();
        assert!(status.success());
    }

    /// The page of the Tracker, and the desk whose threads ask its sink. The
    /// time of the window is what the test says.
    struct Room {
        w: Harness<'static, (Tracker, Box<dyn Desk>)>,
        hands: Hands,
        now: f64,
    }

    impl Room {
        fn new(mut tracker: Tracker, desk: Box<dyn Desk>, hands: Hands, offline: bool) -> Self {
            tracker.init(offline);
            let draw = |ui: &mut egui::Ui, (tracker, desk): &mut (Tracker, Box<dyn Desk>)| {
                let (mut state, mut commands) = (desk.state(), Vec::new());
                tracker.follow(ui, &mut state, &**desk, &mut commands);
                tracker.ui(ui, &state, &**desk, true);
            };
            let w = Harness::builder()
                .with_size(vec2(1400.0, 900.0))
                .with_context_setup(theme::install)
                .build_ui_state(draw, (tracker, desk));
            Self { w, hands, now: 100.0 }
        }

        fn local(&self) -> Local {
            self.w.state().1.state().mikro.local.clone()
        }

        fn step(&mut self) {
            self.w.input_mut().time = Some(self.now);
            self.w.step();
            sleep(Duration::from_millis(5));
        }

        fn until(&mut self, what: &str, check: impl Fn(&Self) -> bool) {
            let end = Instant::now() + Duration::from_secs(20);
            while !check(self) {
                assert!(Instant::now() < end, "no {what}: {:?}", self.w.state().1.state().mikro);
                self.step();
            }
        }

        /// Touches the Mikro until this is so, and does not draw the window.
        /// The thread of the Mikro forgets a touch when it could not look for
        /// 60 ms, as when this computer is busy. Then it is touched again.
        fn touch(&self, button: u32, pressure: u16, check: impl Fn(&State) -> bool) -> bool {
            (0..5).any(|_| {
                self.hands.press(button, pressure);
                let end = Instant::now() + Duration::from_secs(1);
                let mut came = false;
                while !came && Instant::now() < end {
                    sleep(Duration::from_millis(5));
                    came = check(&self.w.state().1.state());
                }
                self.hands.press(0, 0);
                // It has to see that it was let go.
                sleep(Duration::from_millis(50));
                came
            })
        }
    }

    /// A fault in the sink reaches a thread of the Mikro for a strike, and
    /// the one that has the engine for PLAY and for each look. With a
    /// recorder that one serves MIDI. The window asks nothing of the sink.
    #[test]
    fn a_fault_in_the_sink_is_told_and_ends_no_thread() {
        alone("a_fault_in_the_sink_is_told_and_ends_no_thread", |dir| {
            for offline in [true, false] {
                let (tracker, hands) = (Tracker::default(), Hands::default());
                let sounds = tracker.sounds();
                let desk: Box<dyn Desk> = if offline {
                    let mut desk = Offline::new(&egui::Context::default());
                    desk.use_mikro(hands.at(), Some(sounds), None);
                    Box::new(desk)
                } else {
                    let nowhere = || dir.join("no-recorder");
                    let link = Link::start(Options {
                        runtime_dir: Some(dir.join("runtime")),
                        ..Target::Pipes { rx: nowhere(), tx: nowhere() }.into()
                    });
                    let link = link.unwrap();
                    link.use_sounds(sounds);
                    link.use_mikro(hands.at());
                    Box::new(link)
                };
                let mut room = Room::new(tracker, desk, hands, offline);
                room.w.get_by_label("RCA line").click();
                room.until("Mikro", |room| room.w.state().1.state().mikro.open);
                assert!(room.touch(PAD_MODE, 0, |state| state.mikro.mode == MikroMode::Pads));
                room.until("output", |room| room.local().open);
                for question in [Question::At, Question::Play, Question::Song] {
                    let pads = room.w.state().0.deck.pads.clone();
                    pads.output().open = Some(Box::new(Faulty(question)));
                    // Nobody has to touch it for the first one.
                    let (button, pressure) = match question {
                        Question::At => (0, 0),
                        Question::Play => (0, 1500),
                        Question::Song => (PLAY, 0),
                    };
                    // Its threads go on, and they know why nothing sounds.
                    let told =
                        room.touch(button, pressure, |s| s.mikro.local.why.as_deref() == Some(MISTAKE));
                    assert!(told, "{offline} {question:?}: {:?}", room.local());
                    assert!(room.w.query_by_label(MISTAKE).is_none());
                    // The window tells it, and opens the output again.
                    room.step();
                    room.step();
                    assert!(room.w.query_by_label(MISTAKE).is_some(), "{offline} {question:?}");
                    room.now += 1.9;
                    for _ in 0..20 {
                        room.step();
                    }
                    assert_eq!(room.local().why.as_deref(), Some(MISTAKE));
                    room.now += 0.2;
                    room.until("output again", |room| room.local().open);
                    room.step();
                    room.step();
                    assert!(room.w.query_by_label(MISTAKE).is_none());
                }
                // The Mikro was never closed.
                assert_eq!(room.hands.opened(), 1);
            }
        });
    }
}
