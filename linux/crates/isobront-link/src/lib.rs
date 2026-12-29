//! The connection between VS Studio and the recorder.
//!
//! [`Link`] owns the MIDI port and an [`Engine`](isobront_engine::Engine) on one
//! thread, and serves a Unix socket. [`Client`] uses the socket of a running
//! `Link`, so several programs can share one recorder.

mod client;
mod earlier;
mod error;
mod files;
mod instruments;
mod mikro;
mod port;
mod server;
mod settings;
mod surface;
mod synths;
mod worker;

pub use client::Client;
pub use error::{LinkError, SendError};
pub use files::{JoyFile, KitNote, MixFiles, RouteFiles, SongFiles, kits_folder, recordings_folder};
pub use instruments::{Feed, Instruments, Part, Seen, Track};
pub use mikro::{MikroAt, MikroHost, Sounds, Wire, picture as mikro_picture};
pub use port::{PortInfo, Target, ports};
pub use settings::{
    Kept, NOT_KEPT, OutputChoice, OutputDisplay, OutputKeeper, OutputPart, OutputRoute, PlaysOn, TrackChoice,
    TrackChoices, settings_file,
};
pub use worker::{Link, Options};

use isobront_engine::{Command, Control, Pass, Song, State};
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, sync::Arc, time::Duration};

/// What a window or command line needs from either kind of connection.
pub trait Desk: Send + Sync {
    /// Local clock origin. A client sharing a socket cannot time audio on it.
    fn clock_origin(&self) -> Option<std::time::Instant> {
        None
    }
    /// A route/arm confirmation is separate from the recording confirmation.
    fn prepare_print(&self, _setup: isobront_engine::PrintSetup) -> Result<u64, SendError> {
        Err(SendError::Refused(isobront_engine::Refusal::NotConnected))
    }
    /// Only a local owner can couple a confirmed recording to the audio clock.
    /// `question` is the number of the question that was answered with yes.
    fn record_tracker(
        &self,
        _target: isobront_engine::PrintTarget,
        _question: u64,
    ) -> Result<u64, SendError> {
        Err(SendError::Refused(isobront_engine::Refusal::NotConnected))
    }
    /// The question before a recording, the chosen strip, the Mikro, and
    /// where the keyboard plays.
    fn control(&self, _control: Control) -> Result<(), SendError> {
        Err(SendError::Refused(isobront_engine::Refusal::NotConnected))
    }
    /// What the Tracker of this window says about recording now. Only the
    /// Mikro asks, and it is at the local owner.
    fn pass(&self, _pass: &Pass) {}
    fn state(&self) -> Arc<State>;
    /// Returns the command's number: see [`State::commands`].
    fn send(&self, command: Command) -> Result<u64, SendError>;
}

/// The name of this program's folder wherever the desktop keeps a kind of files.
const FOLDER: &str = "isobront";

/// Directory of the lock and the socket.
pub fn runtime_dir() -> Result<PathBuf, LinkError> {
    if let Some(dir) = earlier::variables("RUNTIME_DIR").next() {
        return Ok(dir.into());
    }
    let base = std::env::var_os("XDG_RUNTIME_DIR").ok_or(LinkError::NoRuntimeDir)?;
    Ok(PathBuf::from(base).join(FOLDER))
}

/// The state is sent this often, even when nothing changed.
const HEARTBEAT: Duration = Duration::from_millis(500);
/// How long the other side of the socket may take.
const PATIENCE: Duration = Duration::from_secs(2);
const SOCKET: &str = "control.sock";
const LOCK: &str = "lock";
/// Locked while a program has the Maschine Mikro open.
const MIKRO_LOCK: &str = "mikro.lock";
/// Locked while a program reads the settings and writes them again.
const SETTINGS_LOCK: &str = "settings.lock";
/// Longest request line: more than a command with the longest song takes.
const LINE_LIMIT: u64 = 8 << 20;

/// One line of JSON to the socket.
#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged)]
enum Request {
    Ask { ask: Question },
    Control(Control),
    Command(Command),
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Question {
    /// The state once.
    State,
    /// The state now and after every change.
    Watch,
    /// Show the existing owner's page. This never touches the transport.
    ShowTracker,
}

/// One line of JSON from the socket.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Response {
    /// The number of the accepted command.
    Ok(u64),
    Tracker(bool),
    State(Box<State>),
    /// The song of the states that follow, which have only its size.
    Song(Arc<Song>),
    Refused(isobront_engine::Refusal),
    Error(String),
}

/// A program that is being started holds every open file of this one for a
/// moment. Tests that start one, or that wait for the last end of a pipe to
/// close, run one at a time.
#[cfg(test)]
pub(crate) fn alone() -> std::sync::MutexGuard<'static, ()> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    ONE.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}
