//! A whole Tracker song as one text, the form in which a person or an agent
//! writes it: a head, patterns of one bar, and the order in which they play.
//!
//! Its notes are those that a click on the page writes ([`Step::strikes`]), so
//! the page can edit every cell of a song that came from a text. What is wrong
//! in a text is said with its line and with what is allowed there, because the
//! one who mends it may see no more than that.
use std::{collections::BTreeMap, str};

use isobront_engine::{Event, Note, Song, TEMPI, TICKS_PER_BAR, key_name, key_named};
use isobront_link::SongFiles;

use crate::{Cell, LANES, Pattern, Step};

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
    for line in text.strip_suffix(b"\n").unwrap_or(text).split(|byte| *byte == b'\n') {
        reader.line += 1;
        if !reader.take(line) {
            return Err(reader.told());
        }
    }
    reader.finish()
}

/// The song in the text form. An error says what the text cannot hold, and
/// where.
pub fn write(song: &Song, title: Option<&str>, kit: Option<&str>) -> Result<String, String> {
    if let Some(why) = song.too_big_for_atari() {
        return Err(why);
    }
    let bars = patterns_of(song)?;
    let mut text = format!("{} 1\n", MARKS[0]);
    let tempo = song.bpm().to_string();
    for (head, rest) in HEADS.into_iter().zip([title, Some(&*tempo), kit]) {
        if let Some(rest) = rest {
            text += &format!("{head} {rest}\n");
        }
    }
    // The first bar of each pattern, and the bars from one change to the next.
    let mut first: Vec<usize> = Vec::new();
    let mut order = Vec::new();
    let mut from = 0;
    for same in bars.chunk_by(|a, b| a.steps == b.steps) {
        let steps = &same[0].steps;
        let name = if *steps == Pattern::default().steps {
            ".".to_owned()
        } else {
            let known = first.iter().copied().find(|bar| bars[*bar].steps == *steps);
            let bar = known.unwrap_or(from);
            if known.is_none() {
                first.push(bar);
            }
            format!("bar{}", bar + 1)
        };
        let to = from + same.len();
        let numbers = if same.len() == 1 { to.to_string() } else { format!("{}-{to}", from + 1) };
        order.push(vec![numbers, name]);
        from = to;
    }
    for bar in first {
        text += &format!("\npattern bar{}{}", bar + 1, written(&bars[bar]));
    }
    Ok(text + "\norder\n" + &columns(&order))
}

/// What parts the words of a line.
const BLANKS: [char; 2] = [' ', '\t'];
/// The lines that stand once above the order, and what a cell can say behind
/// its key.
const HEADS: [&str; 3] = ["title", "tempo", "kit"];
const SIGNS: [char; 4] = ['/', '~', '+', '*'];
const LONGEST_NAME: usize = 24;
const ROWS: usize = 16;
/// What the Tracker holds.
const BARS: u32 = 128;
const EVENTS: usize = 4096;
/// The lane whose keys are slices: 60 and up forward, 76 and up backwards.
const BREAK: usize = 3;
const FORWARD: u8 = 60;
const BACKWARDS: u8 = 76;
const SLICES: u8 = 16;
/// So many things are named in one sentence, and then the number of the rest.
const NAMED: usize = 20;

/// A cell with a note, where it stands, and its strikes from the start of a bar.
struct Filled<'t> {
    line: usize,
    text: &'t str,
    row: usize,
    lane: usize,
    strikes: Vec<Note>,
}

/// A cell in one bar of the song, from its first strike to its last release.
struct Struck<'a> {
    cell: &'a Filled<'a>,
    bar: u32,
    key: u8,
    start: u32,
    end: u32,
}

