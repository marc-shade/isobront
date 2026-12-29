//! The commands for songs as text. What was asked for is on the output, and
//! everything else on the error output.
use std::{
    fmt::Display,
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    iter,
    path::{self, Path, PathBuf},
};

use isobront_engine::Song;
use isobront_link::{KitNote, SongFiles, kits_folder};
use isobront_tracker::{
    FACTORY_KIT, JUNGLE, Kit, KitFolder, TRIP_HOP, kit_folders, kit_named, report, sounds,
    text::{self, Fault, Written},
};
use serde::Serialize;

/// More than the longest song takes, as a MIDI file and as text.
const LONGEST: usize = 4 << 20;
/// So many faults are printed.
const SHOWN: usize = 50;

/// Why a command ends early.
pub enum Stop {
    Why(String),
    /// The song text has faults. These lines say which.
    Faults(Vec<String>),
}

impl From<String> for Stop {
    fn from(why: String) -> Self {
        Self::Why(why)
    }
}

/// To the output. A reader that has seen enough ends nothing with an error.
pub fn say(text: &str) -> Result<(), Stop> {
    let mut out = io::stdout().lock();
    match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        Err(why) if why.kind() != io::ErrorKind::BrokenPipe => Err(Stop::Why(format!("the output: {why}"))),
        _ => Ok(()),
    }
}

fn bytes(file: &str) -> Result<Vec<u8>, String> {
    let told = |why| format!("{file}: {why}");
    let mut bytes = Vec::new();
    let open = File::open(file).map_err(told)?;
    open.take(LONGEST as u64 + 1).read_to_end(&mut bytes).map_err(told)?;
    if bytes.len() > LONGEST {
        return Err(format!("{file} is longer than 4 MiB."));
    }
    Ok(bytes)
}

/// `jungle`, `triphop`, a MIDI file with the kit that is noted beside it, or a
/// song text. What there is to note is told on the error output.
pub fn open(name: &str) -> Result<Written, Stop> {
    let built_in = match name {
        "jungle" => Some(JUNGLE),
        "triphop" => Some(TRIP_HOP),
        _ => None,
    };
    let bytes = built_in.map_or_else(|| bytes(name), |song| Ok(song.to_vec()))?;
    if !bytes.starts_with(b"MThd") {
        let read = read(name, &bytes)?;
        read.notes.iter().for_each(|note| eprintln!("{}", noted(name, note)));
        return Ok(read);
    }
    let opened = Song::from_midi(&bytes).map_err(|why| format!("{name}: {why}"))?;
    for change in opened.changes {
        eprintln!("MIDI import: {change}");
    }
    let kit = if built_in.is_some() { None } else { kit_beside(Path::new(name))? };
    Ok(Written { song: opened.song, title: None, kit: kit.map(|kit| (0, kit)), notes: Vec::new() })
}

/// The kit of a song that was saved in this file, as a text names it: by its
/// name in the Kit list, or else by its folder.
fn kit_beside(song: &Path) -> Result<Option<String>, String> {
    let name = song.file_stem().and_then(|name| name.to_str());
    let name = name.filter(|name| SongFiles::check_name(name).is_ok());
    let (Some(name), Some(folder)) = (name, song.parent()) else { return Ok(None) };
    let root = kits_folder();
    Ok(SongFiles::at(folder.to_owned()).kit(name)?.map(|note| match note {
        KitNote::BuiltIn => FACTORY_KIT.to_owned(),
        KitNote::Folder(folder) => {
            let KitFolder { label, path } = KitFolder::named(root.as_deref(), &folder);
            let listed = kit_named(root.as_deref(), &label).is_ok_and(|found| found == Some(path));
            if listed { label } else { folder.display().to_string() }
        }
    }))
}

/// The song of a text, or its faults as they are printed.
fn read(file: &str, bytes: &[u8]) -> Result<Written, Stop> {
    text::read(bytes).map_err(|faults| {
        let line = |Fault { line, why }: &Fault| format!("{file}:{line}: {why}");
        let mut lines: Vec<_> = faults.iter().take(SHOWN).map(line).collect();
        if faults.len() > SHOWN {
            lines.push(format!("{SHOWN} of {} faults are shown.", faults.len()));
        }
        Stop::Faults(lines)
    })
}

/// A song text and nothing else.
fn open_text(file: &str) -> Result<Written, Stop> {
    read(file, &bytes(file)?)
}

fn noted(file: &str, Fault { line, why }: &Fault) -> String {
    format!("{file}:{line}: note: {why}")
}

/// What there is to note where no sound is needed: also that the kit is not
/// there. One that was asked for is in no line of the text.
fn notes(file: &str, read: &Written, asked: Option<&Path>) -> Vec<String> {
    let mut lines = Vec::new();
    let mut notes = read.notes.clone();
    // The built-in kit is always there.
    if (asked.is_some() || read.kit.is_some())
        && let Err(why) = choose(asked, read.kit.as_ref())
    {
        match &read.kit {
            Some((line, _)) if asked.is_none() => notes.push(Fault { line: *line, why }),
            _ => lines.push(format!("note: {why}")),
        }
    }
    notes.sort_by_key(|note| note.line);
    lines.extend(notes.iter().map(|note| noted(file, note)));
    lines
}

/// The kit of a song: its name as the Kit list has it, its folder unless it is
/// the built-in one, and its sounds.
pub struct Chosen {
    pub name: String,
    pub folder: Option<PathBuf>,
    pub kit: Kit,
}

