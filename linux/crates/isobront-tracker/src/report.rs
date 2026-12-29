//! A song in numbers, for somebody who cannot hear it. It measures what the
//! sampler plays. It does not know whether the song is good.
use crate::{
    Bus, Kit, LANES, ROOTS, Render, Result,
    measure::{Bands, Loudness, RATE, db, hundredths, percent},
    render::printable,
    sounds::{self, level},
    text::counted,
    tick_frame,
};
use isobront_engine::{Event, Note, Song, TICKS_PER_BAR, TICKS_PER_BEAT, key_name};
use serde::Serialize;
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
    fmt,
    ops::Range,
};

const KICK: usize = 0;
const SUB: usize = 4;
const REESE: usize = 5;
/// The ticks of a row.
const ROW: u32 = TICKS_PER_BEAT / 4;
/// The bars of a section.
const SECTION: u16 = 8;
/// So many clashes and cut notes of a part stand in the text. The JSON has all.
const SHOWN: usize = 8;
/// What stands between two keys that clash, with whole octaves or without.
const SEMITONE: &str = "semitone";
const SEVENTH: &str = "major seventh";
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
    /// For the lanes Sub, Reese, Keys and Air.
    pub sounding: Vec<Sounding>,
    /// Those of the four with notes in the song whose sound has no sure note.
    /// Nothing is told of what they sound, and no clash with them.
    pub not_judged: Vec<&'static str>,
    pub short: Vec<Short>,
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

/// What is heard when this key is written: the notes of the sound, moved with it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Sounding {
    pub lane: &'static str,
    pub key: String,
    pub notes: usize,
    pub sounds: Vec<String>,
}

/// A key of the lanes Sub, Reese, Keys and Air whose sound is over a row or more
/// before the gate of these notes, or before the next note of the lane.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Short {
    pub lane: &'static str,
    pub key: String,
    /// So long the sound is heard.
    pub ticks: u32,
    pub notes: usize,
    /// The bars in which they begin.
    pub bars: Vec<u16>,
}

/// Bars `from` to `to`, counted from 1. What fades after the last bar of the
/// song is in no part.
///
/// A note sounds to its end, to the next strike of its lane, or until its sound
/// stays 40 dB below its loudest 10 ms, whichever comes first. The fade after
/// its end is not counted.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Part {
    pub from: u16,
    pub to: u16,
    pub lanes: Vec<Lane>,
    pub mix: Mix,
    pub kick: Kick,
    /// Those with a semitone come first, and of each kind the one that sounds longest.
    pub clashes: Vec<Clash>,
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

/// Notes of two lanes that sound together, always with the same two written
/// keys, and have a semitone between them in some octave.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Clash {
    pub lanes: [&'static str; 2],
    pub keys: [String; 2],
    /// The keys that sound a semitone apart.
    pub between: Vec<[String; 2]>,
    /// "semitone", which can also be an octave and a semitone, or "major seventh".
    /// The semitone when `between` has both.
    pub interval: &'static str,
    pub times: usize,
    /// How long they sound together, over all times.
    pub ticks: u32,
    /// Where the later one of the two notes begins.
    pub bars: Vec<u16>,
}

/// Both sides of the stereo mix.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Mix {
    pub peak_db: Option<f64>,
    pub level_db: Option<f64>,
    /// How loud it seems, after ITU-R BS.1770. Silence does not count.
    pub loudness_lufs: Option<f64>,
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
    let steps = steps(kit, &heard)?;
    let meetings = meetings(&heard, &steps);
    let part = |bars: Range<u16>, sums: &Sums, loudness: &Loudness| {
        let clashes = clashes(&meetings, &steps, &ticks(&bars));
        let loudness = loudness.between(frame(bars.start)..frame(bars.end));
        part(bars, &heard, sums, loudness, clashes)
    };
    let mut loudness = Loudness::new();
    let mut whole = Sums::default();
    let mut sections = Vec::new();
    for from in (0..song.bars()).step_by(usize::from(SECTION)) {
        let to = song.bars().min(from + SECTION);
        let sums = Sums::of(&mut render, frame(to) - frame(from), &mut loudness);
        sections.push(part(from..to, &sums, &loudness));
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
        sounding: keys(&heard, &steps),
        not_judged: steps.iter().filter(|(_, steps)| steps.is_none()).map(|(lane, _)| LANES[*lane]).collect(),
        short: short(&heard),
        whole: part(0..song.bars(), &whole, &loudness),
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
    key: u8,
    /// While it sounds.
    ticks: Range<u32>,
    /// The next note of its lane stops it.
    cut: bool,
    /// Its sound is over a row or more before its gate and the next note.
    short: bool,
}

