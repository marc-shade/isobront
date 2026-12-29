//! The same bars as Arrange, with eight channels laid out as tracker lanes.
mod band;
mod deck;
mod grid;
mod kits;
mod outputs;
mod pads;
mod songs;
pub(crate) mod transfer;

use self::deck::Deck;
pub(crate) use self::deck::STALLED;
use self::kits::{Choice, Kits};
use self::songs::{Did, Noted, Songs, Wanted};
use crate::{adjust::presses, theme};
use egui::{
    Button, Color32, ComboBox, DragValue, Frame, Id, Key, Modifiers, Popup, RichText, ScrollArea, Ui, vec2,
};
use isobront_engine::{
    Clip, Command, MAX_BARS, Playback, PrintTarget, Session, SongCommand, State, TEMPI, key_name,
};
use isobront_link::{Desk, KitNote, OutputKeeper, SongFiles, Sounds};
use isobront_tracker::{Cell, JUNGLE, Kit, LANES, Pattern, Result, Step, TRIP_HOP, export};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    thread::{self, JoinHandle},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

fn lane_ink(lane: usize) -> Color32 {
    [theme::LCD, theme::MUTE, theme::PLAY, theme::HAND, theme::SOURCE, theme::SOLO, theme::LCD, theme::PLAY]
        [lane]
}

struct Editor {
    bar: u16,
    lane: usize,
    row: usize,
    brush: Step,
    clip: Option<Clip>,
    selection: Option<(u64, u16)>,
}

impl Default for Editor {
    fn default() -> Self {
        Self { bar: 0, lane: 0, row: 0, brush: Step::brush(0), clip: None, selection: None }
    }
}

impl Editor {
    fn pick(&mut self, pattern: &Pattern, lane: usize, row: usize) {
        if lane != self.lane {
            self.brush = Step::brush(lane);
        }
        self.lane = lane;
        self.row = row;
        if let Cell::Hit(step) = pattern.steps[row][lane] {
            self.brush = step;
        }
    }

    fn roll(&mut self, n: u8) {
        self.brush.hits = n;
        self.brush.delay = 0;
        self.brush.gate = 6 / n - 1;
    }

