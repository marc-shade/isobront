//! The kit folders of this computer: the list on the Tracker page, and the
//! folder that the settings keep for the next start.
use crate::theme;
use egui::{ComboBox, Id, RichText, Ui};
use isobront_link::{KitNote, kits_folder};
use isobront_tracker::{FACTORY_KIT, KitFolder, kit_folders};
use std::path::{Path, PathBuf};

/// What every page says once when the kit of the last time does not play.
/// It is short, because that row of the window does not wrap. The reason
/// with the folder is below the list.
const NOT_LOADED: &str = "The Tracker's kit was not loaded, so the built-in sounds play. Page 8 says why.";

#[derive(Default)]
pub(super) struct Kits {
    /// The folder of the kit that plays. Without one it is the built-in kit.
    chosen: Option<KitFolder>,
    /// The kit of the open song: the one that it came with, or that it was
    /// last saved with here. It does not always play.
    of_song: Option<KitFolder>,
    /// The note of the open song cannot be read: every kit is another one.
    unread: bool,
    /// The user chose the kit that plays. The other kits came with a song.
    by_user: bool,
    /// The user did that for a song before this one, and it went on.
    went_on: bool,
    /// A single sound was put on a lane since that kit was loaded.
    changed: bool,
    /// The kit folders that were there when the list opened.
    found: Vec<KitFolder>,
    /// The list was open in the frame before.
    open: bool,
    /// The button of the list, as it was drawn the last time.
    button: Option<Id>,
    /// The folder that the settings named at the start, until it is loaded.
    pub kept: Option<PathBuf>,
    /// Why that folder does not play. It stays below the list until a kit is
    /// chosen, because the line for messages is used by others too.
    trouble: Option<String>,
    /// The window did not say that on the page that is open.
    untold: bool,
}

/// The kit that plays, as a song is saved with it.
pub(super) struct Playing {
    pub note: KitNote,
    /// How a message names it: "the kit Bright", "the Factory kit".
    pub named: String,
    /// A lane has a sound of its own. No note keeps that.
    pub changed: bool,
}

/// What the user chose in the list.
pub(super) enum Choice {
    Factory,
    Folder(KitFolder),
}

impl Kits {
    /// The kit of this folder plays now. `None`: the built-in kit.
    pub fn plays(&mut self, folder: Option<&Path>) {
        self.chosen = folder.map(|folder| KitFolder::named(kits_folder().as_deref(), folder));
        (self.changed, self.trouble, self.untold) = (false, None, false);
        (self.by_user, self.went_on) = (false, false);
    }

    /// The kit that plays is the user's choice for the open song.
    pub fn is_the_users(&mut self) {
        self.by_user = true;
    }

    /// The open song came with the kit that plays, or was saved with it.
    pub fn is_the_songs(&mut self) {
        self.of_song.clone_from(&self.chosen);
        (self.unread, self.by_user, self.went_on) = (false, false, false);
    }

    /// The kit of the open song does not play. This is what its note says.
    pub fn is_missing(&mut self, note: &Result<KitNote, String>) {
        self.unread = note.is_err();
        self.of_song = match note {
            Ok(KitNote::Folder(folder)) => Some(KitFolder::named(kits_folder().as_deref(), folder)),
            _ => None,
        };
    }

    /// A song came that brings no kit, so the one that plays goes on. When the
    /// user chose it and no song is saved with it, that is still so.
    pub fn goes_on(&mut self) {
        if self.unsaved() { self.went_on = true } else { self.is_the_songs() }
    }

    /// The user chose another kit than the song has. A single sound on a lane
    /// does not count, because no save keeps it.
    pub fn unsaved(&self) -> bool {
        self.by_user && (self.unread || self.chosen != self.of_song)
    }

    /// And chose it for this song.
    pub fn unsaved_here(&self) -> bool {
        self.unsaved() && !self.went_on
    }

    /// One lane has another sound than the kit that was loaded.
    pub fn sound_changed(&mut self) {
        self.changed = true;
    }

    /// The kit that the settings name does not play, and why.
    pub fn not_loaded(&mut self, why: String) {
        (self.trouble, self.untold) = (Some(why), true);
    }

    /// That it does not play, once: for the page that is open.
    pub fn news(&mut self) -> Option<&'static str> {
        std::mem::take(&mut self.untold).then_some(NOT_LOADED)
    }

    /// The name of the kit that plays.
    pub fn title(&self) -> String {
        let name = self.chosen.as_ref().map_or(FACTORY_KIT, |kit| kit.label.as_str());
        format!("{name}{}", if self.changed { " (changed)" } else { "" })
    }

    /// What a song that is saved now notes.
    pub fn playing(&self) -> Playing {
        let (note, named) = match &self.chosen {
            Some(kit) => (KitNote::Folder(kit.path.clone()), format!("the kit {}", kit.label)),
            None => (KitNote::BuiltIn, format!("the {FACTORY_KIT}")),
        };
        Playing { note, named, changed: self.changed }
    }

    /// The list. The folders are read when it opens, so a kit that was
    /// copied there since is in it.
    pub fn list(&mut self, ui: &mut Ui) -> Option<Choice> {
        let (mut choice, mut open) = (None, false);
        super::closes_while_it_waits(ui, self.button);
        let list = ComboBox::from_id_salt("kit")
            .width((ui.available_width() - 4.0).max(96.0))
            .truncate()
            .selected_text(self.title())
            .show_ui(ui, |ui| {
                open = true;
                let root = kits_folder();
                if !self.open {
                    self.found = root.as_deref().map(kit_folders).unwrap_or_default();
                }
                if ui.selectable_label(self.chosen.is_none(), FACTORY_KIT).clicked() {
                    choice = Some(Choice::Factory);
                }
                for kit in &self.found {
                    let plays = self.chosen.as_ref().is_some_and(|chosen| chosen.path == kit.path);
                    let line = ui.selectable_label(plays, &kit.label);
                    if line.on_hover_text(kit.path.display().to_string()).clicked() {
                        choice = Some(Choice::Folder(kit.clone()));
                    }
                }
                if let (true, Some(root)) = (self.found.is_empty(), root) {
                    ui.colored_label(theme::DIM, format!("Put kit folders in {}", root.display()));
                }
            });
        ui.ctx().accesskit_node_builder(list.response.id, |node| node.set_label("Kit"));
        (self.open, self.button) = (open, Some(list.response.id));
        if let Some(why) = &self.trouble {
            ui.label(RichText::new(why).color(theme::MUTE));
        }
        choice
    }
}
