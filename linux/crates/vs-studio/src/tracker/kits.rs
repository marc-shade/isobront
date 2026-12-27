//! The kit folders of this computer: the list on the Tracker page, and the
//! folder that the settings keep for the next start.
use crate::theme;
use egui::{ComboBox, Id, Popup, RichText, Ui};
use std::path::{Path, PathBuf};
use vs_link::{KitNote, kits_folder};
use vs_tracker::{KitFolder, kit_folders};

/// The line of the list for the built-in kit.
const FACTORY: &str = "Factory kit";
/// What every page says once when the kit of the last time does not play.
/// It is short, because that row of the window does not wrap. The reason
/// with the folder is below the list.
const NOT_LOADED: &str = "The Tracker's kit was not loaded, so the built-in sounds play. Page 8 says why.";

#[derive(Default)]
pub(super) struct Kits {
    /// The folder of the kit that plays. Without one it is the built-in kit.
    chosen: Option<KitFolder>,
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
        let name = self.chosen.as_ref().map_or(FACTORY, |kit| kit.label.as_str());
        format!("{name}{}", if self.changed { " (changed)" } else { "" })
    }

    /// What a song that is saved now notes.
    pub fn playing(&self) -> Playing {
        let (note, named) = match &self.chosen {
            Some(kit) => (KitNote::Folder(kit.path.clone()), format!("the kit {}", kit.label)),
            None => (KitNote::BuiltIn, format!("the {FACTORY}")),
        };
        Playing { note, named, changed: self.changed }
    }

    /// The list. The folders are read when it opens, so a kit that was
    /// copied there since is in it.
    pub fn list(&mut self, ui: &mut Ui) -> Option<Choice> {
        let (mut choice, mut open) = (None, false);
        // What a song that plays cannot take over waits. The list itself is
        // drawn apart from the page, so an open one is closed here.
        if !ui.is_enabled() && self.button.is_some_and(|button| ComboBox::is_open(ui.ctx(), button)) {
            Popup::close_all(ui.ctx());
        }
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
                if ui.selectable_label(self.chosen.is_none(), FACTORY).clicked() {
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