/// A pattern: one bar of some lanes.
struct Part<'t> {
    line: usize,
    name: &'t str,
    /// None when they were not understood.
    lanes: Option<Vec<usize>>,
    rows: usize,
    /// One of its rows had not its number.
    astray: bool,
    /// The rows that have another number of cells than there are lanes, by that
    /// number: the line and the row.
    uneven: BTreeMap<usize, Vec<(usize, usize)>>,
    cells: Vec<Filled<'t>>,
    /// The lanes with a cell that is no dot, understood or not.
    used: [bool; LANES.len()],
}

/// Bars of the order, counted from 1, and the patterns that play there.
struct Bars {
    from: u32,
    to: u32,
    parts: Vec<usize>,
}

#[derive(Default)]
struct Reader<'t> {
    /// The line that is read, and the one that begins the song.
    line: usize,
    begun: Option<usize>,
    faults: Vec<Fault>,
    /// The lines of [`HEADS`], and what stands behind their word.
    heads: [Option<(usize, &'t str)>; HEADS.len()],
    parts: Vec<Part<'t>>,
    /// The first pattern of each name.
    names: BTreeMap<&'t str, usize>,
    /// The pattern that takes rows.
    open: Option<Part<'t>>,
    order: Option<usize>,
    bars: Vec<Bars>,
    /// The bar that the next line of the order begins with, when it is known.
    next: Option<u32>,
    /// It was said that the song is too long.
    long: bool,
}

impl<'t> Reader<'t> {
    fn fault(&mut self, why: impl Into<String>) {
        self.faults.push(Fault { line: self.line, why: why.into() });
    }

    fn told(mut self) -> Vec<Fault> {
        if let Some(part) = self.open.take() {
            self.uneven(&part);
        }
        self.faults.sort_by_key(|fault| fault.line);
        self.faults
    }

    /// Takes the next line. False when nothing below it is read.
    fn take(&mut self, line: &'t [u8]) -> bool {
        let Ok(text) = str::from_utf8(line) else {
            self.fault("this line is not UTF-8 text.");
            return false;
        };
        let text = text.strip_suffix('\r').unwrap_or(text).trim_matches(BLANKS);
        if text.is_empty() || text.starts_with('#') {
            return true;
        }
        let (word, rest) = text.split_once(BLANKS).unwrap_or((text, ""));
        let rest = rest.trim_matches(BLANKS);
        if self.begun.is_none() {
            if rest != "1" || !MARKS.contains(&word) {
                self.fault(NO_SONG);
                return false;
            }
            self.begun = Some(self.line);
            return true;
        }
        let head = HEADS.iter().position(|head| *head == word);
        let begins = head.is_some() || word == "pattern" || word == "order";
        if self.order.is_some() {
            if begins {
                self.fault(format!(
                    "\"{word}\" stands below \"order\". The order is the last part of a song."
                ));
            } else {
                self.play(word, rest);
            }
            return !begins;
        }
        if begins {
            self.close();
        }
        match (head, word) {
            (Some(head), _) => self.head(head, rest),
            (_, "pattern") => self.pattern(rest),
            (_, "order") => {
                (self.order, self.next) = (Some(self.line), Some(1));
                if !rest.is_empty() {
                    self.fault(format!(
                        "\"{rest}\" is not understood here. Behind \"order\" stands nothing: its bars are the lines below."
                    ));
                }
            }
            _ => self.row(word, rest),
        }
        true
    }

    fn head(&mut self, head: usize, rest: &'t str) {
        let word = HEADS[head];
        if let Some((line, _)) = self.heads[head] {
            return self.fault(format!("this is the second line \"{word}\". The first is line {line}."));
        }
        self.heads[head] = Some((self.line, rest));
        let why = match word {
            "title" => SongFiles::check_name(rest).err(),
            "tempo" if tempo(rest).is_none() => {
                let (first, last) = (TEMPI.start(), TEMPI.end());
                Some(format!("\"{rest}\" is no tempo. Write a whole number from {first} to {last}."))
            }
            "kit" if rest.is_empty() => {
                Some("the line \"kit\" needs a name from the Kit list or a folder.".to_owned())
            }
            _ => None,
        };
        if let Some(why) = why {
            self.fault(why);
        }
    }

    fn pattern(&mut self, text: &'t str) {
        let mut words = words(text);
        let name = words.next().unwrap_or_default();
        let plain = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_';
        if !(1..=LONGEST_NAME).contains(&name.len()) || !name.bytes().all(plain) {
            self.fault(format!(
                "\"{name}\" is no name for a pattern. Use 1 to {LONGEST_NAME} letters, digits, \"-\" and \"_\"."
            ));
        }
        match self.names.get(name) {
            Some(first) => {
                let line = self.parts[*first].line;
                self.fault(format!("the pattern \"{name}\" is there already, in line {line}."));
            }
            None => _ = self.names.insert(name, self.parts.len()),
        }
        let lanes = match words.next() {
            None => Some((0..LANES.len()).collect()),
            Some("lanes") => self.lanes(words),
            Some(word) => {
                self.fault(format!(
                    "\"{word}\" is not understood here. Behind the name of a pattern stands nothing, or \"lanes\" and its lanes."
                ));
                None
            }
        };
        self.open = Some(Part {
            line: self.line,
            name,
            lanes,
            rows: 0,
            astray: false,
            uneven: BTreeMap::new(),
            cells: Vec::new(),
            used: [false; LANES.len()],
        });
    }

    /// The lanes with these names, when each is one and stands there once.
    fn lanes(&mut self, names: impl Iterator<Item = &'t str>) -> Option<Vec<usize>> {
        let (mut lanes, faults) = (Vec::new(), self.faults.len());
        for name in names {
            match LANES.iter().position(|lane| *lane == name) {
                Some(lane) if lanes.contains(&lane) => self.fault(format!("the lane {name} is named twice.")),
                Some(lane) => lanes.push(lane),
                None => self.no_lane(name),
            }
        }
        if lanes.is_empty() && self.faults.len() == faults {
            self.no_lane("");
        }
        (self.faults.len() == faults).then_some(lanes)
    }

    fn no_lane(&mut self, word: &str) {
        self.fault(format!("\"{word}\" is no lane. The lanes are {}.", LANES.join(" ")));
    }

    /// A line of the pattern that is open: its number, and a cell for each lane.
    fn row(&mut self, word: &str, rest: &'t str) {
        let Some(part) = &mut self.open else {
            return if word.starts_with(|c: char| c.is_ascii_digit()) {
                self.fault(
                    "this row belongs to no pattern: a pattern has 16 rows, 01 to 16, below its line \"pattern NAME\".",
                );
            } else {
                self.fault(format!(
                    "\"{word}\" begins no line of a song. The lines begin with title, tempo, kit, pattern and order."
                ));
            };
        };
        let mut faults = Vec::new();
        part.rows += 1;
        let (row, name) = (part.rows, part.name);
        if !part.astray && (row > ROWS || number(word) != Some(row)) {
            part.astray = true;
            faults.push(format!(
                "this is row {row:02} of the pattern \"{name}\", and the line begins with \"{word}\". Rows go from 01 to {ROWS}."
            ));
        }
        let cells: Vec<_> = words(rest).collect();
        match &part.lanes {
            Some(lanes) if lanes.len() != cells.len() => {
                part.uneven.entry(cells.len()).or_default().push((self.line, row));
            }
            Some(lanes) => {
                for (cell, lane) in
                    cells.into_iter().zip(lanes.iter().copied()).filter(|(cell, _)| !is_empty(cell))
                {
                    part.used[lane] = true;
                    let strikes = |step: Step| step.strikes(6 * (row as u32 - 1), lane as u8);
                    match step(cell, lane).and_then(strikes) {
                        Ok(strikes) => {
                            part.cells.push(Filled { line: self.line, text: cell, row, lane, strikes })
                        }
                        Err(why) => faults.push(format!("{} \"{cell}\": {why}", LANES[lane])),
                    }
                }
            }
            None => {}
        }
        faults.into_iter().for_each(|why| self.fault(why));
    }

    /// The pattern that took rows until here has all of them, or that is told.
    fn close(&mut self) {
        let Some(part) = self.open.take() else { return };
        self.uneven(&part);
        if part.rows != ROWS {
            let (name, rows) = (part.name, counted(part.rows, "row"));
            let why = format!("the pattern \"{name}\" has {rows}. It needs {ROWS}, from 01 to {ROWS}.");
            self.faults.push(Fault { line: part.line, why });
        }
        self.parts.push(part);
    }

    /// Rows with too many or too few cells: one fault for each number of cells.
    fn uneven(&mut self, part: &Part) {
        let lanes: Vec<_> = part.lanes.iter().flatten().map(|lane| LANES[*lane]).collect();
        for (cells, rows) in &part.uneven {
            let mut why = format!(
                "this row has {} for the {} {}. An empty cell is a dot.",
                counted(*cells, "cell"),
                counted(lanes.len(), "lane"),
                lanes.join(" ")
            );
            let more = rows[1..].iter().map(|(_, row)| format!("{row:02}"));
            match more.len() {
                0 => {}
                1 => why += &format!(" The row {} has {cells} too.", named(more, ", ")),
                _ => why += &format!(" The rows {} have {cells} too.", named(more, ", ")),
            }
            self.faults.push(Fault { line: rows[0].0, why });
        }
    }

    /// A line of the order: bars, and what plays in them.
    fn play(&mut self, word: &str, rest: &str) {
        let (from, to) = word.split_once('-').unwrap_or((word, word));
        let bars = bar(from).zip(bar(to)).filter(|(from, to)| from <= to);
        match bars {
            None => {
                self.fault(format!("\"{word}\" is no bar. Write 5, or 5-8 for the first and the last."));
            }
            Some((from, to)) => {
                if let Some(next) = self.next.filter(|next| *next != from) {
                    self.fault(format!("the next bar is {next}, and this line begins with {from}."));
                }
                if to > BARS && !self.long {
                    self.long = true;
                    self.fault(format!("a song has at most {BARS} bars."));
                }
            }
        }
        // A line with a fault is told once: the one below is held against it.
        self.next = bars.map(|(_, to)| to.saturating_add(1));
        let parts = if rest == "." { Vec::new() } else { self.together(rest) };
        self.bars.extend(bars.map(|(from, to)| Bars { from, to, parts }));
    }

    /// The patterns with these names. Two of them have no note in one lane.
    fn together(&mut self, names: &str) -> Vec<usize> {
        let (mut parts, mut unnamed) = (Vec::new(), false);
        let mut owner = [None; LANES.len()];
        for name in names.split('+').map(|name| name.trim_matches(BLANKS)) {
            if name.is_empty() {
                unnamed = true;
                continue;
            }
            let Some(&index) = self.names.get(name) else {
                let all = named(self.names.keys(), ", ");
                let which = if all.is_empty() {
                    "The song has none.".into()
                } else {
                    format!("The patterns are {all}.")
                };
                self.fault(format!("there is no pattern \"{name}\". {which}"));
                continue;
            };
            let used = self.parts[index].used;
            let clash =
                (0..LANES.len()).filter(|lane| used[*lane]).find_map(|lane| Some((lane, owner[lane]?)));
            if let Some((lane, first)) = clash {
                let first: &str = first;
                let lane = LANES[lane];
                self.fault(format!(
                    "\"{first}\" and \"{name}\" both have notes in the lane {lane}. Patterns that play together must not."
                ));
            }
            for (owner, _) in owner.iter_mut().zip(used).filter(|(_, used)| *used) {
                *owner = Some(name);
            }
            parts.push(index);
        }
        if unnamed {
            self.fault("no pattern is named. Write names with \"+\" between them, or a dot for empty bars.");
        }
        parts
    }

    /// The whole song, when every line was understood.
    fn finish(mut self) -> Result<Written, Vec<Fault>> {
        self.close();
        let [title, tempo_line, kit] = self.heads;
        let Some(begun) = self.begun else {
            return Err(vec![Fault { line: 1, why: NO_SONG.to_owned() }]);
        };
        if tempo_line.is_none() {
            self.faults.push(Fault { line: begun, why: "the song has no line \"tempo N\".".to_owned() });
        }
        if self.order.is_none() {
            self.fault("the song has no \"order\". It says which patterns play in which bars.");
        }
        if self.next == Some(1) {
            self.faults
                .extend(self.order.map(|line| Fault { line, why: "the order names no bar.".to_owned() }));
        }
        let bpm = tempo_line.and_then(|(_, text)| tempo(text));
        let (Some(bpm), Some(order), true) = (bpm, self.order, self.faults.is_empty()) else {
            return Err(self.told());
        };
        let last = self.bars.last().map_or(0, |bars| bars.to);
        let struck = self.struck();
        let mut faults = too_long(&struck, (last * TICKS_PER_BAR).saturating_sub(1));
        let mut events = Vec::new();
        for Struck { cell, bar, .. } in &struck {
            for note in &cell.strikes {
                let (on, off) = (0x90 | note.channel, 0x80 | note.channel);
                let start = (bar - 1) * TICKS_PER_BAR + note.start;
                events.push(Event { tick: start, status: on, a: note.key, b: note.velocity });
                events.push(Event { tick: start + note.length, status: off, a: note.key, b: 0 });
            }
        }
        if events.is_empty() {
            faults.push(Fault { line: order, why: "the song has no note.".to_owned() });
        }
        if events.len() > EVENTS {
            let why = format!(
                "the song has {} events, and the Tracker holds {EVENTS}. Each strike is two.",
                events.len()
            );
            faults.push(Fault { line: order, why });
        }
        if !faults.is_empty() {
            return Err(faults);
        }
        // At one tick the releases come first, as in the built-in songs.
        events.sort_unstable_by_key(|e| (e.tick, e.status, e.a, e.b));
        let song = serde_json::from_value(serde_json::json!({ "bars": last, "bpm": bpm, "events": events }))
            .map_err(|why| vec![Fault { line: order, why: why.to_string() }])?;
        let plays = |index| self.bars.iter().any(|bars| bars.parts.contains(&index));
        let silent = self.parts.iter().enumerate().filter(|(index, _)| !plays(*index));
        let note = |part: &Part| Fault {
            line: part.line,
            why: format!("the pattern \"{}\" plays in no bar.", part.name),
        };
        let mut notes: Vec<_> = silent.map(|(_, part)| note(part)).collect();
        notes.extend(self.parts.iter().filter_map(no_slice));
        notes.sort_by_key(|note| note.line);
        Ok(Written {
            song,
            title: title.map(|(_, text)| text.to_owned()),
            kit: kit.map(|(line, text)| (line, text.to_owned())),
            notes,
        })
    }

    /// Every cell in every bar where it plays, by lane and key, then in time.
    fn struck(&self) -> Vec<Struck<'_>> {
        let mut struck = Vec::new();
        for Bars { from, to, parts } in &self.bars {
            for bar in *from..=*to {
                for cell in parts.iter().flat_map(|part| &self.parts[*part].cells) {
                    let at = (bar - 1) * TICKS_PER_BAR;
                    if let (Some(first), Some(last)) = (cell.strikes.first(), cell.strikes.last()) {
                        let (start, end) = (at + first.start, at + last.start + last.length);
                        struck.push(Struck { cell, bar, key: first.key, start, end });
                    }
                }
            }
        }
        struck.sort_unstable_by_key(|struck| (struck.cell.lane, struck.key, struck.start));
        struck
    }
}

