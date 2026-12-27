//! A song in numbers, for somebody who cannot hear it. It measures what the
//! sampler plays. It does not know whether the song is good.
use crate::{
    Bus, Kit, LANES, Render, Result,
    measure::{Bands, RATE, db, hundredths, percent},
    render::printable,
    sounds, tick_frame,
};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};
use vs_engine::{Event, Note, Song, TICKS_PER_BAR, TICKS_PER_BEAT};

const KICK: usize = 0;
const SUB: usize = 4;
const REESE: usize = 5;
/// The bars of a section.
const SECTION: u16 = 8;
/// One decibel, as a factor.
const DECIBEL: f64 = 1.122018454301963;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Report {
    /// The name of the kit, as the user sees it.
    pub kit: String,
    pub bars: u16,
    pub bpm: u16,
    pub events: usize,
    /// Until the end of the last bar.
    pub seconds: f64,
    /// Bars with different notes. An empty bar is one too, and another velocity
    /// or length makes a bar different.
    pub different_bars: usize,
    pub longest_run: Run,
    /// For each lane a sign for each bar: `x` when a note begins in it, else `.`.
    pub map: Vec<String>,
    pub whole: Part,
    /// 8 bars each, from bar 1 on. The last one may be shorter.
    pub sections: Vec<Part>,
}

/// So many equal bars, one after the other. The first is counted from 1.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Run {
    pub bars: u16,
    pub from: u16,
}

/// Bars `from` to `to`, counted from 1. What fades after the last bar of the
/// song is in no part.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Part {
    pub from: u16,
    pub to: u16,
    pub lanes: Vec<Lane>,
    pub mix: Mix,
    pub kick: Kick,
}

/// A lane before the mix.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Lane {
    pub lane: &'static str,
    /// Those that begin here.
    pub notes: usize,
    pub peak_db: Option<f64>,
    /// The mean over all the time, also while the lane is silent.
    pub level_db: Option<f64>,
    /// The notes that still sound when the next one of the lane begins.
    pub cut: Vec<Place>,
}

/// Where a note begins. Both count from 1. A bar has 16 rows.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Place {
    pub bar: u16,
    pub row: u8,
}

/// The notes of the lane Kick, and those that sound together with a bass.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Kick {
    pub notes: usize,
    /// With Sub, then with Reese.
    pub with: Vec<With>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct With {
    pub lane: &'static str,
    pub times: usize,
    /// The bars in which these kicks begin.
    pub bars: Vec<u16>,
}

/// Both sides of the stereo mix.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Mix {
    pub peak_db: Option<f64>,
    pub level_db: Option<f64>,
    /// The share of the energy below 60 Hz, 60 to 250, 250 to 1000, 1000 to
    /// 4000, and above.
    pub bands_percent: Option<[u32; 5]>,
    /// The share of the time in which the limiter takes 1 dB or more from a side.
    pub limited_percent: u32,
    /// The most that it takes. It always bends a little.
    pub limited_most_db: f64,
}

pub fn report(song: &Song, kit: &Kit, name: &str) -> Result<Report> {
    printable(song)?;
    let mut render = Render::new(song, kit.clone(), RATE, None, false)?;
    let frame = |bar: u16| tick_frame(u32::from(bar) * TICKS_PER_BAR, song.bpm(), RATE);
    let heard = sounding(song, kit);
    let mut whole = Sums::default();
    let mut sections = Vec::new();
    for from in (0..song.bars()).step_by(usize::from(SECTION)) {
        let to = song.bars().min(from + SECTION);
        let sums = Sums::of(&mut render, frame(to) - frame(from));
        sections.push(part(from..to, &heard, &sums));
        whole.add(&sums);
    }
    let (different_bars, longest_run, map) = repeats(song);
    Ok(Report {
        kit: name.to_owned(),
        bars: song.bars(),
        bpm: song.bpm(),
        events: song.events().len(),
        seconds: hundredths(f64::from(song.bars()) * 240.0 / f64::from(song.bpm())),
        different_bars,
        longest_run,
        map,
        whole: part(0..song.bars(), &heard, &whole),
        sections,
    })
}

