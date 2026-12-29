//! What the sounds of a kit are like, in numbers, for somebody who cannot
//! hear them. All is measured on what the sampler plays of a sound alone.
use crate::{
    Kit, LANES, ROOTS, Render, Result, Step,
    measure::{Bands, Lines, RATE, db, hundredths, percent, spectrum},
    render::struck,
    tick_frame,
};
use isobront_engine::key_name;
use serde::Serialize;
use std::{array, f64::consts::TAU, fmt, ops::Range};

/// The lane whose sound is played in 16 slices.
const BREAK: usize = 3;
/// The frames of a block of 10 ms.
const BLOCK: usize = RATE as usize / 100;
/// The least share of the energy of a whole sound that its notes have.
const OF_WHOLE: f64 = 0.4;
/// The most that any other key has there, against the strongest note. A chord
/// that moves and keeps one key gives its other keys half as much. Both limits
/// were tried on 367 made-up sounds, 400 noises and 120 recorded ones.
const OTHER_KEY: f64 = 0.45;
/// The frames in which notes are looked for: 1.49 seconds.
const WINDOW: usize = 65536;
/// So many keys above a note are its partials 3, 5, 6 and 7. They belong to one
/// key of an instrument, and a real note at this distance is taken for one.
const OVERTONES: [usize; 4] = [19, 28, 31, 34];
/// So many cents from its key, a tone is between two keys, and why it is not sure then.
const BETWEEN: f64 = 35.0;
const TWO_KEYS: &str = "between two keys";

/// The sounds of a kit. As a text it is a table.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Sounds {
    pub kit: String,
    pub lanes: Vec<Sound>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Sound {
    pub lane: &'static str,
    /// The name of its file, or of the built-in sound.
    pub sound: String,
    /// The length of the sample. A gate ends it earlier, and another key
    /// makes it shorter or longer.
    pub seconds: f64,
    /// Until it stays more than 20 dB below its loudest 10 ms. At most 7.92.
    pub rings_seconds: f64,
    /// "hit", "held" or "break".
    pub kind: &'static str,
    pub peak_db: Option<f64>,
    /// The level of its loudest 50 ms.
    pub loud_db: Option<f64>,
    /// The share of the energy below 60 Hz, 60 to 250, 250 to 1000, 1000 to
    /// 4000, and above.
    pub bands_percent: Option<[u32; 5]>,
    /// None for the lane Break, which has a drum in each slice.
    pub notes: Option<Notes>,
    /// Only for the lane Break.
    #[serde(rename = "break")]
    pub tempo: Option<Tempo>,
}

/// The tones that are strong in a sound.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Notes {
    pub sure: bool,
    /// Why not. None when it is sure.
    pub why: Option<&'static str>,
    /// From the lowest key. Empty: no clear note.
    pub keys: Vec<Tone>,
    /// Those that are partials of a lower one. They colour the sound.
    pub overtones: Vec<Tone>,
}

/// A key with all that sounds in its octaves.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Tone {
    pub key: String,
    /// The share of the energy of the whole sound.
    pub share_percent: u32,
    /// The mean distance from the key.
    pub cents: i32,
}

/// The tempo at which the 16 slices of a break fill one bar, and whether the
/// slices begin where its hits are.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Tempo {
    pub bpm: f64,
    /// Four slices or more begin with a hit. These are at least three quarters of
    /// the hits or of the slices.
    pub sure: bool,
    /// The strokes that are louder than what still rings.
    pub hits: usize,
    /// The slices that begin with a hit. It can be 25 ms late, as some are on
    /// purpose. One that is more than 10 ms early loses its start to the slice before.
    pub on_slices: usize,
}

/// What the sampler plays of the sound alone. The lane Break: its 16 slices in turn.
pub(crate) fn played(kit: &Kit, lane: usize) -> Result<Vec<f64>> {
    let wave = kit.slots.get(lane).ok_or("Select a lane first.")?;
    // The longest gate at the slowest tempo: 7.92 seconds.
    let (gate, bpm) = (95, 30);
    let most = tick_frame(u32::from(gate), bpm, RATE) as usize;
    let slices: u8 = if lane == BREAK { 16 } else { 1 };
    let length = wave.pcm.len() / usize::from(slices) * RATE as usize;
    let length = length.div_ceil(wave.rate as usize).min(most);
    let mut frames = Vec::new();
    for slice in 0..slices {
        let step = Step { key: ROOTS[lane] + slice, velocity: 127, gate, ..Step::brush(lane) };
        let mut render = Render::audition(kit.clone(), RATE, lane as u8, step, bpm)?;
        frames.extend((0..length).map_while(|_| render.next_parts()).map(|parts| f64::from(parts[lane])));
    }
    Ok(frames)
}

