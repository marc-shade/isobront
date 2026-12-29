//! The whole window, drawn from a recorder state.

use crate::{
    adjust::keys_are_free,
    arrange::Arrange,
    audio::Audio,
    detail,
    effects::Effects,
    gamepad::{Gamepad, Pad},
    mixer::{self, Mixer},
    routing::Routing,
    session::Session,
    takes, theme,
    tracker::Tracker,
    transport::Transport,
    widgets::{self, Lit},
};
use egui::{CentralPanel, Event, Frame, Key, Margin, Modifiers, Panel, RichText, Ui, vec2};
use isobront_engine::{Command, Control, Engine, Link, Motion, Playback, Refusal, SongCommand, State};
use isobront_link::{
    Desk, JoyFile, Kept, MikroAt, MikroHost, MixFiles, OutputKeeper, RouteFiles, SendError, SongFiles, Sounds,
};
use isobront_proto::{Action, Input, Mmc, Param};
use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Instant,
};

/// How long an error stays in front of the recorder's own messages.
const ERROR_TIME: f64 = 5.0;
/// Windows lower than this start without the settings of the selected strip.
const ROOM: f32 = 700.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Page {
    #[default]
    Mixer,
    Routing,
    Takes,
    Effects,
    Audio,
    Arrange,
    Session,
    Tracker,
}

const PAGES: [(Page, &str, Key); 8] = [
    (Page::Mixer, "MIXER", Key::Num1),
    (Page::Routing, "ROUTING", Key::Num2),
    (Page::Takes, "V-TRACKS", Key::Num3),
    (Page::Effects, "EFFECTS", Key::Num4),
    (Page::Audio, "AUDIO", Key::Num5),
    (Page::Arrange, "ARRANGE", Key::Num6),
    (Page::Session, "SESSION", Key::Num7),
    (Page::Tracker, "TRACKER", Key::Num8),
];

/// A private sequencer for editing on a machine with no recorder attached.
/// A Maschine Mikro works with it too.
pub struct Offline {
    engine: Arc<Mutex<Engine>>,
    since: Instant,
    ctx: egui::Context,
    mikro: Option<MikroHost>,
}

impl Offline {
    /// `ctx` is of the window that shows it.
    pub fn new(ctx: &egui::Context) -> Self {
        let mut engine = Engine::new(0x10);
        engine.lost("Offline. Choose a song and output in Tracker (8).");
        Self { engine: Arc::new(Mutex::new(engine)), since: Instant::now(), ctx: ctx.clone(), mikro: None }
    }

    /// Each change that comes from the Mikro draws the window again. Its pads
    /// and its PLAY reach `sounds`. Whether it is used and what its pads do
    /// is kept at `kept`.
    pub fn use_mikro(&mut self, at: MikroAt, sounds: Option<Arc<dyn Sounds>>, kept: Option<Kept>) {
        let ctx = self.ctx.clone();
        let changed = Box::new(move || ctx.request_repaint());
        self.mikro = Some(MikroHost::start(self.engine.clone(), at, sounds, self.since, kept, changed));
    }

    /// The Mikro's thread waits for the engine while somebody has it.
    pub fn engine(&self) -> MutexGuard<'_, Engine> {
        self.engine.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// This link gets the song, and goes on with the Mikro as it is used here.
    pub fn give(&self, link: &isobront_link::Link) -> Result<(), SendError> {
        link.import_editor(&mut self.engine(), self.mikro.as_ref())
    }

    /// This link takes its place, and gets the Mikro as soon as that is dark.
    /// Nothing here waits for that, as dropping the desk does.
    pub fn leave(self, link: &isobront_link::Link) {
        if let Some(mikro) = self.mikro {
            mikro.leave(link);
        }
    }
}

