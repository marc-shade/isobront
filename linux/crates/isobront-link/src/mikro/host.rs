//! Runs a Mikro for an engine that has no link to a recorder.

use super::{LAST, MikroAt, Runner, Said, Sounds};
use crate::{
    Kept, Link, LinkError, NOT_KEPT, runtime_dir,
    settings::{Choices, Had, Keeper, MikroChoice, Place, Settings},
    worker::{Event, IDLE, SCAN, lock},
};
use isobront_engine::{Engine, MikroMode, State};
use std::{
    sync::{
        Arc, Mutex, MutexGuard,
        mpsc::{self, Receiver, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// Runs the Mikro for the engine of a window without a recorder, on a thread
/// of its own: a strike must sound also while the window is not drawn.
///
/// Never drop it while the engine is locked. It waits for its thread then,
/// and that one needs the engine once more.
pub struct MikroHost {
    events: Sender<Event>,
    thread: Option<JoinHandle<()>>,
    /// None: nothing is kept.
    choices: Option<Arc<Mutex<Choices>>>,
}

impl MikroHost {
    /// `since` is when the time of the engine began. `changed` is called on
    /// the host's thread after each change of the state. The engine is free
    /// then, so it may ask for the state. Whether the Mikro is used is kept
    /// at `kept`, and what its pads do, where the window with the recorder
    /// keeps both too.
    pub fn start(
        engine: Arc<Mutex<Engine>>,
        at: MikroAt,
        sounds: Option<Arc<dyn Sounds>>,
        since: Instant,
        kept: Option<Kept>,
        changed: Box<dyn Fn() + Send>,
    ) -> Self {
        let (events, inbox) = mpsc::channel();
        let mut mikro = Runner::default();
        mikro.use_it(at);
        if let Some(sounds) = sounds {
            mikro.use_sounds(sounds);
        }
        let mut host = Host::new(engine, mikro, events.clone(), since, changed);
        if let Some(kept) = kept {
            host.keep(kept);
        }
        let choices = host.keeper.as_ref().map(|keeper| keeper.choices.clone());
        Self { events, thread: Some(thread::spawn(move || host.run(&inbox))), choices }
    }

    /// A link goes on with the Mikro, whose pads do this, and keeps what is
    /// chosen from now on. None: nothing was kept.
    pub(crate) fn give(&self, mode: MikroMode) -> Option<Had> {
        self.choices.as_ref().map(|choices| Keeper::give(choices, mode))
    }

    /// What plays its pads and the Tracker's song on this computer. As with
    /// [`Link::use_sounds`](crate::Link::use_sounds), one that is open is
    /// closed and opened again with this. The outputs are asked while the
    /// engine is locked, so they may not ask it for anything.
    pub fn use_sounds(&self, sounds: Arc<dyn Sounds>) {
        // Its thread is gone only after a panic.
        _ = self.events.send(Event::UseSounds(sounds));
    }

    /// The window has a recorder now, with this link. The Mikro goes dark by
    /// itself, and nobody else gets it before the link had its turn. Nothing
    /// here waits for that, as dropping it does.
    pub fn leave(mut self, link: &Link) {
        // Its thread is gone only after a panic, and the Mikro with it.
        _ = self.events.send(Event::Leave(link.events()));
        self.thread = None;
    }
}

impl Drop for MikroHost {
    fn drop(&mut self) {
        // One that has left ends by itself, and still hears of last presses:
        // it is not to be told to stop.
        let Some(thread) = self.thread.take() else { return };
        _ = self.events.send(Event::Stop);
        // A panic there was already printed by the panic handler.
        _ = thread.join();
    }
}

/// What runs on the host's thread.
struct Host {
    engine: Arc<Mutex<Engine>>,
    mikro: Runner,
    /// It is looked after as the engine wants it: used, or left alone.
    on: bool,
    /// None: it is time for the next look.
    looked: Option<Instant>,
    events: Sender<Event>,
    since: Instant,
    changed: Box<dyn Fn() + Send>,
    /// The state that the window was told of last.
    told: Option<State>,
    keeper: Option<Keeper>,
    /// What was read, with what was chosen here since.
    chosen: Settings,
    /// Why the Mikro cannot be used.
    trouble: Option<String>,
    /// Why the choice could not be read or written.
    unsaved: Option<String>,
}

/// The engine, and its time now. The window can have had the engine for a
/// while and moved it on, so the time from before that would be too early.
fn take(engine: &Mutex<Engine>, since: Instant) -> (MutexGuard<'_, Engine>, Duration) {
    let engine = lock(engine);
    (engine, since.elapsed())
}

impl Host {
    fn new(
        engine: Arc<Mutex<Engine>>,
        mikro: Runner,
        events: Sender<Event>,
        since: Instant,
        changed: Box<dyn Fn() + Send>,
    ) -> Self {
        Self {
            engine,
            mikro,
            on: false,
            looked: None,
            events,
            since,
            changed,
            told: None,
            keeper: None,
            chosen: Settings::default(),
            trouble: None,
            unsaved: None,
        }
    }

    /// Begins with what was chosen the last time, and keeps what is chosen
    /// from now on.
    fn keep(&mut self, kept: Kept) {
        match Settings::load(&kept.settings) {
            Ok(chosen) => self.chosen = chosen,
            Err(why) => self.unsaved = Some(why),
        }
        lock(&self.engine).mikro_chosen(self.chosen.mikro.on, self.chosen.mikro.mode);
        let events = self.events.clone();
        // The host is gone only while the window is closing.
        let told = move |trouble| _ = events.send(Event::Settings(trouble));
        let keeper = kept.runtime_dir.map_or_else(runtime_dir, Ok).and_then(|runtime_dir| {
            let file = kept.settings;
            let place = Place { file: file.clone(), runtime_dir, renews: false };
            Keeper::start(place, self.chosen.clone(), told).map_err(|e| LinkError::Io(file, e))
        });
        match keeper {
            Ok(keeper) => self.keeper = Some(keeper),
            Err(why) => self.unsaved = Some(why.to_string()),
        }
    }

    fn run(mut self, inbox: &Receiver<Event>) {
        loop {
            self.look_after();
            self.transmit();
            let Ok(event) = inbox.recv_timeout(IDLE) else { continue };
            if let Event::Leave(next) = event {
                return self.leave(&next, inbox);
            }
            if !self.hear(event) {
                return;
            }
        }
    }

    /// The link that hears of this goes on with the Mikro, which goes dark by
    /// itself. Its thread can still tell of a last press meanwhile. So the
    /// link hears what the pads do now, and what they did before that.
    fn leave(mut self, next: &Sender<Event>, inbox: &Receiver<Event>) {
        let began = Instant::now();
        if let Some(last) = self.mikro.leave() {
            // A link that is gone needs it no more.
            _ = next.send(Event::After(last));
        }
        let mut before = self.keeper.as_ref().and_then(|keeper| lock(&keeper.choices).given);
        loop {
            let mode = lock(&self.engine).state().mikro.mode;
            if let Some(before) = before.replace(mode) {
                _ = next.send(Event::Pads(before, mode));
            }
            let Ok(event) = inbox.recv_timeout(LAST.saturating_sub(began.elapsed())) else { break };
            if let Event::Mikro(_, Said::Opened) = event {
                // It was given away while it was opened. A press can come
                // right behind this, and the engine hears none before it.
                let (mut engine, now) = take(&self.engine, self.since);
                engine.mikro_open(true, now);
            } else {
                self.hear(event);
            }
        }
        let (mut engine, now) = take(&self.engine, self.since);
        engine.mikro_open(false, now);
    }

    /// Looks whether it is plugged in, when it is time for that. The engine
    /// is free meanwhile.
    fn look_after(&mut self) {
        if self.looked.is_some_and(|looked| looked.elapsed() < SCAN) {
            return;
        }
        self.looked = Some(Instant::now());
        self.on = lock(&self.engine).state().mikro.on;
        self.trouble = self.mikro.look_after(self.on, &self.events);
        lock(&self.engine).ports().troubles = self.troubles();
    }

    fn troubles(&self) -> Vec<String> {
        let unsaved = self.unsaved.as_ref().map(|why| format!("{NOT_KEPT}: {why}"));
        self.trouble.iter().cloned().chain(unsaved).collect()
    }

    /// False at the end.
    fn hear(&mut self, event: Event) -> bool {
        let (mut engine, now) = take(&self.engine, self.since);
        match event {
            Event::Mikro(generation, said) if generation == self.mikro.generation() => {
                self.mikro.said(said, &mut engine, self.since, now);
            }
            Event::UseSounds(sounds) => self.mikro.use_sounds(sounds),
            Event::Settings(trouble) => {
                self.unsaved = trouble;
                engine.ports().troubles = self.troubles();
            }
            Event::Stop => {
                engine.mikro_open(false, now);
                return false;
            }
            _ => {}
        }
        true
    }

    fn transmit(&mut self) {
        let (mut engine, now) = take(&self.engine, self.since);
        // There is no recorder and no synthesizer to send this to.
        self.mikro.poll(&mut engine, now);
        engine.played();
        let used = MikroChoice::of(engine.state());
        let same = used.on == self.on;
        self.mikro.show(&mut engine, same, now);
        if !same {
            // Nobody waits for the next look when it was switched.
            self.looked = None;
        }
        if self.chosen.mikro != used {
            self.chosen.mikro = used;
            if let Some(keeper) = &self.keeper {
                keeper.keep(&self.chosen);
            }
        }
        if self.told.as_ref() == Some(engine.state()) {
            return;
        }
        self.told = Some(engine.state().clone());
        drop(engine);
        (self.changed)();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Desk, Options, SendError, Target, Wire,
        mikro::{LOOK, PERIOD},
        mikro_picture,
        worker::STALE,
    };
    use isobront_engine::{Command, Control, Local, Note, Refusal, SongCommand, Turns, velocity};
    use isobront_proto::Strip;
    use std::{fs, io, path::Path, sync::mpsc::RecvTimeoutError};

    /// Bits in its first report, as the real one sent them on 2026-12-24.
    const SHIFT: u32 = 1;
    const REC: u32 = 1 << 2;
    const PLAY: u32 = 1 << 3;
    const RESTART: u32 = 1 << 7;
    const F2: u32 = 1 << 22;
    const SOLO: u32 = 1 << 25;
    const PAD_MODE: u32 = 1 << 29;
    /// Its own number of pad 3. It counts its rows from the top.
    const THIRD: u16 = 14;
    /// The place of the lamp of PAD MODE in the report with all of them.
    const PAD_MODE_LAMP: usize = 1 + 13;

    #[derive(Default)]
    struct Shown {
        lamps: Vec<u8>,
        dots: Vec<u8>,
        light: bool,
    }

    struct Model {
        reports: Receiver<Vec<u8>>,
        shown: Arc<Mutex<Shown>>,
        /// How long it takes each report that is written to it.
        slow: Duration,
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
            thread::sleep(self.slow);
            let mut shown = lock(&self.shown);
            match report {
                [0x80, ..] => shown.lamps = report.into(),
                [_, _, _, row, _, _, _, _, _, dots @ ..] => {
                    shown.dots.resize(8 * 128, 0);
                    shown.dots[usize::from(*row) * 128..][..dots.len()].copy_from_slice(dots);
                }
                _ => panic!("the Mikro has no such report: {report:02X?}"),
            }
            Ok(())
        }
        fn light(&mut self, on: bool) -> io::Result<()> {
            lock(&self.shown).light = on;
            Ok(())
        }
    }

    /// A model whose pads send all the time, as those of the real one. What
    /// comes while nobody reads it waits in the kernel.
    struct Streaming {
        model: Model,
        /// When the last read found nothing that waited, if it did.
        empty: Option<Instant>,
    }

    impl Wire for Streaming {
        fn read(&mut self, report: &mut [u8], limit: Duration) -> io::Result<usize> {
            let kept = self.model.read(report, Duration::ZERO)?;
            self.empty = (kept == 0).then(Instant::now);
            if kept > 0 { Ok(kept) } else { self.model.read(report, limit) }
        }
        fn write(&mut self, report: &[u8]) -> io::Result<()> {
            self.model.write(report)
        }
        fn light(&mut self, on: bool) -> io::Result<()> {
            thread::sleep(self.model.slow);
            self.model.light(on)
        }
        fn waited(&self) -> bool {
            self.empty.is_some()
        }
        fn found_empty(&self) -> Option<Instant> {
            self.empty
        }
    }

    /// The hands on it, and what it shows. It is plugged in again after each
    /// time that it was pulled out.
    #[derive(Clone, Default)]
    struct Hands {
        cable: Arc<Mutex<Option<Sender<Vec<u8>>>>>,
        shown: Arc<Mutex<Shown>>,
    }

    impl Hands {
        fn at(&self, slow: Duration) -> MikroAt {
            let hands = self.clone();
            MikroAt::Model(Box::new(move || {
                let (sender, reports) = mpsc::channel();
                *lock(&hands.cable) = Some(sender);
                Some(Box::new(Model { reports, shown: hands.shown.clone(), slow }))
            }))
        }

        /// One that sends a report of its pads every 1.33 ms. Nobody strikes them.
        fn streaming(&self, slow: Duration) -> MikroAt {
            let hands = self.clone();
            MikroAt::Model(Box::new(move || {
                let (sender, reports) = mpsc::channel();
                let pads = sender.clone();
                thread::spawn(move || {
                    let words = (0..32u16).flat_map(|i| ((i % 16) << 12).to_le_bytes());
                    let report: Vec<u8> = std::iter::once(0x20).chain(words).collect();
                    // Until the model is closed.
                    while pads.send(report.clone()).is_ok() {
                        thread::sleep(PERIOD);
                    }
                });
                *lock(&hands.cable) = Some(sender);
                let model = Model { reports, shown: hands.shown.clone(), slow };
                Some(Box::new(Streaming { model, empty: None }))
            }))
        }

        fn send(&self, report: Vec<u8>) {
            lock(&self.cable).as_ref().unwrap().send(report).unwrap();
        }

        /// These are held from now on, and no others.
        fn hold(&self, buttons: u32) {
            self.send([&[1][..], &buttons.to_le_bytes(), &[0]].concat());
        }

        fn tap(&self, button: u32) {
            self.hold(button);
            self.hold(0);
        }

        /// One pad goes down and comes up again.
        fn strike(&self, index: u16) {
            for pressure in std::iter::repeat_n(1500, 4).chain(std::iter::repeat_n(0, 13)) {
                let words = (0..32).map(|i| (i % 16) << 12 | if i % 16 == index { pressure } else { 0 });
                self.send(std::iter::once(0x20).chain(words.flat_map(u16::to_le_bytes)).collect());
            }
        }

        fn is_lit(&self) -> bool {
            lock(&self.shown).light
        }
    }

    /// An output for the pads. It plays the song when it is told to, and a
    /// little behind the second sixteenth is heard all the time.
    #[derive(Default)]
    struct Output {
        played: Mutex<Vec<(u8, u8, u8)>>,
        songs: Mutex<Vec<bool>>,
    }

    impl Sounds for Output {
        fn play(&self, lane: u8, key: u8, velocity: u8) -> bool {
            lock(&self.played).push((lane, key, velocity));
            true
        }
        fn song(&self, play: bool) -> bool {
            lock(&self.songs).push(play);
            true
        }
        fn at(&self, _time: Instant) -> Local {
            let plays = lock(&self.songs).last() == Some(&true);
            let (heard, span) = (plays.then_some(8), plays.then_some((0, 384)));
            Local { open: true, heard, span, ..Local::default() }
        }
    }

    /// An engine as the offline window has it, whose time began a while ago.
    fn offline() -> (Arc<Mutex<Engine>>, Instant) {
        let mut engine = Engine::new(0x10);
        engine.lost("Offline.");
        (Arc::new(Mutex::new(engine)), Instant::now() - Duration::from_secs(10))
    }

    fn started(engine: &(Arc<Mutex<Engine>>, Instant), at: MikroAt) -> MikroHost {
        MikroHost::start(engine.0.clone(), at, None, engine.1, None, Box::new(|| {}))
    }

    /// The link of a window that waits for a recorder.
    fn link(dir: &Path) -> Link {
        let nowhere = || dir.join("no-recorder");
        let options = Options {
            runtime_dir: Some(dir.join("runtime")),
            settings: Some(dir.join("settings.json")),
            ..Target::Pipes { rx: nowhere(), tx: nowhere() }.into()
        };
        Link::start(options).unwrap()
    }

    /// A host that keeps its choice where that link does.
    fn keeps(engine: &(Arc<Mutex<Engine>>, Instant), dir: &Path, at: MikroAt) -> MikroHost {
        let kept = Kept { settings: dir.join("settings.json"), runtime_dir: Some(dir.join("runtime")) };
        MikroHost::start(engine.0.clone(), at, None, engine.1, Some(kept), Box::new(|| {}))
    }

    /// "Use it" on the SESSION page.
    fn switch(engine: &(Arc<Mutex<Engine>>, Instant), on: bool) {
        lock(&engine.0).control(Control::Mikro { on }, engine.1.elapsed()).unwrap();
    }

    fn until(what: &str, check: impl Fn() -> bool) {
        let began = Instant::now();
        while !check() {
            assert!(began.elapsed() < Duration::from_secs(5), "no {what}");
            thread::sleep(Duration::from_millis(2));
        }
    }

    /// The engine's state comes to this.
    fn comes(engine: &(Arc<Mutex<Engine>>, Instant), what: &str, check: impl Fn(&State) -> bool) {
        until(what, || check(lock(&engine.0).state()));
    }

    #[test]
    fn it_runs_a_mikro_without_a_recorder() {
        let (engine, hands) = (offline(), Hands::default());
        let _host = started(&engine, hands.at(Duration::ZERO));
        comes(&engine, "Mikro", |s| s.mikro.open);
        assert_eq!(lock(&engine.0).state().mikro_text(), "connected");
        let shows = || {
            let page = lock(&engine.0).state().page();
            lock(&hands.shown).dots == mikro_picture(&page)
        };
        until("page on its display", shows);
        hands.hold(SHIFT);
        comes(&engine, "SHIFT", |s| s.mikro.shift);
        hands.tap(F2);
        comes(&engine, "pan", |s| !s.mikro.shift && s.mikro.turns == Turns::Pan);
        hands.strike(THIRD);
        comes(&engine, "the track of pad 3", |s| s.selected == Strip::Track(2));
        // What needs a recorder says so, and only for a moment.
        hands.tap(RESTART);
        comes(&engine, "refusal", |s| s.mikro.message.as_deref() == Some("The recorder is not connected."));
        until("refusal on its display", || lock(&engine.0).state().mikro.message.is_some() && shows());
        comes(&engine, "end of that", |s| s.mikro.message.is_none());

        // It is pulled out, and plugged in again.
        hands.hold(SHIFT);
        comes(&engine, "SHIFT", |s| s.mikro.shift);
        *lock(&hands.cable) = None;
        comes(&engine, "end", |s| !s.mikro.open && !s.mikro.shift);
        comes(&engine, "Mikro again", |s| s.mikro.open);
    }

    /// The outputs can come later than the Mikro. From then on the pads
    /// play, and PLAY and REC are for the song here.
    #[test]
    fn a_strike_sounds_and_goes_into_the_song_without_a_recorder() {
        let (engine, hands, output) = (offline(), Hands::default(), Arc::new(Output::default()));
        let host = started(&engine, hands.at(Duration::ZERO));
        comes(&engine, "Mikro", |s| s.mikro.open);
        hands.tap(PAD_MODE);
        comes(&engine, "PAD MODE", State::pads);
        hands.tap(PLAY);
        let no_output = |s: &State| s.mikro.message.as_deref() == Some("No output is open for the pads.");
        comes(&engine, "reason for the silence", no_output);
        host.use_sounds(output.clone());
        comes(&engine, "output", |s| s.pads() && s.mikro.local.open);
        plays_into_the_song(&engine, &hands, &output);

        // Or they are there from the beginning.
        let (engine, hands, output) = (offline(), Hands::default(), Arc::new(Output::default()));
        let _host = MikroHost::start(
            engine.0.clone(),
            hands.at(Duration::ZERO),
            Some(output.clone()),
            engine.1,
            None,
            Box::new(|| {}),
        );
        comes(&engine, "Mikro", |s| s.mikro.open && s.mikro.local.open);
        hands.tap(PAD_MODE);
        plays_into_the_song(&engine, &hands, &output);
    }

    fn plays_into_the_song(engine: &(Arc<Mutex<Engine>>, Instant), hands: &Hands, output: &Output) {
        hands.tap(PLAY);
        until("song", || *lock(&output.songs) == [true]);
        hands.tap(REC);
        comes(engine, "capture", |s| s.mikro.capture && s.mikro.local.span.is_some());
        // Its thread knows of the pads when their lamps are lit.
        until("lamp of PAD MODE", || lock(&hands.shown).lamps[PAD_MODE_LAMP] == 31);
        hands.strike(THIRD);
        comes(engine, "strike in the song", |s| !s.session.song.notes(2, 0, 384).is_empty());
        let notes = lock(&engine.0).state().session.song.notes(2, 0, 384);
        assert_eq!(
            (notes.len(), notes[0].start, notes[0].key),
            (1, 6, 60),
            "at the sixteenth that was heard"
        );
        assert_eq!(*lock(&output.played), [(2, 60, velocity(1500))]);
    }

    /// The window asks for the state when it hears of a change. So it hears
    /// of it when the engine is free, and hears nothing while nothing happens.
    #[test]
    fn the_window_hears_of_each_change_while_the_engine_is_free() {
        let (engine, hands) = (offline(), Hands::default());
        let (heard, changes) = mpsc::channel();
        let theirs = engine.0.clone();
        let changed = Box::new(move || {
            let mut engine = theirs.try_lock().expect("the engine is free");
            let open = engine.ports().troubles.is_empty() && engine.state().mikro.open;
            _ = heard.send((open, engine.state().mikro.shift));
        });
        let _host = MikroHost::start(engine.0, hands.at(Duration::ZERO), None, engine.1, None, changed);
        let hears = |wanted| {
            let limit = Instant::now() + Duration::from_secs(5);
            let next = || changes.recv_timeout(limit.saturating_duration_since(Instant::now()));
            while next().expect("it hears of it") != wanted {}
        };
        hears((true, false));
        until("light", || hands.is_lit());
        thread::sleep(Duration::from_millis(100));
        changes.try_iter().take(100).for_each(drop);
        thread::sleep(Duration::from_millis(200));
        assert!(changes.try_recv().is_err(), "nothing happened");
        hands.hold(SHIFT);
        hears((true, true));
    }

    #[test]
    fn what_is_wrong_with_it_is_in_the_state() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("isobront-host-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        let (engine, hands) = (offline(), Hands::default());
        let MikroAt::Model(next) = hands.at(Duration::ZERO) else { unreachable!() };
        let _host = started(&engine, MikroAt::OneUser(dir.clone(), next));
        comes(&engine, "trouble", |s| s.mikro_trouble().is_some());
        let why = lock(&engine.0).state().mikro_trouble().map(str::to_owned);
        assert!(why.is_some_and(|why| why.ends_with("must be a folder that only you can open.")));
        // And it is no trouble any more when it works, a moment later.
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        comes(&engine, "Mikro", |s| s.mikro.open);
        comes(&engine, "end of the trouble", |s| s.mikro_trouble().is_none());
        fs::remove_dir_all(&dir).unwrap();
    }

    /// The window that ends waits until it is dark. One that goes on with a
    /// recorder does not: it would stand still for that time. Its link gets
    /// the Mikro then.
    #[test]
    fn it_is_dark_at_the_end_and_leaving_waits_for_nothing() {
        let (engine, hands) = (offline(), Hands::default());
        let host = started(&engine, hands.at(Duration::from_millis(40)));
        comes(&engine, "Mikro", |s| s.mikro.open);
        until("light", || hands.is_lit());
        drop(host);
        assert!(!hands.is_lit());
        assert!(!lock(&engine.0).state().mikro.open);

        let _alone = crate::alone();
        let dir = std::env::temp_dir().join(format!("isobront-host-leaves-{}", std::process::id()));
        let one_user = |hands: &Hands, slow| {
            let MikroAt::Model(next) = hands.at(slow) else { unreachable!() };
            MikroAt::OneUser(dir.join("runtime"), next)
        };
        let link = link(&dir);
        let (engine, hands, next) = (offline(), Hands::default(), Hands::default());
        let host = started(&engine, one_user(&hands, Duration::from_millis(40)));
        comes(&engine, "Mikro", |s| s.mikro.open);
        until("light", || hands.is_lit());
        // Five reports make it dark, and each takes this one 40 ms.
        let began = Instant::now();
        host.leave(&link);
        link.use_mikro(one_user(&next, Duration::ZERO));
        assert!(began.elapsed() < Duration::from_millis(150), "{:?}", began.elapsed());
        assert!(hands.is_lit(), "it goes dark by itself");
        until("dark", || {
            assert!(!next.is_lit() || !hands.is_lit(), "one after the other");
            !hands.is_lit()
        });
        comes(&engine, "end", |s| !s.mikro.open);
        until("light of the next one", || next.is_lit() && link.state().mikro.open);
        drop(link);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn one_that_is_switched_off_is_left_alone() {
        let (engine, hands) = (offline(), Hands::default());
        let _host = started(&engine, hands.at(Duration::ZERO));
        comes(&engine, "Mikro", |s| s.mikro.open);
        until("light", || hands.is_lit());
        switch(&engine, false);
        until("dark", || {
            assert!(!lock(&engine.0).state().mikro.open, "it does not count while it is closed");
            !hands.is_lit()
        });
        thread::sleep(SCAN + Duration::from_millis(100));
        assert!(!hands.is_lit() && !lock(&engine.0).state().mikro.open);
        switch(&engine, true);
        comes(&engine, "Mikro", |s| s.mikro.open);
    }

    /// Nobody here has synthesizers. What the song plays for them is not
    /// kept, also while no window asks for the state.
    #[test]
    fn what_the_song_plays_is_not_piled_up() {
        let engine = offline();
        let _host = started(&engine, MikroAt::Model(Box::new(|| None)));
        let note = Note { channel: 0, key: 60, start: 0, length: 6, velocity: 100 };
        for command in [SongCommand::Notes { remove: vec![], add: vec![note] }, SongCommand::Play] {
            lock(&engine.0).command(Command::Song(command), engine.1.elapsed()).unwrap();
        }
        comes(&engine, "song behind the note", |s| s.session.position > 12);
        assert!(lock(&engine.0).played().is_empty());
    }

    /// The window can have the engine for long. What was done on the Mikro
    /// meanwhile is as old as it is, and does nothing then.
    #[test]
    fn a_touch_that_waited_for_the_engine_is_late() {
        let (engine, hands) = (offline(), Hands::default());
        let _host = started(&engine, hands.at(Duration::ZERO));
        comes(&engine, "Mikro", |s| s.mikro.open);
        // Nearly always its thread is told of the touch while it waits for
        // the engine, and now and then before that.
        for _ in 0..3 {
            let taken = lock(&engine.0);
            hands.hold(SHIFT);
            thread::sleep(STALE + Duration::from_millis(100));
            drop(taken);
            thread::sleep(Duration::from_millis(60));
            assert!(!lock(&engine.0).state().mikro.shift);
            hands.tap(SHIFT);
            thread::sleep(Duration::from_millis(60));
        }
        hands.hold(SHIFT);
        comes(&engine, "SHIFT", |s| s.mikro.shift);
    }

    /// The window can have the engine meanwhile.
    #[test]
    fn it_looks_for_one_every_second() {
        let (engine, looks) = (offline(), Arc::<Mutex<Vec<bool>>>::default());
        let (theirs, noted) = (engine.0.clone(), looks.clone());
        let none = move || {
            lock(&noted).push(theirs.try_lock().is_ok());
            None
        };
        let _host = started(&engine, MikroAt::Model(Box::new(none)));
        thread::sleep(SCAN + SCAN / 2);
        assert_eq!(*lock(&looks), [true, true]);
    }

    /// The window with the recorder and the one without keep their choices
    /// in one file. Each of them reads what the other one kept, and writes
    /// only what was chosen in it.
    #[test]
    fn the_choice_is_kept_for_the_window_with_the_recorder_too() {
        let _alone = crate::alone();
        let dir = std::env::temp_dir().join(format!("isobront-host-kept-{}", std::process::id()));
        let has =
            |what: &str| fs::read_to_string(dir.join("settings.json")).unwrap_or_default().contains(what);
        let link_there = link(&dir);
        let (engine, hands) = (offline(), Hands::default());
        let host = keeps(&engine, &dir, hands.at(Duration::ZERO));
        comes(&engine, "Mikro", |s| s.mikro.open);
        assert!(!dir.join("settings.json").exists(), "nothing was chosen yet");
        switch(&engine, false);
        until("choice", || has(r#""on": false"#));
        // The other one still has its own choice from before.
        assert!(link_there.state().mikro.on);
        link_there.send(Command::Keyboard { port: Some("No Such Keys".into()) }).unwrap();
        until("port", || has("No Such Keys"));
        assert!(has(r#""on": false"#));
        switch(&engine, true);
        until("other choice", || has(r#""on": true"#));
        assert!(has("No Such Keys"));
        // What its pads do is a choice too. It is made at the Mikro.
        comes(&engine, "Mikro", |s| s.mikro.open);
        hands.tap(PAD_MODE);
        until("mode", || has(r#""mode": "pads""#));
        assert!(has("No Such Keys") && has(r#""on": true"#));
        switch(&engine, false);
        until("choice", || has(r#""on": false"#));
        assert_eq!(lock(&engine.0).state().ports.troubles, [""; 0]);
        drop((host, link_there));

        // Each of them begins with what the other one chose last, and that
        // is no choice of its own.
        let link_there = link(&dir);
        let begins = |s: &State| (s.mikro.on, s.mikro.mode);
        assert_eq!(begins(&link_there.state()), (false, MikroMode::Pads));
        let (engine, hands) = (offline(), Hands::default());
        let host = keeps(&engine, &dir, hands.at(Duration::ZERO));
        assert_eq!(begins(lock(&engine.0).state()), (false, MikroMode::Pads));
        switch(&engine, true);
        until("choice", || has(r#""on": true"#));
        link_there.send(Command::Keyboard { port: Some("Other Keys".into()) }).unwrap();
        until("other port", || has("Other Keys"));
        assert!(has(r#""on": true"#));
        drop(host);

        // The two of them take turns.
        let other = crate::worker::claim(&dir.join("runtime"), crate::SETTINGS_LOCK).unwrap();
        link_there.control(Control::Mikro { on: true }).unwrap();
        until("complaint of the link", || {
            let busy =
                "The choice is not kept: Another VS Studio window has the settings and does not let them go.";
            link_there.state().ports.troubles.iter().any(|trouble| trouble == busy)
        });
        drop(other);
        drop(link_there);
        fs::remove_dir_all(dir).unwrap();
    }

    /// An output that says when it is asked.
    struct Asked(Sender<()>);

    impl Sounds for Asked {
        fn play(&self, _lane: u8, _key: u8, _velocity: u8) -> bool {
            false
        }
        fn song(&self, _play: bool) -> bool {
            false
        }
        fn at(&self, _time: Instant) -> Local {
            _ = self.0.send(());
            Local::default()
        }
    }

    /// How many choices of its window are not in the file yet.
    fn waiting(host: &MikroHost) -> usize {
        lock(host.choices.as_ref().unwrap()).made.len()
    }

    /// The user connects a recorder, and the Mikro goes on as it was used
    /// just then: pads that were drums do not mute a track of the recorder.
    /// What was chosen and is not in the file yet gets there from the link,
    /// also when it is what was before the choices that could not be kept.
    #[test]
    fn a_connection_uses_the_mikro_as_the_window_did() {
        use MikroMode::{Mute, Pads, Select, Solo};
        let _alone = crate::alone();
        let dir = std::env::temp_dir().join(format!("isobront-host-connects-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let file = dir.join("settings.json");
        // What was chosen, and what is chosen just then. What the file says,
        // and what it says then.
        let cases = [
            (vec![(true, Pads)], (true, Pads), (true, Mute), (true, Pads)),
            (vec![(false, Select), (true, Select)], (true, Select), (false, Solo), (true, Solo)),
            (vec![(true, Pads), (false, Pads), (true, Pads)], (true, Pads), (false, Solo), (true, Pads)),
            (vec![], (false, Mute), (true, Solo), (false, Mute)),
        ];
        for (number, (chosen, last, there, then)) in cases.into_iter().enumerate() {
            // The window cannot write to its own file.
            let own = dir.join(number.to_string());
            fs::create_dir(&own).unwrap();
            fs::write(own.join("settings.json"), "{ not json").unwrap();
            let (engine, hands) = (offline(), Hands::default());
            let host = keeps(&engine, &own, Hands::default().at(Duration::ZERO));
            for (index, (on, mode)) in chosen.into_iter().enumerate() {
                lock(&engine.0).mikro_chosen(on, mode);
                until("choice", || waiting(&host) == index + 1);
            }
            let there = MikroChoice { on: there.0, mode: there.1 };
            Settings { mikro: there, ..Settings::default() }.save(&file).unwrap();
            let link = link(&dir);
            let used = |s: &State| (s.mikro.on, s.mikro.mode);
            assert_eq!(used(&link.state()), (there.on, there.mode));
            let mut window = lock(&engine.0);
            window.mikro_chosen(last.0, last.1);
            link.import_editor(&mut window, Some(&host)).unwrap();
            drop(window);
            drop(host);
            assert_eq!(used(&link.state()), last);

            // It is not even opened when it was switched off.
            let looks = Arc::<Mutex<u32>>::default();
            let (MikroAt::Model(mut next), count) = (hands.at(Duration::ZERO), looks.clone()) else {
                unreachable!()
            };
            link.use_mikro(MikroAt::Model(Box::new(move || {
                *lock(&count) += 1;
                next()
            })));
            // The link asks the output after it did all that came before.
            let (asks, asked) = mpsc::channel();
            link.use_sounds(Arc::new(Asked(asks)));
            asked.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!(*lock(&looks) > 0, last.0);
            let kept = || Settings::load(&file).unwrap().mikro;
            until("choice in the file", || kept() == MikroChoice { on: then.0, mode: then.1 });
        }
        fs::remove_dir_all(dir).unwrap();
    }

    /// Nobody chose anything in the window without a recorder that is not in
    /// the file. So the file keeps what it says, whoever wrote it since then,
    /// and the link goes on with what that window showed all the same.
    #[test]
    fn a_connection_writes_nothing_that_nobody_chose() {
        use MikroMode::{Mute, Pads, Select, Solo};
        const OFF: &str = r#"{"mikro": {"on": false, "mode": "solo"}}"#;
        const ON: &str = r#"{"mikro": {"on": true, "mode": "solo"}}"#;
        let _alone = crate::alone();
        let dir = std::env::temp_dir().join(format!("isobront-host-untouched-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let file = dir.join("settings.json");
        let text = || fs::read_to_string(&file).unwrap();
        // One thread writes one choice after the other. So what the link wrote
        // before this one is in the file from before.
        let is_theirs = |link: &Link, theirs: &str| {
            link.send(Command::Keyboard { port: Some("Other Keys".into()) }).unwrap();
            until("other choice", || text().contains("Other Keys"));
            assert_eq!(fs::read_to_string(file.with_extension("bak")).unwrap(), theirs);
            let mikro = Settings::load(&file).unwrap().mikro;
            assert_eq!(mikro, MikroChoice { on: theirs == ON, mode: Solo });
        };
        let mute = r#"{"mikro": {"on": true, "mode": "mute"}}"#;
        let left_alone = r#"{"mikro": {"on": false, "mode": "mute"}}"#;
        // What the window read, what is chosen there, and how it uses the
        // Mikro then. What the file says by then.
        for (read, chosen, (on, shows), theirs) in [
            (mute, None, (true, Mute), OFF),
            (mute, Some(Pads), (true, Pads), OFF),
            ("{ not json", None, (true, Select), OFF),
            (left_alone, None, (false, Mute), ON),
        ] {
            fs::write(&file, read).unwrap();
            let engine = offline();
            let host = keeps(&engine, &dir, Hands::default().at(Duration::ZERO));
            comes(&engine, "Mikro", |s| {
                s.mikro.open == on && s.mikro.mode == if read.contains("mute") { Mute } else { Select }
            });
            if let Some(mode) = chosen {
                lock(&engine.0).mikro_chosen(true, mode);
                until("choice in the file", || text().contains("pads") && waiting(&host) == 0);
            }
            // Another window chose something else, or the user wrote it.
            fs::write(&file, theirs).unwrap();
            let link = link(&dir);
            link.import_editor(&mut lock(&engine.0), Some(&host)).unwrap();
            let goes_on = |s: &State| s.mikro.on == on && s.mikro.mode == shows;
            assert!(goes_on(&link.state()));
            host.leave(&link);
            link.use_mikro(Hands::default().at(Duration::ZERO));
            until("Mikro", || link.state().mikro.open == on);
            assert!(goes_on(&link.state()));

            is_theirs(&link, theirs);
        }

        // A file that nobody can read stays as it is until somebody chooses.
        {
            fs::write(&file, "{ not json").unwrap();
            let engine = offline();
            let host = keeps(&engine, &dir, Hands::default().at(Duration::ZERO));
            let link = link(&dir);
            link.import_editor(&mut lock(&engine.0), Some(&host)).unwrap();
            host.leave(&link);
            link.use_mikro(Hands::default().at(Duration::ZERO));
            until("Mikro", || link.state().mikro.open);
            // It ends when all is written.
            drop(link);
            assert_eq!(text(), "{ not json");
        }

        // Nor does it write when nothing was kept there.
        fs::write(&file, OFF).unwrap();
        let link = link(&dir);
        link.import_editor(&mut lock(&offline().0), None).unwrap();
        assert!(link.state().mikro.on && link.state().mikro.mode == Select);
        is_theirs(&link, OFF);

        // What is chosen from then on is kept, also when it leads back to
        // what that window had.
        let hands = Hands::default();
        link.use_mikro(hands.at(Duration::ZERO));
        until("light", || hands.is_lit());
        for on in [false, true] {
            link.control(Control::Mikro { on }).unwrap();
            until("switch", || hands.is_lit() == on);
        }
        until("choice in the file", || Settings::load(&file).unwrap().mikro.on);
        fs::remove_dir_all(dir).unwrap();
    }

    /// Another window has the settings while the user connects, so what was
    /// chosen before still waits for them. It is not written over a newer
    /// choice, made right before the connection or right after it.
    #[test]
    fn what_waited_is_not_written_over_a_newer_choice() {
        use MikroMode::{Pads, Solo};
        let _alone = crate::alone();
        let dir = std::env::temp_dir().join(format!("isobront-host-newer-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let file = dir.join("settings.json");
        for before in [true, false] {
            let (link, engine) = (link(&dir), offline());
            // The two of them have locks in two folders here. So the host is
            // the last one that can write, and not by chance.
            let other = crate::worker::claim(&dir.join("host"), crate::SETTINGS_LOCK).unwrap();
            let kept = Kept { settings: file.clone(), runtime_dir: Some(dir.join("host")) };
            let none = MikroAt::Model(Box::new(|| None));
            let host = MikroHost::start(engine.0.clone(), none, None, engine.1, Some(kept), Box::new(|| {}));
            lock(&engine.0).mikro_chosen(false, Pads);
            until("choice", || waiting(&host) == 1);

            let mut window = lock(&engine.0);
            if before {
                // The host does not hear of this one any more.
                window.mikro_chosen(true, Solo);
            }
            link.import_editor(&mut window, Some(&host)).unwrap();
            drop(window);
            let choices = Arc::downgrade(host.choices.as_ref().unwrap());
            host.leave(&link);
            if !before {
                link.control(Control::Mikro { on: true }).unwrap();
            }
            let newest = MikroChoice { on: true, mode: if before { Solo } else { Pads } };
            let kept = || Settings::load(&file).unwrap().mikro;
            until("newest choice in the file", || kept() == newest);
            // The host has its turn, and then nobody there writes any more.
            drop(other);
            until("end of the host", || choices.strong_count() == 0);
            assert_eq!(kept(), newest);
        }
        fs::remove_dir_all(dir).unwrap();
    }

    /// A song that still plays is not given away, and then the window goes on
    /// without a recorder. It also goes on hearing its Mikro and keeping what
    /// is chosen there.
    #[test]
    fn a_connection_that_is_refused_takes_no_choices() {
        let _alone = crate::alone();
        let dir = std::env::temp_dir().join(format!("isobront-host-refused-{}", std::process::id()));
        let (link, engine, hands) = (link(&dir), offline(), Hands::default());
        let host = keeps(&engine, &dir, hands.at(Duration::ZERO));
        comes(&engine, "Mikro", |s| s.mikro.open);
        let song = |command| lock(&engine.0).command(Command::Song(command), engine.1.elapsed()).unwrap();
        song(SongCommand::Play);
        let refused = link.import_editor(&mut lock(&engine.0), Some(&host));
        assert!(matches!(refused, Err(SendError::Refused(Refusal::NotStopped))), "{refused:?}");
        hands.hold(SOLO);
        comes(&engine, "press", |s| s.mikro.mode == MikroMode::Solo);
        song(SongCommand::Stop);
        switch(&engine, false);
        let kept = || Settings::load(&dir.join("settings.json")).unwrap().mikro;
        let both = MikroChoice { on: false, mode: MikroMode::Solo };
        until("choice in the file", || kept() == both && waiting(&host) == 0);
        drop((host, link));
        fs::remove_dir_all(dir).unwrap();
    }

    /// The window can hear of a last press at its Mikro after the link took
    /// over: before the window left it, while it goes dark, and also when it
    /// was given away while it was opened. The link hears of it then, and
    /// keeps it, beside what was chosen there meanwhile.
    #[test]
    fn a_last_press_counts_after_the_connection() {
        use isobront_engine::{Button, Touch};
        let _alone = crate::alone();
        let dir = std::env::temp_dir().join(format!("isobront-host-press-{}", std::process::id()));
        for (opens, goes_dark) in [(false, false), (false, true), (true, true)] {
            fs::create_dir(&dir).unwrap();
            let (link, engine) = (link(&dir), offline());
            let (events, inbox) = mpsc::channel();
            let mut mikro = Runner::default();
            mikro.use_it(Hands::default().at(Duration::ZERO));
            let mut host = Host::new(engine.0.clone(), mikro, events.clone(), engine.1, Box::new(|| {}));
            let file = dir.join("settings.json");
            host.keep(Kept { settings: file.clone(), runtime_dir: Some(dir.join("runtime")) });
            let choices = host.keeper.as_ref().map(|keeper| keeper.choices.clone());
            // The host runs here. The window knows a thread of it all the same.
            let window = MikroHost { events: events.clone(), thread: Some(thread::spawn(|| {})), choices };
            host.look_after();
            let mut opened = Some(inbox.recv_timeout(Duration::from_secs(5)).unwrap());
            assert!(matches!(opened, Some(Event::Mikro(1, Said::Opened))));
            if !opens {
                assert!(host.hear(opened.take().unwrap()));
            }

            link.import_editor(&mut lock(&engine.0), Some(&window)).unwrap();
            link.control(Control::Mikro { on: false }).unwrap();
            let press = |button| Event::Mikro(1, Said::Touched(Touch::Press(button), Instant::now()));
            if !goes_dark {
                assert!(host.hear(press(Button::PadMode)));
                host.transmit();
            }
            assert_eq!(waiting(&window), 0, "the link writes it");
            window.leave(&link);
            if let Some(opened) = opened {
                events.send(opened).unwrap();
            }
            let mode = if goes_dark {
                for button in [Button::PadMode, Button::Solo] {
                    events.send(press(button)).unwrap();
                }
                MikroMode::Solo
            } else {
                MikroMode::Pads
            };
            let began = Instant::now();
            host.run(&inbox);
            assert!(began.elapsed() >= LAST, "it can take so long until it is dark");
            assert!(!lock(&engine.0).state().mikro.open);
            let both = MikroChoice { on: false, mode };
            until("press", || MikroChoice::of(&link.state()) == both);
            until("press in the file", || Settings::load(&file).unwrap().mikro == both);
            drop(link);
            fs::remove_dir_all(&dir).unwrap();
        }
    }

    /// Its thread reads a press only when a part of the picture is written,
    /// and the window has left the Mikro by then. This one takes a part more
    /// slowly than a real one, and not so slowly that reports count as lost.
    #[test]
    fn a_press_while_it_draws_counts_after_the_connection() {
        let _alone = crate::alone();
        let dir = std::env::temp_dir().join(format!("isobront-host-draws-{}", std::process::id()));
        let (link, engine, hands) = (link(&dir), offline(), Hands::default());
        let host = keeps(&engine, &dir, hands.at(Duration::from_millis(20)));
        until("first part of its picture", || !lock(&hands.shown).dots.is_empty());
        // Then it looks for a moment, and writes the next part.
        thread::sleep(LOOK + LOOK);
        hands.hold(PAD_MODE);
        link.import_editor(&mut lock(&engine.0), Some(&host)).unwrap();
        host.leave(&link);
        until("press", || link.state().mikro.mode == MikroMode::Pads);
        // It ends when all is written.
        drop(link);
        let kept = Settings::load(&dir.join("settings.json")).unwrap().mikro;
        assert_eq!(kept, MikroChoice { on: true, mode: MikroMode::Pads });
        fs::remove_dir_all(dir).unwrap();
    }

    /// The pads of the real one send a report every 1.33 ms. While its thread
    /// draws or opens it, they wait in front of a last press. That counts all
    /// the same, just before the hand-over and between that and the end.
    #[test]
    fn a_press_behind_the_reports_of_the_pads_counts_after_the_connection() {
        let _alone = crate::alone();
        let dir = std::env::temp_dir().join(format!("isobront-host-streams-{}", std::process::id()));
        for (opens, handed_over) in [(false, false), (false, true), (true, false), (true, true)] {
            let (link, engine, hands) = (link(&dir), offline(), Hands::default());
            let host = keeps(&engine, &dir, hands.streaming(Duration::from_millis(10)));
            if opens {
                until("opening", || lock(&hands.cable).is_some());
            } else {
                until("first part of its picture", || !lock(&hands.shown).dots.is_empty());
            }
            // Some reports wait by then.
            thread::sleep(LOOK);
            if !handed_over {
                hands.hold(PAD_MODE);
            }
            link.import_editor(&mut lock(&engine.0), Some(&host)).unwrap();
            if handed_over {
                hands.hold(PAD_MODE);
            }
            host.leave(&link);
            until("press", || link.state().mikro.mode == MikroMode::Pads);
            // It ends when all is written.
            drop(link);
            let kept = Settings::load(&dir.join("settings.json")).unwrap().mikro;
            assert_eq!(kept, MikroChoice { on: true, mode: MikroMode::Pads });
            fs::remove_dir_all(&dir).unwrap();
        }
    }

    /// What the pads do by a press at the link's own Mikro is newer than a
    /// last press before the connection, whenever the link hears of that.
    #[test]
    fn a_last_press_changes_nothing_that_was_chosen_since() {
        let _alone = crate::alone();
        let dir = std::env::temp_dir().join(format!("isobront-host-since-{}", std::process::id()));
        let (link, hands) = (link(&dir), Hands::default());
        link.use_mikro(hands.at(Duration::ZERO));
        until("Mikro", || link.state().mikro.open);
        hands.tap(SOLO);
        until("SOLO", || link.state().mikro.mode == MikroMode::Solo);
        link.events().send(Event::Pads(MikroMode::Select, MikroMode::Pads)).unwrap();
        // The link asks the output after it did all that came before.
        let (asks, asked) = mpsc::channel();
        link.use_sounds(Arc::new(Asked(asks)));
        asked.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(link.state().mikro.mode, MikroMode::Solo);
        drop(link);
        fs::remove_dir_all(dir).unwrap();
    }

    /// Switched off by the last window, and with these pads.
    #[test]
    fn it_begins_as_it_was_used_the_last_time() {
        let dir = std::env::temp_dir().join(format!("isobront-host-off-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("settings.json"), r#"{"mikro": {"on": false, "mode": "solo"}}"#).unwrap();
        let (engine, hands) = (offline(), Hands::default());
        let asked = Arc::<Mutex<u32>>::default();
        let (MikroAt::Model(mut next), count) = (hands.at(Duration::ZERO), asked.clone()) else {
            unreachable!()
        };
        let at = MikroAt::Model(Box::new(move || {
            *lock(&count) += 1;
            next()
        }));
        let _host = keeps(&engine, &dir, at);
        let mikro = lock(&engine.0).state().mikro.clone();
        assert_eq!((mikro.on, mikro.mode), (false, MikroMode::Solo));
        thread::sleep(3 * IDLE);
        assert_eq!(*lock(&asked), 0, "it is left alone");
        switch(&engine, true);
        comes(&engine, "Mikro", |s| s.mikro.open);
        until("light", || hands.is_lit());
        let kept = || fs::read_to_string(dir.join("settings.json")).unwrap();
        until("choice", || kept().contains(r#""on": true"#));
        assert!(kept().contains(r#""mode": "solo""#));
        fs::remove_dir_all(dir).unwrap();
    }

    /// The choice counts in this window also when it cannot be kept, and the
    /// window says why. It never writes over a file that it cannot read.
    #[test]
    fn a_choice_that_is_not_kept_is_told_and_holds() {
        let _alone = crate::alone();
        let dir = std::env::temp_dir().join(format!("isobront-host-broken-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let file = dir.join("settings.json");
        fs::write(&file, "{ not json").unwrap();
        let (engine, hands) = (offline(), Hands::default());
        let _host = keeps(&engine, &dir, hands.at(Duration::ZERO));
        let why = format!("The choice is not kept: The settings in {} cannot be read: ", file.display());
        let told = |s: &State| s.ports.troubles.iter().any(|trouble| trouble.starts_with(&why));
        comes(&engine, "Mikro and complaint", |s| s.mikro.open && told(s));
        until("light", || hands.is_lit());
        switch(&engine, false);
        until("dark", || !hands.is_lit());
        thread::sleep(5 * IDLE);
        comes(&engine, "complaint", |s| !s.mikro.open && told(s));
        assert_eq!(fs::read_to_string(&file).unwrap(), "{ not json");

        // The user mended it, and it says what was chosen last. The next
        // choice is kept, though it is the one from before the first.
        fs::write(&file, r#"{"mikro": {"on": false}}"#).unwrap();
        switch(&engine, true);
        comes(&engine, "end of the complaint", |s| s.mikro.open && s.ports.troubles.is_empty());
        assert!(fs::read_to_string(&file).unwrap().contains(r#""on": true"#));

        // Another window does not let the settings go. The switch does not
        // wait for that.
        let other = crate::worker::claim(&dir.join("runtime"), crate::SETTINGS_LOCK).unwrap();
        let began = Instant::now();
        switch(&engine, false);
        until("dark", || !hands.is_lit());
        assert!(began.elapsed() < Duration::from_secs(1), "{:?}", began.elapsed());
        let busy =
            "The choice is not kept: Another VS Studio window has the settings and does not let them go.";
        comes(&engine, "other complaint", |s| s.ports.troubles == [busy]);
        drop(other);
        fs::remove_dir_all(dir).unwrap();
    }

    /// The window goes on at once, also while the host looks for a Mikro and
    /// the USB answers slowly. And then the host opens no other one.
    #[test]
    fn leaving_does_not_wait_for_a_look() {
        let _alone = crate::alone();
        let dir = std::env::temp_dir().join(format!("isobront-host-looks-{}", std::process::id()));
        let link = link(&dir);
        let (looks, looked) = mpsc::channel();
        let none = MikroAt::Model(Box::new(move || {
            looks.send(()).unwrap();
            thread::sleep(Duration::from_millis(400));
            None
        }));
        let host = started(&offline(), none);
        looked.recv_timeout(Duration::from_secs(5)).unwrap();
        let began = Instant::now();
        host.leave(&link);
        assert!(began.elapsed() < Duration::from_millis(200), "{:?}", began.elapsed());
        // It ends, and what looks for a Mikro with it.
        let another = looked.recv_timeout(Duration::from_secs(5));
        assert_eq!(another, Err(RecvTimeoutError::Disconnected));
        drop(link);
        fs::remove_dir_all(dir).unwrap();
    }

    /// It is let go when it is switched off, and not at the next look.
    #[test]
    fn a_switch_counts_at_once() {
        let engine = offline();
        let (events, _inbox) = mpsc::channel();
        let mut mikro = Runner::default();
        mikro.use_it(Hands::default().at(Duration::ZERO));
        let mut host = Host::new(engine.0.clone(), mikro, events, engine.1, Box::new(|| {}));
        host.look_after();
        assert!(host.hear(Event::Mikro(1, Said::Opened)));
        host.transmit();
        host.look_after();
        assert!(host.mikro.is_open());
        switch(&engine, false);
        host.transmit();
        host.look_after();
        assert!(!host.mikro.is_open());
    }

    /// What became of a choice is told when it is known, beside what is wrong
    /// with the Mikro, and not at the next look.
    #[test]
    fn a_complaint_comes_and_goes_at_once() {
        let engine = offline();
        let (events, _inbox) = mpsc::channel();
        let mut mikro = Runner::default();
        // No folder can be made here for its lock.
        mikro.use_it(MikroAt::OneUser("/dev/null/runtime".into(), Box::new(|| None)));
        let mut host = Host::new(engine.0.clone(), mikro, events, engine.1, Box::new(|| {}));
        host.look_after();
        let troubles = || lock(&engine.0).state().ports.troubles.clone();
        let of_the_mikro = troubles();
        assert_eq!(of_the_mikro.len(), 1);
        assert!(of_the_mikro[0].starts_with("The Maschine Mikro cannot be used: "), "{of_the_mikro:?}");
        assert!(host.hear(Event::Settings(Some("The disk is full.".into()))));
        assert_eq!(troubles(), [&of_the_mikro[0], "The choice is not kept: The disk is full."]);
        assert!(host.hear(Event::Settings(None)));
        assert_eq!(troubles(), of_the_mikro);
    }

    /// The window hears at once that its thread is gone, and why at the next
    /// look.
    #[test]
    fn a_mistake_of_its_thread_is_told() {
        let engine = offline();
        let (events, _inbox) = mpsc::channel();
        let mut mikro = Runner::default();
        mikro.use_it(Hands::default().at(Duration::ZERO));
        let mut host = Host::new(engine.0.clone(), mikro, events, engine.1, Box::new(|| {}));
        host.look_after();
        assert!(host.hear(Event::Mikro(1, Said::Opened)));
        assert!(lock(&engine.0).state().mikro.open);
        assert!(host.hear(Event::Mikro(1, Said::Panicked)));
        assert!(!lock(&engine.0).state().mikro.open && !host.mikro.is_open());
        host.looked = None;
        host.look_after();
        let why = "The Maschine Mikro stopped working: VS Studio made a mistake.";
        assert_eq!(lock(&engine.0).state().mikro_trouble(), Some(why));
    }

    /// Its thread can say something just when it is closed.
    #[test]
    fn what_the_one_before_says_counts_no_more() {
        use isobront_engine::{Button, Touch};
        let (engine, since) = offline();
        let (events, _inbox) = mpsc::channel();
        let mut mikro = Runner::default();
        mikro.use_it(Hands::default().at(Duration::ZERO));
        let mut host = Host::new(engine.clone(), mikro, events, since, Box::new(|| {}));
        host.look_after();
        let now = host.mikro.generation();
        assert!(host.hear(Event::Mikro(now, Said::Opened)));
        let shift = || Said::Touched(Touch::Press(Button::Shift), Instant::now());
        assert!(host.hear(Event::Mikro(now - 1, shift())));
        assert!(!lock(&engine).state().mikro.shift);
        assert!(host.hear(Event::Mikro(now, shift())));
        assert!(lock(&engine).state().mikro.shift);
        // What is for a recorder's link changes nothing here.
        assert!(host.hear(Event::Wake));
        assert!(!host.hear(Event::Stop));
    }

    /// The thread of the window can have panicked while it had the engine.
    /// Nothing here depends on that.
    #[test]
    fn it_goes_on_after_a_panic_in_the_window() {
        let (engine, hands) = (offline(), Hands::default());
        let theirs = engine.0.clone();
        let panicked = thread::spawn(move || {
            let _engine = lock(&theirs);
            // As a panic, and without its report.
            std::panic::resume_unwind(Box::new("the window"));
        });
        assert!(panicked.join().is_err() && engine.0.is_poisoned());
        let _host = started(&engine, hands.at(Duration::ZERO));
        comes(&engine, "Mikro", |s| s.mikro.open);
    }
}
