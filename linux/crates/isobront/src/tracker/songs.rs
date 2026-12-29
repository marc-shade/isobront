//! The saved songs on the Tracker page, and the kit that a song was saved
//! with.
use super::{closes_while_it_waits, kits::Playing};
use crate::{theme, widgets};
use egui::{Button, ComboBox, Id, RichText, TextEdit, Ui};
use isobront_engine::{Opened, Session, Song, SongCommand};
use isobront_link::{KitNote, SongFiles};
use isobront_tracker::{JUNGLE, TRIP_HOP};

/// The two songs that the program brings, as the list names them.
const BUILT_IN: [(&str, &[u8]); 2] =
    [("Jungle 172 (built-in)", JUNGLE), ("Trip hop 84 (built-in)", TRIP_HOP)];

/// What Save says when a lane has a sound of its own.
const NOT_KEPT: &str = "The single sound on a lane is not kept.";

/// What Save says of a song whose kit does not play.
const KEEPS_NOTE: &str = "keeps the note of its kit, which was not loaded.";

/// What is noted for a song that came: the number of the song
/// ([`Session::since`]), its name, and the kit or why the note cannot be read.
pub(super) type Noted = (u64, String, Result<KitNote, String>);

/// A song that is to be opened. One that the user saved has its name, and
/// what the library says about mixer moves.
pub(super) struct Wanted {
    pub name: Option<String>,
    pub opened: Opened,
    pub moves: bool,
}

impl Wanted {
    /// A song from a MIDI file that is no song of the library: it has no name.
    pub fn unnamed(opened: Opened) -> Self {
        Self { name: None, opened, moves: false }
    }

    /// One of the songs that the program brings.
    pub fn built_in(bytes: &[u8]) -> Result<Self, String> {
        Song::from_midi(bytes).map(Self::unnamed).map_err(|why| why.to_string())
    }
}

/// What the user did with the songs of the page.
pub(super) enum Did {
    /// A song of the list is to be opened.
    Chose(Wanted),
    /// The song was saved. What the engine is to hear, and what the page
    /// says: as an error when the kit was not noted.
    Saved(SongCommand, Result<String, String>),
    /// What could not be done, and why.
    Failed(String),
}

pub(super) struct Songs {
    /// The library that ARRANGE and `isobrontctl song` have too.
    files: Result<SongFiles, String>,
    /// The number of the song that this window saw last: [`Session::since`].
    seen: u64,
    /// That song had a name.
    had_name: bool,
    /// The number of a song whose kit was not loaded. The built-in sounds
    /// that play in its place are not its kit, so a save leaves its note as
    /// it is until a kit is chosen.
    unloaded: Option<u64>,
    list: List,
    naming: Naming,
}

/// The list "Song".
#[derive(Default)]
struct List {
    /// The saved songs that were there when the list opened.
    found: Vec<String>,
    /// Why they cannot be read.
    trouble: Option<String>,
    /// The list was open in the frame before.
    open: bool,
    /// The button of the list, as it was drawn the last time.
    button: Option<Id>,
}

/// The field "Name" and Save.
#[derive(Default)]
struct Naming {
    /// The name in the field.
    name: String,
    /// The name of the open song when the field took it over.
    named: Option<String>,
    /// The file of another song, while Save asks about it, and the number
    /// of the song that it asks about.
    replacing: Option<(u64, String)>,
}

impl Default for Songs {
    fn default() -> Self {
        Self::at(SongFiles::open())
    }
}

impl Songs {
    pub fn at(files: Result<SongFiles, String>) -> Self {
        Self {
            files,
            seen: 0,
            had_name: false,
            unloaded: None,
            list: List::default(),
            naming: Naming::default(),
        }
    }

    /// Another song came since the last call: whether the one before had a
    /// name.
    pub fn came(&mut self, session: &Session) -> Option<bool> {
        let before = std::mem::replace(&mut self.had_name, session.name.is_some());
        (std::mem::replace(&mut self.seen, session.since) != session.since).then_some(before)
    }

    /// What is noted for the open song. One without a name or without a note
    /// leaves the kit as it is.
    pub fn noted(&self, session: &Session) -> Option<Noted> {
        let name = session.name.as_ref()?;
        Some((session.since, name.clone(), self.brings(name)?))
    }

    /// The kit that this song of the library brings, or why its note cannot
    /// be read.
    pub fn brings(&self, name: &str) -> Option<Result<KitNote, String>> {
        self.files.as_ref().ok()?.kit(name).transpose()
    }

    /// The kit that is noted for the song of this number does not play.
    pub fn kit_not_loaded(&mut self, since: u64) {
        self.unloaded = Some(since);
    }