impl Desk for Offline {
    fn state(&self) -> Arc<State> {
        let mut engine = self.engine();
        engine.poll(self.since.elapsed());
        engine.played();
        if let Some(due) = engine.next_due() {
            self.ctx.request_repaint_after(due.saturating_sub(self.since.elapsed()));
        }
        Arc::new(engine.state().clone())
    }

    fn send(&self, command: Command) -> Result<u64, SendError> {
        if !matches!(command, Command::Song(_)) {
            return Err(SendError::Refused(isobront_engine::Refusal::NotConnected));
        }
        let number = self.engine().command(command, self.since.elapsed())?;
        self.ctx.request_repaint();
        Ok(number)
    }

    /// A strip can be chosen without a recorder, and the Mikro be switched on
    /// and off. All else here needs a recorder.
    fn control(&self, control: Control) -> Result<(), SendError> {
        if !matches!(control, Control::Select { .. } | Control::Mikro { .. }) {
            return Err(SendError::Refused(isobront_engine::Refusal::NotConnected));
        }
        self.engine().control(control, self.since.elapsed())?;
        self.ctx.request_repaint();
        Ok(())
    }
}

pub struct Console {
    /// Only an explicitly offline window can repurpose the recorder buttons.
    offline: bool,
    page: Page,
    routing: Routing,
    effects: Effects,
    audio: Audio,
    arrange: Arrange,
    session: Session,
    tracker: Tracker,
    gamepad: Gamepad,
    transport: Transport,
    mixer: Mixer,
    /// The number of the choice of a strip that the mixer shows: see
    /// [`State::chosen`]. With another number a strip was chosen since, here
    /// or elsewhere, and the last choice is the state's.
    chosen: Option<u64>,
    error: Option<(String, f64)>,
    /// Whether the settings of the selected strip are shown. Until someone
    /// decides, they are when there is room.
    detail: Option<bool>,
    /// Which set of values was shown last: see [`State::epoch`].
    epoch: u64,
}

impl Default for Console {
    /// With the user's own gamepad and files.
    fn default() -> Self {
        Self::new(Gamepad::default())
    }
}

/// The recorder moves or records, or the song of ARRANGE runs.
fn runs(state: &State) -> bool {
    let recorder = matches!(state.motion, Motion::Playing | Motion::Shuttling);
    recorder || state.session.playback != Playback::Stopped || state.record.is_on()
}

impl Console {
    /// The map of the gamepad is all that is read before the window is drawn.
    /// So with one from elsewhere nothing of the user's is touched.
    pub fn new(gamepad: Gamepad) -> Self {
        Self {
            offline: false,
            page: Page::default(),
            routing: Routing::default(),
            effects: Effects::default(),
            audio: Audio::default(),
            arrange: Arrange::default(),
            session: Session::default(),
            tracker: Tracker::default(),
            gamepad,
            transport: Transport::default(),
            mixer: Mixer::default(),
            chosen: None,
            error: None,
            detail: None,
            epoch: 0,
        }
    }

    pub fn offline_tracker() -> Self {
        let mut console = Self { offline: true, page: Page::Tracker, ..Self::default() };
        console.tracker.init(true);
        console
    }

    /// What the pads of the Maschine Mikro and its PLAY reach.
    pub fn sounds(&self) -> Arc<dyn Sounds> {
        self.tracker.sounds()
    }

    pub fn show_tracker(&mut self) {
        self.page = Page::Tracker;
    }

    pub fn request_connection(&mut self) -> bool {
        if self.offline && std::mem::take(&mut self.tracker.connect) && !self.tracker.audio_active() {
            self.tracker.connecting = true;
            return true;
        }
        false
    }

    pub fn connection_result(&mut self, result: Result<(), String>) {
        self.offline = result.is_err();
        self.tracker.connection_result(result);
    }

    /// Another desk counts its questions and its choices of a strip anew.
    /// What the window remembers by their numbers is about the desk before.
    pub fn desk_replaced(&mut self) {
        self.chosen = None;
        self.transport.forget_question();
    }

