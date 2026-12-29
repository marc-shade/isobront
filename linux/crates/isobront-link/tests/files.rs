use isobront_link::{JoyFile, KitNote, RouteFiles};
use isobront_proto::{JoyLoad, JoyMap, Routes, Strip};
use std::fs;

fn routes(bus: u8) -> Routes {
    let mut routes = Routes::default();
    routes.set(bus, Strip::Track(3), true);
    routes
}

#[test]
fn routing_files_keep_the_one_before() {
    let folder = std::env::temp_dir().join(format!("isobront-files-{}", std::process::id()));
    let files = RouteFiles::at(folder.join("routing"));
    assert_eq!(files.names(), Ok(vec![]), "no folder yet");
    files.save("Live set", &routes(1), 16).unwrap();
    let path = files.save("Live set", &routes(2), 16).unwrap();
    files.save("Live set", &routes(3), 16).unwrap();
    files.save("drums", &routes(4), 16).unwrap();
    assert_eq!(files.names(), Ok(vec!["drums".into(), "Live set".into()]));
    assert_eq!(files.load("Live set"), Ok(routes(3)));
    assert_eq!(RouteFiles::read(&path.with_extension("bak")), Ok(routes(2)));
    assert_eq!(fs::read_dir(files.folder()).unwrap().count(), 3, "nothing else is left behind");

    // The computer stopped in the middle of an earlier save.
    fs::write(path.with_extension("bak.new"), "").unwrap();
    files.save("Live set", &routes(3), 16).unwrap();
    assert_eq!(fs::read_dir(files.folder()).unwrap().count(), 3);

    // Every routing from before a restore stays, but each only once.
    for (bus, name) in [(5, "Before restore 1"), (6, "Before restore 2"), (5, "Before restore 1")] {
        assert_eq!(files.save_before_restore(&routes(bus), 16).as_deref(), Ok(name));
        assert_eq!(files.load(name), Ok(routes(bus)));
    }

    for bad in ["", "..", ".hidden", "a/b", " a", "a\n", &"x".repeat(61)] {
        assert!(files.save(bad, &routes(1), 16).is_err(), "{bad:?}");
        assert!(files.load(bad).is_err(), "{bad:?}");
    }
    assert!(files.load("none").unwrap_err().contains("none.syx"));
    fs::write(&path, [0; 2000]).unwrap();
    assert!(files.load("Live set").unwrap_err().contains("not a"));

    // A folder that cannot be written loses nothing.
    let file = folder.join("file");
    fs::write(&file, "").unwrap();
    assert!(RouteFiles::at(file).save("x", &routes(1), 16).is_err());
    fs::remove_dir_all(&folder).unwrap();
}