/// The notes of a song that can be printed, in the order in which they begin.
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
    for (i, event) in events.iter().enumerate().filter(|(_, event)| strikes(event)) {
        let (lane, key) = (event.channel(), event.a);
        let mut later =
            events[i + 1..].iter().filter(|event| event.channel() == lane && event.key().is_some());
        let next = later.clone().find(strikes).map_or(song.end(), |event| event.tick);
        // The same key struck again ends a note too.
        let end = later.find(|event| event.a == key).map_or(song.end(), |event| event.tick);
        let over = end.min(event.tick + lasts(lane.into(), key));
        heard.push(Heard {
            lane: lane.into(),
            key,
            ticks: event.tick..over.min(next),
            cut: next < over,
            short: end.min(next) >= over + ROW,
        });
    }
    heard
}

/// The bar of this tick, counted from 1.
fn bar(tick: u32) -> u16 {
    (tick / TICKS_PER_BAR) as u16 + 1
}

/// The ticks of these bars, counted from 0.
fn ticks(bars: &Range<u16>) -> Range<u32> {
    u32::from(bars.start) * TICKS_PER_BAR..u32::from(bars.end) * TICKS_PER_BAR
}

/// These bars, counted from 0: the notes that begin in them, and what was measured.
fn part(
    bars: Range<u16>,
    heard: &[Heard],
    sums: &Sums,
    loudness_lufs: Option<f64>,
    clashes: Vec<Clash>,
) -> Part {
    let ticks = ticks(&bars);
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
                row: (note.ticks.start % TICKS_PER_BAR / ROW) as u8 + 1,
            })
            .collect(),
    };
    let mix = Mix {
        peak_db: db(sums.mix.peak),
        level_db: sums.mix.mean(2 * sums.frames),
        loudness_lufs,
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
        clashes,
    }
}

/// For how many ticks two notes sound together.
fn together(one: &Heard, two: &Heard) -> u32 {
    let end = one.ticks.end.min(two.ticks.end);
    end.saturating_sub(one.ticks.start.max(two.ticks.start))
}

/// For each of the lanes 5 to 8 that has a note in the song: the notes of its
/// sound, as steps from the key that is written. None when they are not sure.
type Steps = BTreeMap<usize, Option<Vec<i32>>>;

fn steps(kit: &Kit, heard: &[Heard]) -> Result<Steps> {
    let mut steps = Steps::new();
    for lane in (SUB..8).filter(|&lane| heard.iter().any(|note| note.lane == lane)) {
        let from_root = |key: usize| key as i32 - i32::from(ROOTS[lane]);
        let keys = sounds::sure_keys(kit, lane)?;
        steps.insert(lane, keys.map(|keys| keys.into_iter().map(from_root).collect()));
    }
    Ok(steps)
}

/// What each written key of these lanes sounds, by lane and key.
fn keys(heard: &[Heard], steps: &Steps) -> Vec<Sounding> {
    let mut written = BTreeMap::<(usize, u8), usize>::new();
    heard.iter().for_each(|note| *written.entry((note.lane, note.key)).or_default() += 1);
    let sounding = |((lane, key), notes): ((usize, u8), usize)| {
        let sounds = steps.get(&lane)?.as_ref()?.iter().map(|step| name(i32::from(key) + step));
        Some(Sounding { lane: LANES[lane], key: key_name(key), notes, sounds: sounds.collect() })
    };
    written.into_iter().filter_map(sounding).collect()
}

/// The notes of the lanes from Sub to Air that end too early, by lane and key.
fn short(heard: &[Heard]) -> Vec<Short> {
    let mut found = BTreeMap::<(usize, u8), Vec<&Heard>>::new();
    for note in heard.iter().filter(|note| note.short && note.lane >= SUB) {
        found.entry((note.lane, note.key)).or_default().push(note);
    }
    let short = |((lane, key), notes): ((usize, u8), Vec<&Heard>)| {
        let mut bars: Vec<_> = notes.iter().map(|note| bar(note.ticks.start)).collect();
        bars.dedup();
        let ticks = notes[0].ticks.end - notes[0].ticks.start;
        Short { lane: LANES[lane], key: key_name(key), ticks, notes: notes.len(), bars }
    };
    found.into_iter().map(short).collect()
}