    /// In the window with the recorder the Tracker has the bar at the top on
    /// its page. Play in it is the Tracker's alone. The recorder keeps the
    /// bar while it is known to run and a Stop can reach it, while it asks
    /// before recording, and while a pass to it is cued. The offline window
    /// is not meant: there the Tracker has the bar on every page.
    fn tracker_has_bar(&self, state: &State) -> bool {
        let runs = runs(state) && state.takes_stop();
        let needed = runs || state.question.is_some() || self.tracker.cued();
        !self.offline && self.page == Page::Tracker && !needed
    }

    /// A fader held while the recorder went away or opened another song must
    /// not carry its old value over.
    fn let_go(&mut self, ui: &Ui, state: &State) {
        // The notes of a song are no values of the recorder. They stay in
        // the hand, and what is owed is done on the next page.
        if matches!(self.page, Page::Arrange | Page::Tracker) {
            return;
        }
        if state.link != Link::Online || state.epoch != self.epoch {
            ui.ctx().stop_dragging();
            self.epoch = state.epoch;
        }
    }

    /// With routing files in another place than the user's data folder.
    pub fn with_files(files: RouteFiles) -> Self {
        Self::default().with_routes(files)
    }

    /// The same for one that is there already.
    #[must_use]
    pub fn with_routes(mut self, files: RouteFiles) -> Self {
        self.routing = Routing::new(Ok(files));
        self
    }

    /// With songs in another place too.
    #[must_use]
    pub fn with_songs(mut self, songs: SongFiles) -> Self {
        self.tracker.songs_at(Ok(SongFiles::at(songs.folder().into())));
        self.arrange = Arrange::new(Ok(songs));
        self
    }

    /// And mixes.
    #[must_use]
    pub fn with_mixes(mut self, mixes: MixFiles) -> Self {
        self.session = Session::new(Ok(mixes));
        self
    }

    /// And a gamepad at a path of its own, with its map in this file.
    #[must_use]
    pub fn with_gamepad(mut self, pad: Pad, map: JoyFile) -> Self {
        self.gamepad = Gamepad::new(pad, Ok(map));
        self
    }

    /// The Tracker uses the sound output that the user chose the last time, and
    /// each new choice of it is kept there too.
    pub fn keep_output(&mut self, ctx: &egui::Context, kept: Kept) {
        let ctx = ctx.clone();
        // The window says it when that fails.
        self.tracker.keep_output(OutputKeeper::start(kept, move || ctx.request_repaint()));
    }

    /// Lets the gamepad wake the window, which is drawn only when something happens.
    pub fn wake(&mut self, ctx: &egui::Context) {
        self.gamepad.wake(ctx);
    }

    /// One step of the selected strip's fader or pan, as on the Atari. Steps
    /// that come together add up.
    fn trim(&self, state: &State, param: Param, by: i16, commands: &mut Vec<Command>) {
        let strip = self.mixer.selected();
        let sent = commands.iter().rev().find_map(|command| match command {
            Command::Set { strip: s, param: p, value } if (*s, *p) == (strip, param) => Some(*value),
            _ => None,
        });
        let Some(now) = sent.or_else(|| state.strip(strip)[param].get()) else { return };
        let range = param.range();
        let value = (i16::from(now) + by).clamp((*range.start()).into(), (*range.end()).into()) as u8;
        if value != now {
            commands.push(Command::Set { strip, param, value });
        }
    }

