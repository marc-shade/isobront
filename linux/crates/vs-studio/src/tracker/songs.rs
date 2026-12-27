//! The saved songs on the Tracker page, and the kit that a song was saved
//! with.
use super::kits::Playing;
use crate::{theme, widgets};
use egui::{Button, RichText, TextEdit, Ui};
use vs_engine::{Session, SongCommand};
use vs_link::{KitNote, SongFiles};

/// What Save says when a lane has a sound of its own.
const NOT_KEPT: &str = "The single sound on a lane is not kept.";

/// What is noted for a song that came: its name, and the kit or why the
/// note cannot be read.
pub(super) type Noted = (String, Result<KitNote, String>);

/// A Save that was tried: what the engine is to hear when the song was
/// written, and what the page is to say.
pub(super) type Saved = (Option<SongCommand>, Result<String, String>);

pub(super) struct Songs {
    /// The library that ARRANGE and `vsctl song` have too.
    files: Result<SongFiles, String>,
    /// The number of the song that this window saw last: [`Session::since`].
    seen: u64,
    /// The name in the field beside Save.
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
        Self { files, seen: 0, name: String::new(), named: None, replacing: None }
    }

    /// Another song came since the last call, and a kit is noted for it. A
    /// song without a name or without a note leaves the kit as it is.
    pub fn came(&mut self, session: &Session) -> Option<Noted> {
        if std::mem::replace(&mut self.seen, session.since) == session.since {
            return None;
        }
        let name = session.name.as_ref()?;
        let note = self.files.as_ref().ok()?.kit(name).transpose()?;
        Some((name.clone(), note))
    }

    /// The field for the name, and Save. The rules are those of ARRANGE:
    /// the file of another song is asked about first. `may`: the page can
    /// be edited and nothing plays.
    pub fn save_ui(&mut self, ui: &mut Ui, session: &Session, kit: &Playing, may: bool) -> Option<Saved> {
        if self.named != session.name {
            self.named.clone_from(&session.name);
            self.name = session.name.clone().unwrap_or_default();
        }
        let files = match &self.files {
            Ok(files) => files,
            Err(why) => {
                ui.label(RichText::new(why).color(theme::RECORD));
                return None;
            }
        };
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

    /// Another page saved the song under `name`. In a window that uses the
    /// Tracker the note is the kit that plays, and what no note keeps is
    /// said. Another window has no kit of its own: the song keeps the note
    /// that it came with, also under a new name. `before`: the name it had.
    pub fn saved_elsewhere(
        &self,
        name: &str,
        before: Option<&str>,
        kit: Option<&Playing>,
    ) -> Result<Option<String>, String> {
        let files = self.files.as_ref().map_err(Clone::clone)?;
        let Some(kit) = kit else {
            return files.carry_kit(before, name).map(|()| None);
        };
        note(files, name, kit)?;
        Ok(kit.changed.then(|| format!("The song {name} notes {}. {NOT_KEPT}", kit.named)))
    }
}

const STOP_FIRST: &str = "Stop the song first.";

/// Notes the kit that plays for the song `name`.
fn note(files: &SongFiles, name: &str, kit: &Playing) -> Result<(), String> {
    files.note_kit(name, Some(&kit.note)).map_err(|why| {
        // The note of the save before would name a kit that the song does
        // not have any more.
        match files.note_kit(name, None) {
            Ok(()) => why,
            Err(_) => format!("{why} The note that was there before stays."),
        }
    })
}

/// Writes the song with its note. A note that is not written leaves the
/// song saved, and the page says both.
fn write_song(files: &SongFiles, name: String, session: &Session, kit: &Playing) -> Saved {
    if let Err(why) = files.save(&name, &session.song, session.moves) {
        return (None, Err(why));
    }
    let atari = session.song.too_big_for_atari().map(|text| format!(" {text}")).unwrap_or_default();
    let told = match note(files, &name, kit) {
        Ok(()) if kit.changed => Ok(format!("Saved {name} with {}. {NOT_KEPT}{atari}", kit.named)),
        Ok(()) => Ok(format!("Saved {name}.{atari}")),
        Err(why) => Err(format!("Saved {name}. {why}{atari}")),
    };
    (Some(SongCommand::Saved { name, revision: session.revision }), told)
}

#[cfg(test)]
mod tests {
    use super::*;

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