/// The energy of each block, this many in a second. One that the end of the
/// sound cuts is filled with silence.
fn blocks(frames: &[f64], a_second: usize) -> Vec<f64> {
    let begin = |at: usize| (at * RATE as usize / a_second).min(frames.len());
    let blocks = (0..).map(|at| begin(at)..begin(at + 1)).take_while(|block| !block.is_empty());
    blocks.map(|block| frames[block].iter().map(|x| x * x).sum()).collect()
}

/// The frames from the first to the last block that has at least this part of
/// the energy of the loudest one. Silence has none.
fn loud(frames: &[f64], part: f64) -> Range<usize> {
    let blocks = blocks(frames, RATE as usize / BLOCK);
    let loudest = blocks.iter().copied().fold(0.0, f64::max);
    let loud = |&block: &f64| block > 0.0 && block >= part * loudest;
    let (first, last) = (blocks.iter().position(loud), blocks.iter().rposition(loud));
    first.unwrap_or(0) * BLOCK..last.map_or(0, |last| ((last + 1) * BLOCK).min(frames.len()))
}

/// How many seconds a strike of this key is heard when nothing ends it: until
/// it stays 40 dB below its loudest part. Many samples end with silence.
pub(crate) fn heard(kit: &Kit, lane: usize, key: u8) -> f64 {
    let (samples, a_second) = struck(kit, lane, key);
    loud(&samples, 1.0e-4).end as f64 / a_second
}

pub fn sound(kit: &Kit, lane: usize) -> Result<Sound> {
    let frames = played(kit, lane)?;
    let wave = &kit.slots[lane];
    // 20 dB are a hundredth of the energy.
    let rings_seconds = hundredths(loud(&frames, 1.0e-2).end as f64 / f64::from(RATE));
    let blocks = blocks(&frames, RATE as usize / BLOCK);
    let loudest = (0..blocks.len()).map(|at| blocks[at..].iter().take(5).sum()).fold(0.0, f64::max);
    let mut bands = Bands::new();
    frames.iter().for_each(|&x| bands.push(x));
    Ok(Sound {
        lane: LANES[lane],
        sound: kit.names[lane].clone(),
        seconds: hundredths(wave.pcm.len() as f64 / f64::from(wave.rate)),
        rings_seconds,
        kind: match lane {
            BREAK => "break",
            _ if rings_seconds < 0.5 => "hit",
            _ => "held",
        },
        peak_db: db(frames.iter().fold(0.0, |peak, x| peak.max(x.abs()))),
        loud_db: db((loudest / (5 * BLOCK) as f64).sqrt()),
        bands_percent: percent(bands.finish()),
        notes: (lane != BREAK).then(|| notes(&frames)),
        tempo: (lane == BREAK).then(|| tempo(&frames, wave.pcm.len() as f64 / f64::from(wave.rate))),
    })
}

/// The hits of a break: the blocks of 5 ms in which they begin.
fn hits(blocks: &[f64]) -> Vec<usize> {
    let after = |at: usize| blocks[at..].iter().take(2).sum::<f64>();
    let before = |at: usize| blocks[at.saturating_sub(4)..at].iter().sum::<f64>();
    let loudest = (0..blocks.len()).map(after).fold(0.0, f64::max);
    // From a hit on, 10 ms have at least four times the mean energy of the
    // 20 ms before it. A shorter time would follow the waves of a low drum.
    // They are at most 30 dB, a thousandth of the energy, below the loudest.
    let rise = |at: usize| {
        let rise = after(at) - 2.0 * before(at);
        (rise >= 0.0 && after(at) > 0.0 && after(at) >= loudest / 1000.0).then_some(rise)
    };
    let rises: Vec<Option<f64>> = (0..blocks.len()).map(rise).collect();
    // It counts when no stronger one is within 30 ms.
    let counts = |&at: &usize| {
        let mut near = at.saturating_sub(6)..rises.len().min(at + 7);
        rises[at].is_some() && near.all(|other| (rises[other], other) <= (rises[at], at))
    };
    (0..rises.len()).filter(counts).collect()
}