    /// What the gamepad's inputs do. Where a transport key does the same, the
    /// key is pressed for it, so that both ask and are refused alike. No other
    /// key is pressed: a knob that has the keyboard is not the gamepad's.
    /// `tracker`: the bar at the top is the Tracker's in this window with the recorder.
    fn pad(&mut self, ui: &Ui, state: &State, tracker: bool, commands: &mut Vec<Command>) {
        self.gamepad.poll(ui.input(|i| i.focused));
        while let Some(input) = self.gamepad.take() {
            // As with a key, nothing while a field or a question has the keyboard.
            if !keys_are_free(ui.ctx()) || state.question.is_some() {
                continue;
            }
            // On the page where the map is made, a press only chooses its input.
            if self.page == Page::Session {
                self.gamepad.selected = input;
                continue;
            }
            let key = match (self.gamepad.map.get(input), input) {
                (Action::Off, _) | (Action::PageDirection, Input::Fire) => None,
                // Left and right choose where the page has a row to choose
                // from, and on the mixer up and down move the fader of the
                // strip, which is chosen first as on the Atari.
                (Action::PageDirection, Input::Left | Input::Right) => {
                    let by = if input == Input::Left { -1 } else { 1 };
                    match self.page {
                        Page::Mixer => self.mixer.step(by),
                        Page::Effects => self.effects.step(by),
                        Page::Audio => self.audio.step(by),
                        Page::Routing | Page::Takes | Page::Arrange | Page::Session | Page::Tracker => {}
                    }
                    None
                }
                (Action::PageDirection, Input::Up | Input::Down) => {
                    if self.page == Page::Mixer {
                        self.trim(state, Param::Level, if input == Input::Up { 1 } else { -1 }, commands);
                    }
                    None
                }
                (Action::LevelUp, _) => {
                    self.trim(state, Param::Level, 1, commands);
                    None
                }
                (Action::LevelDown, _) => {
                    self.trim(state, Param::Level, -1, commands);
                    None
                }
                (Action::PanLeft, _) => {
                    self.trim(state, Param::Pan, -1, commands);
                    None
                }
                (Action::PanRight, _) => {
                    self.trim(state, Param::Pan, 1, commands);
                    None
                }
                (Action::PrevStrip, _) => {
                    self.mixer.step(-1);
                    None
                }
                (Action::NextStrip, _) => {
                    self.mixer.step(1);
                    None
                }
                // As on the Atari, Stop while the song goes, and here also
                // while the recorder does. In the bar of the Tracker it is
                // the song that plays here.
                (Action::TogglePlay, _) => {
                    let goes = if tracker { self.tracker.previews() } else { runs(state) };
                    Some(if goes { Key::S } else { Key::P })
                }
                (Action::Play, _) => Some(Key::P),
                (Action::Stop, _) => Some(Key::S),
                (Action::Rewind, _) => Some(Key::W),
                (Action::Forward, _) => Some(Key::F),
                (Action::Zero, _) => Some(Key::Z),
                (Action::Record, _) => Some(Key::R),
                (Action::PunchOut, _) => Some(Key::O),
                // The Tracker has no locators, and its bar moves no recorder.
                (Action::Locator(_), _) if tracker => None,
                (Action::Locator(slot), _) => {
                    commands.push(Command::Transport { action: Mmc::Recall(slot), confirmed: false });
                    None
                }
            };
            let Some(key) = key else { continue };
            ui.input_mut(|i| {
                for pressed in [true, false] {
                    let (physical_key, repeat, modifiers) = (None, false, Modifiers::NONE);
                    i.events.push(Event::Key { key, physical_key, pressed, repeat, modifiers });
                }
            });
            // The transport takes one key in a frame, so the next waits for the next frame.
            if self.gamepad.is_waiting() {
                ui.ctx().request_repaint();
            }
            break;
        }
    }

    fn shows_detail(&self, ui: &Ui) -> bool {
        self.page == Page::Mixer && self.detail.unwrap_or(ui.max_rect().height() >= ROOM)
    }

    /// Opening it leads back to the mixer, which it belongs to.
    fn show_detail(&mut self, open: bool) {
        self.detail = Some(open);
        if open {
            self.page = Page::Mixer;
        }
    }

