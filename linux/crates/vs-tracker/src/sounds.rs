//! What the sounds of a kit are like, in numbers, for somebody who cannot
//! hear them. All is measured on what the sampler plays of a sound alone.
use crate::{
    Kit, LANES, ROOTS, Render, Result, Step,
    measure::{Bands, RATE, db, percent},
    tick_frame,
};
use serde::Serialize;

/// The lane whose sound is played in 16 slices.
const BREAK: usize = 3;
/// The frames of a block of 10 ms.
const BLOCK: usize = RATE as usize / 100;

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
}

/// What the sampler plays of the sound alone. The lane Break: its 16 slices in turn.
pub(crate) fn played(kit: &Kit, lane: usize) -> Result<Vec<f64>> {
    let wave = kit.slots.get(lane).ok_or("Select a lane first.")?;
    // The longest gate at the slowest tempo: 7.92 seconds.
    let (gate, bpm) = (95, 30);
    let most = tick_frame(u32::from(gate), bpm, RATE) as usize;
    let slices: u8 = if lane == BREAK { 16 } else { 1 };
    let mut frames = Vec::new();
    for slice in 0..slices {
        let step = Step { key: ROOTS[lane] + slice, velocity: 127, gate, ..Step::brush(lane) };
        let mut render = Render::audition(kit.clone(), RATE, lane as u8, step, bpm)?;
        let begin = |slice: u8| usize::from(slice) * wave.pcm.len() / usize::from(slices);
        let length = (begin(slice + 1) - begin(slice)) * RATE as usize;
        let heard = length.div_ceil(wave.rate as usize).min(most);
        frames.extend((0..heard).map_while(|_| render.next_parts()).map(|parts| f64::from(parts[lane])));
    }
    Ok(frames)
}

pub fn sound(kit: &Kit, lane: usize) -> Result<Sound> {
    let frames = played(kit, lane)?;
    let wave = &kit.slots[lane];
    // A block that the end of the sound cuts is filled with silence.
    let blocks: Vec<f64> = frames.chunks(BLOCK).map(|block| block.iter().map(|x| x * x).sum()).collect();
    let loudest = blocks.iter().copied().fold(0.0, f64::max);
    // 20 dB are a hundredth of the energy. Silence does not ring.
    let rings = |&block: &f64| block > 0.0 && block >= loudest / 100.0;
    let rings = blocks.iter().rposition(rings).map_or(0, |last| last + 1);
    let rings_seconds = hundredths((rings * BLOCK).min(frames.len()) as f64 / f64::from(RATE));
    let loud = (0..blocks.len()).map(|at| blocks[at..].iter().take(5).sum()).fold(0.0, f64::max);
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
        loud_db: db((loud / (5 * BLOCK) as f64).sqrt()),
        bands_percent: percent(bands.finish()),
    })
}

fn hundredths(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}
