//! Eight tracker lanes. A pattern is one 4/4 bar in VS Studio's actual MIDI song.
pub mod capture;
mod hdmi;
mod kit;
mod output;
mod render;

use vs_engine::{Note, Song, SongCommand, TICKS_PER_BAR};

pub use hdmi::{HdmiOutput, hdmi_outputs};
pub use kit::Kit;
pub use output::{Device, Playback, Progress, Stage, devices, listen};
pub use render::{Bus, Player, Render, export, tick_frame};

pub const LANES: [&str; 8] = ["Kick", "Snare", "Hats", "Break", "Sub", "Reese", "Keys", "Air"];
pub const ROOTS: [u8; 8] = [60, 60, 60, 60, 29, 41, 53, 65];
pub const JUNGLE: &[u8] = include_bytes!("../../../../tracker/JUNGLE.MID");
pub const TRIP_HOP: &[u8] = include_bytes!("../../../../tracker/TRIPHOP.MID");
pub const RATES: [u32; 3] = [44100, 48000, 32000];
pub type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step {
    pub key: u8,
    pub velocity: u8,
    pub gate: u8,
    pub delay: u8,
    pub hits: u8,
}

impl Step {
    pub fn brush(lane: usize) -> Self {
        Self { key: ROOTS[lane], velocity: 104, gate: 5, delay: 0, hits: 1 }
    }

    pub fn strikes(self, at: u32, lane: u8) -> Result<Vec<Note>> {
        if lane >= 8
            || self.key >= 128
            || !(1..=127).contains(&self.velocity)
            || !(1..=95).contains(&self.gate)
            || self.delay > 5
            || !(1..=3).contains(&self.hits)
        {
            return Err("Note, timing or velocity out of range.".into());
        }
        let gap = 6 / self.hits;
        let (delay, length) = if self.hits > 1 { (0, gap - 1) } else { (self.delay, self.gate) };
        Ok((0..self.hits)
            .map(|i| Note {
                channel: lane,
                key: self.key,
                velocity: self.velocity,
                start: at + u32::from(delay + gap * i),
                length: u32::from(length),
            })
            .collect())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Cell {
    #[default]
    Empty,
    Hit(Step),
    Complex,
}

#[derive(Default)]
pub struct Pattern {
    pub steps: [[Cell; 8]; 16],
}

fn attacks(song: &Song, lane: u8, start: u32, end: u32) -> Vec<Note> {
    song.notes(lane, start, end).into_iter().filter(|n| n.start >= start).collect()
}

impl Pattern {
    pub fn read(song: &Song, bar: u16) -> Self {
        let mut p = Self::default();
        let base = u32::from(bar) * TICKS_PER_BAR;
        for lane in 0..8 {
            let notes = attacks(song, lane, base, base + TICKS_PER_BAR);
            for group in notes.chunk_by(|a, b| a.start / 6 == b.start / 6) {
                let n = group[0];
                let tick = n.start / 6 * 6;
                let step = Step {
                    key: n.key,
                    velocity: n.velocity,
                    gate: n.length.min(255) as u8,
                    delay: (n.start - tick) as u8,
                    hits: group.len().min(255) as u8,
                };
                let cell = if step.strikes(tick, lane).is_ok_and(|notes| notes == group)
                    && group.iter().all(|n| has_release(song, n))
                {
                    Cell::Hit(step)
                } else {
                    Cell::Complex
                };
                p.steps[((tick - base) / 6) as usize][lane as usize] = cell;
            }
        }
        p
    }
}

// Arrange treats a repeated strike or the song end as an implicit release.
// Tracker edits only explicit note pairs, just like the Atari program.
fn has_release(song: &Song, n: &Note) -> bool {
    let events = song.events();
    let at = events.partition_point(|e| e.tick <= n.start);
    events[at..]
        .iter()
        .find(|e| e.channel() == n.channel && e.key().is_some_and(|(k, _)| k == n.key))
        .is_some_and(|e| e.tick == n.start + n.length && e.key() == Some((n.key, 0)))
}

/// Build one undoable sequencer edit. Protect chords and unrelated MIDI.
pub fn edit(song: &Song, bar: u16, row: usize, lane: usize, set: Option<Step>) -> Result<SongCommand> {
    if lane >= 8 || row >= 16 || bar >= song.bars() {
        return Err("Outside the song.".into());
    }
    if Pattern::read(song, bar).steps[row][lane] == Cell::Complex {
        return Err("Complex cell. Edit its individual notes in Arrange.".into());
    }
    let at = u32::from(bar) * TICKS_PER_BAR + row as u32 * 6;
    let remove = attacks(song, lane as u8, at, at + 6);
    let add = match set {
        Some(step) => step.strikes(at, lane as u8)?,
        None => vec![],
    };
    if let (Some(first), Some(last)) = (add.first(), add.last()) {
        let end = last.start + last.length;
        if end >= song.end() {
            return Err("Shorten the last gate before the end of the song.".into());
        }
        if song
            .notes(lane as u8, first.start, end + 1)
            .iter()
            .any(|n| n.key == first.key && !(at..at + 6).contains(&n.start))
        {
            return Err("This key would overlap another note.".into());
        }
    }
    if song.events().len().saturating_sub(2 * remove.len()) + 2 * add.len() > 4096 {
        return Err("Tracker limit is 4096 MIDI events on the Atari.".into());
    }
    if remove == add {
        return Err("Cell unchanged.".into());
    }
    Ok(SongCommand::Notes { remove, add })
}
