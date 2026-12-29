use crate::{
    Desk, LOCK, LinkError, NOT_KEPT, SOCKET, SendError, Target, earlier,
    mikro::{MikroAt, MikroHost, Open, Runner, Said, Sounds},
    port::{Port, PortInfo, Source, scan},
    runtime_dir, server,
    settings::{Had, Keeper, MikroChoice, Place, Settings},
    surface::Surface,
    synths::{Present, Synths},
};
use isobront_engine::{Command, Control, Engine, Keys, Link as Status, MikroMode, Pass, State};
use std::{
    fs::{self, File, Permissions, TryLockError},
    os::unix::{
        fs::{DirBuilderExt, MetadataExt, PermissionsExt},
        net::UnixListener,
    },
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const BUSY: Duration = Duration::from_millis(2);
pub(crate) const IDLE: Duration = Duration::from_millis(20);
/// How often to look at which interfaces are plugged in.
pub(crate) const SCAN: Duration = Duration::from_secs(1);
/// A touch of the Mikro that this thread hears of later than this does nothing.
pub(crate) const STALE: Duration = Duration::from_millis(500);
/// How long a silent port is kept. Then the next one is tried, or the same one
/// is opened again: after a USB reset an open port can stay silent.
const TURN: Duration = Duration::from_secs(5);

pub(crate) enum Event {
    /// From the recorder, and when they arrived: they can wait here a while.
    Bytes(u64, Vec<u8>, Instant),
    Closed(u64, String),
    /// From the keyboard's own port, or the mixer's.
    Heard(Source, u64, Vec<u8>),
    /// That port has nothing more to say.
    Ended(Source, u64),
    /// The settings were written, or could not be.
    Settings(Option<String>),
    /// From now on a Mikro is used.
    UseMikro(MikroAt),
    /// It is opened after this one, which another part of the program had.
    After(Open),
    /// The Mikro goes to the link that hears of this.
    Leave(Sender<Event>),
    /// In the window that gave its Mikro away the pads did the first of these,
    /// and by a last press there they do the second now.
    Pads(MikroMode, MikroMode),
    /// From now on this plays the pads and the Tracker's song.
    UseSounds(Arc<dyn Sounds>),
    Mikro(u64, Said),
    /// A command is waiting in the engine.
    Wake,
    Stop,
}

type Waker = Box<dyn Fn() + Send + Sync>;

pub struct Options {
    pub target: Target,
    /// `None` uses [`runtime_dir`].
    pub runtime_dir: Option<PathBuf>,
    /// Where the chosen ports are kept, as from [`settings_file`](crate::settings_file).
    /// `None` forgets them.
    pub settings: Option<PathBuf>,
    /// Called after every change of the state, from the MIDI thread.
    pub on_change: Option<Waker>,
}

impl From<Target> for Options {
    fn from(target: Target) -> Self {
        Self { target, runtime_dir: None, settings: None, on_change: None }
    }
}

/// State shared by the MIDI thread, the socket and the window.
pub(crate) struct Shared {
    engine: Mutex<Engine>,
    published: Mutex<Published>,
    changed: Condvar,
    events: Sender<Event>,
    started: Instant,
    on_change: Option<Waker>,
    /// How the window without a recorder had the Mikro, until the worker
    /// heard of it.
    carried: Mutex<Option<Had>>,
}

struct Published {
    state: Arc<State>,
    version: u64,
    closing: bool,
    /// Only a window can accept a request to show its Tracker page.
    tracker: Option<bool>,
}

/// A panic elsewhere must not take the MIDI connection with it.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    fn now(&self) -> Duration {
        self.started.elapsed()
    }

    pub fn state(&self) -> Arc<State> {
        lock(&self.published).state.clone()
    }

    pub fn command(&self, command: Command) -> Result<u64, SendError> {
        self.update(|engine, now| engine.command(command, now))
    }

    pub fn control(&self, control: Control) -> Result<(), SendError> {
        self.update(|engine, now| engine.control(control, now))
    }

    fn update<T>(
        &self,
        change: impl FnOnce(&mut Engine, Duration) -> Result<T, isobront_engine::Refusal>,
    ) -> Result<T, SendError> {
        let mut engine = lock(&self.engine);
        let done = change(&mut engine, self.now())?;
        self.publish(&engine);
        drop(engine);
        self.events.send(Event::Wake).map_err(|e| SendError::Disconnected(e.to_string()))?;
        Ok(done)
    }

    fn publish(&self, engine: &Engine) {
        let mut published = lock(&self.published);
        if *published.state == *engine.state() {
            return;
        }
        published.state = Arc::new(engine.state().clone());
        published.version += 1;
        drop(published);
        self.changed.notify_all();
        if let Some(wake) = &self.on_change {
            wake();
        }
    }

    /// Waits for a state newer than `version`, or returns the current one after
    /// `limit`. `None` when the link closes.
    pub fn wait(&self, version: u64, limit: Duration) -> Option<(u64, Arc<State>)> {
        let same = |published: &mut Published| published.version == version && !published.closing;
        let published = lock(&self.published);
        let (published, _) =
            self.changed.wait_timeout_while(published, limit, same).unwrap_or_else(PoisonError::into_inner);
        (!published.closing).then(|| (published.version, published.state.clone()))
    }

    pub fn show_tracker(&self) -> bool {
        let mut published = lock(&self.published);
        if published.closing || published.tracker.is_none() {
            return false;
        }
        published.tracker = Some(true);
        drop(published);
        if let Some(wake) = &self.on_change {
            wake();
        }
        true
    }

    pub fn closing(&self) -> bool {
        lock(&self.published).closing
    }
}

/// Owns the recorder's MIDI port until it is dropped.
pub struct Link {
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
    socket: PathBuf,
    _lock: File,
}

impl Link {
    /// Called only on the fresh owner. If another window has already
    /// edited its song, neither song is replaced. The Mikro goes on as it was
    /// used there: switched off, or with these pads. `mikro` ran it there. What
    /// was chosen there and is not in the file yet is kept from here.
    pub fn import_editor(&self, editor: &mut Engine, mikro: Option<&MikroHost>) -> Result<(), SendError> {
        let mut engine = lock(&self.shared.engine);
        if self.shared.closing() {
            return Err(SendError::Disconnected("MIDI owner is closing.".into()));
        }
        engine.import_editor(editor)?;
        let used = MikroChoice::of(editor.state());
        engine.mikro_chosen(used.on, used.mode);
        let had = mikro.and_then(|host| host.give(used.mode));
        *lock(&self.shared.carried) = Some(had.unwrap_or((used, None)));
        self.shared.publish(&engine);
        Ok(())
    }

    /// Register this link as a window. Returning true consumes a pending
    /// page request. Command line owners never register.
    pub fn take_tracker_request(&self) -> bool {
        lock(&self.shared.published).tracker.replace(false).unwrap_or(false)
    }

    /// Lets a Maschine Mikro control the recorder. Only a program with a
    /// window asks for that, so that no other one takes it away.
    pub fn use_mikro(&self, at: MikroAt) {
        // The worker is gone only while the program is closing.
        let _ = self.shared.events.send(Event::UseMikro(at));
    }

    /// What plays the Mikro's pads and the Tracker's song on this computer.
    /// The window gives it before [`use_mikro`](Self::use_mikro), so that the
    /// Mikro is opened once.
    pub fn use_sounds(&self, sounds: Arc<dyn Sounds>) {
        // The worker is gone only while the program is closing.
        let _ = self.shared.events.send(Event::UseSounds(sounds));
    }

    /// For who gives this link something.
    pub(crate) fn events(&self) -> Sender<Event> {
        self.shared.events.clone()
    }

    pub fn start(options: impl Into<Options>) -> Result<Self, LinkError> {
        let Options { target, runtime_dir: dir, settings, on_change } = options.into();
        let dir = dir.map_or_else(runtime_dir, Ok)?;
        let lock = claim_alone(&dir, LOCK)?;
        let socket = dir.join(SOCKET);
        let listener = listen(&socket)?;
        let (events, inbox) = mpsc::channel();
        let events_for_keeper = events.clone();
        let mut engine = Engine::new(0x10);
        // With settings that cannot be read it starts without, and says so.
        let (chosen, broken) =
            match settings.as_deref().map_or_else(|| Ok(Settings::default()), Settings::load) {
                Ok(chosen) => (chosen, None),
                Err(why) => (Settings::default(), Some(format!("{NOT_KEPT}: {why}"))),
            };
        engine.ports().keyboard.clone_from(&chosen.keyboard);
        engine.ports().keyboard_channel = chosen.keyboard_channel;
        engine.ports().surface.clone_from(&chosen.surface);
        engine.ports().synths.clone_from(&chosen.synths);
        engine.mikro_chosen(chosen.mikro.on, chosen.mikro.mode);
        engine.ports().troubles.extend(broken.clone());
        let shared = Arc::new(Shared {
            published: Mutex::new(Published {
                state: Arc::new(engine.state().clone()),
                version: 1,
                closing: false,
                tracker: None,
            }),
            engine: Mutex::new(engine),
            changed: Condvar::new(),
            events,
            started: Instant::now(),
            on_change,
            carried: Mutex::default(),
        });
        let told = {
            let events = events_for_keeper;
            // The worker is gone only while the program is closing.
            move |trouble| _ = events.send(Event::Settings(trouble))
        };
        let keeper = settings.map(|path| {
            let place = Place { file: path.clone(), runtime_dir: dir, renews: true };
            Keeper::start(place, chosen.clone(), told).map_err(|e| LinkError::Io(path, e))
        });
        let worker = Worker {
            shared: shared.clone(),
            inbox,
            target,
            port: None,
            generation: 0,
            opened: Duration::ZERO,
            next_scan: Duration::ZERO,
            turn: 0,
            synths: Synths::default(),
            surface: Surface::default(),
            mikro: Runner::default(),
            present: Present::default(),
            recorder_keys: Keys::default(),
            keeper: keeper.transpose()?,
            chosen,
            unsaved: broken,
            due: None,
        };
        let io = |e| LinkError::Io(socket.clone(), e);
        let worker = thread::Builder::new().name("midi".into()).spawn(move || worker.run()).map_err(io)?;
        server::spawn(listener, shared.clone()).map_err(io)?;
        Ok(Self { shared, worker: Some(worker), socket, _lock: lock })
    }
}

impl Desk for Link {
    fn prepare_print(&self, setup: isobront_engine::PrintSetup) -> Result<u64, SendError> {
        self.shared.update(|engine, now| engine.prepare_print(setup, now))
    }

    fn record_tracker(&self, target: isobront_engine::PrintTarget, question: u64) -> Result<u64, SendError> {
        self.shared.update(|engine, now| engine.record_pass(target, question, now))
    }

    fn clock_origin(&self) -> Option<Instant> {
        Some(self.shared.started)
    }

    fn state(&self) -> Arc<State> {
        self.shared.state()
    }

