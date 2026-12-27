//! A whole Tracker song as one text, the form in which a person or an agent
//! writes it: a head, patterns of one bar, and the order in which they play.
//!
//! Its notes are those that a click on the page writes ([`Step::strikes`]), so
//! the page can edit every cell of a song that came from a text.
use std::str;

use vs_engine::{Event, Song, TEMPI, TICKS_PER_BAR, key_named};

use crate::{LANES, Step};

/// What is wrong or to be noted, and in which line, counted from 1.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fault {
    pub line: usize,
    pub why: String,
}

/// A song as its text says it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Written {
    pub song: Song,
    pub title: Option<String>,
    /// The kit, and the line that names it.
    pub kit: Option<(usize, String)>,
    /// What is no fault and likely a mistake.
    pub notes: Vec<Fault>,
}

/// The song of a text, or every fault that was found, in the order of the
/// lines.
pub fn read(text: &[u8]) -> Result<Written, Vec<Fault>> {
    let mut reader = Reader::default();
    for (index, bytes) in text.split(|byte| *byte == b'\n').enumerate() {
        let line = index + 1;
        let Ok(text) = str::from_utf8(bytes) else {
            reader.fault(line, UNCLEAR);
            break;
        };
        let text = text.strip_suffix('\r').unwrap_or(text).trim_matches(BLANKS);
        if !text.is_empty() && !text.starts_with('#') && !reader.line(line, text) {
            break;
        }
    }
    reader.finish()
}

const UNCLEAR: &str = "this line is not understood.";
/// What parts the words of a line.
const BLANKS: [char; 2] = [' ', '\t'];
/// The lane whose keys are slices.
const BREAK: usize = 3;
const ROWS: usize = 16;

/// A cell with a note, and where it stands.
struct Filled {
    row: usize,
    lane: usize,
    step: Step,
}

/// A pattern: one bar of some lanes.
struct Part<'t> {
    name: &'t str,
    lanes: Vec<usize>,
    rows: usize,
    cells: Vec<Filled>,
}

/// Bars of the order, counted from 1, and the patterns that play there.
struct Bars {
    from: u16,
    to: u16,
    parts: Vec<usize>,
}

#[derive(Default)]
struct Reader<'t> {
    faults: Vec<Fault>,
    begun: bool,
    title: Option<String>,
    tempo: Option<u16>,
    kit: Option<(usize, String)>,
    parts: Vec<Part<'t>>,
    /// The last pattern still takes rows.
    open: bool,
    order: Option<usize>,
    bars: Vec<Bars>,
}

impl<'t> Reader<'t> {
    fn fault(&mut self, line: usize, why: impl Into<String>) {
        self.faults.push(Fault { line, why: why.into() });
    }

    /// Takes a line that means something. False when nothing below it is read.
    fn line(&mut self, line: usize, text: &'t str) -> bool {
        let (word, rest) = first(text);
        if !self.begun {
            self.begun = word == "vs-tracker-song" && rest == "1";
            if !self.begun {
                self.fault(line, UNCLEAR);
            }
            return self.begun;
        }
        if self.order.is_some() {
            self.play(line, word, rest);
            return true;
        }
        let head = ["title", "tempo", "kit", "pattern", "order"].contains(&word);
        self.open &= !head;
        match word {
            "title" => self.title = Some(rest.to_owned()),
            "tempo" => match number(rest).filter(|tempo| TEMPI.contains(tempo)) {
                Some(tempo) => self.tempo = Some(tempo),
                None => self.fault(line, UNCLEAR),
            },
            "kit" => self.kit = Some((line, rest.to_owned())),
            "pattern" => self.pattern(line, rest),
            "order" => self.order = Some(line),
            _ if self.open => self.row(line, word, rest),
            _ => self.fault(line, UNCLEAR),
        }
        true
    }

    fn pattern(&mut self, line: usize, text: &'t str) {
        let mut names = words(text);
        let name = names.next().unwrap_or_default();
        let lanes = match names.next() {
            None => Some((0..LANES.len()).collect()),
            Some("lanes") => names.map(|name| LANES.iter().position(|lane| *lane == name)).collect(),
            Some(_) => None,
        };
        match lanes {
            Some(lanes) => self.parts.push(Part { name, lanes, rows: 0, cells: Vec::new() }),
            None => self.fault(line, UNCLEAR),
        }
        self.open = true;
    }

