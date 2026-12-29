//! Eight tracker lanes. A pattern is one 4/4 bar in VS Studio's actual MIDI song.
pub mod capture;
mod clock;
mod hdmi;
mod kit;
mod measure;
mod output;
mod render;
pub mod report;
pub mod sounds;
pub mod text;

pub use isobront_engine::pattern::{Cell, LANES, Pattern, ROOTS, Step, edit};

pub use hdmi::{HdmiOutput, hdmi_outputs};
pub use kit::{FACTORY_KIT, Kit, KitFolder, kit_folders, kit_named};
pub use output::{Device, Live, MISTAKE, Playback, Progress, Stage, devices, listen};
pub use render::{Bus, Player, Render, export, tick_frame};

pub const JUNGLE: &[u8] = include_bytes!("../../../../tracker/JUNGLE.MID");
pub const TRIP_HOP: &[u8] = include_bytes!("../../../../tracker/TRIPHOP.MID");
pub const RATES: [u32; 3] = [44100, 48000, 32000];
pub type Result<T> = std::result::Result<T, String>;