    fn control(&self, control: Control) -> Result<(), SendError> {
        self.shared.control(control)
    }

    fn pass(&self, pass: &Pass) {
        let mut engine = lock(&self.shared.engine);
        engine.pass(pass);
        self.shared.publish(&engine);
    }

    /// Returns once the command is accepted. The state shows its result.
    fn send(&self, command: Command) -> Result<u64, SendError> {
        self.shared.command(command)
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        lock(&self.shared.published).closing = true;
        self.shared.changed.notify_all();
        let stopped = self.shared.events.send(Event::Stop).is_ok();
        if let Some(worker) = self.worker.take().filter(|_| stopped) {
            // A panic there was already printed by the panic handler.
            let _ = worker.join();
        }
        // Wakes the listener so that it sees `closing` and ends.
        drop(std::os::unix::net::UnixStream::connect(&self.socket));
        if let Err(e) = fs::remove_file(&self.socket) {
            eprintln!("{}: {e}", self.socket.display());
        }
    }
}

/// Takes the lock of this name that only one program at a time can hold.
pub(crate) fn claim(dir: &Path, name: &str) -> Result<File, LinkError> {
    let io = |path: &Path| {
        let path = path.to_owned();
        move |e| LinkError::Io(path, e)
    };
    if !dir.exists() {
        // At once with its mode: another program can look at it right then.
        fs::DirBuilder::new().recursive(true).mode(0o700).create(dir).map_err(io(dir))?;
    }
    let path = dir.join(name);
    let file = File::options().create(true).truncate(false).write(true).open(&path).map_err(io(&path))?;
    let folder = fs::symlink_metadata(dir).map_err(io(dir))?;
    // We own files we create, so a different owner means someone else's folder.
    let mine = file.metadata().map_err(io(&path))?.uid() == folder.uid();
    if !folder.is_dir() || !mine || folder.mode() & 0o077 != 0 {
        return Err(LinkError::Unsafe(dir.into()));
    }
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(LinkError::InUse),
        Err(TryLockError::Error(e)) => Err(LinkError::Io(path, e)),
    }
}

/// The same for what only one window can have, also one that is still open
/// under the earlier name.
pub(crate) fn claim_alone(dir: &Path, name: &str) -> Result<File, LinkError> {
    if earlier::holds(dir, name) { Err(LinkError::Earlier) } else { claim(dir, name) }
}

/// We hold the lock, so a socket file that exists was left by a crash.
fn listen(path: &Path) -> Result<UnixListener, LinkError> {
    let io = |e| LinkError::Io(path.into(), e);
    if path.exists() {
        fs::remove_file(path).map_err(io)?;
    }
    let listener = UnixListener::bind(path).map_err(io)?;
    fs::set_permissions(path, Permissions::from_mode(0o600)).map_err(io)?;
    Ok(listener)
}

/// The ports to ask for a recorder, in turn.
fn candidates(
    target: &Target,
    chosen: &Settings,
    found: Vec<PortInfo>,
) -> Result<Vec<PortInfo>, &'static str> {
    // The mixer is nobody's recorder, unless it was named as one.
    let mixer = chosen.surface.as_ref().filter(|_| !matches!(target, Target::Named(_)));
    let others = |port: &PortInfo| mixer != Some(&port.name);
    let only_mixer = !found.is_empty() && !found.iter().any(others);
    let mut found = target.matching(found.into_iter().filter(others).collect());
    // Ask a synthesizer for a recorder only after all others.
    found.sort_by_key(|p| chosen.names().any(|name| *name == p.name));
    match target {
        _ if !found.is_empty() => Ok(found),
        Target::Named(_) => Err("The chosen MIDI interface is not plugged in."),
        _ if only_mixer => {
            Err("The only MIDI interface that is plugged in is chosen as the mixer. Plug in the recorder's.")
        }
        _ => Err("No MIDI interface is plugged in."),
    }
}

struct Worker {
    shared: Arc<Shared>,
    inbox: Receiver<Event>,
    target: Target,
    port: Option<Port>,
    generation: u64,
    opened: Duration,
    next_scan: Duration,
    /// Which of several interfaces is tried next.
    turn: usize,
    synths: Synths,
    surface: Surface,
    mikro: Runner,
    present: Present,
    /// Keys of the song that sound at the recorder's port.
    recorder_keys: Keys,
    keeper: Option<Keeper>,
    /// The choice that the open ports follow.
    chosen: Settings,
    /// Why the settings could not be read or written.
    unsaved: Option<String>,
    /// When the song's next note is due.
    due: Option<Duration>,
}

impl Worker {
    fn run(mut self) {
        loop {
            self.look_after_port();
            self.transmit();
            let wait = if lock(&self.shared.engine).busy() { BUSY } else { IDLE };
            let wait = self.due.map_or(wait, |due| wait.min(due.saturating_sub(self.shared.now())));
            let first = match self.inbox.recv_timeout(wait) {
                Ok(event) => event,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return,
            };
            let queued: Vec<_> = self.inbox.try_iter().collect();
            for event in std::iter::once(first).chain(queued) {
                match event {
                    Event::Bytes(generation, bytes, at) if generation == self.generation => {
                        self.heard(&bytes, at);
                    }
                    Event::Closed(generation, why) if generation == self.generation => self.lost(&why),
                    Event::Heard(Source::Keyboard, generation, bytes)
                        if generation == self.synths.generation() =>
                    {
                        lock(&self.shared.engine).keyboard(&bytes, self.shared.now());
                    }
                    Event::Ended(Source::Keyboard, generation) if generation == self.synths.generation() => {
                        self.synths.keyboard_closed();
                        lock(&self.shared.engine).keyboard_gone(self.shared.now());
                    }
                    Event::Heard(Source::Surface, generation, bytes)
                        if generation == self.surface.generation() =>
                    {
                        lock(&self.shared.engine).surface_moved(&bytes, self.shared.now());
                    }
                    Event::Ended(Source::Surface, generation) if generation == self.surface.generation() => {
                        self.surface.close();
                    }
                    Event::Settings(trouble) => {
                        self.unsaved = trouble.map(|why| format!("{NOT_KEPT}: {why}"));
                        self.look_after_synths();
                    }
                    Event::UseMikro(at) => {
                        self.mikro.use_it(at);
                        self.look_after_synths();
                    }
                    Event::UseSounds(sounds) => self.use_sounds(sounds),
                    Event::Mikro(generation, said) if generation == self.mikro.generation() => {
                        self.mikro_said(said);
                    }
                    Event::After(last) => self.mikro.comes_after(last),
                    Event::Pads(before, mode) => {
                        let mut engine = lock(&self.shared.engine);
                        let now = MikroChoice::of(engine.state());
                        // What was chosen here since is newer.
                        if now.mode == before {
                            engine.mikro_chosen(now.on, mode);
                        }
                    }
                    // Only one without a link gives its Mikro away.
                    Event::Leave(_) => {}
                    Event::Bytes(..) | Event::Closed(..) | Event::Mikro(..) => {}
                    Event::Heard(..) | Event::Ended(..) | Event::Wake => {}
                    Event::Stop => {
                        let mut engine = lock(&self.shared.engine);
                        if engine.state().print.is_some() {
                            let result = engine.command(
                                Command::Transport { action: isobront_proto::Mmc::Stop, confirmed: false },
                                self.shared.now(),
                            );
                            if let Err(error) = result {
                                eprintln!("Could not stop the Tracker pass on exit: {error}");
                            }
                        }
                        // Nothing that is held there winds on.
                        engine.mikro_open(false, self.shared.now());
                        engine.silence();
                        drop(engine);
                        self.transmit();
                        // Whatever still sounds at the recorder's port.
                        self.release_recorder_keys();
                        return;
                    }
                }
            }
            let engine = lock(&self.shared.engine);
            self.shared.publish(&engine);
        }
    }

    /// The recorder said this at `at`. This thread can hear of it later, and
    /// what came back for a command is told from when it arrived.
    fn heard(&self, bytes: &[u8], at: Instant) {
        let at = at.saturating_duration_since(self.shared.started);
        lock(&self.shared.engine).receive_at(bytes, at, self.shared.now());
    }

    fn use_sounds(&mut self, sounds: Arc<dyn Sounds>) {
        self.mikro.use_sounds(sounds);
    }

    fn mikro_said(&mut self, said: Said) {
        let now = self.shared.now();
        let mut engine = lock(&self.shared.engine);
        self.mikro.said(said, &mut engine, self.shared.started, now);
    }

    fn transmit(&mut self) {
        let mut engine = lock(&self.shared.engine);
        if let Some((mikro, older)) = lock(&self.shared.carried).take() {
            // That is no choice here, whatever the file says by now.
            self.chosen.mikro = mikro;
            if let Some(keeper) = &self.keeper {
                keeper.goes_on(&self.chosen, older);
            }
        }
        let messages = self.mikro.poll(&mut engine, self.shared.now());
        let played = engine.played();
        self.due = engine.next_due();
        let online = engine.state().link == Status::Online;
        let ports = &engine.state().ports;
        let mikro = MikroChoice::of(engine.state());
        let old = &self.chosen;
        let same = ports.keyboard == old.keyboard
            && ports.keyboard_channel == old.keyboard_channel
            && ports.surface == old.surface
            && ports.synths == old.synths
            && mikro == old.mikro;
        let chosen = (!same).then(|| Settings {
            keyboard: ports.keyboard.clone(),
            keyboard_channel: ports.keyboard_channel,
            surface: ports.surface.clone(),
            synths: ports.synths.clone(),
            mikro,
            // The window writes these four itself.
            output: old.output.clone(),
            tracker_loop: old.tracker_loop,
            tracker_kit: old.tracker_kit.clone(),
            tracker_tracks: old.tracker_tracks.clone(),
        });
        if same && engine.state().surface.open != self.surface.is_open() {
            // It ended, or was chosen away and back before anybody looked.
            engine.surface_open(self.surface.is_open());
        }
        self.mikro.show(&mut engine, same, self.shared.now());
        let lamps = engine.lamps();
        self.shared.publish(&engine);
        // Writing can wait for the cable, so let others use the engine.
        drop(engine);
        if let Some(chosen) = chosen {
            self.choose(chosen);
        }
        // What the recorder's port holds down once the notes are sent. Its
        // own record follows only what was sent.
        let mut after = self.recorder_keys.clone();
        let mut notes = Vec::new();
        for played in &played {
            match &self.chosen.synths[usize::from(played.channel)] {
                _ if played.ends_nothing => {}
                Some(name) if self.port.as_ref().is_none_or(|port| port.name() != name) => {
                    self.synths.play(name, played);
                }
                _ if played.synth_only => {}
                // While a recorder is being looked for, any device may be
                // there. But a key that sounds there ends there.
                _ if !online && !after.ends(&played.message) => {}
                // The release of a key that was struck elsewhere says nothing here.
                _ if !after.follow(&played.message) => {}
                _ => notes.push(&played.message),
            }
        }
        if !self.surface.light(&lamps) {
            // Opened again at the next look, with all its lamps.
            self.surface.close();
        }
        let Some(port) = &mut self.port else { return };
        // Notes first: a question to the recorder takes several milliseconds.
        for note in notes {
            if let Err(error) = port.send(note) {
                // A strike may have arrived in part, a release is owed.
                if !self.recorder_keys.ends(note) {
                    self.recorder_keys.follow(note);
                }
                let why = format!("{} stopped working: {error}.", port.name());
                return self.lost(&why);
            }
            self.recorder_keys.follow(note);
        }
        if let Some(error) = messages.iter().find_map(|m| port.send(m).err()) {
            let why = format!("{} stopped working: {error}.", port.name());
            self.lost(&why);
        }
    }