/// The tempo of a break of so many seconds, and how its slices cut it.
fn tempo(frames: &[f64], seconds: f64) -> Tempo {
    let hits = hits(&blocks(frames, 200));
    // From the start of a slice to the middle of the block of the hit, in ms.
    // Two hits are farther apart than this window is long.
    let on_slice = |&&at: &&usize| {
        let begin = |slice: u8| f64::from(slice) * frames.len() as f64 / 16.0 * 1000.0 / f64::from(RATE);
        (0..16).any(|slice| (-10.0..25.0).contains(&((at as f64 + 0.5) * 5.0 - begin(slice))))
    };
    let on_slices = hits.iter().filter(on_slice).count();
    Tempo {
        bpm: (240.0 / seconds * 10.0).round() / 10.0,
        sure: on_slices >= 4 && 4 * on_slices >= 3 * hits.len().min(16),
        hits: hits.len(),
        on_slices,
    }
}

/// A key with all that sounds in its octaves.
#[derive(Clone, Copy)]
struct Group {
    /// The lowest key with at least an eighth of the energy.
    key: usize,
    energy: f64,
    /// The mean distance from the key.
    cents: f64,
}

/// The energy of each line from 25 to 5000 Hz goes to its nearest key. The keys
/// an octave apart are one group: twelve of them, from C on.
fn groups(lines: &[f64]) -> [Group; 12] {
    // For each key its energy, and the energy times the distance in cents.
    let mut keys = [[0.0; 2]; 128];
    for (k, energy) in lines.iter().enumerate() {
        let hz = k as f64 * f64::from(RATE) / WINDOW as f64;
        if (25.0..=5000.0).contains(&hz) {
            let exact = 69.0 + 12.0 * libm::log2(hz / 440.0);
            let key = &mut keys[exact.round() as usize];
            key[0] += energy;
            key[1] += energy * 100.0 * (exact - exact.round());
        }
    }
    array::from_fn(|class| {
        let octaves = || keys[class..].iter().step_by(12);
        let energy: f64 = octaves().map(|key| key[0]).sum();
        let lowest = octaves().position(|key| key[0] >= energy / 8.0).unwrap_or(0);
        Group { key: class + 12 * lowest, energy, cents: octaves().map(|key| key[1]).sum::<f64>() / energy }
    })
}

fn strongest(groups: &[Group]) -> f64 {
    groups.iter().map(|group| group.energy).fold(0.0, f64::max)
}

/// The notes of a sound.
fn notes(frames: &[f64]) -> Notes {
    let Strong { why, tones, overtones, energy } = strong(frames);
    let tone = |group: Group| Tone {
        key: key_name(group.key as u8),
        share_percent: (100.0 * group.energy / energy).round() as u32,
        cents: group.cents.round() as i32,
    };
    let [keys, overtones] = [tones, overtones].map(|groups| groups.into_iter().map(tone).collect());
    Notes { sure: why.is_none(), why, keys, overtones }
}

/// The keys of the notes of a lane's sound. None when they are not sure.
pub(crate) fn sure_keys(kit: &Kit, lane: usize) -> Result<Option<Vec<usize>>> {
    let Strong { why, tones, .. } = strong(&played(kit, lane)?);
    Ok(why.is_none().then(|| tones.iter().map(|group| group.key).collect()))
}

/// The tones that are strong in a sound, whatever their octave.
struct Strong {
    /// Why they are not sure.
    why: Option<&'static str>,
    tones: Vec<Group>,
    overtones: Vec<Group>,
    /// Of the whole sound.
    energy: f64,
}

fn strong(frames: &[f64]) -> Strong {
    // A window that begins and ends at zero, while the sound is within 40 dB
    // of its loudest block. It keeps the notes of a short sound apart.
    let part = loud(frames, 1.0e-4);
    let part = &frames[part.start..part.end.min(part.start + WINDOW)];
    let shape = |i: usize| (1.0 - libm::cos(TAU * (i as f64 + 0.5) / part.len() as f64)) / 2.0;
    let mut x: Vec<f64> = part.iter().enumerate().map(|(i, x)| x * shape(i)).collect();
    x.resize(WINDOW, 0.0);
    let lines = spectrum(&x);
    let energy: f64 = lines.iter().sum();
    let mut found = groups(&lines).to_vec();
    let most = strongest(&found);
    // In silence all twelve stay, which are too many to be notes.
    found.retain(|group| group.energy >= most / 5.0);
    found.sort_by_key(|group| group.key);
    let share = |groups: &[Group], of: f64| groups.iter().map(|group| group.energy).sum::<f64>() / of;
    let together = share(&found, energy);
    // That window leaves out the loud start of a drum, and what comes later.
    // So the whole sound has to have these notes, and no other one.
    let mut whole = Lines::new(WINDOW);
    frames.iter().for_each(|&x| whole.push(x));
    let whole = whole.finish();
    let (same, others): (Vec<Group>, Vec<Group>) =
        groups(&whole).iter().partition(|group| found.iter().any(|note| note.key % 12 == group.key % 12));
    let agrees =
        share(&same, whole.iter().sum()) >= OF_WHOLE && strongest(&others) <= OTHER_KEY * strongest(&same);
    let why = if found.len() > 5 || together < 0.4 || !agrees {
        found.clear();
        Some("no clear note")
    } else if together < 0.7 {
        Some("much of it is noise")
    } else if found.windows(2).any(|two| two[1].key - two[0].key == 1) {
        Some("two neighbouring keys")
    } else if found.iter().any(|group| group.energy == most && group.cents.abs() > BETWEEN) {
        Some(TWO_KEYS)
    } else {
        None
    };
    let partial = |high: &Group, low: &Group| OVERTONES.iter().any(|steps| low.key + steps == high.key);
    let (overtones, tones) = found.iter().partition(|high| found.iter().any(|low| partial(high, low)));
    Strong { why, tones, overtones, energy }
}