/// The number of different bars, the longest run of equal ones, and the map.
fn repeats(song: &Song) -> (usize, Run, Vec<String>) {
    // Equal bars have the same notes in the same order: by lane, then by start.
    let mut bars = vec![Vec::new(); usize::from(song.bars())];
    for note in (0..8).flat_map(|lane| song.notes(lane, 0, song.end())) {
        let start = note.start % TICKS_PER_BAR;
        bars[(note.start / TICKS_PER_BAR) as usize].push(Note { start, ..note });
    }
    let mut longest = Run { bars: 0, from: 1 };
    let mut from = 1;
    for equal in bars.chunk_by(PartialEq::eq) {
        let run = Run { bars: equal.len() as u16, from };
        from += run.bars;
        if run.bars > longest.bars {
            longest = run;
        }
    }
    let sign = |bar: &Vec<Note>, lane| if bar.iter().any(|note| note.channel == lane) { 'x' } else { '.' };
    let map = (0..8).map(|lane| bars.iter().map(|bar| sign(bar, lane)).collect()).collect();
    (bars.iter().collect::<BTreeSet<_>>().len(), longest, map)
}

/// A note of lanes 1 to 8 as one hears it.
struct Heard {
    lane: usize,
    /// Until it stops to sound. What fades after its end does not count.
    ticks: Range<u32>,
    /// The next note of its lane stops it.
    cut: bool,
}

/// The notes of the song in the order in which they begin. Each one sounds to
/// its end, to the next strike of its lane, or until its sound is over.
fn sounding(song: &Song, kit: &Kit) -> Vec<Heard> {
    let mut known = BTreeMap::new();
    let mut lasts = |lane: usize, key: u8| {
        let ticks =
            || sounds::heard(kit, lane, key) * f64::from(song.bpm()) * f64::from(TICKS_PER_BEAT) / 60.0;
        // To the nearest tick: a slice that is a little longer than its row is not cut.
        *known.entry((lane, key)).or_insert_with(|| ticks().round().max(1.0) as u32)
    };
    let events = song.events();
    let strikes = |event: &&Event| event.key().is_some_and(|(_, velocity)| velocity > 0);
    let mut heard = Vec::new();
    for (i, event) in events.iter().enumerate().filter(|(_, event)| strikes(event) && event.channel() < 8) {
        let (lane, key) = (event.channel(), event.a);
        let mut later =
            events[i + 1..].iter().filter(|event| event.channel() == lane && event.key().is_some());
        let next = later.clone().find(strikes).map_or(song.end(), |event| event.tick);
        // The same key struck again ends a note too.
        let end = later.find(|event| event.a == key).map_or(song.end(), |event| event.tick);
        let over = end.min(event.tick + lasts(lane.into(), key));
        heard.push(Heard { lane: lane.into(), ticks: event.tick..over.min(next), cut: next < over });
    }
    heard
}

/// The bar of this tick, counted from 1.
fn bar(tick: u32) -> u16 {
    (tick / TICKS_PER_BAR) as u16 + 1
}

/// These bars, counted from 0: the notes that begin in them, and what was measured.
fn part(bars: Range<u16>, heard: &[Heard], sums: &Sums) -> Part {
    let ticks = u32::from(bars.start) * TICKS_PER_BAR..u32::from(bars.end) * TICKS_PER_BAR;
    let here: Vec<&Heard> = heard.iter().filter(|note| ticks.contains(&note.ticks.start)).collect();
    let of = |lane: usize| here.iter().filter(move |note| note.lane == lane);
    let lane = |(i, name): (usize, &&'static str)| Lane {
        lane: name,
        notes: of(i).count(),
        peak_db: db(sums.lanes[i].peak),
        level_db: sums.lanes[i].mean(sums.frames),
        cut: of(i)
            .filter(|note| note.cut)
            .map(|note| Place {
                bar: bar(note.ticks.start),
                row: (note.ticks.start % TICKS_PER_BAR / (TICKS_PER_BEAT / 4)) as u8 + 1,
            })
            .collect(),
    };
    let mix = Mix {
        peak_db: db(sums.mix.peak),
        level_db: sums.mix.mean(2 * sums.frames),
        bands_percent: percent(sums.bands),
        limited_percent: (100.0 * sums.limited as f64 / sums.frames as f64).round() as u32,
        // In silence this is no number.
        limited_most_db: db(sums.pushed / libm::tanh(sums.pushed)).unwrap_or(0.0),
    };
    let with = |lane: usize| {
        let meets = |kick: &&&Heard| heard.iter().any(|note| note.lane == lane && together(kick, note) > 0);
        let mut bars: Vec<u16> = of(KICK).filter(meets).map(|kick| bar(kick.ticks.start)).collect();
        let times = bars.len();
        bars.dedup();
        With { lane: LANES[lane], times, bars }
    };
    let kick = Kick { notes: of(KICK).count(), with: [SUB, REESE].map(with).into() };
    Part {
        from: bars.start + 1,
        to: bars.end,
        lanes: LANES.iter().enumerate().map(lane).collect(),
        mix,
        kick,
    }
}