    /// Opens and closes ports after the user chose others, and keeps the choice.
    fn choose(&mut self, chosen: Settings) {
        // What sounds at the recorder's port ends there.
        let gone: Vec<_> = (0..16).map(|i| chosen.synths[i] != self.chosen.synths[i]).collect();
        let offs = self.recorder_keys.release(|channel| gone[usize::from(channel)]);
        if let Some(port) = &mut self.port
            && let Some((sent, error)) =
                offs.iter().enumerate().find_map(|(i, off)| Some((i, port.send(off).err()?)))
        {
            // What did not go is owed, as is all else that sounds there.
            let why = format!("{} stopped working: {error}.", port.name());
            self.synths.owe(port.name(), offs[sent..].to_vec());
            self.lost(&why);
        }
        self.chosen = chosen;
        if let Some(keeper) = &self.keeper {
            keeper.keep(&self.chosen);
        }
        self.look_after_synths();
    }

    fn look_after_synths(&mut self) {
        let recorder = self.port.as_ref().map(Port::name);
        let had_keyboard = self.synths.has_keyboard();
        let mut troubles = self.synths.look_after(&self.chosen, &self.present, recorder, &self.shared.events);
        if had_keyboard && !self.synths.has_keyboard() {
            // Unplugged: its keys will not be released by it any more.
            lock(&self.shared.engine).keyboard_gone(self.shared.now());
        }
        let before = self.surface.generation();
        let chosen = self.chosen.surface.as_deref();
        troubles.extend(self.surface.look_after(chosen, &self.present, recorder, &self.shared.events));
        let surface = (self.surface.generation() != before).then(|| self.surface.is_open());
        let mikro = self.mikro.generation();
        // As it is wanted now: it can have been switched off just before this,
        // and then it is not opened first.
        let on = lock(&self.shared.engine).state().mikro.on;
        troubles.extend(self.mikro.look_after(on, &self.shared.events));
        let mikro = (self.mikro.generation() != mikro).then(|| self.mikro.is_open());
        troubles.extend(self.unsaved.clone());
        let names = |list: &[PortInfo]| list.iter().map(|p| p.name.clone()).collect();
        let mut engine = lock(&self.shared.engine);
        engine.keyboard_apart(self.synths.has_keyboard());
        if let Some(open) = surface {
            engine.surface_open(open);
        }
        if let Some(open) = mikro {
            engine.mikro_open(open, self.shared.now());
        }
        let ports = engine.ports();
        ports.inputs = names(&self.present.inputs);
        ports.outputs = names(&self.present.outputs);
        ports.troubles = troubles;
        ports.recorder = self.port.as_ref().map(|port| port.name().into());
        self.shared.publish(&engine);
    }

    /// Ends what sounds at the recorder's port. What cannot be sent now is
    /// sent when the port is back.
    fn release_recorder_keys(&mut self) {
        let offs = self.recorder_keys.release(|_| true);
        let Some(port) = &mut self.port else { return };
        if offs.iter().any(|off| port.send(off).is_err()) {
            self.synths.owe(port.name(), offs);
        }
    }

    fn lost(&mut self, why: &str) {
        let offs = self.recorder_keys.release(|_| true);
        if let Some(port) = &self.port {
            self.synths.owe(port.name(), offs);
        }
        self.port = None;
        self.generation += 1;
        let mut engine = lock(&self.shared.engine);
        engine.lost(why);
        self.shared.publish(&engine);
    }

    fn look_after_port(&mut self) {
        let now = self.shared.now();
        if now < self.next_scan {
            if self.mikro.is_due() {
                self.look_after_synths();
            }
            return;
        }
        self.next_scan = now + SCAN;
        self.look_after_recorder(now);
        self.synths.found(&self.present);
        self.look_after_synths();
    }

    fn look_after_recorder(&mut self, now: Duration) {
        if let Target::Pipes { rx, tx } = &self.target {
            if self.port.is_none() {
                let events = self.shared.events.clone();
                match Port::open_pipes(rx, tx, self.generation + 1, events) {
                    Ok(port) => self.adopt(port),
                    Err(e) => self.lost(&format!("Waiting for the recorder model: {e}.")),
                }
            }
            return;
        }
        let found = match scan() {
            Ok(found) => {
                let both = found.both();
                self.present = Present { inputs: found.inputs, outputs: found.outputs };
                both
            }
            Err(e) => return self.lost(&e.to_string()),
        };
        if self.port.as_ref().is_some_and(|p| !p.present(&found)) {
            self.lost("The MIDI interface was unplugged.");
        }
        let status = lock(&self.shared.engine).state().link;
        match &self.port {
            Some(_) if status != Status::Silent || now - self.opened < TURN => return,
            _ => {}
        }
        self.open_next(found);
    }

    fn open_next(&mut self, found: Vec<PortInfo>) {
        let found = match candidates(&self.target, &self.chosen, found) {
            Ok(found) => found,
            Err(why) => return self.lost(why),
        };
        let info = found[self.turn % found.len()].clone();
        self.turn = (self.turn + 1) % found.len();
        // What sounds at the port from before ends there.
        self.release_recorder_keys();
        self.port = None;
        match Port::open(info, self.generation + 1, self.shared.events.clone()) {
            Ok(port) => self.adopt(port),
            Err(why) => self.lost(&why),
        }
    }

    fn adopt(&mut self, mut port: Port) {
        // What sounded there when it went away.
        let offs = self.synths.take_owed(port.name());
        if offs.iter().any(|off| port.send(off).is_err()) {
            self.synths.owe(port.name(), offs);
        }
        self.port = Some(port);
        self.generation += 1;
        self.opened = self.shared.now();
        let mut engine = lock(&self.shared.engine);
        // Keep showing what is wrong until a recorder answers here.
        if engine.state().link == Status::Silent {
            engine.reopened(self.opened);
        } else {
            engine.connected(self.opened);
        }
    }
}

/// The engine's own model of the recorder, for a worker that is online.
#[cfg(test)]
#[allow(dead_code)]
#[path = "../../isobront-engine/tests/common/mod.rs"]
mod common;

/// Steps of the worker taken one by one, so that a port can stop taking
/// bytes at a chosen moment.
#[cfg(test)]
mod tests {
    use super::{common::Bench, *};
    use isobront_engine::{Button, Event as Message, Note, Played, SongCommand, Touch};
    use isobront_proto::{Incoming, Parser};
    use std::{
        fs::OpenOptions,
        io::{Read, Write},
        os::unix::fs::OpenOptionsExt,
        process::Command as Process,
    };