    fn row(&mut self, line: usize, word: &str, rest: &str) {
        let Some(part) = self.parts.last_mut() else { return };
        part.rows += 1;
        let mut understood = number(word) == Some(part.rows) && part.rows <= ROWS;
        let cells: Vec<_> = words(rest).collect();
        understood &= cells.len() == part.lanes.len();
        for (cell, lane) in cells.iter().zip(&part.lanes) {
            match step(cell, *lane) {
                Ok(Some(step)) => part.cells.push(Filled { row: part.rows - 1, lane: *lane, step }),
                Ok(None) => {}
                Err(_) => understood = false,
            }
        }
        if !understood {
            self.fault(line, UNCLEAR);
        }
    }

    /// A line of the order: bars, and what plays in them.
    fn play(&mut self, line: usize, word: &str, rest: &str) {
        let (from, to) = word.split_once('-').unwrap_or((word, word));
        let next = self.bars.last().map_or(1, |bars| bars.to + 1);
        let bars = number(from).zip(number(to)).filter(|(from, to)| *from == next && from <= to);
        let parts = match rest {
            "." => Some(Vec::new()),
            _ => rest
                .split('+')
                .map(|name| self.parts.iter().position(|part| part.name == name.trim_matches(BLANKS)))
                .collect(),
        };
        match bars.zip(parts) {
            Some(((from, to), parts)) => self.bars.push(Bars { from, to, parts }),
            None => self.fault(line, UNCLEAR),
        }
    }

    fn finish(self) -> Result<Written, Vec<Fault>> {
        let Self { mut faults, title, tempo, kit, parts, order, bars, .. } = self;
        let (Some(bpm), Some(order), true) = (tempo, order, faults.is_empty()) else {
            faults.push(Fault { line: 1, why: UNCLEAR.to_owned() });
            return Err(faults);
        };
        let mut events = Vec::new();
        for Bars { from, to, parts: playing } in &bars {
            for bar in *from..=*to {
                for Filled { row, lane, step } in playing.iter().flat_map(|part| &parts[*part].cells) {
                    let at = u32::from(bar - 1) * TICKS_PER_BAR + 6 * *row as u32;
                    for note in step.strikes(at, *lane as u8).into_iter().flatten() {
                        let (on, off) = (0x90 | note.channel, 0x80 | note.channel);
                        events.push(Event { tick: note.start, status: on, a: note.key, b: note.velocity });
                        let end = note.start + note.length;
                        events.push(Event { tick: end, status: off, a: note.key, b: 0 });
                    }
                }
            }
        }
        // At one tick the releases come first, as in the built-in songs.
        events.sort_unstable_by_key(|e| (e.tick, e.status, e.a, e.b));
        let bars = bars.last().map_or(0, |bars| bars.to);
        serde_json::from_value(serde_json::json!({ "bars": bars, "bpm": bpm, "events": events }))
            .map(|song| Written { song, title, kit, notes: Vec::new() })
            .map_err(|why| vec![Fault { line: order, why: why.to_string() }])
    }
}

/// The first word of a line, and the rest without spaces at its ends.
fn first(text: &str) -> (&str, &str) {
    let (word, rest) = text.split_once(BLANKS).unwrap_or((text, ""));
    (word, rest.trim_matches(BLANKS))
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(BLANKS).filter(|word| !word.is_empty())
}

/// Digits and nothing else.
fn number<N: str::FromStr>(text: &str) -> Option<N> {
    text.bytes().all(|b| b.is_ascii_digit()).then(|| text.parse().ok()).flatten()
}

/// What a cell says: a dot is nothing, else a key with its options.
fn step(cell: &str, lane: usize) -> Result<Option<Step>, String> {
    if cell == "." {
        return Ok(None);
    }
    let end = cell.find(['/', '~', '+', '*']).unwrap_or(cell.len());
    let (key, mut options) = cell.split_at(end);
    let slice = |sign, first| {
        key.strip_prefix(sign).and_then(number::<u8>).filter(|n| (1..=16).contains(n)).map(|n| first + n - 1)
    };
    let slice = slice('S', 60).or_else(|| slice('R', 76)).filter(|_| lane == BREAK);
    let mut step = Step { key: slice.or_else(|| key_named(key)).ok_or(UNCLEAR)?, ..Step::brush(lane) };
    while let Some(sign) = options.chars().next() {
        let rest = &options[1..];
        let end = rest.find(['/', '~', '+', '*']).unwrap_or(rest.len());
        let value = number(&rest[..end]).ok_or(UNCLEAR)?;
        match sign {
            '/' => step.velocity = value,
            '~' => step.gate = value,
            '+' => step.delay = value,
            _ => step.hits = value,
        }
        options = &rest[end..];
    }
    step.strikes(0, 0).map(|_| Some(step))
}