/// The cells whose note the page would not take: one that still sounds when
/// its key begins again in the lane, or at the end of the song. Each is told
/// once, with the first bar where it is so.
fn too_long(struck: &[Struck], last: u32) -> Vec<Fault> {
    let mut told = BTreeMap::new();
    for (index, Struck { cell, bar, key, start, end }) in struck.iter().enumerate() {
        let next = struck.get(index + 1).filter(|next| (next.cell.lane, next.key) == (cell.lane, *key));
        let next = next.filter(|next| next.start < *end);
        if next.is_none() && *end <= last {
            continue;
        }
        let (_, more) = told.entry((cell.line, cell.lane, next.is_some())).or_insert_with(|| {
            let what = format!("{} \"{}\" in bar {bar}", LANES[cell.lane], cell.text);
            let why = if let Some(next) = next {
                let key = slice(*key).filter(|_| cell.lane == BREAK).unwrap_or_else(|| key_name(*key));
                let (bar, row, apart) = (next.bar, next.cell.row, next.start - start);
                let (ticks, are) = (counted(apart as usize, "tick"), are(apart));
                format!("{what} still sounds when {key} begins again in bar {bar}, row {row:02}. {ticks} {are} between them.")
            } else {
                let (gate, left) = (counted((end - start) as usize, "tick"), last - start);
                format!("{what}: the gate is {gate}, and {left} {} left in the song there.", are(left))
            };
            (why, 0)
        });
        *more += 1;
    }
    let fault = |((line, ..), (mut why, bars)): ((usize, usize, bool), (String, usize))| {
        if bars > 1 {
            why += &format!(" So also in {}.", counted(bars - 1, "more bar"));
        }
        Fault { line, why }
    };
    told.into_iter().map(fault).collect()
}