    fn keys(&mut self, ui: &Ui, session: &Session, commands: &mut Vec<Command>) -> Option<bool> {
        let plain = |k| presses(ui, k, Modifiers::NONE);
        let command = |key| ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, key));
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z)) || command(Key::Y) {
            commands.push(Command::Song(SongCommand::Redo));
        } else if command(Key::Z) {
            commands.push(Command::Song(SongCommand::Undo));
        }
        let dx = plain(Key::ArrowRight) - plain(Key::ArrowLeft);
        let dy = plain(Key::ArrowDown) - plain(Key::ArrowUp);
        let db = plain(Key::PageDown) - plain(Key::PageUp) + presses(ui, Key::Period, Modifiers::SHIFT)
            - presses(ui, Key::Comma, Modifiers::SHIFT);
        if dx != 0 || dy != 0 || db != 0 {
            self.bar = (i32::from(self.bar) + db).clamp(0, i32::from(session.song.bars()) - 1) as u16;
            let lane = (self.lane as i32 + dx).rem_euclid(8) as usize;
            let row = (self.row as i32 + dy).rem_euclid(16) as usize;
            self.pick(&Pattern::read(&session.song, self.bar), lane, row);
        }
        let semitones = plain(Key::Plus) + plain(Key::Equals) + presses(ui, Key::Plus, Modifiers::SHIFT)
            - plain(Key::Minus);
        let gate = plain(Key::Period) - plain(Key::Comma);
        let volume = plain(Key::CloseBracket) - plain(Key::OpenBracket);
        self.brush.key = (i32::from(self.brush.key) + semitones).clamp(0, 127) as u8;
        self.brush.velocity = (i32::from(self.brush.velocity) + volume).clamp(1, 127) as u8;
        if gate != 0 {
            self.brush.gate = (i32::from(self.brush.gate) + gate).clamp(1, 95) as u8;
            self.brush.hits = 1;
        }
        if plain(Key::D) > 0 {
            self.brush.delay = (self.brush.delay + 1) % 6;
            self.brush.hits = 1;
        }
        if plain(Key::X) > 0 {
            self.roll(self.brush.hits % 3 + 1);
        }
        if plain(Key::C) > 0 {
            self.copy(session);
        }
        if plain(Key::V) > 0 {
            self.paste(session, commands);
        }
        if plain(Key::Delete) + plain(Key::Backspace) > 0 {
            Some(false)
        } else if plain(Key::Enter) > 0 {
            Some(true)
        } else {
            None
        }
    }

    fn copy(&mut self, session: &Session) {
        self.clip = Some(session.song.copy_bar(self.bar, session.moves));
    }

    fn paste(&self, session: &Session, cmd: &mut Vec<Command>) {
        if let Some(clip) = self.clip.clone()
            && !clip.is_empty()
            && session.song.events().len() + clip.event_count() <= 4096
        {
            cmd.push(Command::Song(SongCommand::Paste { bar: self.bar, clip }));
        }
    }

    fn bar_tools(&mut self, ui: &mut Ui, session: &Session, cmd: &mut Vec<Command>) {
        ui.horizontal_wrapped(|ui| {
            let last = session.song.bars() - 1;
            if ui.add_enabled(self.bar > 0, Button::new("<")).clicked() {
                self.bar -= 1;
            }
            let mut bar = self.bar + 1;
            let label = ui.colored_label(theme::LCD, "BAR");
            if ui
                .add(DragValue::new(&mut bar).speed(0.1).range(1..=last + 1).update_while_editing(false))
                .labelled_by(label.id)
                .changed()
            {
                self.bar = bar - 1;
            }
            ui.monospace(format!("/ {}", last + 1));
            if ui.add_enabled(self.bar < last, Button::new(">")).clicked() {
                self.bar += 1;
            }
            ui.separator();
            if ui.button("Copy bar").clicked() {
                self.copy(session);
            }
            let ready = self
                .clip
                .as_ref()
                .is_some_and(|c| !c.is_empty() && session.song.events().len() + c.event_count() <= 4096)
                && session.song.is_bar_empty(self.bar);
            if ui
                .add_enabled(ready, Button::new("Paste"))
                .on_disabled_hover_text("Copy a bar, then select an empty one. Atari limit is 4096 events.")
                .clicked()
            {
                self.paste(session, cmd);
            }
            if ui.add_enabled(session.can_undo, Button::new("Undo")).clicked() {
                cmd.push(Command::Song(SongCommand::Undo));
            }
            if ui.add_enabled(session.can_redo, Button::new("Redo")).clicked() {
                cmd.push(Command::Song(SongCommand::Redo));
            }
            ui.separator();
            ui.colored_label(theme::DIM, format!("{} / 4096 events", session.song.events().len()));
        });
    }

    fn inspector(&mut self, ui: &mut Ui, complex: bool) -> Option<bool> {
        let ink = lane_ink(self.lane);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!(
                    "{:02}   {}    /    ROW {:02}",
                    self.lane + 1,
                    LANES[self.lane].to_uppercase(),
                    self.row + 1
                ))
                .strong()
                .color(ink),
            );
            ui.colored_label(theme::TEXT, key_name(self.brush.key));
        });
        if complex {
            ui.colored_label(theme::MUTE, "Use Arrange to edit these individual notes.");
            return None;
        }
        let mut write = None;
        ui.horizontal_wrapped(|ui| {
            let label = ui.label("Key");
            ui.add(DragValue::new(&mut self.brush.key).range(0..=127).speed(0.25)).labelled_by(label.id);
            let label = ui.label("Velocity");
            ui.add(DragValue::new(&mut self.brush.velocity).range(1..=127).speed(0.5)).labelled_by(label.id);
        });
        ui.horizontal_wrapped(|ui| {
            let label = ui.label("Gate");
            if ui
                .add(DragValue::new(&mut self.brush.gate).range(1..=95).speed(0.2))
                .labelled_by(label.id)
                .changed()
            {
                self.brush.hits = 1;
            }
            let label = ui.label("Delay");
            if ui
                .add(DragValue::new(&mut self.brush.delay).range(0..=5).speed(0.1))
                .labelled_by(label.id)
                .changed()
            {
                self.brush.hits = 1;
            }
        });
        ui.horizontal(|ui| {
            ui.label("Hits");
            for i in 1..=3 {
                if ui.selectable_label(self.brush.hits == i, format!("x{i}")).clicked() {
                    self.roll(i);
                }
            }
        });
        if self.lane == 3 {
            ui.colored_label(theme::DIM, "60 to 75 slice the break. 76 to 91 reverse it.");
        }
        ui.horizontal(|ui| {
            if ui.add(Button::new(RichText::new("Write step").color(theme::ON_LIT)).fill(ink)).clicked() {
                write = Some(true);
            }
            if ui.button("Clear").clicked() {
                write = Some(false);
            }
            if ui.button("Reset").clicked() {
                self.brush = Step::brush(self.lane);
            }
        });
        write
    }
}

