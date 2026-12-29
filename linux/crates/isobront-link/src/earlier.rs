//! Isobront was called VS Studio until December 2026. This is the only place
//! that knows the names of its variables and folders from then, so that what
//! that program left on a computer is still found.

use crate::FOLDER;
use std::{
    env,
    ffi::OsString,
    fs::{File, TryLockError},
    path::{Path, PathBuf},
};

const EARLIER: &str = "vs-studio";
/// How its MIDI ports begin.
pub(crate) const CLIENT: &str = "VS Studio";

/// What the variables of this program with this ending say, the one of today
/// first.
pub(crate) fn variables(ending: &str) -> impl Iterator<Item = OsString> {
    ["ISOBRONT", "VS_STUDIO"].into_iter().filter_map(move |name| env::var_os(format!("{name}_{ending}")))
}

/// The program's folder in `base`. The earlier one is used for as long as it
/// is the only one: `linux/install.sh` gives it the name of today.
pub(crate) fn folder(base: &Path) -> PathBuf {
    let (now, earlier) = (base.join(FOLDER), base.join(EARLIER));
    if earlier.is_dir() && !now.exists() { earlier } else { now }
}

/// Whether a VS Studio that is still open has this lock. Its folder is beside
/// `dir`.
pub(crate) fn holds(dir: &Path, lock: &str) -> bool {
    let file = File::open(dir.with_file_name(EARLIER).join(lock));
    file.is_ok_and(|file| matches!(file.try_lock(), Err(TryLockError::WouldBlock)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    struct Base(PathBuf);

    impl Base {
        fn new(name: &str) -> Self {
            let base = env::temp_dir().join(format!("earlier-{name}-{}", std::process::id()));
            fs::create_dir_all(&base).unwrap();
            Self(base)
        }

        /// The folder that is used, without the base.
        fn used(&self) -> PathBuf {
            folder(&self.0).strip_prefix(&self.0).unwrap().into()
        }
    }

    impl Drop for Base {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn the_earlier_folder_is_used_while_it_is_the_only_one() {
        let base = Base::new("only");
        assert_eq!(base.used(), Path::new("isobront"), "a computer that is new to both");
        let (now, earlier) = (base.0.join("isobront"), base.0.join("vs-studio"));
        fs::create_dir(&earlier).unwrap();
        assert_eq!(base.used(), Path::new("vs-studio"));
        fs::rename(&earlier, &now).unwrap();
        assert_eq!(base.used(), Path::new("isobront"));
        // The installer leaves a link, for paths that begin with it.
        symlink("isobront", &earlier).unwrap();
        assert_eq!(base.used(), Path::new("isobront"));
        fs::remove_file(&earlier).unwrap();
        fs::create_dir(&earlier).unwrap();
        assert_eq!(base.used(), Path::new("isobront"), "both are there");
    }

    /// Someone can have it on another disk.
    #[test]
    fn a_link_to_the_earlier_folder_is_used_unless_it_leads_nowhere() {
        let base = Base::new("link");
        symlink(base.0.join("elsewhere"), base.0.join("vs-studio")).unwrap();
        assert_eq!(base.used(), Path::new("isobront"));
        fs::create_dir(base.0.join("elsewhere")).unwrap();
        assert_eq!(base.used(), Path::new("vs-studio"));
    }

    #[test]
    fn a_lock_of_the_earlier_program_is_noticed_while_that_is_open() {
        let base = Base::new("lock");
        let dir = base.0.join("isobront");
        assert!(!holds(&dir, "lock"), "it never ran");
        fs::create_dir(base.0.join("vs-studio")).unwrap();
        let file = File::create(base.0.join("vs-studio/lock")).unwrap();
        assert!(!holds(&dir, "lock"), "it was closed");
        file.lock().unwrap();
        assert!(holds(&dir, "lock"));
        assert!(!holds(&dir, "mikro.lock"));
        drop(file);
        assert!(!holds(&dir, "lock"), "it is closed again");
    }
}