/// The sampler plays a slice for every key in the lane Break. One that has no
/// name as a slice is likely a key of the lane beside it.
fn no_slice(part: &Part) -> Option<Fault> {
    let key = |cell: &Filled| cell.strikes[0].key;
    let mut cells = part.cells.iter().filter(|cell| cell.lane == BREAK && slice(key(cell)).is_none());
    let first = cells.next()?;
    let plays = slice(FORWARD + key(first).wrapping_sub(FORWARD) % SLICES)?;
    let mut why = format!("Break \"{}\": this key is no slice. It plays {plays}.", first.text);
    let more = cells.count();
    if more > 0 {
        why += &format!(" So also in {} of the pattern.", counted(more, "more cell"));
    }
    Some(Fault { line: first.line, why })
}

/// The word that a song begins with, and the one from before this program had
/// its name. Behind it stands the version of the form.
const MARKS: [&str; 2] = ["isobront-song", "vs-tracker-song"];

const NO_SONG: &str = "a song begins with the line \"isobront-song 1\".";

/// A dot, or the dots or dashes that an empty cell of another tracker has.
fn is_empty(cell: &str) -> bool {
    ['.', '-'].iter().any(|sign| cell.trim_start_matches(*sign).is_empty())
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(BLANKS).filter(|word| !word.is_empty())
}