/// The name of a key. A sample can also sound below key 0 and above key 127.
fn name(key: i32) -> String {
    // The names of the lowest octave end with "-1".
    let lowest = key_name(key.rem_euclid(12) as u8);
    format!("{}{}", lowest.trim_end_matches("-1"), key.div_euclid(12) - 1)
}

/// Two notes that sound together and have a semitone between them.
struct Meeting {
    lanes: [usize; 2],
    keys: [u8; 2],
    /// The start of the later one.
    at: u32,
    ticks: u32,
}

fn meetings(heard: &[Heard], steps: &Steps) -> Vec<Meeting> {
    let mut meetings = Vec::new();
    for one in heard.iter().filter(|note| note.lane >= SUB) {
        for two in heard.iter().filter(|note| note.lane > one.lane) {
            let (lanes, keys, ticks) = ([one.lane, two.lane], [one.key, two.key], together(one, two));
            if ticks > 0 && !semitones(steps, lanes, keys).is_empty() {
                let at = one.ticks.start.max(two.ticks.start);
                meetings.push(Meeting { lanes, keys, at, ticks });
            }
        }
    }
    meetings
}

/// What sounds a semitone apart, in any octave, when these keys are written.
fn semitones(steps: &Steps, lanes: [usize; 2], keys: [u8; 2]) -> Vec<[i32; 2]> {
    let sounds = |i: usize| steps[&lanes[i]].iter().flatten().map(move |step| i32::from(keys[i]) + step);
    let pairs = sounds(0).flat_map(|one| sounds(1).map(move |two| [one, two]));
    pairs.filter(|[one, two]| matches!((one - two).rem_euclid(12), 1 | 11)).collect()
}