#[derive(Default)]
pub struct Tracker {
    pub(super) connect: bool,
    pub(super) connecting: bool,
    edit: Editor,
    deck: Deck,
    kit: Option<Kit>,
    kits: Kits,
    songs: Songs,
    /// The kit of the song that came before the Tracker was set up.
    due: Option<Noted>,
    export: Option<JoinHandle<Result<String>>>,
    need_discard: Option<(u64, Wanted)>,
    pending: Option<Wanted>,
    pattern: Pattern,
}

/// What a song that plays cannot take over waits. A list is drawn apart from
/// the page, so one that is open is closed here. `button`: the button of the
/// list, as it was drawn the last time.
fn closes_while_it_waits(ui: &Ui, button: Option<Id>) {
    if !ui.is_enabled() && button.is_some_and(|button| ComboBox::is_open(ui.ctx(), button)) {
        Popup::close_all(ui.ctx());
    }
}

impl Tracker {
    pub(super) fn init(&mut self, offline: bool) {
        if self.kit.is_none() {
            self.kit = Some(Kit::default());
            self.deck.offline = offline;
            if let Err(why) = self.deck.outputs.init(offline) {
                self.deck.tell(Err(why));
            }
            self.kept_kit();
            if let Some(noted) = self.due.take() {
                self.song_kit(noted);
            }
        }
    }

    /// With songs in another place.
    pub(super) fn songs_at(&mut self, files: Result<SongFiles>) {
        self.songs = Songs::at(files);
    }

    /// ARRANGE saved the song under `name`; `before` is the name it had. The
    /// kit belongs to the song as its notes do, so its note is written too.
    /// What comes back is for the window to say.
    pub(super) fn song_saved(&mut self, name: &str, before: Option<&str>) -> Result<Option<String>> {
        let kit = self.kit.is_some().then(|| self.kits.playing());
        let told = self.songs.saved_elsewhere(name, before, kit.as_ref())?;
        self.kits.is_the_songs();
        Ok(told)
    }

    /// The user chose a kit that the song is not saved with. Only this window
    /// knows that: to the engine a kit is no part of the song.
    pub(super) fn kit_unsaved(&self) -> bool {
        self.kits.unsaved()
    }

    /// That choice is lost when the next song comes: the one with this name,
    /// or one without a name. The note of an open song that has a name says
    /// another kit than the one that was chosen for it. Otherwise the kit goes
    /// on playing, unless the next song brings another one.
    pub(super) fn loses_kit(&self, session: &Session, next: Option<&str>) -> bool {
        let brings = next.and_then(|name| self.songs.brings(name));
        let another = brings.is_some_and(|kit| kit != Ok(self.kits.playing().note));
        self.kits.unsaved() && another || self.kits.unsaved_here() && session.name.is_some()
    }

    /// A song that is opened brings the kit it was saved with: on every page,
    /// and whoever opened it. In a window that did not use the Tracker yet,
    /// the kit waits until it is set up. The kit that the settings keep for
    /// the next start stays the user's own choice.
    fn song_came(&mut self, session: &Session) {
        let Some(before_had_name) = self.songs.came(session) else { return };
        match self.songs.noted(session) {
            Some(noted) if self.kit.is_some() => self.song_kit(noted),
            Some(noted) => self.due = Some(noted),
            // The kit goes on. The user gave up the choice for a song with a
            // name, and the kit is the one of this song now.
            None if before_had_name && self.kits.unsaved_here() => self.kits.is_the_songs(),
            None => self.kits.goes_on(),
        }
    }