/// Digits and nothing else.
fn number<N: str::FromStr>(text: &str) -> Option<N> {
    text.bytes().all(|byte| byte.is_ascii_digit()).then(|| text.parse().ok()).flatten()
}

fn tempo(text: &str) -> Option<u16> {
    number(text).filter(|tempo| TEMPI.contains(tempo))
}

/// A bar, counted from 1. A number with too many digits is a very late one.
fn bar(text: &str) -> Option<u32> {
    let digits = !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    digits.then(|| text.parse().unwrap_or(u32::MAX)).filter(|bar| *bar > 0)
}

/// The patterns of all bars, or why the text cannot hold a note.
fn patterns_of(song: &Song) -> Result<Vec<Pattern>, String> {
    let far = (LANES.len() as u8..16).flat_map(|channel| song.notes(channel, 0, song.end()));
    let far: Vec<_> = far.collect();
    if let Some(first) = far.iter().min() {
        let notes = counted(far.len(), "note");
        let (is, them) = if far.len() == 1 { ("It is", "it") } else { ("The first is", "them") };
        let (bar, channel) = (first.start / TICKS_PER_BAR + 1, first.channel + 1);
        return Err(format!(
            "{notes} on channels 9 to 16 cannot be written as text. {is} in bar {bar} on channel {channel}. Move {them} into lanes 1 to 8 in Arrange."
        ));
    }
    let bars: Vec<_> = (0..song.bars()).map(|bar| Pattern::read(song, bar)).collect();
    let mut places = Vec::new();
    let mut empty = true;
    for (bar, pattern) in (1..).zip(&bars) {
        for (row, cells) in (1..).zip(&pattern.steps) {
            for (lane, cell) in LANES.iter().zip(cells) {
                empty &= *cell == Cell::Empty;
                if *cell == Cell::Complex {
                    places.push(format!("{lane} in bar {bar}, row {row:02}"));
                }
            }
        }
    }
    if empty {
        return Err("The song has no note on lanes 1 to 8.".to_owned());
    }
    if !places.is_empty() {
        let more = places.len().saturating_sub(NAMED);
        places.truncate(NAMED);
        let more = if more > 0 { format!("; and {more} more") } else { String::new() };
        return Err(format!(
            "Cells that the Tracker shows as MULTI cannot be written as text: {}{more}. Edit their notes in Arrange.",
            places.join("; ")
        ));
    }
    Ok(bars)
}