/// The clashes that begin in these ticks.
fn clashes(meetings: &[Meeting], steps: &Steps, begin: &Range<u32>) -> Vec<Clash> {
    let mut found = BTreeMap::<_, (usize, u32, BTreeSet<u16>)>::new();
    for meeting in meetings.iter().filter(|meeting| begin.contains(&meeting.at)) {
        let (times, ticks, bars) = found.entry((meeting.lanes, meeting.keys)).or_default();
        *times += 1;
        *ticks += meeting.ticks;
        bars.insert(bar(meeting.at));
    }
    let clash = |((lanes, keys), (times, ticks, bars)): (_, (_, _, BTreeSet<u16>))| {
        let between = semitones(steps, lanes, keys);
        let is_close = between.iter().any(|[one, two]| (one - two).abs() % 12 == 1);
        Clash {
            lanes: <[usize; 2]>::map(lanes, |lane| LANES[lane]),
            keys: <[u8; 2]>::map(keys, key_name),
            between: between.into_iter().map(|two| two.map(name)).collect(),
            interval: if is_close { SEMITONE } else { SEVENTH },
            times,
            ticks,
            bars: bars.into_iter().collect(),
        }
    };
    let mut clashes: Vec<Clash> = found.into_iter().map(clash).collect();
    // Those of the same length stay in the order of their lanes and keys.
    clashes.sort_by_key(|clash| (clash.interval == SEVENTH, Reverse(clash.ticks)));
    clashes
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
    /// The next frames of the song. They go on into `loudness` too.
    fn of(render: &mut Render, frames: u64, loudness: &mut Loudness) -> Self {
        let mut sums = Self { frames, ..Self::default() };
        let mut sides = [Bands::new(), Bands::new()];
        for parts in (0..frames).map_while(|_| render.next_parts()) {
            sums.lanes.iter_mut().zip(parts).for_each(|(lane, x)| lane.push(x));
            let pushed = Bus::pushed(parts).iter().fold(0.0, |most, x| f64::max(most, x.abs().into()));
            sums.pushed = sums.pushed.max(pushed);
            sums.limited += u64::from(pushed > 0.0 && pushed >= DECIBEL * libm::tanh(pushed));
            let mix = Bus::Mix.stereo(parts);
            loudness.push(mix.map(f64::from));
            for (side, x) in sides.iter_mut().zip(mix) {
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

/// Bars as a list, such as "1-4, 9".
fn listed(bars: &[u16]) -> String {
    let run = |run: &[u16]| match (run[0], run[run.len() - 1]) {
        (from, to) if from == to => from.to_string(),
        (from, to) => format!("{from}-{to}"),
    };
    bars.chunk_by(|one, next| one + 1 == *next).map(run).collect::<Vec<_>>().join(", ")
}

/// "bar 9", or "bars 1-4, 9".
fn in_bars(bars: &[u16]) -> String {
    format!("bar{} {}", if bars.len() == 1 { "" } else { "s" }, listed(bars))
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let Self { kit, bars, bpm, events, seconds, longest_run, .. } = self;
        let long = counted((*bars).into(), "bar");
        writeln!(f, "{long} at {bpm} BPM, {events} of 4096 events, {seconds:.2} seconds. Kit: {kit}.")?;
        let different = counted(self.different_bars, "different bar");
        writeln!(
            f,
            "{different}. Longest run of equal bars: {} from bar {}.",
            longest_run.bars, longest_run.from
        )?;

        // The map in groups of eight bars, with the bars above.
        let numbers: Vec<_> = (1..=*bars).collect();
        let above: String = numbers.chunks(8).map(|eight| format!("{:<9}", listed(eight))).collect();
        writeln!(f, "\nBars   {}", above.trim_end())?;
        for (lane, signs) in LANES.iter().zip(&self.map) {
            let signs: Vec<_> = signs.chars().collect();
            let eights: Vec<String> = signs.chunks(8).map(|eight| eight.iter().collect()).collect();
            writeln!(f, "{lane:<5}  {}", eights.join(" "))?;
        }

        if !(self.sounding.is_empty() && self.not_judged.is_empty()) {
            writeln!(f)?;
        }
        for Sounding { lane, key, notes, sounds } in &self.sounding {
            writeln!(f, "{lane} {key} sounds {} ({})", sounds.join(" "), counted(*notes, "note"))?;
        }
        if !self.not_judged.is_empty() {
            writeln!(f, "Not judged for clashes: {}", self.not_judged.join(", "))?;
        }
        for Short { lane, key, ticks, notes, bars } in &self.short {
            let [long, notes] =
                [(*ticks as usize, "tick"), (*notes, "note")].map(|(n, what)| counted(n, what));
            let bars = in_bars(bars);
            writeln!(f, "Short: {lane} {key} sounds for {long}, less than the gate of {notes} ({bars})")?;
        }

        write!(f, "\n{}", self.whole)?;
        // The one section of a short song is the whole song.
        for section in self.sections.iter().filter(|_| self.sections.len() > 1) {
            write!(f, "\n{section}")?;
        }
        writeln!(f, "\nThe report measures. It does not know whether a song is good.")
    }
}

impl fmt::Display for Part {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match (self.from, self.to) {
            (from, to) if from == to => writeln!(f, "Bar {from}")?,
            (from, to) => writeln!(f, "Bars {from} to {to}")?,
        }
        writeln!(f, "Lane   Notes   Peak  Level  Cut")?;
        for Lane { lane, notes, peak_db, level_db, cut } in &self.lanes {
            let [peak, mean] = [peak_db, level_db].map(|db| level(*db));
            writeln!(f, "{lane:<5}  {notes:>5}  {peak:>5}  {mean:>5}  {:>3}", cut.len())?;
        }
        write!(f, "{}{}", self.mix, self.kick)?;

        for (interval, head) in [(SEMITONE, "Clash"), (SEVENTH, "Seventh")] {
            let here = |clash: &&Clash| clash.interval == interval;
            for clash in self.clashes.iter().take(SHOWN).filter(here) {
                write!(f, "{head}: {clash}")?;
            }
            if let more @ 1.. = self.clashes.iter().skip(SHOWN).filter(here).count() {
                writeln!(f, "{head}: and {more} more")?;
            }
        }
        let place =
            |lane: &'static str| move |Place { bar, row }: &Place| format!("{lane} bar {bar} row {row:02}");
        let cuts: Vec<_> = self.lanes.iter().flat_map(|lane| lane.cut.iter().map(place(lane.lane))).collect();
        let more = match cuts.len().saturating_sub(SHOWN) {
            0 => String::new(),
            more => format!(", and {more} more"),
        };
        if !cuts.is_empty() {
            writeln!(f, "Cut: {}{more}", cuts[..cuts.len().min(SHOWN)].join(", "))?;
        }
        Ok(())
    }
}

/// The last line of the table of lanes, the loudness and the limiter.
impl fmt::Display for Mix {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let [peak, mean] = [self.peak_db, self.level_db].map(level);
        write!(f, "Mix           {peak:>5}  {mean:>5}")?;
        if let Some([lowest, low, middle, high, highest]) = self.bands_percent {
            write!(
                f,
                "  {lowest} % below 60 Hz, {low} % to 250, {middle} % to 1000, {high} % to 4000, {highest} % above"
            )?;
        }
        writeln!(f)?;
        if self.loudness_lufs.is_some() {
            writeln!(f, "Loudness: {:>5} LUFS", level(self.loudness_lufs))?;
        }
        let Self { limited_percent, limited_most_db, .. } = self;
        writeln!(
            f,
            "Limiter: 1 dB or more in {limited_percent} % of the time, at most {limited_most_db:.1} dB"
        )
    }
}

/// Nothing without a kick.
impl fmt::Display for Kick {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        if self.notes == 0 {
            return Ok(());
        }
        let with = |With { lane, bars, .. }: &With| match &bars[..] {
            [] => format!("with {lane}"),
            bars => format!("with {lane} ({})", in_bars(bars)),
        };
        let of = [format!(" of {} sound", self.notes), String::new()];
        let with: Vec<_> =
            self.with.iter().zip(of).map(|(one, of)| format!("{}{of} {}", one.times, with(one))).collect();
        writeln!(f, "Kick: {}", with.join(", "))
    }
}