    /// A kit plays that the user chose, or that a song brought.
    pub fn kit_plays(&mut self) {
        self.unloaded = None;
    }

    /// The list of the songs, the field for the name, and Save. Without a
    /// place for files the reason is there in their place. `may`: the page
    /// can be edited and nothing plays.
    pub fn ui(&mut self, ui: &mut Ui, session: &Session, kit: &Playing, may: bool) -> Option<Did> {
        let files = match &self.files {
            Ok(files) => files,
            Err(why) => {
                ui.label(RichText::new(why).color(theme::RECORD));
                return None;
            }
        };
        let chose = ui.add_enabled_ui(may, |ui| self.list.show(ui, files, session)).inner;
        let keeps = self.unloaded == Some(session.since);
        let saved = self.naming.show(ui, files, session, (kit, keeps), may);
        chose.or(saved)
    }

    /// Another page saved the song under `name`. In a window that uses the
    /// Tracker the note is the kit that plays, and what no note keeps is
    /// said. Another window has no kit of its own: the song keeps the note
    /// that it came with, also under a new name. So does a song whose kit
    /// was not loaded, and that is said. `before`: the name it had.
    pub fn saved_elsewhere(
        &self,
        name: &str,
        before: Option<&str>,
        kit: Option<&Playing>,
    ) -> Result<Option<String>, String> {
        let files = self.files.as_ref().map_err(Clone::clone)?;
        let Some(kit) = kit else {
            return files.carry_kit_or_none(before, name).map(|()| None);
        };
        if self.unloaded == Some(self.seen) {
            files.carry_kit_or_none(before, name)?;
            return Ok(Some(format!("The song {name} {}", keeps_note(kit))));
        }
        files.note_kit_or_none(name, &kit.note)?;
        Ok(kit.changed.then(|| format!("The song {name} notes {}. {NOT_KEPT}", kit.named)))
    }
}

impl List {
    /// The names are read when the list opens, so a song that was saved
    /// since, by another program too, is in it.
    fn show(&mut self, ui: &mut Ui, files: &SongFiles, session: &Session) -> Option<Did> {
        closes_while_it_waits(ui, self.button);
        let (mut chose, mut open) = (None, false);
        let list = ComboBox::from_id_salt("song")
            .width(170.0)
            .height(400.0)
            .truncate()
            .selected_text(session.name.as_deref().unwrap_or("Untitled"))
            .show_ui(ui, |ui| {
                open = true;
                if !self.open {
                    (self.found, self.trouble) = match files.names() {
                        Ok(names) => (names, None),
                        Err(why) => (Vec::new(), Some(why)),
                    };
                }
                if let Some(why) = &self.trouble {
                    ui.label(RichText::new(why).color(theme::RECORD));
                }
                for name in &self.found {
                    if ui.selectable_label(session.name.as_ref() == Some(name), name).clicked() {
                        chose = Some(match files.load(name) {
                            Ok((opened, moves)) => {
                                Did::Chose(Wanted { name: Some(name.clone()), opened, moves })
                            }
                            Err(why) => Did::Failed(why),
                        });
                    }
                }
                for (line, song) in BUILT_IN {
                    if ui.selectable_label(false, line).clicked() {
                        chose = Some(Wanted::built_in(song).map_or_else(Did::Failed, Did::Chose));
                    }
                }
            });
        ui.ctx().accesskit_node_builder(list.response.id, |node| node.set_label("Song"));
        (self.open, self.button) = (open, Some(list.response.id));
        chose
    }
}

impl Naming {
    /// The rules are those of ARRANGE: the file of another song is asked
    /// about first. `kit`: the kit that plays, and whether the song keeps
    /// the note of its own, which was not loaded. `may`: the page can be
    /// edited and nothing plays.
    fn show(
        &mut self,
        ui: &mut Ui,
        files: &SongFiles,
        session: &Session,
        kit: (&Playing, bool),
        may: bool,
    ) -> Option<Did> {
        if self.named != session.name {
            self.named.clone_from(&session.name);
            self.name = session.name.clone().unwrap_or_default();
        }
        let label = ui.label(RichText::new("Name").color(theme::DIM));
        ui.add(TextEdit::singleline(&mut self.name).desired_width(150.0)).labelled_by(label.id);
        let name = self.name.trim().to_owned();
        let folder = files.folder().display();
        let why_not = if name.is_empty() { "Give the song a name first." } else { STOP_FIRST };
        let save = ui
            .add_enabled(may && !name.is_empty(), Button::new("Save"))
            .on_hover_text(format!("Songs are MIDI files in {folder}. Arrange [6] has the same songs."))
            .on_disabled_hover_text(why_not);
        let mut write = None;
        if save.clicked() {
            if session.name.as_ref() != Some(&name) && files.holds(&name) {
                self.replacing = Some((session.since, name));
            } else {
                write = Some(name);
            }
        }
        // A song that came since is not the one that was asked about.
        if let Some((since, name)) = self.replacing.take().filter(|(since, _)| *since == session.since) {
            let title = format!("Replace \"{name}\"?");
            let text =
                if may { "Another song is saved under this name. It would be replaced." } else { STOP_FIRST };
            match widgets::question(ui, "replace tracker song", &title, text, "Replace", may) {
                Some(true) => write = Some(name),
                Some(false) => {}
                None => self.replacing = Some((since, name)),
            }
        }
        write.map(|name| write_song(files, name, session, kit))
    }
}

