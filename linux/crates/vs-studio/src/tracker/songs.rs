//! The saved songs on the Tracker page, and the kit that a song was saved
//! with.
use vs_engine::Session;
use vs_link::{KitNote, SongFiles};

/// What is noted for a song that came: its name, and the kit or why the
/// note cannot be read.
pub(super) type Noted = (String, Result<KitNote, String>);

pub(super) struct Songs {
    /// The library that ARRANGE and `vsctl song` have too.
    files: Result<SongFiles, String>,
    /// The number of the song that this window saw last: [`Session::since`].
    seen: u64,
}

impl Default for Songs {
    fn default() -> Self {
        Self::at(SongFiles::open())
    }
}

impl Songs {
    pub fn at(files: Result<SongFiles, String>) -> Self {
        Self { files, seen: 0 }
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
}