/// What stands behind the name of a pattern: the lanes with a note, when some
/// have none, and the lines below.
fn written(pattern: &Pattern) -> String {
    let used = |lane: &usize| pattern.steps.iter().any(|row| row[*lane] != Cell::Empty);
    let lanes: Vec<_> = (0..LANES.len()).filter(used).collect();
    let names = || lanes.iter().map(|lane| LANES[*lane].to_owned());
    let mut lines = vec![std::iter::once("#".to_owned()).chain(names()).collect::<Vec<_>>()];
    for (row, cells) in (1..).zip(&pattern.steps) {
        let cells = lanes.iter().map(|lane| cell(cells[*lane], *lane));
        lines.push(std::iter::once(format!("{row:02}")).chain(cells).collect());
    }
    let some = lanes.len() < LANES.len();
    let head = if some { format!(" lanes {}", names().collect::<Vec<_>>().join(" ")) } else { String::new() };
    format!("{head}\n{}", columns(&lines))
}

/// The gate of a cell that names none. The delay does not move the end of the
/// note, so the same key may follow in the next row.
fn usual_gate(lane: usize, delay: u8) -> u8 {
    Step::brush(lane).gate.saturating_sub(delay).max(1)
}

/// A cell with what differs from a step that one click writes.
fn cell(cell: Cell, lane: usize) -> String {
    let Cell::Hit(step) = cell else { return ".".to_owned() };
    let brush = Step::brush(lane);
    let mut text = slice(step.key).filter(|_| lane == BREAK).unwrap_or_else(|| key_name(step.key));
    let mut say = |sign, value: u8, usual| {
        if value != usual {
            text += &format!("{sign}{value}");
        }
    };
    say('/', step.velocity, brush.velocity);
    // A roll sets its gate and its delay itself.
    if step.hits == 1 {
        say('~', step.gate, usual_gate(lane, step.delay));
        say('+', step.delay, brush.delay);
    }
    say('*', step.hits, brush.hits);
    text
}

