//! A song in numbers, for somebody who cannot hear it. It measures what the
//! sampler plays. It does not know whether the song is good.
use crate::{
    Bus, Kit, LANES, Render, Result,
    measure::{Bands, RATE, db, hundredths, percent},
    render::printable,
    tick_frame,
};
use serde::Serialize;
use std::ops::Range;
use vs_engine::{Song, TICKS_PER_BAR};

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
    pub whole: Part,
    /// 8 bars each, from bar 1 on. The last one may be shorter.
    pub sections: Vec<Part>,
}

/// Bars `from` to `to`, counted from 1. What fades after the last bar of the
/// song is in no part.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Part {
    pub from: u16,
    pub to: u16,
    pub lanes: Vec<Lane>,
    pub mix: Mix,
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
    let mut whole = Sums::default();
    let mut sections = Vec::new();
    for from in (0..song.bars()).step_by(usize::from(SECTION)) {
        let to = song.bars().min(from + SECTION);
        let sums = Sums::of(&mut render, frame(to) - frame(from));
        sections.push(part(song, from..to, &sums));
        whole.add(&sums);
    }
    Ok(Report {
        kit: name.to_owned(),
        bars: song.bars(),
        bpm: song.bpm(),
        events: song.events().len(),
        seconds: hundredths(f64::from(song.bars()) * 240.0 / f64::from(song.bpm())),
        whole: part(song, 0..song.bars(), &whole),
        sections,
    })
}

/// These bars, counted from 0, with what was measured in them.
fn part(song: &Song, bars: Range<u16>, sums: &Sums) -> Part {
    let ticks = u32::from(bars.start) * TICKS_PER_BAR..u32::from(bars.end) * TICKS_PER_BAR;
    let begun =
        song.events().iter().filter(|e| ticks.contains(&e.tick) && e.key().is_some_and(|(_, v)| v > 0));
    let begun: Vec<u8> = begun.map(|e| e.channel()).collect();
    let lane = |(i, name): (usize, &&'static str)| Lane {
        lane: name,
        notes: begun.iter().filter(|&&channel| usize::from(channel) == i).count(),
        peak_db: db(sums.lanes[i].peak),
        level_db: sums.lanes[i].mean(sums.frames),
    };
    let mix = Mix {
        peak_db: db(sums.mix.peak),
        level_db: sums.mix.mean(2 * sums.frames),
        bands_percent: percent(sums.bands),
        limited_percent: (100.0 * sums.limited as f64 / sums.frames as f64).round() as u32,
        // In silence this is no number.
        limited_most_db: db(sums.pushed / libm::tanh(sums.pushed)).unwrap_or(0.0),
    };
    Part { from: bars.start + 1, to: bars.end, lanes: LANES.iter().enumerate().map(lane).collect(), mix }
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