/// Other programs write "Demo.Mid" and the like.
#[test]
fn a_song_is_found_whatever_the_case_of_its_ending() {
    let dir = std::env::temp_dir().join(format!("isobront-song-files-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let song: isobront_engine::Song =
        serde_json::from_str(r#"{"bars": 3, "bpm": 77, "events": []}"#).unwrap();
    std::fs::write(dir.join("Demo.Mid"), song.to_midi()).unwrap();
    let files = isobront_link::SongFiles::at(dir.clone());
    assert_eq!(files.names().unwrap(), ["Demo"]);
    assert_eq!(files.load("Demo").unwrap().0.song, song);
    // Saved again, it stays one file.
    assert_eq!(files.save("Demo", &song, true).unwrap(), dir.join("Demo.Mid"));
    assert_eq!(files.names().unwrap(), ["Demo"]);
    assert!(dir.join("Demo.bak").exists() && !dir.join("Demo.mid").exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

fn song(bars: u16, events: &[[u32; 4]]) -> isobront_engine::Song {
    serde_json::from_value(serde_json::json!({ "bars": bars, "bpm": 100, "events": events })).unwrap()
}

/// A song can be refused for its name before there is anything to save.
#[test]
fn a_name_is_checked_by_the_rule_that_saves() {
    let dir = std::env::temp_dir().join(format!("isobront-song-files-{}-names", std::process::id()));
    let files = isobront_link::SongFiles::at(dir.clone());
    for bad in ["", "..", ".hidden", "a/b", " a", "a\n", &"x".repeat(61)] {
        let why = isobront_link::SongFiles::check_name(bad).unwrap_err();
        assert_eq!(files.save(bad, &song(2, &[]), false), Err(why), "{bad:?}");
    }
    assert!(!dir.exists(), "a refused name leaves nothing behind");
    for good in ["Night bus", &"x".repeat(60), "a.b", "\u{e9}t\u{e9}"] {
        assert_eq!(isobront_link::SongFiles::check_name(good), Ok(()), "{good:?}");
        files.save(good, &song(2, &[]), false).unwrap();
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The window and another program can save the same song at one moment.
#[test]
fn songs_saved_at_the_same_time_are_whole() {
    let dir = std::env::temp_dir().join(format!("isobront-song-files-{}-together", std::process::id()));
    let songs: Vec<_> = (1..=4u16)
        .map(|n| song(n, &(0..2000).map(|i| [i / 21, 0x90, 60, u32::from(n)]).collect::<Vec<_>>()))
        .collect();
    std::thread::scope(|scope| {
        for song in &songs {
            let files = isobront_link::SongFiles::at(dir.clone());
            scope.spawn(move || {
                for _ in 0..25 {
                    files.save("Same", song, true).unwrap();
                }
            });
        }
    });
    let files = isobront_link::SongFiles::at(dir.clone());
    let whole = |path: std::path::PathBuf| {
        let saved = isobront_link::SongFiles::read(&path).unwrap();
        assert!(saved.own && songs.contains(&saved.song), "{}", path.display());
    };
    whole(dir.join("Same.mid"));
    // The song and what was noted about it are from the same save.
    assert!(files.load("Same").unwrap().1);
    std::fs::rename(dir.join("Same.bak"), dir.join("Before.mid")).unwrap();
    whole(dir.join("Before.mid"));
    let mut left: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
    left.sort();
    assert_eq!(left, ["Before.mid", "Same.mid", "Same.moves"], "nothing half written is left");
    assert_eq!(files.names().unwrap(), ["Before", "Same"]);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A file from another program, or what a keyboard played, can hold
/// controllers that mean a fader here.
#[test]
fn a_song_keeps_that_it_leaves_the_mixer_alone() {
    let dir = std::env::temp_dir().join(format!("isobront-song-files-{}-moves", std::process::id()));
    let files = isobront_link::SongFiles::at(dir.clone());
    let moves = |name: &str| files.load(name).unwrap().1;
    let imported = song(2, &[[0, 0xB0, 7, 1]]);
    assert!(!files.holds("Import"));
    files.save("Import", &imported, false).unwrap();
    assert!(files.holds("Import") && !files.holds("Other"));
    let (opened, may) = files.load("Import").unwrap();
    assert!(opened.own, "the file is one of ours now");
    assert!(!may);
    assert_eq!(files.names().unwrap(), ["Import"]);
    // Saved again, the song from before is still the spare one.
    files.save("Import", &song(3, &[]), false).unwrap();
    assert_eq!(isobront_link::SongFiles::read(&dir.join("Import.bak")).unwrap().song, imported);
    assert!(!moves("Import"));
    // The choice can be taken back, and it is the song's own.
    files.save("Other", &imported, true).unwrap();
    assert!(moves("Other"));
    files.save("Import", &imported, true).unwrap();
    assert!(moves("Import"));
    // Saved without it many times, nothing but the song, the one before and the note is left.
    for bars in 2..6 {
        files.save("Import", &song(bars, &[]), false).unwrap();
    }
    // What is noted has no spare file, also when the song is not there any more.
    fs::remove_file(dir.join("Other.mid")).unwrap();
    files.save("Other", &imported, true).unwrap();
    let mut left: Vec<_> =
        fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    left.sort();
    assert_eq!(left, ["Import.bak", "Import.mid", "Import.moves", "Other.mid", "Other.moves"]);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn what_a_song_may_do_to_the_mixer_belongs_to_that_very_file() {
    let dir = std::env::temp_dir().join(format!("isobront-song-files-{}-bound", std::process::id()));
    let files = isobront_link::SongFiles::at(dir.clone());
    let moves = |name: &str| files.load(name).unwrap().1;
    let (first, second) = (song(2, &[[0, 0xB0, 7, 1]]), song(2, &[[0, 0xB0, 7, 99]]));
    // The first was saved to leave the mixer alone, the second to move it.
    files.save("Take", &first, false).unwrap();
    files.save("Take", &second, true).unwrap();
    assert!(moves("Take"));
    // The first one comes back from the spare file. What was noted is about the second.
    fs::copy(dir.join("Take.bak"), dir.join("Take.mid")).unwrap();
    assert_eq!(
        files.load("Take").unwrap(),
        (isobront_link::SongFiles::read(&dir.join("Take.bak")).unwrap(), false)
    );
    // The same when another program writes the file.
    files.save("Take", &second, true).unwrap();
    assert!(moves("Take"));
    fs::write(dir.join("Take.mid"), first.to_midi()).unwrap();
    assert!(!moves("Take"));

    // Without any note: ours from the Atari's disk may, another program's file may not.
    fs::write(dir.join("SONG1.MID"), first.to_midi()).unwrap();
    assert!(moves("SONG1"));
    let mut foreign = first.to_midi();
    foreign[13] = 96;
    fs::write(dir.join("Foreign.mid"), &foreign).unwrap();
    let (opened, may) = files.load("Foreign").unwrap();
    assert!(!opened.own && !may);
    // A note of the version before this one still counts.
    fs::write(dir.join("SONG1.nomoves"), "").unwrap();
    assert!(!moves("SONG1"));
    files.save("SONG1", &first, true).unwrap();
    assert!(moves("SONG1") && !dir.join("SONG1.nomoves").exists());

    // A note that cannot be written leaves the song as it was, and the mixer alone.
    files.save("Take", &first, true).unwrap();
    fs::remove_file(dir.join("Take.moves")).unwrap();
    fs::create_dir(dir.join("Take.moves")).unwrap();
    assert!(files.save("Take", &second, true).unwrap_err().contains("Take.moves"));
    assert_eq!(files.load("Take").map(|(opened, may)| (opened.song, may)), Ok((first.clone(), false)));
    std::fs::remove_dir_all(&dir).unwrap();
}

fn left_in(dir: &std::path::Path) -> Vec<String> {
    let mut left: Vec<_> =
        fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    left.sort();
    left
}

/// A song notes the kit it was made with, in a file of its own beside it.
#[test]
fn a_song_keeps_the_kit_it_was_saved_with() {
    let dir = std::env::temp_dir().join(format!("isobront-song-files-{}-kit", std::process::id()));
    let files = isobront_link::SongFiles::at(dir.clone());
    let bright = KitNote::Folder("/kits/Bright One".into());
    files.save("Night", &song(2, &[]), false).unwrap();
    assert_eq!(files.kit("Night"), Ok(None));
    files.note_kit("Night", Some(&bright)).unwrap();
    assert_eq!(files.kit("Night"), Ok(Some(bright.clone())));
    // The form of the file is fixed: a note of another version is understood.
    let written = || fs::read_to_string(dir.join("Night.kit")).unwrap();
    const WHAT: &str = "The kit that the song beside this file was saved with.\n";
    assert_eq!(written(), format!("folder /kits/Bright One\n{WHAT}"));
    // A program that knows no kit saves the song: the note stays.
    files.save("Night", &song(3, &[]), false).unwrap();
    assert_eq!(files.kit("Night"), Ok(Some(bright.clone())));
    // The note is no song.
    assert_eq!(files.names().unwrap(), ["Night"]);
    assert_eq!(left_in(&dir), ["Night.bak", "Night.kit", "Night.mid", "Night.moves"]);
    // The built-in kit is a note too, and no folder is taken for it.
    files.note_kit("Night", Some(&KitNote::BuiltIn)).unwrap();
    assert_eq!(files.kit("Night"), Ok(Some(KitNote::BuiltIn)));
    assert_eq!(written(), format!("built-in\n{WHAT}"));
    // Only the first line counts, so a later version can say more.
    fs::write(dir.join("Night.kit"), "folder /kits/Bright One\nand more\n").unwrap();
    assert_eq!(files.kit("Night"), Ok(Some(bright.clone())));
    fs::write(dir.join("Night.kit"), "built-in").unwrap();
    assert_eq!(files.kit("Night"), Ok(Some(KitNote::BuiltIn)));
    // A folder as deep as a path can be is read back whole.
    let deep = format!("/kits/{}", "x".repeat(4000));
    for folder in ["built-in", "/kits/ends with a space ", " ", deep.as_str()] {
        let odd = KitNote::Folder(folder.into());
        files.note_kit("Night", Some(&odd)).unwrap();
        assert_eq!(files.kit("Night"), Ok(Some(odd)), "{folder:?}");
    }
    // The file from before that a save keeps is the song's. A note keeps none.
    assert_eq!(fs::read(dir.join("Night.bak")).unwrap(), song(2, &[]).to_midi());
    // A name with a dot in it has a note of its own.
    files.save("Night.v2", &song(2, &[]), false).unwrap();
    files.note_kit("Night.v2", Some(&KitNote::BuiltIn)).unwrap();
    files.note_kit("Night", Some(&bright)).unwrap();
    assert_eq!(files.kit("Night.v2"), Ok(Some(KitNote::BuiltIn)));
    assert_eq!(files.kit("Night"), Ok(Some(bright)));
    files.note_kit("Night.v2", None).unwrap();
    for file in ["Night.v2.mid", "Night.v2.moves"] {
        fs::remove_file(dir.join(file)).unwrap();
    }
    // Taken away, also twice, and nothing else is left of it.
    files.note_kit("Night", None).unwrap();
    assert_eq!(files.kit("Night"), Ok(None));
    files.note_kit("Night", None).unwrap();
    assert_eq!(left_in(&dir), ["Night.bak", "Night.mid", "Night.moves"]);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A song that is saved under another name has the same sounds.
#[test]
fn the_kit_note_goes_with_a_song_to_a_new_name() {
    let dir = std::env::temp_dir().join(format!("isobront-song-files-{}-carry", std::process::id()));
    let files = isobront_link::SongFiles::at(dir.clone());
    let soft = KitNote::Folder("/kits/Soft".into());
    for name in ["A", "Bare", "B"] {
        files.save(name, &song(2, &[]), false).unwrap();
    }
    files.note_kit("A", Some(&soft)).unwrap();
    // B was another song's file, with that song's note.
    files.note_kit("B", Some(&KitNote::BuiltIn)).unwrap();
    files.carry_kit(Some("A"), "B").unwrap();
    assert_eq!(files.kit("B"), Ok(Some(soft.clone())));
    // A song without a note leaves none behind it.
    files.carry_kit(Some("Bare"), "B").unwrap();
    assert_eq!(files.kit("B"), Ok(None));
    // So does a song that never had a name.
    files.note_kit("B", Some(&KitNote::BuiltIn)).unwrap();
    files.carry_kit(None, "B").unwrap();
    assert_eq!(files.kit("B"), Ok(None));
    // Onto itself changes nothing.
    files.carry_kit(Some("A"), "A").unwrap();
    assert_eq!(files.kit("A"), Ok(Some(soft)));
    // The note of a song that cannot be read is not carried as "none".
    fs::write(dir.join("Bare.kit"), "what is this\n").unwrap();
    files.note_kit("B", Some(&KitNote::BuiltIn)).unwrap();
    assert!(files.carry_kit(Some("Bare"), "B").is_err());
    assert_eq!(files.kit("B"), Ok(Some(KitNote::BuiltIn)));
    // Onto itself nothing is read, so such a note stays as it is.
    files.carry_kit(Some("Bare"), "Bare").unwrap();
    assert_eq!(fs::read_to_string(dir.join("Bare.kit")).unwrap(), "what is this\n");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// What a save does with the note. The note of the file from before names a
/// kit that the song does not have, so it must not stay.
#[test]
fn a_note_that_a_save_cannot_write_leaves_none() {
    const STAYS: &str = " The note that was there before stays.";
    let dir = std::env::temp_dir().join(format!("isobront-song-files-{}-ornone", std::process::id()));
    let files = isobront_link::SongFiles::at(dir.clone());
    let soft = KitNote::Folder("/kits/Soft".into());
    for name in ["A", "Bare", "B"] {
        files.save(name, &song(2, &[]), false).unwrap();
    }
    // What can be written is written, as `note_kit` and `carry_kit` do it.
    files.note_kit_or_none("A", &soft).unwrap();
    assert_eq!(files.kit("A"), Ok(Some(soft.clone())));
    files.note_kit("B", Some(&KitNote::BuiltIn)).unwrap();
    files.carry_kit_or_none(Some("A"), "B").unwrap();
    assert_eq!(files.kit("B"), Ok(Some(soft.clone())));
    files.carry_kit_or_none(Some("Bare"), "B").unwrap();
    assert_eq!(files.kit("B"), Ok(None));
    files.note_kit("B", Some(&KitNote::BuiltIn)).unwrap();
    files.carry_kit_or_none(None, "B").unwrap();
    assert_eq!(files.kit("B"), Ok(None));

    // A kit whose folder is no line of text: the note from before goes.
    let bad = KitNote::Folder("/kits/two\nlines".into());
    let why = files.note_kit_or_none("A", &bad).unwrap_err();
    assert!(why.starts_with("The kit of \"A\" is not noted: ") && !why.ends_with(STAYS), "{why}");
    assert_eq!(files.kit("A"), Ok(None));

    // The note of the song that was open cannot be read. It is not carried,
    // and the file that the song replaced loses its own.
    fs::write(dir.join("Bare.kit"), "what is this\n").unwrap();
    files.note_kit("B", Some(&KitNote::BuiltIn)).unwrap();
    let why = files.carry_kit_or_none(Some("Bare"), "B").unwrap_err();
    assert!(why.starts_with("The kit of \"B\" is not noted: ") && why.contains("Bare.kit"), "{why}");
    assert!(!why.ends_with(STAYS), "{why}");
    assert_eq!(files.kit("B"), Ok(None));
    assert_eq!(fs::read_to_string(dir.join("Bare.kit")).unwrap(), "what is this\n", "left alone");
    // Onto itself nothing is read and nothing changes.
    files.carry_kit_or_none(Some("Bare"), "Bare").unwrap();
    assert_eq!(fs::read_to_string(dir.join("Bare.kit")).unwrap(), "what is this\n");

    // What cannot be taken away either is said.
    fs::create_dir(dir.join("B.kit")).unwrap();
    files.note_kit("A", Some(&soft)).unwrap();
    for why in [
        files.note_kit_or_none("B", &soft),
        files.note_kit_or_none("B", &bad),
        files.carry_kit_or_none(Some("A"), "B"),
        files.carry_kit_or_none(Some("Bare"), "B"),
    ] {
        let why = why.unwrap_err();
        assert!(why.starts_with("The kit of \"B\" is not noted: ") && why.ends_with(STAYS), "{why}");
    }
    // A song without a note finds the same thing in its way.
    let why = files.carry_kit_or_none(None, "B").unwrap_err();
    assert!(why.contains("B.kit") && why.ends_with(STAYS), "{why}");
    assert!(dir.join("B.kit").is_dir());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_kit_note_that_cannot_be_written_or_read_says_so() {
    use std::os::unix::ffi::OsStringExt;
    let dir = std::env::temp_dir().join(format!("isobront-song-files-{}-badkit", std::process::id()));
    let files = isobront_link::SongFiles::at(dir.clone());
    files.save("Night", &song(2, &[]), false).unwrap();
    // A note is one line of text.
    let no_text = std::ffi::OsString::from_vec(vec![b'/', b'k', 0xff]);
    for folder in ["/kits/two\nlines".into(), "/kits/two\rlines".into(), no_text, "".into()] {
        let bad = KitNote::Folder(folder.into());
        let why = files.note_kit("Night", Some(&bad)).unwrap_err();
        assert!(why.starts_with("The kit of \"Night\" is not noted: "), "{why}");
        assert_eq!(files.kit("Night"), Ok(None), "nothing was written");
    }
    assert!(files.note_kit("a/b", Some(&KitNote::BuiltIn)).is_err());
    assert!(files.kit("a/b").is_err());
    assert_eq!(left_in(&dir), ["Night.mid", "Night.moves"]);
    // What another program left there is not taken for a kit, nor for none.
    for other in ["what is this\n", "", "folder \n", "folder\n", "built-in and more\n", "folder /a\0b\n"] {
        fs::write(dir.join("Night.kit"), other).unwrap();
        let why = files.kit("Night").unwrap_err();
        assert!(why.contains("Night.kit"), "{other:?}: {why}");
    }
    fs::write(dir.join("Night.kit"), [b'f', b'o', b'l', b'd', b'e', b'r', b' ', b'/', 0xff, b'\n']).unwrap();
    assert!(files.kit("Night").is_err(), "a path that is no text was not written by us");
    // A note that is much too long is not read to its end.
    fs::write(dir.join("Night.kit"), format!("folder /{}\n", "x".repeat(100_000))).unwrap();
    assert!(files.kit("Night").unwrap_err().contains("Night.kit"));
    // A note that the disk does not take says the same as one that is no text.
    fs::remove_file(dir.join("Night.kit")).unwrap();
    fs::create_dir(dir.join("Night.kit")).unwrap();
    let why = files.note_kit("Night", Some(&KitNote::BuiltIn)).unwrap_err();
    assert!(why.starts_with("The kit of \"Night\" is not noted: ") && why.contains("Night.kit"), "{why}");
    // A note that cannot be read, or cannot even be looked at, is not "none":
    // a song would lose its kit without a word.
    assert!(files.kit("Night").unwrap_err().contains("Night.kit"));
    let place = dir.join("no folder");
    fs::write(&place, "x").unwrap();
    assert!(isobront_link::SongFiles::at(place).kit("Night").unwrap_err().contains("Night.kit"));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The steps of a save belong together, so a note waits for whoever writes
/// in the folder: another program, or another window.
#[test]
fn a_kit_note_waits_for_the_writer_in_the_folder() {
    type Change = fn(&isobront_link::SongFiles) -> Result<(), String>;
    let dir = std::env::temp_dir().join(format!("isobront-song-files-{}-kit-waits", std::process::id()));
    let files = isobront_link::SongFiles::at(dir.clone());
    for name in ["A", "B"] {
        files.save(name, &song(2, &[]), false).unwrap();
    }
    files.note_kit("A", Some(&KitNote::BuiltIn)).unwrap();
    let changes: [Change; 4] = [
        |files| files.note_kit("B", Some(&KitNote::BuiltIn)),
        |files| files.note_kit_or_none("B", &KitNote::BuiltIn),
        |files| files.carry_kit(Some("A"), "B"),
        |files| files.carry_kit_or_none(Some("A"), "B"),
    ];
    for (n, change) in changes.into_iter().enumerate() {
        files.note_kit("B", None).unwrap();
        let writer = fs::File::open(&dir).unwrap();
        writer.lock().unwrap();
        std::thread::scope(|scope| {
            let noted = scope.spawn(|| change(&isobront_link::SongFiles::at(dir.clone())));
            std::thread::sleep(std::time::Duration::from_millis(200));
            assert!(!noted.is_finished() && !dir.join("B.kit").exists(), "{n}: the note did not wait");
            writer.unlock().unwrap();
            noted.join().unwrap().unwrap();
        });
        assert_eq!(files.kit("B"), Ok(Some(KitNote::BuiltIn)), "{n}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The window notes the kit while another program saves the song.
#[test]
fn a_song_and_its_kit_note_written_at_the_same_time_are_whole() {
    let dir = std::env::temp_dir().join(format!("isobront-song-files-{}-kit-together", std::process::id()));
    let songs: Vec<_> = (1..=2u16)
        .map(|n| song(n, &(0..2000).map(|i| [i / 21, 0x90, 60, u32::from(n)]).collect::<Vec<_>>()))
        .collect();
    let kits = [KitNote::Folder("/kits/Bright".into()), KitNote::Folder("/kits/Soft".into())];
    std::thread::scope(|scope| {
        for (song, kit) in songs.iter().zip(&kits) {
            let files = isobront_link::SongFiles::at(dir.clone());
            scope.spawn(move || {
                for _ in 0..25 {
                    files.save("Same", song, true).unwrap();
                }
            });
            let files = isobront_link::SongFiles::at(dir.clone());
            scope.spawn(move || {
                for _ in 0..25 {
                    files.note_kit("Same", Some(kit)).unwrap();
                }
            });
        }
    });
    let files = isobront_link::SongFiles::at(dir.clone());
    let (saved, moves) = files.load("Same").unwrap();
    assert!(moves && songs.contains(&saved.song));
    assert!(kits.contains(&files.kit("Same").unwrap().unwrap()));
    assert_eq!(
        left_in(&dir),
        ["Same.bak", "Same.kit", "Same.mid", "Same.moves"],
        "nothing half written is left"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn mix_files_are_the_ataris_and_belong_to_one_recorder() {
    let mix = |first: u8| isobront_proto::Mix {
        levels: std::array::from_fn(|i| first + 6 * i as u8),
        pans: std::array::from_fn(|i| 1 + 8 * i as u8),
    };
    let folder = std::env::temp_dir().join(format!("isobront-mix-files-{}", std::process::id()));
    let files = isobront_link::MixFiles::at(folder.join("mixes"));
    assert_eq!(files.names(), Ok(vec![]), "no folder yet");
    let path = files.save("Rough", &mix(20), 16).unwrap();
    files.save("Rough", &mix(21), 16).unwrap();
    assert_eq!(files.names(), Ok(vec!["Rough".into()]));
    assert_eq!(files.load("Rough", 16), Ok(mix(21)));
    assert_eq!(isobront_link::MixFiles::read(&path.with_extension("bak"), 16), Ok(mix(20)));
    let other = files.load("Rough", 17).unwrap_err();
    assert!(
        other.contains("Rough.syx") && other.ends_with("saved from a recorder with Device ID 17."),
        "{other}"
    );

    // What the Atari wrote for the first of these, from the reference run.
    let atari = "F0 41 10 00 0E 12 02 06 20 14 1A 20 26 2C 32 38 3E 44 4A 50 56 5C 62 68 6E 48 F7 \
                 F0 41 10 00 0E 12 02 06 60 01 09 11 19 21 29 31 39 41 49 51 59 61 69 71 79 48 F7";
    let bytes: Vec<u8> = atari.split(' ').map(|b| u8::from_str_radix(b, 16).unwrap()).collect();
    assert_eq!(fs::read(path.with_extension("bak")).unwrap(), bytes);
    let from_disk = folder.join("VSMIX.SYX");
    fs::write(&from_disk, &bytes).unwrap();
    assert_eq!(isobront_link::MixFiles::read(&from_disk, 16), Ok(mix(20)));
    fs::write(&from_disk, [&bytes[..], &[0]].concat()).unwrap();
    assert!(isobront_link::MixFiles::read(&from_disk, 16).unwrap_err().contains("55 bytes"));

    // Every mix from before a recall stays, but each only once.
    for (first, name) in [(5, "Before recall 1"), (6, "Before recall 2"), (5, "Before recall 1")] {
        assert_eq!(files.save_before_recall(&mix(first), 16).as_deref(), Ok(name));
        assert_eq!(files.load(name, 16), Ok(mix(first)));
    }
    assert!(files.load("none", 16).unwrap_err().contains("none.syx"));
    assert!(files.save("a/b", &mix(1), 16).is_err());
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn the_joystick_map_is_the_ataris_file_and_the_one_before_is_kept() {
    let folder = std::env::temp_dir().join(format!("isobront-files-joy-{}", std::process::id()));
    let _ = fs::remove_dir_all(&folder);
    let file = JoyFile::at(folder.join("joymap.cfg"));
    assert_eq!(file.load(), (JoyMap::STUDIO, JoyLoad::Preset), "no folder yet");
    let (mixer, locators) = (JoyMap::PRESETS[1].1, JoyMap::PRESETS[3].1);
    file.save(&mixer).unwrap();
    assert_eq!(fs::read(file.path()).unwrap(), b"[1,2,3,4,5,8]\r\n");
    assert_eq!(file.load(), (mixer, JoyLoad::Own));
    file.save(&locators).unwrap();
    assert_eq!(file.load(), (locators, JoyLoad::Own));
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 2, "the file and the one before");

    // The newer file is gone: the one kept at the last save is used.
    fs::remove_file(file.path()).unwrap();
    assert_eq!(file.load(), (mixer, JoyLoad::Recovered));
    // A file that is no map is not replaced by the older one, as on the Atari.
    fs::write(file.path(), "[1,2,3").unwrap();
    assert_eq!(file.load(), (JoyMap::STUDIO, JoyLoad::Unreadable));
    fs::write(file.path(), format!("[1,2,3,4,5,8]{}", " ".repeat(200))).unwrap();
    assert_eq!(file.load(), (JoyMap::STUDIO, JoyLoad::Unreadable), "longer than the Atari reads");
    // Something that cannot be read at all is no map either.
    fs::remove_file(file.path()).unwrap();
    fs::create_dir(file.path()).unwrap();
    assert_eq!(file.load(), (JoyMap::STUDIO, JoyLoad::Unreadable));
    fs::remove_dir_all(&folder).unwrap();
}

/// The Atari writes the names of its files in capitals.
#[test]
fn the_joystick_map_of_the_ataris_disk_is_read_and_replaced() {
    let folder = std::env::temp_dir().join(format!("isobront-files-joy-atari-{}", std::process::id()));
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();
    let [mixer, transport, locators] = [1, 2, 3].map(|i| JoyMap::PRESETS[i].1);
    fs::write(folder.join("JOYMAP.CFG"), mixer.encode()).unwrap();
    fs::write(folder.join("JOYMAP.BAK"), locators.encode()).unwrap();
    let file = JoyFile::at(folder.join("joymap.cfg"));
    assert_eq!(file.load(), (mixer, JoyLoad::Own));
    fs::rename(folder.join("JOYMAP.CFG"), folder.join("AWAY")).unwrap();
    assert_eq!(file.load(), (locators, JoyLoad::Recovered));
    fs::rename(folder.join("AWAY"), folder.join("JOYMAP.CFG")).unwrap();
    // A save replaces them: the Atari's map is the one kept, and nothing else stays.
    file.save(&transport).unwrap();
    let mut names: Vec<_> = fs::read_dir(&folder).unwrap().map(|entry| entry.unwrap().file_name()).collect();
    names.sort();
    assert_eq!(names, ["joymap.bak", "joymap.cfg"]);
    assert_eq!(file.load(), (transport, JoyLoad::Own));
    assert_eq!(fs::read(folder.join("joymap.bak")).unwrap(), mixer.encode());
    // This program's spelling counts where both are there.
    fs::write(folder.join("JOYMAP.CFG"), locators.encode()).unwrap();
    assert_eq!(file.load(), (transport, JoyLoad::Own));
    file.save(&mixer).unwrap();
    assert_eq!(file.load(), (mixer, JoyLoad::Own));
    assert_eq!(fs::read(folder.join("JOYMAP.CFG")).unwrap(), locators.encode());
    fs::remove_dir_all(&folder).unwrap();
}

/// The folder of the kits comes from the environment of the program, so each
/// case runs in a process of its own.
#[test]
fn the_kits_folder_is_in_the_home_unless_the_variable_names_another() {
    const NAME: &str = "the_kits_folder_is_in_the_home_unless_the_variable_names_another";
    if let Some(expected) = std::env::var_os("ISOBRONT_TEST_KITS_CHILD") {
        let expected = (!expected.is_empty()).then(|| std::path::PathBuf::from(expected));
        assert_eq!(isobront_link::kits_folder(), expected);
        return;
    }
    for (own, home, expected) in [
        (None, Some("/home/user"), "/home/user/Music/Tracker-Kits"),
        (Some("/mnt/kits"), Some("/home/user"), "/mnt/kits"),
        (Some("/mnt/kits"), None, "/mnt/kits"),
        // A folder that does not begin at the root is none.
        (Some("kits"), Some("/home/user"), "/home/user/Music/Tracker-Kits"),
        (Some(""), Some("/home/user"), "/home/user/Music/Tracker-Kits"),
        (None, Some("user"), ""),
        (None, None, ""),
    ] {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child.args(["--exact", NAME]).env("ISOBRONT_TEST_KITS_CHILD", expected);
        child.env_remove("ISOBRONT_KITS_DIR").env_remove("ISOBRONT_KITS_DIR").env_remove("HOME");
        if let Some(own) = own {
            child.env("ISOBRONT_KITS_DIR", own);
        }
        if let Some(home) = home {
            child.env("HOME", home);
        }
        assert!(child.status().unwrap().success(), "{own:?} {home:?}");
    }
}

/// Each place of files, once with this name and once with the one before it.
/// They come from the environment, so each case runs in a process of its own.
#[test]
fn what_the_earlier_name_left_is_still_found() {
    const NAME: &str = "what_the_earlier_name_left_is_still_found";
    if let Ok(expected) = std::env::var("ISOBRONT_TEST_PLACES_CHILD") {
        let places = [
            isobront_link::recordings_folder().unwrap(),
            isobront_link::settings_file().unwrap(),
            isobront_link::JoyFile::open().unwrap().path().into(),
            isobront_link::kits_folder().unwrap(),
            isobront_link::runtime_dir().unwrap(),
        ];
        assert_eq!(places.map(|place| place.display().to_string()).join("\n"), expected);
        return;
    }
    let folder = std::env::temp_dir().join(format!("isobront-places-{}", std::process::id()));
    let home = folder.to_str().unwrap();
    let found = |variables: &[(&str, &str)], expected: [&str; 5]| {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child
            .args(["--exact", NAME])
            .env("ISOBRONT_TEST_PLACES_CHILD", expected.join("\n").replace('~', home));
        for (name, _) in std::env::vars_os() {
            let name = name.to_string_lossy();
            if ["ISOBRONT_", "VS_STUDIO_", "XDG_"].iter().any(|ours| name.starts_with(ours)) {
                child.env_remove(&*name);
            }
        }
        child.env("HOME", home).env("XDG_RUNTIME_DIR", format!("{home}/run")).envs(variables.iter().copied());
        assert!(child.status().unwrap().success(), "{variables:?}");
    };
    let kits = "~/Music/Tracker-Kits";
    let today = [
        "~/.local/share/isobront/recordings",
        "~/.config/isobront/settings.json",
        "~/.config/isobront/joymap.cfg",
        kits,
        "~/run/isobront",
    ];
    found(&[], today);
    // Each folder by itself: a window of today makes its own in the runtime
    // folder, where nothing is kept.
    let make = |folder: &str| fs::create_dir_all(format!("{home}/{folder}")).unwrap();
    make("run/vs-studio");
    make(".local/share/vs-studio");
    let mut half = today;
    half[0] = "~/.local/share/vs-studio/recordings";
    found(&[], half);
    make(".config/vs-studio");
    (half[1], half[2]) = ("~/.config/vs-studio/settings.json", "~/.config/vs-studio/joymap.cfg");
    found(&[], half);
    make(".config/isobront");
    make(".local/share/isobront");
    found(&[], today);

    let earlier = [
        ("VS_STUDIO_DATA_DIR", "/earlier/data"),
        ("VS_STUDIO_CONFIG_DIR", "/earlier/config"),
        ("VS_STUDIO_KITS_DIR", "/earlier/kits"),
        ("VS_STUDIO_RUNTIME_DIR", "/earlier/run"),
    ];
    let named = [
        "/earlier/data/recordings",
        "/earlier/config/settings.json",
        "/earlier/config/joymap.cfg",
        "/earlier/kits",
        "/earlier/run",
    ];
    found(&earlier, named);
    let own = [
        ("ISOBRONT_DATA_DIR", "/own/data"),
        ("ISOBRONT_CONFIG_DIR", "/own/config"),
        ("ISOBRONT_KITS_DIR", "/own/kits"),
        ("ISOBRONT_RUNTIME_DIR", "/own/run"),
    ];
    let named = named.map(|place| place.replace("earlier", "own"));
    found(&[&own[..], &earlier[..]].concat(), named.each_ref().map(String::as_str));
    fs::remove_dir_all(&folder).unwrap();
}