    /// A kit that cannot be loaded leaves the built-in sounds, because the
    /// kit of the song before is not the one of this song. They are not its
    /// kit either: a save leaves its note as it is until a kit is chosen.
    fn song_kit(&mut self, (since, song, note): Noted) {
        let (which, loaded) = match &note {
            Ok(KitNote::BuiltIn) => (String::new(), Ok((Kit::default(), None))),
            Ok(KitNote::Folder(folder)) => {
                (format!(" {}", folder.display()), Kit::load(folder).map(|kit| (kit, Some(&**folder))))
            }
            Err(why) => (String::new(), Err(why.clone())),
        };
        match loaded {
            Ok((kit, folder)) => {
                self.play_kit(kit, folder);
                self.kits.is_the_songs();
            }
            Err(why) => {
                self.play_kit(Kit::default(), None);
                let told = format!(
                    "The kit{which} of the song {song} was not loaded, so the built-in sounds play. {why}"
                );
                self.kits.not_loaded(told);
                self.kits.is_missing(&note);
                self.songs.kit_not_loaded(since);
            }
        }
    }

    pub(super) fn keep_output(&mut self, keeper: OutputKeeper) {
        self.deck.once = !keeper.looping();
        if let Err(why) = self.deck.band.begin(keeper.tracks()) {
            self.deck.tell(Err(why));
        }
        self.kits.kept = keeper.kit().filter(|folder| !folder.is_empty()).map(PathBuf::from);
        self.deck.outputs.keep_at(keeper);
        self.kept_kit();
    }

    /// The kit that the user chose the last time plays again. A folder that
    /// is gone leaves the built-in kit, and the settings as they are: it is
    /// perhaps on a drive that is not there today. The window says so on
    /// the page that is open, and below the list for as long as it is so.
    /// It is no choice for the song that is open now.
    fn kept_kit(&mut self) {
        if self.kit.is_none() {
            // It is loaded when the Tracker is set up.
            return;
        }
        let Some(folder) = self.kits.kept.take() else { return };
        match Kit::load(&folder) {
            Ok(kit) => {
                self.play_kit(kit, Some(&folder));
                self.kits.is_the_songs();
            }
            Err(why) => {
                let folder = folder.display();
                let told = format!("The kit {folder} was not loaded, so the built-in sounds play. {why}");
                self.kits.not_loaded(told);
            }
        }
    }