/// For how many ticks two notes sound together.
fn together(one: &Heard, two: &Heard) -> u32 {
    let end = one.ticks.end.min(two.ticks.end);
    end.saturating_sub(one.ticks.start.max(two.ticks.start))
}

/// The largest value of some samples, and their energy.
#[derive(Clone, Copy, Default)]
struct Level {
    peak: f64,
    energy: f64,
}

impl Level {
    fn push(&mut self, x: f32) {
        let x = f64::from(x);
        self.add(Self { peak: x.abs(), energy: x * x });
    }

    fn add(&mut self, other: Self) {
        self.peak = self.peak.max(other.peak);
        self.energy += other.energy;
    }

    fn mean(self, samples: u64) -> Option<f64> {
        db((self.energy / samples as f64).sqrt())
    }
}

/// What is measured in some bars.
#[derive(Default)]
struct Sums {
    frames: u64,
    lanes: [Level; 8],
    /// Of both sides, and so are its bands.
    mix: Level,
    bands: [f64; 5],
    /// The largest value that goes into the limiter.
    pushed: f64,
    /// The frames in which it takes a decibel or more.
    limited: u64,
}

impl Sums {
    /// The next frames of the song.
    fn of(render: &mut Render, frames: u64) -> Self {
        let mut sums = Self { frames, ..Self::default() };
        let mut sides = [Bands::new(), Bands::new()];
        for parts in (0..frames).map_while(|_| render.next_parts()) {
            sums.lanes.iter_mut().zip(parts).for_each(|(lane, x)| lane.push(x));
            let pushed = Bus::pushed(parts).iter().fold(0.0, |most, x| f64::max(most, x.abs().into()));
            sums.pushed = sums.pushed.max(pushed);
            sums.limited += u64::from(pushed > 0.0 && pushed >= DECIBEL * libm::tanh(pushed));
            for (side, x) in sides.iter_mut().zip(Bus::Mix.stereo(parts)) {
                sums.mix.push(x);
                side.push(x.into());
            }
        }
        for side in sides {
            sums.bands.iter_mut().zip(side.finish()).for_each(|(sum, energy)| *sum += energy);
        }
        sums
    }

    fn add(&mut self, other: &Self) {
        self.frames += other.frames;
        self.lanes.iter_mut().zip(other.lanes).for_each(|(lane, more)| lane.add(more));
        self.mix.add(other.mix);
        self.bands.iter_mut().zip(other.bands).for_each(|(sum, energy)| *sum += energy);
        self.pushed = self.pushed.max(other.pushed);
        self.limited += other.limited;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{JUNGLE, TRIP_HOP};

    #[test]
    fn the_built_in_songs_have_no_equal_bars_and_no_cut_notes() {
        // tracker/scores.py refuses a note that begins while its lane still holds one.
        for bytes in [JUNGLE, TRIP_HOP] {
            let song = Song::from_midi(bytes).unwrap().song;
            let (different, run, map) = repeats(&song);
            assert_eq!((different, run), (96, Run { bars: 1, from: 1 }));
            assert!(map.len() == 8 && map.iter().all(|lane| lane.len() == 96 && lane.contains('x')));
            let heard = sounding(&song, &Kit::default());
            assert_eq!(2 * heard.len(), song.events().len());
            assert!(heard.iter().all(|note| !note.cut));
        }
    }
}