    fn complain(&mut self, ui: &Ui, why: String) {
        self.error = Some((why, ui.input(|i| i.time) + ERROR_TIME));
        ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(ERROR_TIME));
    }

    /// False when the keyboard belongs to a field, a menu or a question.
    fn keys(&mut self, ui: &Ui, asking: bool) -> bool {
        if !keys_are_free(ui.ctx()) || asking {
            return false;
        }
        let pressed = |wanted: Key| {
            let is = |event: &Event| {
                matches!(event, Event::Key { key, pressed: true, repeat: false, modifiers, .. }
                    if *key == wanted && modifiers.is_none())
            };
            ui.input(|i| i.events.iter().any(is))
        };
        for (page, _, key) in PAGES {
            if pressed(key) {
                self.page = page;
            }
        }
        if pressed(Key::E) {
            self.show_detail(!self.shows_detail(ui));
        }
        let presses = |key| ui.input(|i| i.num_presses(key)) as isize;
        let by = presses(Key::ArrowRight) - presses(Key::ArrowLeft);
        match self.page {
            Page::Mixer => self.mixer.step(by),
            Page::Effects => self.effects.step(by),
            Page::Audio => self.audio.step(by),
            // The song's page reads the arrows itself, for its two parts.
            Page::Routing | Page::Takes | Page::Arrange | Page::Session | Page::Tracker => {}
        }
        true
    }

    pub fn ui(&mut self, ui: &mut Ui, desk: &dyn Desk) {
        let mut state = desk.state();
        let now = ui.input(|i| i.time);
        self.let_go(ui, &state);
        if self.chosen.replace(state.chosen) != Some(state.chosen) {
            self.mixer.select(state.selected);
        }
        let selected = self.mixer.selected();
        let mut commands = Vec::new();
        self.tracker.follow(ui, &mut state, desk, &mut commands);
        if let Some(why) = self.tracker.kit_news() {
            self.complain(ui, why.into());
        }
        let tracker = self.tracker_has_bar(&state);
        self.pad(ui, &state, tracker, &mut commands);
        if let Some(why) = self.routing.follow(&state) {
            self.complain(ui, why);
        }
        let free = self.keys(ui, state.question.is_some());
        // A key can open the page of the Tracker in this frame.
        let tracker = self.tracker_has_bar(&state);
        self.transport.print = self.tracker.policy(&state, desk).or_else(|| {
            (self.page == Page::Tracker)
                .then(|| Err("Cue the intended transfer before recording from Tracker.".into()))
        });
        self.transport.monitor_only = self.page == Page::Tracker && self.tracker.monitoring_hdmi();
        desk.pass(&self.transport.pass());
        let mut open = self.shows_detail(ui);
        let before = open;
        let frame = |margin| Frame::new().fill(theme::DESK).inner_margin(margin);
        Panel::top("transport").exact_size(76.0).frame(frame(Margin::symmetric(10, 8))).show(ui, |ui| {
            self.transport.review_tracker = self.tracker.take_review();
            if self.offline {
                self.tracker.local_transport(ui, &state, self.page == Page::Arrange, false);
            } else if tracker {
                // The page was perhaps not drawn yet.
                self.tracker.init(false);
                // The two bars change places. Its buttons are others than
                // those of the recorder's bar, so a press that began in one
                // bar is no click in the other.
                let bar = |ui: &mut Ui| self.tracker.local_transport(ui, &state, false, true);
                if ui.push_id("bar of the tracker", bar).inner {
                    // The recorder did not show that it stands still.
                    commands.push(Command::Transport { action: Mmc::Stop, confirmed: false });
                }
            } else {
                commands.extend(self.transport.ui(ui, &state, &mut open));
            }
        });
        if open != before {
            self.show_detail(open);
        }
        Panel::bottom("notice").exact_size(32.0).frame(frame(Margin::symmetric(12, 4))).show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                for (page, text, key) in PAGES {
                    let name = format!("{text} page ({})", key.symbol_or_name());
                    let lit = Lit::Shown(self.page == page);
                    if widgets::lamp(ui, vec2(78.0, 22.0), text, &name, lit, theme::LCD).clicked() {
                        self.page = page;
                    }
                }
                ui.add_space(10.0);
                match self.error.as_ref().filter(|(_, until)| now < *until) {
                    Some((text, _)) => ui.label(RichText::new(text).color(theme::RECORD)),
                    None => ui.label(RichText::new(&state.notice).color(theme::DIM)),
                };
            });
        });
        if !self.offline && self.page != Page::Tracker && self.tracker.audio_active() {
            Panel::bottom("tracker-status").exact_size(34.0).frame(frame(Margin::symmetric(10, 4))).show(
                ui,
                |ui| {
                    ui.horizontal_centered(|ui| {
                        if self.tracker.status(ui, &state) {
                            self.page = Page::Tracker;
                        }
                    });
                },
            );
        }
        if open {
            Panel::bottom("strip").exact_size(detail::HEIGHT).frame(frame(Margin::symmetric(10, 4))).show(
                ui,
                |ui| {
                    ui.add_enabled_ui(state.link == Link::Online, |ui| {
                        let strip = self.mixer.selected();
                        commands.extend(detail::ui(ui, strip, &state));
                    });
                },
            );
        }
        if self.page != Page::Session {
            self.session.leave();
        }
        CentralPanel::default().frame(frame(Margin::symmetric(10, 4))).show(ui, |ui| {
            match self.page {
                Page::Mixer => commands.extend(self.mixer.ui(ui, &state)),
                Page::Routing => commands.extend(self.routing.ui(ui, &state, desk)),
                Page::Takes => commands.extend(takes::ui(ui, &state)),
                Page::Effects => {
                    commands.extend(self.effects.ui(ui, &state, state.link == Link::Online));
                }
                Page::Audio => commands.extend(self.audio.ui(ui, &state, state.link == Link::Online)),
                Page::Arrange => {
                    for command in self.arrange.ui(ui, &state, desk, &self.tracker, free) {
                        if let Command::Song(SongCommand::Saved { name, .. }) = &command {
                            match self.tracker.song_saved(name, state.session.name.as_deref()) {
                                Ok(None) => {}
                                Ok(Some(text)) | Err(text) => self.complain(ui, text),
                            }
                        }
                        if self.offline && self.tracker.arrange_command(&state, &command) {
                            ui.ctx().request_repaint();
                        } else {
                            commands.push(command);
                        }
                    }
                }
                Page::Tracker => commands.extend(self.tracker.ui(ui, &state, desk, free)),
                Page::Session => commands.extend(self.session.ui(ui, &state, desk, &mut self.gamepad)),
            }
            // A song is written and played without the recorder too.
            let needed = !matches!(self.page, Page::Arrange | Page::Tracker);
            if needed && state.link != Link::Online && mixer::absent(ui, &state) {
                commands.push(Command::Identify);
            }
        });
        for command in commands {
            if let Err(error) = desk.send(command) {
                self.complain(ui, error.to_string());
            }
        }
        if let Some((target, question)) = self.transport.confirmed_print.take() {
            match desk.record_tracker(target, question) {
                Ok(number) => self.tracker.recorded(number),
                Err(error) => self.complain(ui, error.to_string()),
            }
        }
        for control in std::mem::take(&mut self.transport.controls) {
            let yes = matches!(control, Control::Start { .. });
            if let Err(error) = desk.control(control) {
                if yes {
                    self.transport.refused();
                }
                self.complain(ui, error.to_string());
            }
            // The state has it from now on.
            ui.ctx().request_repaint();
        }
        if self.mixer.selected() != selected {
            match desk.control(Control::Select { strip: self.mixer.selected() }) {
                // The state has it a moment later, as a new choice.
                Ok(()) => {}
                // Without a link to anything the choice is this window's alone.
                Err(SendError::Refused(Refusal::NotConnected)) => {}
                Err(_) => self.mixer.select(state.selected),
            }
        }
    }
}