/// Lines whose words stand below each other, two spaces apart.
fn columns(lines: &[Vec<String>]) -> String {
    let widest = |place: usize| lines.iter().map(|line| line[place].len()).max().unwrap_or(0);
    let widths: Vec<_> = (0..lines.first().map_or(0, Vec::len)).map(widest).collect();
    let line = |words: &Vec<String>| {
        let words = words.iter().zip(&widths).map(|(word, width)| format!("{word:<width$}  "));
        words.collect::<String>().trim_end().to_owned() + "\n"
    };
    lines.iter().map(line).collect()
}

/// "1 row", "2 rows".
pub(crate) fn counted(number: usize, what: &str) -> String {
    format!("{number} {what}{}", if number == 1 { "" } else { "s" })
}

/// The verb behind such a number.
fn are(number: u32) -> &'static str {
    if number == 1 { "is" } else { "are" }
}

/// These names, or the first of them and the number of the rest.
fn named(names: impl ExactSizeIterator<Item = impl ToString>, between: &str) -> String {
    let more = names.len().saturating_sub(NAMED);
    let mut names: Vec<_> = names.take(NAMED).map(|name| name.to_string()).collect();
    if more > 0 {
        names.push(format!("and {more} more"));
    }
    names.join(between)
}

/// The name that a slice has on the page: S01 to S16, and R01 to R16 backwards.
fn slice(key: u8) -> Option<String> {
    match key.checked_sub(FORWARD)? {
        n @ 0..SLICES => Some(format!("S{:02}", n + 1)),
        _ => key.checked_sub(BACKWARDS).filter(|n| *n < SLICES).map(|n| format!("R{:02}", n + 1)),
    }
}

