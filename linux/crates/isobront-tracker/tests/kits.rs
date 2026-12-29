//! The kit folders that the Tracker's list names.
use isobront_tracker::{FACTORY_KIT, Kit, KitFolder, kit_folders, kit_named};
use std::{
    ffi::OsStr,
    fs,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("isobront-tracker-{name}-{}", std::process::id()));
    _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// A short sound in a file of this name. Its folders are made too.
fn wave(path: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut file = hound::WavWriter::create(path, spec).unwrap();
    (0..2000).for_each(|i: i32| file.write_sample((i % 100 * 200 - 10000) as i16).unwrap());
    file.finalize().unwrap();
}

#[test]
fn the_list_has_the_kit_folders_of_two_levels_by_name() {
    let root = scratch("kits");
    // Kits: a folder with one lane, a bank one level down, and one more.
    wave(&root.join("B kit/01.wav"));
    wave(&root.join("Night Set/02-Low/08.wav"));
    wave(&root.join("Night Set/01-High/04.wav"));
    wave(&root.join("a flat/03.wav"));
    // No kits: sounds with other names, a lane that does not exist, a
    // folder two levels down, a file beside the folders.
    wave(&root.join("Night Set/Extras/kick.wav"));
    wave(&root.join("Nine/09.wav"));
    wave(&root.join("Nine/00.wav"));
    wave(&root.join("Deep/down/there/01.wav"));
    wave(&root.join("01.wav"));
    fs::create_dir_all(root.join("Empty")).unwrap();
    // A name that is no text could not be kept in the settings.
    wave(&root.join(OsStr::from_bytes(b"No\xfftext")).join("01.wav"));

    let found = kit_folders(&root);
    let labels: Vec<&str> = found.iter().map(|kit| kit.label.as_str()).collect();
    assert_eq!(labels, ["a flat", "B kit", "Night Set / 01-High", "Night Set / 02-Low"]);
    let paths: Vec<&Path> = found.iter().map(|kit| kit.path.as_path()).collect();
    assert_eq!(paths[2], root.join("Night Set/01-High"));
    assert_eq!(paths[1], root.join("B kit"));
    // Each of them is a folder that the Tracker loads.
    for kit in &found {
        Kit::load(&kit.path).unwrap();
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_folder_has_the_name_of_the_list_or_its_own() {
    let root = Path::new("/home/user/Music/Tracker-Kits");
    for (path, with_root, alone) in [
        ("/home/user/Music/Tracker-Kits/Night Set/03-Mid", "Night Set / 03-Mid", "03-Mid"),
        ("/home/user/Music/Tracker-Kits/Flat", "Flat", "Flat"),
        ("/home/user/Music/Tracker-Kits/a/b/c", "a / b / c", "c"),
        // Elsewhere, and the folder of the kits itself.
        ("/media/stick/Loud Room", "Loud Room", "Loud Room"),
        ("/home/user/Music/Tracker-Kits", "Tracker-Kits", "Tracker-Kits"),
        ("/home/user/Music/Tracker-Kits-2/Flat", "Flat", "Flat"),
        ("/", "/", "/"),
    ] {
        let named = KitFolder::named(Some(root), Path::new(path));
        assert_eq!((named.label.as_str(), named.path.as_path()), (with_root, Path::new(path)));
        assert_eq!(KitFolder::named(None, Path::new(path)).label, alone, "{path}");
    }
    // What is no text has a question mark in its place.
    let path = root.join(OsStr::from_bytes(b"A\xff/No\xfftext"));
    assert_eq!(KitFolder::named(Some(root), &path).label, "A? / No?text");
    assert_eq!(KitFolder::named(None, &path).label, "No?text");
    assert_eq!(KitFolder::named(None, Path::new(OsStr::from_bytes(b"/\xff/.."))).label, "/?/..");
}

#[test]
fn a_folder_that_is_not_there_has_no_kits() {
    let root = scratch("no-kits");
    assert!(kit_folders(&root).is_empty());
    assert!(kit_folders(&root.join("nowhere")).is_empty());
    // A file where the folder should be.
    fs::write(root.join("file"), "x").unwrap();
    assert!(kit_folders(&root.join("file")).is_empty());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_kit_is_found_by_the_name_in_the_list() {
    let root = scratch("named");
    wave(&root.join("Night Set/01-High/04.wav"));
    wave(&root.join("Flat/03.wav"));
    let named = |name: &str| kit_named(Some(&root), name);
    assert_eq!(named("Night Set / 01-High"), Ok(Some(root.join("Night Set/01-High"))));
    let whole = root.join("Flat");
    assert_eq!(named(whole.to_str().unwrap()), Ok(Some(whole.clone())));
    assert_eq!(kit_named(None, whole.to_str().unwrap()), Ok(Some(whole)));
    assert_eq!((named(FACTORY_KIT), kit_named(None, FACTORY_KIT)), (Ok(None), Ok(None)));
    // A name is that of the list, letter for letter, and no way to a folder.
    for name in ["01-High", "flat", "Flat ", "Night Set/01-High", "Night Set", "./Flat", ""] {
        assert_eq!(named(name), Err(format!("The kit \"{name}\" is not in {}.", root.display())));
    }
    let gone = root.join("Gone").display().to_string();
    assert_eq!(named(&gone), Err(format!("The kit \"{gone}\" is not there.")));
    let nowhere = "The kit \"Flat\" cannot be looked for: HOME is not set.";
    assert_eq!(kit_named(None, "Flat"), Err(nowhere.to_owned()));
    fs::remove_dir_all(root).unwrap();
}