const STOP_FIRST: &str = "Stop the song first.";

/// What is said of a song that keeps the note of a kit that does not play.
fn keeps_note(kit: &Playing) -> String {
    if kit.changed { format!("{KEEPS_NOTE} {NOT_KEPT}") } else { KEEPS_NOTE.to_owned() }
}

/// Writes the song with its note. A note that is not written leaves the
/// song saved, and the page says both. `keeps`: the kit of the song was not
/// loaded, so the note is not the kit that plays: the song keeps its own.
fn write_song(files: &SongFiles, name: String, session: &Session, (kit, keeps): (&Playing, bool)) -> Did {
    if let Err(why) = files.save(&name, &session.song, session.moves) {
        return Did::Failed(why);
    }
    let noted = if keeps {
        files.carry_kit_or_none(session.name.as_deref(), &name)
    } else {
        files.note_kit_or_none(&name, &kit.note)
    };
    let told = match noted {
        Ok(()) if keeps => Ok(format!("Saved {name}. The song {}", keeps_note(kit))),
        Ok(()) if kit.changed => Ok(format!("Saved {name} with {}. {NOT_KEPT}", kit.named)),
        Ok(()) => Ok(format!("Saved {name}.")),
        Err(why) => Err(format!("Saved {name}. {why}")),
    };
    let atari = session.song.too_big_for_atari().map(|text| format!(" {text}")).unwrap_or_default();
    let with = |told: String| told + &atari;
    Did::Saved(SongCommand::Saved { name, revision: session.revision }, told.map(with).map_err(with))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Without a place for files there is no list and no Save: the reason
    /// is where they would be.
    #[test]
    fn a_page_without_a_place_for_songs_says_why() {
        use egui_kittest::{Harness, kittest::Queryable};
        const WHY: &str = "HOME is not set, so there is no place for files.";
        let kit = Playing { note: KitNote::BuiltIn, named: "the Factory kit".into(), changed: false };
        let draw = |files: Result<SongFiles, String>| {
            let state = (Songs::at(files), isobront_engine::State::default().session);
            let mut window = Harness::builder().build_ui_state(
                |ui, (songs, session): &mut (Songs, Session)| {
                    assert!(songs.ui(ui, session, &kit, true).is_none());
                },
                state,
            );
            window.run();
            window
        };
        let window = draw(Err(WHY.into()));
        assert!(window.query_by_label(WHY).is_some());
        assert!(window.query_by_label("Song").is_none() && window.query_by_label("Save").is_none());
        // With a place they are there, and the reason is not.
        let dir = std::env::temp_dir().join(format!("isobront-songs-{}", std::process::id()));
        let window = draw(Ok(SongFiles::at(dir)));
        assert!(window.query_by_label(WHY).is_none());
        assert!(window.query_by_label("Song").is_some() && window.query_by_label("Save").is_some());
    }

    /// The page has the songs of the user: the library that ARRANGE and
    /// `isobrontctl song` have.
    #[test]
    fn the_page_has_the_library_of_the_user() {
        let folder = |files: Result<SongFiles, String>| files.map(|files| files.folder().to_owned());
        let users = folder(SongFiles::open());
        assert!(users.is_ok(), "{users:?}");
        assert_eq!(folder(Songs::default().files), users);
    }

    #[test]
    fn a_save_of_another_page_without_a_library_says_why() {
        let songs = Songs::at(Err("No folder for songs.".into()));
        assert_eq!(songs.saved_elsewhere("Night", None, None), Err("No folder for songs.".into()));
        let kit = Playing { note: KitNote::BuiltIn, named: "the Factory kit".into(), changed: true };
        assert_eq!(
            songs.saved_elsewhere("Night", Some("Night"), Some(&kit)),
            Err("No folder for songs.".into())
        );
    }
}