/// The key that stands in a cell of this lane.
fn key(text: &str, lane: usize) -> Result<u8, String> {
    if lane != BREAK {
        return key_named(text).ok_or_else(|| {
            format!("\"{text}\" is no key. Keys are written like C4 or F#3, from C-1 to G9.")
        });
    }
    let slices = |sign, first: u8| {
        let number = text.strip_prefix(sign).and_then(number::<u8>);
        number.filter(|n| (1..=SLICES).contains(n)).map(|n| first + n - 1)
    };
    if let Some(key) = slices('S', FORWARD).or_else(|| slices('R', BACKWARDS)) {
        return Ok(key);
    }
    match key_named(text) {
        None => Err(format!(
            "\"{text}\" is no slice. The slices are S01 to S16 forward and R01 to R16 backwards."
        )),
        Some(key) => {
            slice(key).map_or(Ok(key), |name| Err(format!("this key is the slice {name}. Write {name}.")))
        }
    }
}

/// What a cell with a note says: a key, and behind it what differs from a step
/// that one click writes.
fn step(cell: &str, lane: usize) -> Result<Step, String> {
    let (name, mut rest) = cell.split_at(cell.find(SIGNS).unwrap_or(cell.len()));
    let mut step = Step { key: key(name, lane)?, ..Step::brush(lane) };
    let mut said = Vec::new();
    while let Some(sign) = rest.chars().next() {
        if said.contains(&sign) {
            return Err(format!("\"{sign}\" stands twice."));
        }
        said.push(sign);
        let behind = &rest[1..];
        let (text, next) = behind.split_at(behind.find(SIGNS).unwrap_or(behind.len()));
        rest = next;
        let (value, allowed, why) = match sign {
            '/' => (&mut step.velocity, 1..=127, "the velocity goes from 1 to 127."),
            '~' => (&mut step.gate, 1..=95, "the gate goes from 1 to 95 ticks."),
            '+' => (&mut step.delay, 0..=5, "the delay goes from 0 to 5 ticks."),
            _ => (&mut step.hits, 1..=3, "a roll has 1 to 3 hits."),
        };
        *value = number(text).filter(|number| allowed.contains(number)).ok_or(why)?;
    }
    if step.hits > 1 && (said.contains(&'~') || said.contains(&'+')) {
        return Err("a roll has no gate and no delay of its own.".to_owned());
    }
    if !said.contains(&'~') {
        step.gate = usual_gate(lane, step.delay);
    }
    Ok(step)
}