/// The kit that was asked for, else the one in this line of a text, else the
/// built-in one. A folder that is there is taken before a name of the list.
pub fn choose(asked: Option<&Path>, line: Option<&(usize, String)>) -> Result<Chosen, String> {
    let root = kits_folder();
    let line = line.map(|(_, kit)| Path::new(kit));
    let wanted = asked.or(line).unwrap_or(Path::new(FACTORY_KIT));
    let name = wanted.to_string_lossy();
    let folder = if asked.is_some_and(Path::is_dir) {
        Some(path::absolute(wanted).map_err(|why| format!("{name}: {why}"))?)
    } else {
        kit_named(root.as_deref(), &name)?
    };
    let Some(folder) = folder else {
        return Ok(Chosen { name: FACTORY_KIT.to_owned(), folder: None, kit: Kit::default() });
    };
    let kit = Kit::load(&folder).map_err(|why| format!("The kit \"{name}\" was not loaded. {why}"))?;
    Ok(Chosen { name: KitFolder::named(root.as_deref(), &folder).label, folder: Some(folder), kit })
}

/// "4 bars at 120 BPM, 8 of 4096 events."
fn size(song: &Song) -> String {
    let bars = if song.bars() == 1 { "bar" } else { "bars" };
    format!("{} {bars} at {} BPM, {} of 4096 events.", song.bars(), song.bpm(), song.events().len())
}

/// A song in the text form.
pub fn text(name: &str) -> Result<(), Stop> {
    let Written { song, title, kit, .. } = open(name)?;
    let kit = kit.map(|(_, kit)| kit);
    let text = text::write(&song, title.as_deref(), kit.as_deref())?;
    let strikes = song.events().iter().filter(|event| event.key().is_some_and(|(_, velocity)| velocity > 0));
    match song.events().len() - 2 * strikes.count() {
        0 => {}
        1 => eprintln!("1 event that is no note is left out of the text."),
        n => eprintln!("{n} events that are no notes are left out of the text."),
    }
    say(&text)
}

/// Whether a song text is valid, and what is wrong in which line.
pub fn check(file: &str, kit: Option<&Path>) -> Result<(), Stop> {
    let read = match open_text(file) {
        Err(Stop::Faults(lines)) => {
            say(&(lines.join("\n") + "\n"))?;
            return Err(Stop::Faults(Vec::new()));
        }
        read => read?,
    };
    let lines = [vec![format!("Valid. {}", size(&read.song))], notes(file, &read, kit)].concat();
    say(&(lines.join("\n") + "\n"))
}

/// A MIDI file of a song text. A file that is there is replaced only with `yes`.
pub fn build(file: &str, out: &Path, yes: bool, kit: Option<&Path>) -> Result<(), Stop> {
    let read = open_text(file)?;
    notes(file, &read, kit).iter().for_each(|note| eprintln!("{note}"));
    let place = out.display();
    let mut how = OpenOptions::new();
    how.write(true).create(yes).truncate(yes).create_new(!yes);
    how.open(out).and_then(|mut file| file.write_all(&read.song.to_midi())).map_err(|why| {
        if why.kind() == io::ErrorKind::AlreadyExists {
            return format!("{place} is there already. Add --yes to replace it.");
        }
        format!("{place}: {why}")
    })?;
    say(&format!("{place}: {}\n", size(&read.song)))
}

/// Puts the song of a text into the library, with its kit. A song that is
/// there is replaced only with `yes`.
pub fn save(file: &str, name: Option<&str>, yes: bool, kit: Option<&Path>) -> Result<(), Stop> {
    let read = open_text(file)?;
    read.notes.iter().for_each(|note| eprintln!("{}", noted(file, note)));
    let name = name.or(read.title.as_deref());
    let name =
        name.ok_or("The song has no name. Add a line \"title NAME\" or use --name NAME.".to_owned())?;
    let kit = choose(kit, read.kit.as_ref())?;
    let note = kit.folder.map_or(KitNote::BuiltIn, KitNote::Folder);
    if note.line().is_none() {
        let why = "The folder of the kit is not one line of text, so the library cannot note it.";
        return Err(Stop::Why(why.to_owned()));
    }
    let files = SongFiles::open()?;
    if !yes && files.holds(name) {
        return Err(Stop::Why(format!("Another song is saved as {name}. Add --yes to replace it.")));
    }
    let path = files.save(name, &read.song, false)?;
    let path = path.display();
    files.note_kit_or_none(name, &note).map_err(|why| format!("Saved {path}. {why}"))?;
    say(&format!("Saved {path} with the kit {}.\n", kit.name))
}

/// What was measured, as a text or as one JSON value.
fn told(measured: &(impl Display + Serialize), json: bool) -> Result<(), Stop> {
    if !json {
        return say(&measured.to_string());
    }
    let value = serde_json::to_string(measured).map_err(|why| why.to_string())?;
    say(&(value + "\n"))
}

/// A song in numbers.
pub fn report(song: &str, asked: Option<&Path>, json: bool) -> Result<(), Stop> {
    let read = open(song)?;
    let Chosen { name, kit, .. } = choose(asked, read.kit.as_ref())?;
    told(&report::report(&read.song, &kit, &name)?, json)
}

/// The names of the Kit list, which a song can have as its kit.
pub fn kits() -> Result<(), Stop> {
    let folders = kits_folder().map(|root| kit_folders(&root)).unwrap_or_default();
    let names = iter::once(FACTORY_KIT).chain(folders.iter().map(|kit| kit.label.as_str()));
    say(&names.map(|name| format!("{name}\n")).collect::<String>())
}

/// The sounds of a kit in numbers.
pub fn kit(asked: Option<&Path>, json: bool) -> Result<(), Stop> {
    let Chosen { name, kit, .. } = choose(asked, None)?;
    told(&sounds::sounds(&kit, &name)?, json)
}
