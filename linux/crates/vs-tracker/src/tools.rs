//! The commands for songs as text. What was asked for is on the output, and
//! everything else on the error output.
use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    path::Path,
};

use vs_engine::Song;
use vs_tracker::{
    JUNGLE, TRIP_HOP,
    text::{self, Fault, Written},
};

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

/// `jungle`, `triphop`, a MIDI file or a song text. What there is to note is
/// told on the error output.
pub fn open(name: &str) -> Result<Written, Stop> {
    let bytes = match name {
        "jungle" => JUNGLE.to_vec(),
        "triphop" => TRIP_HOP.to_vec(),
        _ => bytes(name)?,
    };
    if !bytes.starts_with(b"MThd") {
        let read = read(name, &bytes)?;
        tell(name, &read);
        return Ok(read);
    }
    let opened = Song::from_midi(&bytes).map_err(|why| format!("{name}: {why}"))?;
    for change in opened.changes {
        eprintln!("MIDI import: {change}");
    }
    Ok(Written { song: opened.song, title: None, kit: None, notes: Vec::new() })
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

fn notes(file: &str, read: &Written) -> Vec<String> {
    read.notes.iter().map(|Fault { line, why }| format!("{file}:{line}: note: {why}")).collect()
}

/// The notes on the error output.
fn tell(file: &str, read: &Written) {
    for note in notes(file, read) {
        eprintln!("{note}");
    }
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
pub fn check(file: &str) -> Result<(), Stop> {
    let read = match open_text(file) {
        Err(Stop::Faults(lines)) => {
            say(&(lines.join("\n") + "\n"))?;
            return Err(Stop::Faults(Vec::new()));
        }
        read => read?,
    };
    let lines = [vec![format!("Valid. {}", size(&read.song))], notes(file, &read)].concat();
    say(&(lines.join("\n") + "\n"))
}

/// A MIDI file of a song text. A file that is there is replaced only with `yes`.
pub fn build(file: &str, out: &Path, yes: bool) -> Result<(), Stop> {
    let read = open_text(file)?;
    tell(file, &read);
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