    /// That the kit of the last time does not play, once after the start.
    pub(super) fn kit_news(&mut self) -> Option<&'static str> {
        self.kits.news()
    }

    /// This kit plays from now on. `folder`: where it is from, and none for
    /// the built-in kit.
    fn play_kit(&mut self, kit: Kit, folder: Option<&Path>) {
        self.kit = Some(kit);
        self.kits.plays(folder);
        self.songs.kit_plays();
        self.deck.kit_changed();
    }

    /// The user chose this kit, so the next start has it too. A folder whose
    /// path is no text cannot be kept.
    fn choose_kit(&mut self, kit: Kit, folder: Option<&Path>) -> bool {
        self.play_kit(kit, folder);
        self.kits.is_the_users();
        let text = folder.map_or(Some(""), Path::to_str);
        if let Some(text) = text {
            self.deck.outputs.keep_kit(text);
        }
        text.is_some()
    }

    /// What the pads of the Maschine Mikro and its PLAY reach. It stays the
    /// same as long as the Tracker does.
    pub(super) fn sounds(&self) -> Arc<dyn Sounds> {
        self.deck.pads.clone()
    }

    pub(super) fn arrange_command(&mut self, state: &State, command: &Command) -> bool {
        match command {
            Command::Song(action) => self.deck.arrange(state, self.kit.as_ref().unwrap(), action),
            _ => false,
        }
    }

    /// The bar at the top while it is the Tracker's. `recorder`: the window
    /// has one, and the bar says how it is connected. True when Stop was
    /// pressed for that recorder too, because it may run.
    pub(super) fn local_transport(
        &mut self,
        ui: &mut Ui,
        state: &State,
        from_ruler: bool,
        recorder: bool,
    ) -> bool {
        use crate::transport::{LocalAction, local_controls, may_run};
        let preview = self.deck.preview();
        let hint = if state.session.song.events().is_empty() {
            Some("Choose Jungle or Trip hop in Tracker (8)")
        } else {
            self.deck.outputs.prompt().or_else(|| self.deck.error.then_some(self.deck.message.as_str()))
        };
        let recorder = recorder.then_some(state);
        match local_controls(ui, preview.as_ref(), self.deck.outputs.label(), hint, recorder) {
            Some(LocalAction::Play) => {
                self.deck.mix(state, self.kit.as_ref().unwrap(), from_ruler);
                ui.ctx().request_repaint();
                false
            }
            Some(LocalAction::Stop) => {
                self.deck.stop_preview();
                recorder.is_some_and(may_run)
            }
            None => false,
        }
    }

    pub(super) fn audio_active(&self) -> bool {
        self.deck.busy()
    }

    /// A pass to the recorder is cued, or its cue waits for the output.
    pub(super) fn cued(&self) -> bool {
        self.deck.cued()
    }

    /// Something plays here that Stop in the bar at the top ends.
    pub(super) fn previews(&self) -> bool {
        self.deck.preview().is_some()
    }

    pub(super) fn take_review(&mut self) -> bool {
        std::mem::take(&mut self.deck.review)
    }

    pub(super) fn status(&mut self, ui: &mut Ui, state: &State) -> bool {
        let show = ui.button("Tracker (8)").clicked();
        self.deck.status(ui, state);
        show
    }

    pub(super) fn connection_result(&mut self, result: Result<()>) {
        self.connecting = false;
        if result.is_ok() {
            self.deck.offline = false;
        }
        self.deck
            .tell(result.map(|()| "MIDI control enabled. Choose RCA line or S/PDIF to send tracks.".into()));
    }

    pub(super) fn monitoring_hdmi(&self) -> bool {
        self.deck.outputs.hdmi()
    }

    pub(super) fn policy(&self, state: &State, desk: &dyn Desk) -> Option<Result<PrintTarget>> {
        self.deck.policy(state, desk)
    }
    pub(super) fn recorded(&mut self, number: u64) {
        self.deck.recorded(number);
    }
    pub(super) fn follow(
        &mut self,
        ui: &Ui,
        state: &mut Arc<State>,
        desk: &dyn Desk,
        cmd: &mut Vec<Command>,
    ) {
        if self.deck.wants_pads(state, desk) {
            // Also in a window that did not show this page yet.
            self.init(false);
        }
        self.song_came(&state.session);
        if let Some(kit) = &self.kit {
            self.deck.follow(ui, state, kit, desk, cmd);
        }
        if self.deck.offline {
            self.deck.show_preview(&mut Arc::make_mut(state).session);
        }
        if let Some(job) = &self.export {
            if job.is_finished() {
                let result = self
                    .export
                    .take()
                    .unwrap()
                    .join()
                    .unwrap_or_else(|_| Err("Export thread failed.".into()));
                self.deck.tell(result);
            } else {
                ui.ctx().request_repaint_after(Duration::from_millis(120));
            }
        }
    }

    fn export(&mut self, session: &Session) -> Result<String> {
        let files = SongFiles::open()?;
        let base = files.folder().parent().ok_or("Missing data directory.")?.join("prints");
        fs::create_dir_all(&base).map_err(|e| e.to_string())?;
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|e| e.to_string())?.as_millis();
        let folder = base.join(format!("{}bpm-{stamp}", session.song.bpm()));
        let song = session.song.clone();
        let kit = self.kit.clone().unwrap_or_default();
        let rate = self.deck.outputs.rate();
        self.export = Some(
            thread::Builder::new()
                .name("tracker-export".into())
                .spawn(move || {
                    export(&song, kit, rate, &folder)?;
                    Ok(format!("Saved MIDI, mix, pairs and stems in {}", folder.display()))
                })
                .map_err(|e| e.to_string())?,
        );
        Ok("Rendering 24-bit audio…".into())
    }

    fn built_in(&mut self, bytes: &[u8]) {
        match Wanted::built_in(bytes) {
            Ok(song) => self.pending = Some(song),
            Err(why) => self.deck.tell(Err(why)),
        }
    }

    fn open(&mut self, wanted: Wanted, confirmed: bool, cmd: &mut Vec<Command>) {
        let Wanted { name, opened, moves } = wanted;
        let changes = opened.changes.join(" ");
        let message = match &name {
            Some(name) if changes.is_empty() => format!("Opened {name}."),
            Some(name) => format!("Opened {name}. {changes}"),
            None if changes.is_empty() => "Save keeps this song under a name.".to_owned(),
            None => format!("MIDI import. {changes}"),
        };
        cmd.push(Command::Song(SongCommand::Open { name, song: opened.song, moves, confirmed }));
        self.edit = Editor::default();
        self.deck.tell(Ok(message));
    }

    fn drop_file(&mut self, ui: &Ui) {
        let files = ui.input(|i| i.raw.dropped_files.clone());
        if files.is_empty() {
            return;
        }
        let [one] = files.as_slice() else {
            self.deck.tell(Err("Drop a single MIDI file, WAV or kit folder.".into()));
            return;
        };
        let path = one.path();
        if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("mid") || e.eq_ignore_ascii_case("midi")) {
            match SongFiles::read(path) {
                Ok(opened) => self.pending = Some(Wanted::unnamed(opened)),
                Err(why) => self.deck.tell(Err(why)),
            }
            return;
        }
        let lane = self.edit.lane;
        self.deck.kit_changed();
        let result = if path.is_dir() {
            Kit::load(path).map(|kit| {
                if self.choose_kit(kit, Some(path)) {
                    return format!("Loaded {}", path.display());
                }
                let kit = self.kits.title();
                format!(
                    "Loaded kit {kit}. The name of its folder is no text, so the next start does not have it."
                )
            })
        } else {
            let kit = self.kit.as_mut().unwrap();
            kit.replace(lane, path).map(|()| {
                self.kits.sound_changed();
                let (name, lane) = (&kit.names[lane], LANES[lane]);
                format!("Loaded {name} on {lane}. A single sound is not kept for the next start.")
            })
        };
        self.deck.tell(result);
    }

    fn title(&mut self, ui: &mut Ui, session: &Session, cmd: &mut Vec<Command>, can_edit: bool, busy: bool) {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("TRACKER").size(18.0).strong().color(theme::LCD));
            ui.separator();
            let kit = self.kits.playing();
            match self.songs.ui(ui, session, &kit, can_edit && !busy) {
                Some(Did::Chose(song)) => self.pending = Some(song),
                Some(Did::Saved(saved, told)) => {
                    cmd.push(Command::Song(saved));
                    if told.is_ok() {
                        self.kits.is_the_songs();
                    }
                    self.deck.tell(told);
                    ui.ctx().request_repaint();
                }
                Some(Did::Failed(why)) => self.deck.tell(Err(why)),
                None => {}
            }
            if session.unsaved || self.kit_unsaved() {
                ui.label(RichText::new("Not saved.").color(theme::MUTE));
            }
            ui.separator();
            for (name, data) in [("Jungle 172", JUNGLE), ("Trip hop 84", TRIP_HOP)] {
                if ui.add_enabled(can_edit, Button::new(name)).clicked() {
                    self.built_in(data);
                }
            }
            let mut bpm = session.song.bpm();
            let mut bars = session.song.bars();
            if ui
                .add_enabled(
                    can_edit,
                    DragValue::new(&mut bpm)
                        .range(TEMPI)
                        .speed(0.25)
                        .suffix(" BPM")
                        .update_while_editing(false),
                )
                .changed()
            {
                cmd.push(Command::Song(SongCommand::Tempo { bpm }));
            }
            if ui
                .add_enabled(
                    can_edit,
                    DragValue::new(&mut bars)
                        .range(1..=MAX_BARS)
                        .speed(0.1)
                        .suffix(" bars")
                        .update_while_editing(false),
                )
                .changed()
            {
                cmd.push(Command::Song(SongCommand::Bars { bars }));
            }
            ui.separator();
            if ui
                .add_enabled(self.export.is_none() && !self.deck.busy(), Button::new("Export WAV + MIDI"))
                .clicked()
            {
                let result = self.export(session);
                self.deck.tell(result);
                ui.ctx().request_repaint();
            }
            if self.deck.offline {
                let label = if self.connecting { "Connecting…" } else { "Connect VS-1680" };
                if ui
                    .add_enabled(can_edit && !busy && !self.connecting, Button::new(label))
                    .on_hover_text("Keep this song and kit. Start MIDI control in this window.")
                    .clicked()
                {
                    self.connect = true;
                    ui.ctx().request_repaint();
                }
            }
        });
        if let Some(opened) = self.pending.take() {
            if session.unsaved || self.loses_kit(session, opened.name.as_deref()) {
                self.need_discard = Some((session.revision, opened));
            } else {
                self.open(opened, false, cmd);
            }
        }
        if let Some((revision, opened)) = self.need_discard.take() {
            if revision != session.revision || !can_edit {
                self.need_discard = None;
                return;
            }
            let (heading, text) = if !session.unsaved && self.kit_unsaved() {
                let kit = self.kits.playing().named;
                let text = format!("This song is not saved with {kit}. Cancel and save to keep it.");
                ("Discard the choice of the kit?", text)
            } else {
                ("Discard the unsaved edits?", "Cancel and save to keep this song.".to_owned())
            };
            let mut load = false;
            let modal = egui::Modal::new(egui::Id::unique("tracker-song")).show(ui.ctx(), |ui| {
                ui.heading(heading);
                ui.label(text);
                ui.horizontal(|ui| {
                    if ui.button("Cancel").clicked() {
                        ui.close();
                    }
                    if ui.button("Discard and load").clicked() {
                        load = true;
                        ui.close();
                    }
                });
            });
            if load {
                self.open(opened, true, cmd);
            } else if !modal.should_close() {
                self.need_discard = Some((revision, opened));
            }
        }
    }

    fn samples(&mut self, ui: &mut Ui, state: &State) {
        let lane = self.edit.lane;
        let mut choice = self.kits.list(ui);
        ui.horizontal(|ui| {
            ui.colored_label(theme::DIM, "Drop MID, WAV or kit");
            if ui.small_button("Factory").on_hover_text("Restore all eight factory sounds").clicked() {
                choice = Some(Choice::Factory);
            }
        });
        match choice {
            Some(Choice::Factory) => {
                self.choose_kit(Kit::default(), None);
                self.deck.tell(Ok("Factory kit restored.".into()));
            }
            Some(Choice::Folder(folder)) => {
                let loaded = Kit::load(&folder.path).map(|kit| {
                    self.choose_kit(kit, Some(&folder.path));
                    format!("Loaded kit {}", folder.label)
                });
                self.deck.tell(loaded);
            }
            None => {}
        }
        let kit = self.kit.as_mut().unwrap();
        let audition = ui
            .horizontal(|ui| {
                let play = ui.small_button("Audition").clicked();
                ui.add(
                    egui::Label::new(RichText::new(&kit.names[lane]).color(lane_ink(lane)).monospace())
                        .truncate(),
                );
                play
            })
            .inner;
        if self.edit.waveform(ui, kit) || audition {
            self.deck.audition(state, kit, lane, self.edit.brush);
        }
    }

    pub(super) fn ui(&mut self, ui: &mut Ui, state: &State, desk: &dyn Desk, free: bool) -> Vec<Command> {
        let mut cmd = Vec::new();
        self.init(false);
        let session = &state.session;
        // The song can be edited while the output of this computer plays it.
        let busy = self.deck.busy();
        let still = session.playback == Playback::Stopped || self.deck.offline && busy;
        let edit = still && !self.deck.cued() && !state.record.is_on();
        self.edit.bar = self.edit.bar.min(session.song.bars() - 1);
        let head = self.deck.head(state);
        if let Some((bar, _)) = head {
            self.edit.bar = bar;
        }
        let mut write = None;
        if edit && !busy && free && self.need_discard.is_none() {
            self.drop_file(ui);
        }
        if free && self.need_discard.is_none() {
            if presses(ui, Key::Escape, Modifiers::NONE) > 0 {
                self.deck.stop_preview();
            }
            if edit {
                write = self.edit.keys(ui, session, &mut cmd);
                if presses(ui, Key::J, Modifiers::NONE) > 0 {
                    self.built_in(JUNGLE);
                }
                if presses(ui, Key::H, Modifiers::NONE) > 0 {
                    self.built_in(TRIP_HOP);
                }
            }
        }
        let width = ui.available_width() - 14.0;
        let height = ui.available_height();
        let side = if width > 1160.0 { 316.0 } else { 276.0 };
        let left = (width - side - 14.0).max(635.0);
        let line = ((height - 197.0 - grid::HEADER) / 16.0).floor().clamp(22.0, 44.0);
        ScrollArea::both().auto_shrink(false).show(ui, |ui| {
            ui.set_width(left + side + 12.0);
            self.title(ui, session, &mut cmd, edit, busy);
            ui.separator();
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(left);
                    ui.add_enabled_ui(edit, |ui| self.edit.bar_tools(ui, session, &mut cmd));
                    let current = (session.revision, self.edit.bar);
                    if self.edit.selection != Some(current) {
                        self.pattern = Pattern::read(&session.song, self.edit.bar);
                        self.edit.pick(&self.pattern, self.edit.lane, self.edit.row);
                        self.edit.selection = Some(current);
                    }
                    let row = head.map(|(_, r)| r);
                    let deck = &mut self.deck;
                    let plays_on = |ui: &mut Ui, lane, rect| deck.plays_on(ui, lane, rect);
                    write = self.edit.grid(ui, &self.pattern, line, row, edit, plays_on).or(write);
                    self.deck.listen(ui, state, self.kit.as_ref().unwrap(), self.edit.bar, self.edit.lane);
                    ui.colored_label(
                        theme::DIM,
                        "Arrows select    Enter writes    Del clears    X rolls    \
                        D delays    [ ] velocity    , . gate    + − pitch",
                    );
                    // Why an instrument is silent stands there as long as it
                    // is so. The line below it is for what happens.
                    if let Some(why) = self.deck.band.news(ui) {
                        ui.colored_label(theme::MUTE, why);
                    } else {
                        ui.colored_label(
                            theme::DIM,
                            "Double-click to write    Right-click to clear    \
                            PgUp / PgDn change bar    C / V copy and paste",
                        );
                    }
                    if self.deck.message.is_empty() {
                        ui.colored_label(theme::DIM, &session.notice);
                    } else {
                        let ink = if self.deck.error { theme::MUTE } else { theme::LCD };
                        ui.colored_label(ink, &self.deck.message);
                    }
                });
                ui.add_space(2.0);
                let frame = Frame::new().fill(theme::STRIP).corner_radius(4).inner_margin(10);
                frame.show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.set_width(side - 20.0);
                        ui.spacing_mut().item_spacing = vec2(5.0, 5.0);
                        ui.spacing_mut().button_padding = vec2(8.0, 5.0);
                        ui.add_enabled_ui(edit, |ui| {
                            let cell = self.pattern.steps[self.edit.row][self.edit.lane];
                            write = self.edit.inspector(ui, cell == Cell::Complex).or(write);
                            ui.separator();
                            ui.add_enabled_ui(!busy, |ui| self.samples(ui, state));
                        });
                        ui.separator();
                        self.deck.output(ui, state, desk, self.kit.as_ref().unwrap(), &mut cmd);
                    });
                });
            });
        });
        if self.deck.busy() {
            ui.ctx().request_repaint_after(Duration::from_millis(20));
        }
        if edit && let Some(write) = write {
            let step = write.then_some(self.edit.brush);
            let result =
                isobront_tracker::edit(&session.song, self.edit.bar, self.edit.row, self.edit.lane, step);
            match result {
                Ok(change) => {
                    self.deck.tell(Ok(String::new()));
                    cmd.push(Command::Song(change));
                }
                Err(why) => self.deck.tell(Err(why)),
            }
        }
        cmd
    }
}

impl Drop for Tracker {
    fn drop(&mut self) {
        if let Some(job) = self.export.take() {
            match job.join() {
                Ok(Ok(result)) => eprintln!("{result}"),
                Ok(Err(why)) => eprintln!("Export failed: {why}"),
                Err(_) => eprintln!("Export thread failed."),
            }
        }
    }
}