/// What is told about the eight sounds of a kit with this name.
pub fn sounds(kit: &Kit, name: &str) -> Result<Sounds> {
    let lanes = (0..LANES.len()).map(|lane| sound(kit, lane)).collect::<Result<_>>()?;
    Ok(Sounds { kit: name.to_owned(), lanes })
}

/// A level as a word of a table. Silence has none.
pub(crate) fn level(db: Option<f64>) -> String {
    db.map_or("-".to_owned(), |db| format!("{db:.1}"))
}

impl fmt::Display for Sounds {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        writeln!(f, "{}", self.kit)?;
        let widest = self.lanes.iter().map(|sound| sound.sound.chars().count()).max().unwrap_or(0).max(5);
        let mut line = |[lane, sound, length, rings, kind, peak, loud]: [&str; 7],
                        bands: [&str; 5],
                        notes: &str| {
            let [a, b, c, d, e] = bands;
            writeln!(
                f,
                "{lane:<5}  {sound:<widest$}  {length:>6}  {rings:>6}  {kind:<5}  {peak:>5}  {loud:>5}  {a:>3}  {b:>4}  {c:>3}  {d:>3}  {e:>3}  {notes}"
            )
        };
        let head = ["Lane", "Sound", "Length", "Rings", "Kind", "Peak", "Loud"];
        line(head, ["<60", "-250", "-1k", "-4k", ">4k"], "Notes")?;
        for sound in &self.lanes {
            let seconds = [sound.seconds, sound.rings_seconds].map(|seconds| format!("{seconds:.2}s"));
            let levels = [sound.peak_db, sound.loud_db].map(level);
            let bands = sound.bands_percent.map(|bands| bands.map(|share| share.to_string()));
            let bands = bands.unwrap_or_else(|| array::from_fn(|_| "-".to_owned()));
            let notes = sound.notes.as_ref().map(ToString::to_string);
            let notes = notes.or(sound.tempo.as_ref().map(ToString::to_string)).unwrap_or_default();
            let [length, rings] = &seconds;
            let [peak, loud] = &levels;
            line(
                [sound.lane, &sound.sound, length, rings, sound.kind, peak, loud],
                bands.each_ref().map(String::as_str),
                &notes,
            )?;
        }
        Ok(())
    }
}

impl fmt::Display for Notes {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self.why {
            Some(why) if self.keys.is_empty() => return f.write_str(why),
            Some(why) => write!(f, "not sure ({why}): ")?,
            None => {}
        }
        let key = |tone: &Tone| match tone.cents {
            cents if self.why == Some(TWO_KEYS) && f64::from(cents.abs()) > BETWEEN => {
                format!("{} {cents:+} cents", tone.key)
            }
            _ => tone.key.clone(),
        };
        let [keys, overtones] = [&self.keys, &self.overtones].map(|tones| tones.iter().map(key));
        f.write_str(&keys.collect::<Vec<_>>().join(" "))?;
        match overtones.collect::<Vec<_>>().as_slice() {
            [] => Ok(()),
            [one] => write!(f, ", overtone {one}"),
            more => write!(f, ", overtones {}", more.join(" ")),
        }
    }
}

impl fmt::Display for Tempo {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let sure = if self.sure { "" } else { ", not sure" };
        write!(f, "{:.1} BPM{sure} ({} of 16 slices begin with a hit)", self.bpm, self.on_slices)
    }
}