    const ON: [u8; 3] = [0x90, 60, 100];
    const OFF: [u8; 3] = [0x80, 60, 0];
    /// What fills a pipe. It is not a channel message.
    const FILLER: u8 = 0xF8;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("isobront-worker-unit-{}-{name}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        /// A pipe and its reading end, which does not wait for bytes.
        fn pipe(&self, name: &str) -> (String, File) {
            let path = self.0.join(name);
            assert!(Process::new("mkfifo").arg(&path).status().unwrap().success());
            let path = path.to_str().unwrap().to_owned();
            let end = OpenOptions::new().read(true).write(true).custom_flags(0o4000).open(&path).unwrap();
            (path, end)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    /// The recorder's port as a pipe.
    fn recorder(path: &str) -> Port {
        Port::Pipes { output: OpenOptions::new().write(true).custom_flags(0o4000).open(path).unwrap() }
    }

    /// As `Link::start` makes it, without its thread and its socket.
    fn worker(engine: Engine, now: Duration, port: Option<Port>) -> Worker {
        let (events, inbox) = mpsc::channel();
        let shared = Arc::new(Shared {
            published: Mutex::new(Published {
                state: Arc::new(engine.state().clone()),
                version: 1,
                closing: false,
                tracker: None,
            }),
            engine: Mutex::new(engine),
            changed: Condvar::new(),
            events,
            started: Instant::now() - now,
            on_change: None,
            carried: Mutex::default(),
        });
        Worker {
            shared,
            inbox,
            target: Target::Pipes { rx: "none".into(), tx: "none".into() },
            port,
            generation: 0,
            opened: Duration::ZERO,
            next_scan: Duration::ZERO,
            turn: 0,
            synths: Synths::default(),
            surface: Surface::default(),
            mikro: Runner::default(),
            present: Present::default(),
            recorder_keys: Keys::default(),
            keeper: None,
            chosen: Settings::default(),
            unsaved: None,
            due: None,
        }
    }

    /// A worker whose recorder answered, with its port at `path`.
    fn online(path: &str) -> Worker {
        let bench = Bench::online();
        worker(bench.engine, bench.now, Some(recorder(path)))
    }

    /// The command, and what the worker does with it at once.
    fn command(worker: &mut Worker, command: Command) {
        worker.shared.command(command).unwrap();
        worker.transmit();
    }

    fn play(worker: &mut Worker) {
        let note = Note { channel: 0, key: 60, start: 0, length: 380, velocity: 100 };
        command(worker, Command::Song(SongCommand::Notes { remove: vec![], add: vec![note] }));
        command(worker, Command::Song(SongCommand::Play));
    }

    fn drain(end: &mut File) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut buffer = [0; 4096];
        while let Ok(n @ 1..) = end.read(&mut buffer) {
            bytes.extend(&buffer[..n]);
        }
        bytes
    }

    /// The channel messages among what came, without the questions to the recorder.
    fn notes(end: &mut File) -> Vec<Vec<u8>> {
        let mut parser = Parser::default();
        let channel = |byte| match parser.feed(byte)? {
            Incoming::Channel { status, a, b } => Some(Message { tick: 0, status, a, b }.message()),
            _ => None,
        };
        drain(end).into_iter().filter_map(channel).collect()
    }

    /// Leaves no room in the pipe.
    fn fill(path: &str) {
        let mut pipe = OpenOptions::new().write(true).custom_flags(0o4000).open(path).unwrap();
        for size in [4096, 1] {
            while pipe.write(&vec![FILLER; size]).is_ok() {}
        }
    }

    #[test]
    fn a_release_the_recorder_could_not_take_is_sent_when_it_is_back() {
        let _alone = crate::alone();
        let folder = Folder::new("full");
        let (path, mut heard) = folder.pipe("recorder");
        let mut worker = online(&path);
        play(&mut worker);
        assert_eq!(notes(&mut heard), [ON]);
        fill(&path);
        command(&mut worker, Command::Song(SongCommand::Stop));
        assert!(worker.port.is_none(), "a port that takes nothing is given up");
        assert!(drain(&mut heard).iter().all(|b| *b == FILLER));
        worker.adopt(recorder(&path));
        assert_eq!(notes(&mut heard), [OFF]);
        worker.release_recorder_keys();
        assert_eq!(notes(&mut heard), [[0; 3]; 0], "once");
    }

    #[test]
    fn a_release_for_a_channel_that_moved_is_sent_when_the_recorder_is_back() {
        let _alone = crate::alone();
        let folder = Folder::new("moved");
        let ((path, mut heard), (synth, mut at_synth)) = (folder.pipe("recorder"), folder.pipe("synth"));
        let mut worker = online(&path);
        play(&mut worker);
        assert_eq!(notes(&mut heard), [ON]);
        fill(&path);
        command(&mut worker, Command::Synth { channel: 0, port: Some(synth) });
        assert!(worker.port.is_none(), "a port that takes nothing is given up");
        assert!(drain(&mut heard).iter().all(|b| *b == FILLER));
        worker.adopt(recorder(&path));
        assert_eq!(notes(&mut heard), [OFF]);
        assert_eq!(notes(&mut at_synth), [[0; 3]; 0], "the synthesizer never had the key");
    }

    /// A synthesizer's port becomes the keyboard while it sounds a key of the
    /// keyboard before.
    #[test]
    fn a_port_that_becomes_the_keyboard_gets_the_release_of_the_one_before() {
        let _alone = crate::alone();
        let folder = Folder::new("keyboard");
        let ((keys, _at_keys), (synth, mut at_synth)) = (folder.pipe("keys"), folder.pipe("synth"));
        let mut worker = worker(Engine::new(0x10), Duration::ZERO, None);
        command(&mut worker, Command::Keyboard { port: Some(keys) });
        command(&mut worker, Command::Synth { channel: 0, port: Some(synth.clone()) });
        lock(&worker.shared.engine).keyboard(&ON, worker.shared.now());
        worker.transmit();
        assert_eq!(drain(&mut at_synth), ON);
        command(&mut worker, Command::Keyboard { port: Some(synth) });
        assert!(worker.synths.has_keyboard());
        // What the port is told, its new reader can take as well.
        let mut told = Vec::new();
        let start = Instant::now();
        while told.len() < 3 && start.elapsed() < Duration::from_secs(2) {
            told.extend(drain(&mut at_synth));
            for event in worker.inbox.try_iter() {
                if let Event::Heard(_, _, bytes) = event {
                    told.extend(bytes);
                }
            }
            thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(told, OFF);
    }

    /// Only that channel's synthesizer hears it. The recorder does not, also
    /// when the channel has none.
    #[test]
    fn a_keyboard_on_a_chosen_channel_is_heard_there_and_not_at_the_recorder() {
        let _alone = crate::alone();
        let folder = Folder::new("channel");
        let ((path, mut heard), (keys, _at_keys)) = (folder.pipe("recorder"), folder.pipe("keys"));
        let ((synth, mut at_synth), (other, mut at_other)) = (folder.pipe("synth"), folder.pipe("other"));
        let mut worker = online(&path);
        command(&mut worker, Command::Keyboard { port: Some(keys) });
        command(&mut worker, Command::Synth { channel: 8, port: Some(synth) });
        command(&mut worker, Command::Synth { channel: 0, port: Some(other) });
        let mut plays_on = |channel, bytes: &[u8]| {
            let now = worker.shared.now();
            let mut engine = lock(&worker.shared.engine);
            engine.control(Control::KeyboardChannel { channel }, now).unwrap();
            engine.keyboard(bytes, now);
            drop(engine);
            worker.transmit();
            assert_eq!(worker.chosen.keyboard_channel, channel);
            (notes(&mut at_synth), notes(&mut at_other))
        };
        let (none, vec) = (Vec::<Vec<u8>>::new, |notes: &[[u8; 3]]| notes.iter().map(Vec::from).collect());
        assert_eq!(plays_on(Some(8), &ON), (vec(&[[0x98, 60, 100]]), none()));
        assert_eq!(plays_on(None, &[62, 90]), (vec(&[[0x88, 60, 0]]), vec(&[[0x90, 62, 90]])));
        assert_eq!(plays_on(Some(9), &[64, 80]), (none(), vec(&[[0x80, 62, 0]])));
        assert_eq!(notes(&mut heard), none());
    }

    /// A worker with the recorder's port and a mixer, and the ends of the
    /// recorder's pipe and of the one with the mixer's lamps.
    fn with_mixer(folder: &Folder) -> (Worker, File, (String, File)) {
        let ((path, heard), (mixer, _)) = (folder.pipe("recorder"), folder.pipe("mixer"));
        let lamps = folder.pipe("lamps");
        let mut worker = online(&path);
        worker.surface = Surface::with_lamps(&mixer, &lamps.0, &worker.shared.events);
        worker.chosen.surface = Some(mixer.clone());
        worker.next_scan = Duration::MAX;
        let mut engine = lock(&worker.shared.engine);
        engine.command(Command::Surface { port: Some(mixer) }, worker.shared.now()).unwrap();
        engine.surface_open(true);
        drop(engine);
        (worker, heard, lamps)
    }

    #[test]
    fn the_mixers_lamps_show_the_recorders_tracks() {
        let _alone = crate::alone();
        let folder = Folder::new("lamps");
        let (mut worker, _heard, (path, mut lamps)) = with_mixer(&folder);
        worker.transmit();
        let first = drain(&mut lamps);
        assert_eq!(first.len(), 3 * 18, "all of them once");
        assert!(first.chunks(3).any(|lamp| lamp == [0x90, 25, 127]), "the bank that it works");
        worker.transmit();
        assert!(drain(&mut lamps).is_empty());
        command(&mut worker, Command::Track { track: 0, status: isobront_proto::TrackStatus::Arm });
        assert_eq!(drain(&mut lamps), [0x90, 3, 127]);

        // One that takes nothing any more is closed, and opened at the next look.
        fill(&path);
        command(&mut worker, Command::Track { track: 0, status: isobront_proto::TrackStatus::Play });
        assert!(!worker.surface.is_open());
        worker.transmit();
        assert!(!lock(&worker.shared.engine).state().surface.open);
    }

    #[test]
    fn only_the_mixer_that_is_open_now_is_heard() {
        let _alone = crate::alone();
        let folder = Folder::new("heard");
        let after = |events: Vec<Event>| {
            let (worker, _heard, _lamps) = with_mixer(&folder);
            let shared = worker.shared.clone();
            events.into_iter().chain([Event::Stop]).for_each(|event| shared.events.send(event).unwrap());
            worker.run();
            for name in ["recorder", "mixer", "lamps"] {
                fs::remove_file(folder.0.join(name)).unwrap();
            }
            let surface = lock(&shared.engine).state().surface.clone();
            (surface.open, surface.at[0][3])
        };
        let moved = |generation| Event::Heard(Source::Surface, generation, vec![0xB0, 19, 64]);
        assert_eq!(after(vec![moved(1)]), (true, Some(64)));
        assert_eq!(after(vec![moved(0)]), (true, None), "that is from the one before");
        assert_eq!(after(vec![Event::Ended(Source::Surface, 0)]), (true, None));
        let ended = vec![moved(1), Event::Ended(Source::Surface, 1), moved(1)];
        assert_eq!(after(ended), (false, None));
    }

    /// Nobody looked in between, so the port was never closed.
    #[test]
    fn a_mixer_that_is_chosen_away_and_back_at_once_stays_open() {
        let _alone = crate::alone();
        let folder = Folder::new("back");
        let (mut worker, _heard, _lamps) = with_mixer(&folder);
        let chosen = worker.chosen.surface.clone();
        worker.shared.command(Command::Surface { port: None }).unwrap();
        worker.shared.command(Command::Surface { port: chosen }).unwrap();
        assert!(!lock(&worker.shared.engine).state().surface.open);
        worker.transmit();
        assert!(worker.surface.is_open() && lock(&worker.shared.engine).state().surface.open);
    }

    /// A Mikro that says nothing and takes everything.
    struct Quiet;

    impl crate::mikro::Wire for Quiet {
        fn read(&mut self, _report: &mut [u8], limit: Duration) -> std::io::Result<usize> {
            thread::sleep(limit);
            Ok(0)
        }
        fn write(&mut self, _report: &[u8]) -> std::io::Result<()> {
            Ok(())
        }
        fn light(&mut self, _on: bool) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// Its wind button was held. Nobody can let it go any more.
    #[test]
    fn a_mikro_that_is_pulled_out_stops_winding_at_once() {
        use isobront_engine::{Button, Touch};
        use isobront_proto::{Mmc, mmc};
        let _alone = crate::alone();
        let folder = Folder::new("pulled");
        let (path, mut heard) = folder.pipe("recorder");
        let mut worker = online(&path);
        worker.next_scan = Duration::MAX;
        worker.mikro.use_it(crate::MikroAt::Model(Box::new(|| Some(Box::new(Quiet) as _))));
        assert_eq!(worker.mikro.look_after(true, &worker.shared.events), None);
        // Its thread says that when it opened it. Nobody hears it here.
        worker.mikro_said(Said::Opened);
        let device = lock(&worker.shared.engine).state().device;
        let has = |bytes: &[u8], command| {
            let wanted = mmc(device, command);
            bytes.windows(wanted.len()).any(|part| part == wanted)
        };
        worker.transmit();
        drain(&mut heard);
        worker.mikro_said(Said::Touched(Touch::Press(Button::Ahead), Instant::now()));
        worker.transmit();
        let wound = drain(&mut heard);
        assert!(has(&wound, Mmc::Forward) && !has(&wound, Mmc::Stop), "{wound:02X?}");

        worker.mikro_said(Said::Gone("it was pulled out".into()));
        assert!(!worker.mikro.is_open() && !lock(&worker.shared.engine).state().mikro.open);
        worker.transmit();
        let after = drain(&mut heard);
        assert!(has(&after, Mmc::Stop), "{after:02X?}");
        let trouble = worker.mikro.look_after(false, &worker.shared.events);
        assert_eq!(trouble, None, "switched off, it is no trouble");
    }

    /// A worker with a recorder and this Mikro, which its thread has opened.
    /// What goes to the recorder is checked with the second thing.
    fn with_mikro(folder: &Folder, wire: impl crate::mikro::Wire + 'static) -> (Worker, File) {
        let (path, heard) = folder.pipe("recorder");
        let mut worker = online(&path);
        worker.next_scan = Duration::MAX;
        let mut wire = Some(Box::new(wire) as Box<dyn crate::mikro::Wire>);
        worker.mikro.use_it(crate::MikroAt::Model(Box::new(move || wire.take())));
        assert_eq!(worker.mikro.look_after(true, &worker.shared.events), None);
        assert!(!lock(&worker.shared.engine).state().mikro.open, "its thread has not said so yet");
        (worker, heard)
    }

    /// Whether this was sent to the recorder since the last time.
    fn told(worker: &Worker, heard: &mut File, command: isobront_proto::Mmc) -> bool {
        let wanted = isobront_proto::mmc(lock(&worker.shared.engine).state().device, command);
        drain(heard).windows(wanted.len()).any(|part| part == wanted)
    }

    /// Its thread says that it opened it, and the first touch comes right
    /// behind that: nobody looked in between.
    #[test]
    fn the_first_touch_of_a_mikro_counts() {
        use isobront_engine::{Button, Touch};
        let _alone = crate::alone();
        let folder = Folder::new("first");
        let (mut worker, _heard) = with_mikro(&folder, Quiet);
        worker.mikro_said(Said::Opened);
        worker.mikro_said(Said::Touched(Touch::Press(Button::Shift), Instant::now()));
        assert!(lock(&worker.shared.engine).state().mikro.shift);
    }

    /// This thread was kept from listening for a while. What was touched
    /// long before it listens again does nothing. And nothing counts as held
    /// after that: a release can be as old.
    #[test]
    fn a_touch_that_is_heard_too_late_does_nothing() {
        use isobront_engine::{Button, Touch};
        use isobront_proto::Mmc;
        let _alone = crate::alone();
        let folder = Folder::new("stale");
        let (mut worker, mut heard) = with_mikro(&folder, Quiet);
        worker.mikro_said(Said::Opened);
        worker.transmit();
        drain(&mut heard);
        let old = || Instant::now() - STALE - Duration::from_millis(50);
        worker.mikro_said(Said::Touched(Touch::Press(Button::Play), old()));
        worker.transmit();
        assert!(!told(&worker, &mut heard, Mmc::Play), "it would begin to play only now");

        let now = Instant::now();
        worker.mikro_said(Said::Touched(Touch::Press(Button::Shift), now));
        worker.mikro_said(Said::Touched(Touch::Press(Button::Ahead), now));
        worker.transmit();
        assert!(told(&worker, &mut heard, Mmc::Forward));
        worker.mikro_said(Said::Touched(Touch::Turn(1), old()));
        assert!(!lock(&worker.shared.engine).state().mikro.shift, "nothing is held after that");
        worker.transmit();
        assert!(told(&worker, &mut heard, Mmc::Stop), "and the wind ends");

        // One that waited for less than that counts.
        let young = Instant::now() - STALE + Duration::from_millis(100);
        worker.mikro_said(Said::Touched(Touch::Press(Button::Shift), young));
        assert!(lock(&worker.shared.engine).state().mikro.shift);
    }

    /// The Mikro's thread tells only what changes under the hands, so what
    /// waits for this thread grows as fast as hands are. Far more of it than
    /// they make while this thread is kept away is worked off at once, and
    /// what was let go behind it counts.
    #[test]
    fn a_long_row_of_old_touches_is_worked_off_at_once() {
        use isobront_proto::Mmc;
        let _alone = crate::alone();
        let folder = Folder::new("row");
        let (mut worker, mut heard) = with_mikro(&folder, Quiet);
        worker.mikro_said(Said::Opened);
        worker.transmit();
        drain(&mut heard);
        let now = Instant::now();
        worker.mikro_said(Said::Touched(Touch::Press(Button::Shift), now));
        worker.mikro_said(Said::Touched(Touch::Press(Button::Ahead), now));
        worker.transmit();
        assert!(told(&worker, &mut heard, Mmc::Forward));
        let old = Instant::now() - STALE - Duration::from_millis(50);
        let began = Instant::now();
        for _ in 0..10_000 {
            worker.mikro_said(Said::Touched(Touch::Turn(1), old));
        }
        let took = began.elapsed();
        assert!(took < Duration::from_millis(250), "{took:?}");
        worker.mikro_said(Said::Touched(Touch::Release(Button::Ahead), Instant::now()));
        worker.transmit();
        assert!(told(&worker, &mut heard, Mmc::Stop), "the wind ended");
    }

    /// A worker that goes on where this bench is, with a Mikro that its
    /// thread has opened. The engine knows of the Mikro already.
    fn from_bench(folder: &Folder, bench: Bench) -> (Worker, File) {
        let (worker, heard) = from_bench_with(folder, bench, Up(true));
        let began = Instant::now();
        while !worker.mikro.knows_enter() {
            assert!(
                began.elapsed() < Duration::from_secs(5),
                "its thread did not read which buttons are down"
            );
            thread::sleep(Duration::from_millis(1));
        }
        (worker, heard)
    }

    /// The same with this Mikro.
    fn from_bench_with(
        folder: &Folder,
        bench: Bench,
        wire: impl crate::mikro::Wire + 'static,
    ) -> (Worker, File) {
        let (path, heard) = folder.pipe("recorder");
        let Bench { engine, now, .. } = bench;
        assert!(engine.state().mikro.open);
        let mut worker = worker(engine, now, Some(recorder(&path)));
        worker.next_scan = Duration::MAX;
        let mut wire = Some(Box::new(wire) as Box<dyn crate::mikro::Wire>);
        worker.mikro.use_it(crate::MikroAt::Model(Box::new(move || wire.take())));
        assert_eq!(worker.mikro.look_after(true, &worker.shared.events), None);
        hear_the_mikro(&mut worker, |said| matches!(said, Said::Opened));
        (worker, heard)
    }

    /// A Mikro that says once that none of its buttons is down, and nothing
    /// after that. It takes everything.
    struct Up(bool);

    impl crate::mikro::Wire for Up {
        fn read(&mut self, report: &mut [u8], limit: Duration) -> std::io::Result<usize> {
            if std::mem::take(&mut self.0) {
                report[..6].copy_from_slice(&[1, 0, 0, 0, 0, 0]);
                return Ok(6);
            }
            thread::sleep(limit);
            Ok(0)
        }
        fn write(&mut self, _report: &[u8]) -> std::io::Result<()> {
            Ok(())
        }
        fn light(&mut self, _on: bool) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// Its buttons are told only when they change. Until a report says which
    /// of them are down, ENTER can be down since before there was a
    /// question, and a press of it that is told then is no yes. So its lamp
    /// is dark until then, also for a question that could be read.
    #[test]
    fn enters_lamp_is_dark_until_the_mikros_thread_knows_its_buttons() {
        use isobront_engine::{Button, Touch};
        let _alone = crate::alone();
        let asks = || {
            let mut bench = Bench::online();
            bench.engine.mikro_open(true, bench.now);
            bench.arm(0b1);
            for touch in [Touch::Press(Button::Rec), Touch::Release(Button::Rec)] {
                bench.engine.mikro_touched(touch, bench.now);
                bench.run(50);
            }
            bench.run(300);
            bench
        };
        // The question is on the display, and for long enough to read it.
        let lamp = |worker: &mut Worker| {
            let page = lock(&worker.shared.engine).state().page();
            worker.transmit();
            hear_the_mikro(worker, |said| matches!(said, Said::Drawn(drawn, _) if *drawn == page));
            thread::sleep(Duration::from_millis(400));
            worker.transmit();
            let at = Button::ALL.iter().position(|button| *button == Button::Enter).unwrap();
            lock(&worker.shared.engine).mikro_lamps().buttons[at]
        };
        let folder = Folder::new("unsure");
        let (mut worker, _heard) = from_bench_with(&folder, asks(), Quiet);
        assert_eq!(lamp(&mut worker), 0, "no report said yet which buttons are down");
        let folder = Folder::new("sure");
        let (mut worker, _heard) = from_bench(&folder, asks());
        assert_eq!(lamp(&mut worker), 31, "one said that none is");
    }

    /// Switched off in the window, it is closed in the same look. Nobody is
    /// told meanwhile that it is open: that would be a state more.
    #[test]
    fn one_that_is_switched_off_is_never_told_as_open() {
        let _alone = crate::alone();
        let folder = Folder::new("switched");
        let (mut worker, _heard) = with_mikro(&folder, Quiet);
        worker.mikro_said(Said::Opened);
        worker.look_after_synths();
        worker.transmit();
        let told = |worker: &Worker| lock(&worker.shared.published).version;
        let before = told(&worker);
        let now = worker.shared.now();
        lock(&worker.shared.engine).control(Control::Mikro { on: false }, now).unwrap();
        worker.transmit();
        assert!(!worker.mikro.is_open() && !lock(&worker.shared.published).state.mikro.open);
        assert_eq!(told(&worker), before + 1);
    }

    /// This thread can be busy when the page of a question gets there. The
    /// page can be read since then, not since it is heard of here.
    #[test]
    fn a_page_stands_there_since_it_was_drawn() {
        let _alone = crate::alone();
        let mut bench = Bench::online();
        bench.engine.mikro_open(true, bench.now);
        bench.arm(0b1);
        for touch in [Touch::Press(Button::Rec), Touch::Release(Button::Rec)] {
            bench.engine.mikro_touched(touch, bench.now);
            bench.run(50);
        }
        bench.run(500);
        let folder = Folder::new("drawn");
        let (mut worker, _heard) = from_bench(&folder, bench);
        worker.transmit();
        let lamp = |worker: &Worker| {
            let at = Button::ALL.iter().position(|button| *button == Button::Enter).unwrap();
            lock(&worker.shared.engine).mikro_lamps().buttons[at]
        };
        assert_eq!(lamp(&worker), 0, "nobody said yet that it is there");
        let page = lock(&worker.shared.engine).state().page();
        worker.mikro_said(Said::Drawn(page, Instant::now() - Duration::from_millis(400)));
        assert_eq!(lamp(&worker), 31);
    }

    /// PLAY and REC end a take. A press of one of them that is heard too
    /// late here, or that the Mikro's thread found among what the kernel
    /// kept, is no touch any more. It still ends a take that ran when it was
    /// pressed, and it does nothing else.
    #[test]
    fn a_late_play_or_rec_still_ends_a_take() {
        use isobront_proto::Mmc;
        let _alone = crate::alone();
        type Says = fn(Instant) -> Said;
        let cases: [(&str, Says, Mmc); 4] = [
            ("PLAY, heard late", |at| Said::Touched(Touch::Press(Button::Play), at), Mmc::Stop),
            ("REC, heard late", |at| Said::Touched(Touch::Press(Button::Rec), at), Mmc::PunchOut),
            ("PLAY, kept", |at| Said::Late(Button::Play, at), Mmc::Stop),
            ("REC, kept", |at| Said::Late(Button::Rec, at), Mmc::PunchOut),
        ];
        for (index, (name, said, ends)) in cases.into_iter().enumerate() {
            let folder = Folder::new(&format!("late-{index}"));
            let mut bench = Bench::online();
            bench.engine.mikro_open(true, bench.now);
            bench.arm(0b100);
            bench.engine.command(Command::Record { tracks: 0b100 }, bench.now).unwrap();
            bench.speed = 2.756;
            bench.run(1500);
            assert!(bench.engine.state().record.is_on());
            let (mut worker, mut heard) = from_bench(&folder, bench);
            worker.transmit();
            drain(&mut heard);
            // It was pressed before the take began, and meant something else.
            worker.mikro_said(said(Instant::now() - Duration::from_secs(3)));
            worker.transmit();
            assert!(!told(&worker, &mut heard, ends), "{name}");
            worker.mikro_said(said(Instant::now() - STALE - Duration::from_millis(50)));
            worker.transmit();
            assert!(told(&worker, &mut heard, ends), "{name}");
        }

        // Nothing is recorded. Then it does nothing at all.
        let folder = Folder::new("late-idle");
        let mut bench = Bench::online();
        bench.engine.mikro_open(true, bench.now);
        bench.run(100);
        let (mut worker, mut heard) = from_bench(&folder, bench);
        worker.transmit();
        drain(&mut heard);
        worker.mikro_said(Said::Late(Button::Play, Instant::now()));
        worker.mikro_said(Said::Late(Button::Rec, Instant::now()));
        worker.transmit();
        let sent = drain(&mut heard);
        let is_mmc = |part: &[u8]| part[..2] == [0xF0, 0x7F] && part[3] == 6;
        assert!(!sent.windows(4).any(is_mmc), "{sent:02X?}");
    }

    /// PLAY or REC went down while the Mikro's reports were lost, and its
    /// thread found it still down. That is heard too late here. It ends a
    /// take all the same, as any press of it that is heard late.
    #[test]
    fn play_or_rec_that_was_found_down_and_is_heard_late_still_ends_a_take() {
        use isobront_proto::Mmc;
        let _alone = crate::alone();
        for (index, (button, ends)) in
            [(Button::Play, Mmc::Stop), (Button::Rec, Mmc::PunchOut)].into_iter().enumerate()
        {
            let folder = Folder::new(&format!("found-late-{index}"));
            let mut bench = Bench::online();
            bench.engine.mikro_open(true, bench.now);
            bench.arm(0b100);
            bench.engine.command(Command::Record { tracks: 0b100 }, bench.now).unwrap();
            bench.speed = 2.756;
            bench.run(1500);
            assert!(bench.engine.state().record.is_on());
            let (mut worker, mut heard) = from_bench(&folder, bench);
            worker.transmit();
            drain(&mut heard);
            let found = Instant::now() - STALE - Duration::from_millis(50);
            worker.mikro_said(Said::Touched(Touch::Found(button), found));
            worker.transmit();
            assert!(told(&worker, &mut heard, ends), "{button:?}");
        }
    }

    /// What the recorder says can wait here until this thread hears it. The
    /// engine is told when it arrived. So the recorder's word that came back
    /// for a command is not taken for a button on the recorder.
    #[test]
    fn what_the_recorder_said_is_as_old_as_when_it_arrived() {
        use isobront_proto::Mmc;
        let _alone = crate::alone();
        let folder = Folder::new("arrived");
        let mut bench = Bench::online();
        bench.engine.mikro_open(true, bench.now);
        bench.speed = 2.756;
        bench.run(1500);
        bench.engine.mikro_touched(Touch::Press(Button::Ahead), bench.now);
        bench.run(1000);
        let (mut worker, mut heard) = from_bench(&folder, bench);
        worker.transmit();
        drain(&mut heard);
        // Its clock stopped for the wind a second ago, right after it was
        // told to wind. The bytes waited here since then.
        worker.heard(&[0xFC], Instant::now() - Duration::from_millis(990));
        worker.mikro_said(Said::Touched(Touch::Release(Button::Ahead), Instant::now()));
        worker.transmit();
        assert!(told(&worker, &mut heard, Mmc::Play), "it played before, and goes on");
    }

    /// The engine can want the same page told once more: what the display
    /// named counts no more, and the page did not change. The Mikro's thread
    /// says only for a page that it was told that it is there.
    #[test]
    fn a_page_that_counts_no_more_is_told_to_the_display_again() {
        use isobront_engine::{PrintPlan, PrintTarget};
        let _alone = crate::alone();
        let folder = Folder::new("again");
        let target = PrintTarget {
            plan: PrintPlan::Mono { track: 0 },
            destinations: 1,
            digital: false,
            rate: 44100,
            takes: [0, 0],
            epoch: 1,
            revision: 0,
        };
        let cued = Pass::Cued("Mono mix to T1".into(), target);
        let mut bench = Bench::online();
        bench.engine.mikro_open(true, bench.now);
        bench.arm(0b1);
        bench.engine.pass(&cued);
        for touch in [Touch::Press(Button::Rec), Touch::Release(Button::Rec)] {
            bench.engine.mikro_touched(touch, bench.now);
            bench.run(50);
        }
        bench.run(300);
        let page = bench.engine.state().page();
        let (mut worker, _heard) = from_bench(&folder, bench);
        let enter = |worker: &Worker| {
            let at = Button::ALL.iter().position(|button| *button == Button::Enter).unwrap();
            lock(&worker.shared.engine).mikro_lamps().buttons[at]
        };
        // The page is shown, and ENTER counts for it when it could be read.
        let shown = |worker: &mut Worker| {
            worker.transmit();
            hear_the_mikro(worker, |said| matches!(said, Said::Drawn(drawn, _) if *drawn == page));
            thread::sleep(Duration::from_millis(400));
            worker.transmit();
        };
        shown(&mut worker);
        assert_eq!(enter(&worker), 31);

        // The window with the pass said for a moment that it waits, between
        // two looks at the display.
        let question = lock(&worker.shared.engine).state().question.clone().unwrap().number;
        lock(&worker.shared.engine).pass(&Pass::Held("Stop local audio first.".into()));
        lock(&worker.shared.engine).pass(&cued);
        let state = lock(&worker.shared.engine).state().clone();
        assert_eq!((state.page(), state.question.unwrap().number), (page.clone(), question), "the same page");
        assert_eq!(enter(&worker), 0, "what it named counts no more");
        shown(&mut worker);
        assert_eq!(enter(&worker), 31, "it said once more that the page is there");
    }

    /// A Mikro that says nothing, and takes no report while it is jammed.
    struct Jammed(Arc<std::sync::atomic::AtomicBool>);

    impl crate::mikro::Wire for Jammed {
        fn read(&mut self, _report: &mut [u8], limit: Duration) -> std::io::Result<usize> {
            thread::sleep(limit);
            Ok(0)
        }
        fn write(&mut self, _report: &[u8]) -> std::io::Result<()> {
            while self.0.load(std::sync::atomic::Ordering::Relaxed) {
                thread::sleep(Duration::from_millis(1));
            }
            Ok(())
        }
        fn light(&mut self, _on: bool) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// Its thread waits in a report that the Mikro does not take. It cannot
    /// hear that the wind button is let go, so the worker ends the wind.
    #[test]
    fn a_mikro_that_takes_no_report_stops_winding() {
        use isobront_engine::{Button, Touch};
        use isobront_proto::Mmc;
        use std::sync::atomic::{AtomicBool, Ordering};
        let _alone = crate::alone();
        let folder = Folder::new("jammed");
        let jammed = Arc::new(AtomicBool::new(false));
        let (mut worker, mut heard) = with_mikro(&folder, Jammed(jammed.clone()));
        hear_the_mikro(&mut worker, |said| matches!(said, Said::Opened));
        // Its lamps and its first page are written while it takes them.
        for _ in 0..20 {
            worker.transmit();
            thread::sleep(Duration::from_millis(10));
        }
        assert!(!worker.mikro.is_stuck());
        drain(&mut heard);

        jammed.store(true, Ordering::Relaxed);
        worker.mikro_said(Said::Touched(Touch::Press(Button::Ahead), Instant::now()));
        worker.transmit();
        assert!(told(&worker, &mut heard, Mmc::Forward));
        worker.transmit();
        assert!(!told(&worker, &mut heard, Mmc::Stop), "it winds while its thread looks");
        // The lamp of the button is to light now, and that report is not taken.
        let began = Instant::now();
        while !worker.mikro.is_stuck() {
            assert!(began.elapsed() < Duration::from_secs(5), "its thread still looks");
            thread::sleep(Duration::from_millis(1));
        }
        worker.transmit();
        assert!(told(&worker, &mut heard, Mmc::Stop));
        jammed.store(false, Ordering::Relaxed);
    }

    /// Tells the worker what the Mikro's thread says, as its loop does, up to
    /// the first thing that is `wanted`.
    fn hear_the_mikro(worker: &mut Worker, wanted: impl Fn(&Said) -> bool) {
        loop {
            match worker.inbox.recv_timeout(Duration::from_secs(5)) {
                Ok(Event::Mikro(generation, said)) if generation == worker.mikro.generation() => {
                    let found = wanted(&said);
                    worker.mikro_said(said);
                    if found {
                        return;
                    }
                }
                Ok(_) => {}
                Err(_) => panic!("its thread did not say that"),
            }
        }
    }

    /// A step of the knob can wait until the worker hears of it. How quickly
    /// the knob was turned is told from when its thread read each step.
    #[test]
    fn a_touch_is_as_old_as_the_mikros_thread_says() {
        use isobront_engine::Touch;
        use isobront_proto::{Param, Strip};
        let _alone = crate::alone();
        let folder = Folder::new("stamps");
        let (path, _heard) = folder.pipe("recorder");
        let mut bench = Bench::online();
        bench.engine.mikro_open(true, bench.now);
        // One step, so that the knob has the level and asks nothing for a while.
        bench.engine.mikro_touched(Touch::Turn(1), bench.now);
        bench.run(50);
        let level = |engine: &Engine| engine.state().strip(Strip::Track(0))[Param::Level].get();
        assert_eq!(level(&bench.engine), Some(101));
        // The worker hears of two more steps in the same moment. They were
        // made 60 ms apart, the first one 50 ms after the step before.
        let Bench { engine, now, .. } = bench;
        let mut worker = worker(engine, now + Duration::from_millis(80), Some(recorder(&path)));
        let first = worker.shared.started + now;
        worker.mikro_said(Said::Touched(Touch::Turn(1), first));
        worker.mikro_said(Said::Touched(Touch::Turn(1), first + Duration::from_millis(60)));
        assert_eq!(level(&lock(&worker.shared.engine)), Some(103), "two slow steps count once each");
    }

    #[test]
    fn what_the_mikros_thread_says_reaches_the_engine() {
        use isobront_engine::{Button, Touch};
        let _alone = crate::alone();
        let folder = Folder::new("said");
        let (path, _heard) = folder.pipe("recorder");
        // Its display asks about track 3, and has done so for long enough.
        let mut bench = Bench::online();
        bench.engine.mikro_open(true, bench.now);
        bench.arm(0b100);
        for touch in [Touch::Press(Button::Rec), Touch::Release(Button::Rec)] {
            bench.engine.mikro_touched(touch, bench.now);
            bench.run(50);
        }
        bench.run(300);
        let page = bench.engine.state().page();
        assert!(bench.engine.mikro_drawn(&page, bench.now, bench.now));
        bench.run(400);
        let Bench { engine, now, .. } = bench;
        let mut worker = worker(engine, now, Some(recorder(&path)));
        worker.next_scan = Duration::MAX;
        worker.mikro.use_it(crate::MikroAt::Model(Box::new(|| Some(Box::new(Quiet) as _))));
        assert_eq!(worker.mikro.look_after(true, &worker.shared.events), None);
        hear_the_mikro(&mut worker, |said| matches!(said, Said::Opened));
        assert!(worker.mikro.is_open());
        let enter = |worker: &Worker| {
            let at = Button::ALL.iter().position(|button| *button == Button::Enter).unwrap();
            lock(&worker.shared.engine).mikro_lamps().buttons[at]
        };
        assert_eq!(enter(&worker), 31, "ENTER counts for what the display named");

        // The display begins to change. What it named is not there for certain.
        worker.mikro_said(Said::Drawing);
        assert_eq!(enter(&worker), 0);

        // A page is shown with the question that it asks. The same words for
        // the next question are another page, which is said again.
        let question = |worker: &Worker| lock(&worker.shared.engine).state().question.clone().unwrap().number;
        let first = question(&worker);
        worker.transmit();
        hear_the_mikro(&mut worker, |said| matches!(said, Said::Drawn(drawn, _) if *drawn == page));
        assert_eq!(enter(&worker), 0, "it stands there only since now");

        // It says that it shows a page which is not the one to show by then.
        // That page is not taken. So it is told the right one once more,
        // also when that is the page that it was told last.
        let other = isobront_engine::Page::Text { lines: vec!["Other".into()], foot: None };
        worker.mikro_said(Said::Drawn(other, Instant::now()));
        worker.transmit();
        hear_the_mikro(&mut worker, |said| matches!(said, Said::Drawn(drawn, _) if *drawn == page));

        worker.shared.control(Control::Close { question: first }).unwrap();
        worker.shared.control(Control::Ask).unwrap();
        assert_ne!(question(&worker), first);
        assert_eq!(lock(&worker.shared.engine).state().page(), page, "the same words");
        worker.transmit();
        hear_the_mikro(&mut worker, |said| matches!(said, Said::Drawn(drawn, _) if *drawn == page));

        // Reports were lost: SHIFT does not count as held any more.
        worker.mikro_said(Said::Touched(Touch::Press(Button::Shift), Instant::now()));
        assert!(lock(&worker.shared.engine).state().mikro.shift);
        worker.mikro_said(Said::LetGo);
        assert!(!lock(&worker.shared.engine).state().mikro.shift);

        // One that could not be opened is closed, and the reason is told.
        worker.mikro_said(Said::Failed("no such device".into()));
        assert!(!worker.mikro.is_open());
        let trouble = worker.mikro.look_after(true, &worker.shared.events);
        assert_eq!(trouble.as_deref(), Some("The Maschine Mikro cannot be used: no such device."));
    }

    /// A synthesizer that had its release, and was seen plugged in since
    /// then, does not get it once more when it is plugged in again.
    #[test]
    fn a_release_that_came_is_not_sent_again() {
        let _alone = crate::alone();
        let folder = Folder::new("came");
        let (port, mut synth) = folder.pipe("synth");
        let mut worker = worker(Engine::new(0x10), Duration::ZERO, None);
        worker.chosen.synths[2] = Some(port.clone());
        let look = |worker: &mut Worker| {
            worker.next_scan = Duration::ZERO;
            worker.look_after_port();
        };
        look(&mut worker);
        for message in [vec![0x92, 60, 100], vec![0x82, 60, 0]] {
            let [synth_only, from_keyboard, ends_nothing] = [false; 3];
            let played = Played { channel: 2, message, synth_only, from_keyboard, ends_nothing };
            worker.synths.play(&port, &played);
        }
        let heard = |synth: &mut File| {
            let mut bytes = [0; 32];
            let count = synth.read(&mut bytes).unwrap_or(0);
            bytes[..count].to_vec()
        };
        assert_eq!(heard(&mut synth), [0x92, 60, 100, 0x82, 60, 0]);
        look(&mut worker);
        fs::remove_file(&port).unwrap();
        let (_, mut synth) = folder.pipe("synth");
        look(&mut worker);
        look(&mut worker);
        assert_eq!(heard(&mut synth), [0; 0]);
    }

    /// The link can hear where the Mikro is before it had the time to keep
    /// that it was switched off. It is not opened for a moment then.
    #[test]
    fn a_mikro_that_was_just_switched_off_is_not_opened() {
        let mut worker = worker(Engine::new(0x10), Duration::ZERO, None);
        let looks = Arc::<Mutex<u32>>::default();
        let count = looks.clone();
        worker.mikro.use_it(crate::MikroAt::Model(Box::new(move || {
            *lock(&count) += 1;
            None
        })));
        lock(&worker.shared.engine).mikro_chosen(false, isobront_engine::MikroMode::Select);
        worker.look_after_synths();
        assert_eq!(*lock(&looks), 0);
        lock(&worker.shared.engine).mikro_chosen(true, isobront_engine::MikroMode::Select);
        worker.look_after_synths();
        assert_eq!(*lock(&looks), 1);
    }

    /// At the first start after a login the folder is not there yet. Another
    /// program that starts at the same time never sees it open to others: it
    /// would refuse it.
    #[test]
    fn a_new_folder_is_never_open_to_others() {
        let _alone = crate::alone();
        let folder = Folder::new("new");
        let mut open = 0;
        for round in 0..300 {
            let dir = folder.0.join(round.to_string());
            let looks = std::sync::Barrier::new(2);
            thread::scope(|scope| {
                scope.spawn(|| {
                    looks.wait();
                    claim(&dir, "lock").unwrap();
                });
                looks.wait();
                let began = Instant::now();
                let seen = loop {
                    if let Ok(seen) = fs::metadata(&dir) {
                        break seen;
                    }
                    assert!(began.elapsed() < Duration::from_secs(5), "there is no folder");
                };
                open += u32::from(seen.mode() & 0o777 != 0o700);
            });
        }
        assert_eq!(open, 0, "of 300 times");
    }

    /// Asking the mixer for a recorder would close it as a mixer.
    #[test]
    fn the_mixer_is_not_asked_for_a_recorder() {
        let asked = |target: Target, chosen: &Settings, names: &[&str]| {
            let found = names.iter().map(|name| PortInfo::unplugged(name)).collect();
            let found = candidates(&target, chosen, found)?;
            Ok::<_, &str>(found.into_iter().map(|p| p.name).collect::<Vec<_>>())
        };
        let mut chosen = Settings::default();
        let both = ["MIDI Mix", "UM-ONE"];
        assert_eq!(asked(Target::Auto, &chosen, &both).unwrap(), both);
        chosen.surface = Some("MIDI Mix".into());
        assert_eq!(asked(Target::Auto, &chosen, &both).unwrap(), ["UM-ONE"]);
        let only =
            "The only MIDI interface that is plugged in is chosen as the mixer. Plug in the recorder's.";
        assert_eq!(asked(Target::Auto, &chosen, &both[..1]), Err(only));
        assert_eq!(asked(Target::Auto, &chosen, &[]), Err("No MIDI interface is plugged in."));
        let named = |name: &str| Target::Named(name.into());
        assert_eq!(asked(named("midi"), &chosen, &both).unwrap(), ["MIDI Mix"], "it was named");
        let missing = "The chosen MIDI interface is not plugged in.";
        assert_eq!(asked(named("other"), &chosen, &both), Err(missing));
    }

    // ---- the pads play ----

    /// An output for the pads. It writes down what it was told, and says
    /// what the test lets it say.
    #[derive(Default)]
    struct Output {
        songs: Mutex<Vec<bool>>,
        played: Mutex<Vec<(u8, u8, u8)>>,
        local: Mutex<isobront_engine::Local>,
        /// It went away: it does not take the song.
        gone: std::sync::atomic::AtomicBool,
    }

    impl Output {
        fn open() -> Arc<Self> {
            let output = Self::default();
            lock(&output.local).open = true;
            Arc::new(output)
        }

        fn says(&self, local: isobront_engine::Local) {
            *lock(&self.local) = local;
        }

        /// What it was told since the last time.
        fn songs(&self) -> Vec<bool> {
            std::mem::take(&mut lock(&self.songs))
        }

        fn played(&self) -> Vec<(u8, u8, u8)> {
            std::mem::take(&mut lock(&self.played))
        }
    }

    impl Sounds for Output {
        fn play(&self, lane: u8, key: u8, velocity: u8) -> bool {
            lock(&self.played).push((lane, key, velocity));
            true
        }
        fn song(&self, play: bool) -> bool {
            lock(&self.songs).push(play);
            !self.gone.load(std::sync::atomic::Ordering::Relaxed)
        }
        fn at(&self, _time: Instant) -> isobront_engine::Local {
            lock(&self.local).clone()
        }
    }

    /// A worker with a recorder, this output for the pads and this Mikro.
    fn with_output(
        folder: &Folder,
        wire: impl crate::mikro::Wire + 'static,
        output: &Arc<Output>,
    ) -> (Worker, File) {
        let (path, heard) = folder.pipe("recorder");
        let mut worker = online(&path);
        worker.next_scan = Duration::MAX;
        worker.use_sounds(output.clone());
        let mut wire = Some(Box::new(wire) as Box<dyn crate::mikro::Wire>);
        worker.mikro.use_it(crate::MikroAt::Model(Box::new(move || wire.take())));
        assert_eq!(worker.mikro.look_after(true, &worker.shared.events), None);
        (worker, heard)
    }

    /// The button goes down and comes up.
    fn press(worker: &mut Worker, button: isobront_engine::Button) {
        use isobront_engine::Touch::{Press, Release};
        worker.mikro_said(Said::Touched(Press(button), Instant::now()));
        worker.mikro_said(Said::Touched(Release(button), Instant::now()));
    }

    /// PLAY in PAD MODE is a wish of the engine. This thread gives it to the
    /// output, once. An output that went away since the press takes nothing,
    /// and the display says so.
    #[test]
    fn a_wish_for_the_song_goes_to_the_output_once() {
        use isobront_engine::Button;
        let _alone = crate::alone();
        let folder = Folder::new("wish");
        let output = Output::open();
        let (mut worker, _heard) = with_output(&folder, Quiet, &output);
        worker.mikro_said(Said::Opened);
        press(&mut worker, Button::PadMode);
        // The engine hears at this look that an output is open.
        worker.transmit();
        press(&mut worker, Button::Play);
        assert_eq!(output.songs(), [false; 0], "this thread did not look yet");
        worker.transmit();
        assert_eq!(output.songs(), [true]);
        worker.transmit();
        assert_eq!(output.songs(), [false; 0], "it is told once");
        assert_eq!(lock(&worker.shared.engine).state().mikro.message, None);

        output.gone.store(true, std::sync::atomic::Ordering::Relaxed);
        press(&mut worker, Button::Play);
        worker.transmit();
        assert_eq!(output.songs(), [true]);
        let message = lock(&worker.shared.engine).state().mikro.message.clone();
        assert_eq!(message.as_deref(), Some("No output is open for the pads."));
    }

    /// The offline window had the Mikro, and has just connected. It works
    /// again as soon as it is dark, and not only at the next look for ports.
    #[test]
    fn a_mikro_that_comes_from_the_offline_window_is_opened_when_it_is_dark() {
        let _alone = crate::alone();
        let folder = Folder::new("comes");
        let at = || {
            let wire = || Some(Box::new(Quiet) as Box<dyn crate::mikro::Wire>);
            crate::MikroAt::OneUser(folder.0.join("runtime"), Box::new(wire))
        };
        let (events, inbox) = mpsc::channel();
        let mut offline = Runner::default();
        offline.use_it(at());
        assert_eq!(offline.look_after(true, &events), None);
        let said = inbox.recv_timeout(Duration::from_secs(5));
        assert!(matches!(said, Ok(Event::Mikro(1, Said::Opened))));

        let bench = Bench::online();
        let mut worker = worker(bench.engine, bench.now, None);
        worker.next_scan = Duration::MAX;
        worker.mikro.use_it(at());
        worker.look_after_synths();
        worker.mikro.comes_after(offline.leave().unwrap());
        let began = Instant::now();
        while worker.mikro.generation() == 0 {
            assert!(began.elapsed() < Duration::from_secs(5), "it is not opened");
            worker.look_after_port();
            thread::sleep(Duration::from_millis(1));
        }
        hear_the_mikro(&mut worker, |said| matches!(said, Said::Opened));
        assert!(worker.mikro.is_open());
    }

    /// While the recorder records, nothing plays on this computer. The window
    /// can be hidden then, so the output is told from here: also when the
    /// Mikro was unplugged since PLAY was pressed.
    #[test]
    fn a_recording_ends_the_song_that_plays_here() {
        use isobront_engine::Local;
        let _alone = crate::alone();
        let folder = Folder::new("ends");
        let (path, _heard) = folder.pipe("recorder");
        let mut bench = Bench::online();
        bench.arm(0b100);
        let mut worker = worker(bench.engine, bench.now, Some(recorder(&path)));
        worker.next_scan = Duration::MAX;
        let output = Output::open();
        worker.use_sounds(output.clone());
        let round = Local { open: true, heard: Some(24), span: Some((0, 384)), ..Local::default() };
        output.says(round.clone());
        worker.transmit();
        assert_eq!(output.songs(), [false; 0], "nothing is recorded yet");
        worker.shared.command(Command::Record { tracks: 0b100 }).unwrap();
        worker.transmit();
        assert_eq!(output.songs(), [false]);
        worker.transmit();
        assert_eq!(output.songs(), [false], "it is told until the song ended");
        output.says(Local { heard: None, span: None, ..round.clone() });
        worker.transmit();
        assert_eq!(output.songs(), [false; 0], "it ended");
        let stop = Command::Transport { action: isobront_proto::Mmc::PunchOut, confirmed: false };
        worker.shared.command(stop).unwrap();
        assert!(!lock(&worker.shared.engine).state().record.is_on());
        output.says(round);
        worker.transmit();
        assert_eq!(output.songs(), [false; 0], "nothing is recorded any more");
    }

    /// PLAY was pressed in PAD MODE, and the recorder began to record before
    /// this thread looked. The song does not begin, and that is no fault of
    /// the output. A wish that the song ends is still told.
    #[test]
    fn a_wish_for_the_song_is_over_when_the_recorder_records() {
        use isobront_engine::{Button, Local};
        let _alone = crate::alone();
        for (index, (plays, gone)) in [(false, false), (false, true), (true, false)].into_iter().enumerate() {
            let folder = Folder::new(&format!("over-{index}"));
            let mut bench = Bench::online();
            bench.arm(0b100);
            bench.engine.mikro_open(true, bench.now);
            bench.engine.mikro_touched(Touch::Press(Button::PadMode), bench.now);
            let span = plays.then_some((0, 384));
            bench.engine.mikro_sound(Local { open: true, span, ..Local::default() });
            bench.engine.mikro_touched(Touch::Press(Button::Play), bench.now);
            bench.engine.command(Command::Record { tracks: 0b100 }, bench.now).unwrap();
            bench.run(20);
            let (mut worker, _heard) = from_bench(&folder, bench);
            let output = Output::open();
            output.gone.store(gone, std::sync::atomic::Ordering::Relaxed);
            worker.use_sounds(output.clone());
            let now = worker.shared.now();
            let mut engine = lock(&worker.shared.engine);
            assert!(engine.state().record.is_on() && engine.state().mikro.open);
            worker.mikro.poll(&mut engine, now);
            assert_eq!(output.songs(), vec![false; usize::from(plays)], "{index}");
            assert_eq!(engine.state().mikro.message, None, "{index}");
            assert_eq!(engine.take_song_wish(), None, "{index}: it waits no more");
        }
    }

    /// What the output says is in the state at each look. And what the
    /// Mikro's thread says of its pads reaches the engine with all of it.
    #[test]
    fn what_the_output_says_reaches_the_state() {
        use isobront_engine::{Button, Drummed, Local, Strike};
        let _alone = crate::alone();
        let folder = Folder::new("says");
        let output = Output::open();
        let (mut worker, _heard) = with_output(&folder, Quiet, &output);
        worker.mikro_said(Said::Opened);
        let round = Local { open: true, heard: Some(123), span: Some((0, 384)), ..Local::default() };
        output.says(round.clone());
        worker.transmit();
        let local = lock(&worker.shared.engine).state().mikro.local.clone();
        assert_eq!(local, Local { heard: Some(120), ..round.clone() }, "the beat that is heard");
        output.says(Local { why: Some("The sound card is busy.".into()), ..Local::default() });
        worker.transmit();
        let local = lock(&worker.shared.engine).state().mikro.local.clone();
        assert_eq!((local.open, local.why.as_deref()), (false, Some("The sound card is busy.")));

        // With REC on in PAD MODE, a strike that sounded goes into the song
        // where it was heard.
        output.says(round);
        press(&mut worker, Button::PadMode);
        press(&mut worker, Button::Rec);
        worker.transmit();
        let strike = |pad| Drummed::Struck(Strike { pad, lane: pad, key: 60, velocity: 84 });
        worker.mikro_said(Said::Drummed { drummed: strike(1), sounded: true, heard: Some(24) });
        worker.mikro_said(Said::Drummed { drummed: strike(2), sounded: false, heard: Some(48) });
        worker.mikro_said(Said::Drummed { drummed: strike(3), sounded: true, heard: None });
        let engine = lock(&worker.shared.engine);
        let song = &engine.state().session.song;
        let starts = |lane| song.notes(lane, 0, song.end()).iter().map(|note| note.start).collect::<Vec<_>>();
        assert_eq!((starts(1), starts(2), starts(3)), (vec![24], vec![], vec![]));
        assert_eq!(engine.state().mikro.sound, 3, "pads 9 to 16 play what was struck last");
    }

    /// A Mikro that sends what the test gives it.
    struct Fed(Receiver<Vec<u8>>);

    impl crate::mikro::Wire for Fed {
        fn read(&mut self, report: &mut [u8], limit: Duration) -> std::io::Result<usize> {
            match self.0.recv_timeout(limit) {
                Ok(sent) => {
                    report[..sent.len()].copy_from_slice(&sent);
                    Ok(sent.len())
                }
                Err(RecvTimeoutError::Timeout) => Ok(0),
                Err(RecvTimeoutError::Disconnected) => {
                    thread::sleep(limit);
                    Ok(0)
                }
            }
        }
        fn write(&mut self, _report: &[u8]) -> std::io::Result<()> {
            Ok(())
        }
        fn light(&mut self, _on: bool) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// Reports of all pads with pad 9 pressed so. The Mikro's own number of
    /// that pad is 4.
    fn pad_nine(sender: &Sender<Vec<u8>>, pressure: u16, many: usize) {
        let mut report = vec![0x20];
        for index in (0..16u16).chain(0..16) {
            report.extend((index << 12 | if index == 4 { pressure } else { 20 }).to_le_bytes());
        }
        for _ in 0..many {
            sender.send(report.clone()).unwrap();
        }
    }

    /// The Mikro's thread plays its pads while the engine is in PAD MODE,
    /// with the sound that the engine has.
    #[test]
    fn the_mikros_thread_plays_its_pads_in_pad_mode() {
        use isobront_engine::{Button, Drummed, Strike, Touch};
        let _alone = crate::alone();
        let folder = Folder::new("plays");
        let output = Output::open();
        let (sender, reports) = mpsc::channel();
        let (mut worker, _heard) = with_output(&folder, Fed(reports), &output);
        hear_the_mikro(&mut worker, |said| matches!(said, Said::Opened));
        // The engine's sound is the Reese, from a strike that was told before.
        let reese = Drummed::Struck(Strike { pad: 5, lane: 5, key: 41, velocity: 84 });
        worker.mikro_said(Said::Drummed { drummed: reese, sounded: false, heard: None });
        worker.transmit();
        // Outside PAD MODE a pad is the recorder's.
        pad_nine(&sender, 1600, 4);
        hear_the_mikro(&mut worker, |said| matches!(said, Said::Touched(Touch::Hit { .. }, _)));
        pad_nine(&sender, 20, 13);
        hear_the_mikro(&mut worker, |said| matches!(said, Said::Touched(Touch::Lift(_), _)));
        assert_eq!(output.played(), []);

        press(&mut worker, Button::PadMode);
        worker.transmit();
        thread::sleep(Duration::from_millis(50));
        pad_nine(&sender, 1600, 4);
        hear_the_mikro(&mut worker, |said| matches!(said, Said::Drummed { .. }));
        assert_eq!(output.played(), [(5, 41, 84)]);
        // PAD MODE is left with the pad down.
        press(&mut worker, Button::Select);
        worker.transmit();
        hear_the_mikro(&mut worker, |said| matches!(said, Said::Drummed { .. }));
        assert_eq!(output.played(), [(5, 41, 0)]);
    }
}