impl fmt::Display for Clash {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let Self { lanes: [one, two], keys: [key, other], times, ticks, bars, .. } = self;
        let (often, all) = match times {
            1 => ("once".to_owned(), ""),
            _ => (format!("{times} times"), " in all"),
        };
        let between: Vec<_> = self.between.iter().map(|[one, two]| format!("{one} and {two}")).collect();
        let long = counted(ticks.div_ceil(ROW) as usize, "row");
        writeln!(
            f,
            "{one} {key} with {two} {other}, {often} in {}, for {long}{all}: {}",
            in_bars(bars),
            between.join(", ")
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{JUNGLE, TRIP_HOP};

    #[test]
    fn the_built_in_songs_have_no_equal_bars_and_no_cut_or_short_notes() {
        // tracker/scores.py refuses a note that begins while its lane still holds one.
        for bytes in [JUNGLE, TRIP_HOP] {
            let song = Song::from_midi(bytes).unwrap().song;
            let (different, run, map) = repeats(&song);
            assert_eq!((different, run), (96, Run { bars: 1, from: 1 }));
            assert!(map.len() == 8 && map.iter().all(|lane| lane.len() == 96 && lane.contains('x')));
            let heard = sounding(&song, &Kit::default());
            assert_eq!(2 * heard.len(), song.events().len());
            assert!(heard.iter().all(|note| !note.cut) && short(&heard).is_empty());
        }
    }

    #[test]
    fn the_built_in_songs_have_no_clash() {
        let kit = Kit::default();
        let songs = [JUNGLE, TRIP_HOP].map(|bytes| sounding(&Song::from_midi(bytes).unwrap().song, &kit));
        // tracker/scores.py refuses to write a song with one, by the same rule. There it says
        // that the sample of Keys is a minor seventh chord, and that of Air a fifth (SOUNDS).
        let right = [(4, vec![0]), (5, vec![0]), (6, vec![0, 3, 7, 10]), (7, vec![0, 7])];
        let mut steps = steps(&kit, &songs[0]).unwrap();
        assert_eq!(steps, Steps::from(right.map(|(lane, steps)| (lane, Some(steps)))));
        assert!(songs.iter().all(|song| meetings(song, &steps).is_empty()));
        // With a sample of Air that is a semitone higher the same songs have many.
        steps.insert(7, Some(vec![1, 8]));
        assert!(songs.iter().all(|song| meetings(song, &steps).len() > 50));
    }

    #[test]
    fn a_key_has_a_name_beyond_the_keyboard() {
        for key in 0..=127 {
            assert_eq!(name(i32::from(key)), key_name(key));
        }
        let beyond = [-1, -12, -13, 128, 132].map(name);
        assert_eq!(beyond, ["B-2", "C-2", "B-3", "G#9", "C10"]);
    }
}
