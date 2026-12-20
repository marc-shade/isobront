//! Sample-locked rendering. Every strike uses its absolute MIDI tick, including
//! the last bar. The WAV writer and the ALSA worker consume the same frames.
use super::{Kit, LANES, RATES, ROOTS, Result};
use crate::kit::Wave;
// Keep the 24-bit rounding of the mix and peak limiter stable across Linux
// hosts. Their system tanhf functions can disagree in the last sample bit.
use libm::tanhf;
use std::{
    f64::consts::PI,
    fs::{self, File},
    io::BufWriter,
    path::Path,
    sync::OnceLock,
};
use vs_engine::{PrintPlan, Song, TICKS_PER_BAR, TICKS_PER_BEAT};

pub fn tick_frame(tick: u32, bpm: u16, rate: u32) -> u64 {
    let denom = u64::from(bpm) * u64::from(TICKS_PER_BEAT);
    (u64::from(tick) * 60 * u64::from(rate) + denom / 2) / denom
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bus {
    Mix,
    /// Fold the actual stereo master down to the left input. The unused
    /// right output stays silent, including during the release tail.
    Mono,
    Pair(u8),
    Solo(u8),
}

impl From<PrintPlan> for Bus {
    fn from(plan: PrintPlan) -> Self {
        match plan {
            PrintPlan::Mono { .. } => Self::Mono,
            PrintPlan::Stereo { .. } => Self::Mix,
            PrintPlan::Individual { pair, .. } => Self::Pair(pair),
        }
    }
}

impl Bus {
    pub fn valid(self) -> bool {
        match self {
            Self::Mix | Self::Mono => true,
            Self::Pair(p) => p < 4,
            Self::Solo(s) => s < 8,
        }
    }
    pub fn stereo(self, parts: [f32; 8]) -> [f32; 2] {
        match self {
            Self::Mono => {
                let [left, right] = Self::Mix.stereo(parts);
                [(left + right) * 0.5, 0.0]
            }
            Self::Mix => {
                let mut lr = [0.0; 2];
                for (lane, &x) in parts.iter().enumerate() {
                    let pan = [0.0, 0.04, -0.26, 0.18, 0.0, 0.04, -0.29, 0.35][lane];
                    lr[0] += x * (1.0 - pan);
                    lr[1] += x * (1.0 + pan);
                }
                lr.map(|v| tanhf(v * 0.74) * 0.89)
            }
            Self::Pair(n) if n < 4 => {
                let i = usize::from(n) * 2;
                [parts[i], parts[i + 1]]
            }
            Self::Solo(n) if n < 8 => [parts[usize::from(n)]; 2],
            _ => panic!("invalid output bus"),
        }
    }
}

// Polyphase windowed sinc. All tables are built before the playback loop.
// Downward bandwidth steps prevent an up-pitched sample from folding back.
const TAPS: usize = 32;
const PHASES: usize = 256;
type Kernel = [f32; TAPS];
const CUTS: [f64; 19] = [
    1.0, 0.95, 0.91, 0.85, 0.79, 0.74, 0.68, 0.62, 0.56, 0.50, 0.44, 0.39, 0.34, 0.29, 0.24, 0.19, 0.14,
    0.09, 0.04,
];
fn tables() -> &'static [Kernel] {
    static COEFFS: OnceLock<Vec<Kernel>> = OnceLock::new();
    COEFFS.get_or_init(|| {
        let mut lut = Vec::with_capacity(CUTS.len() * PHASES);
        for scale in CUTS {
            let cut = 0.96 * scale;
            for phase in 0..PHASES {
                let mut weights = std::array::from_fn(|i| {
                    let x = i as f64 - 15.0 - phase as f64 / PHASES as f64;
                    let w = 0.42 + 0.5 * (PI * x / 16.0).cos() + 0.08 * (PI * x / 8.0).cos();
                    (w * if x == 0.0 { cut } else { (PI * cut * x).sin() / (PI * x) }) as f32
                });
                let total = weights.iter().sum::<f32>();
                for w in &mut weights {
                    *w /= total;
                }
                lut.push(weights);
            }
        }
        lut
    })
}

#[derive(Clone, Copy)]
struct Voice {
    key: u8,
    gain: f32,
    start: usize,
    end: usize,
    reverse: bool,
    step: f64,
    table: usize,
    frame: u64,
    stop: u64,
    attack: u32,
    release: u32,
}

impl Voice {
    fn new(wave: &Wave, rate: u32, lane: usize, key: u8, velocity: u8) -> Self {
        let chop = lane == 3;
        let slice = usize::from(key.wrapping_sub(60) & 15);
        let len = wave.pcm.len();
        let (start, end) = if chop { (slice * len / 16, (slice + 1) * len / 16) } else { (0, len) };
        let reverse = chop && (76..92).contains(&key);
        let pitch = if chop { 0.0 } else { f64::from(key) - f64::from(ROOTS[lane]) };
        let step = f64::from(wave.rate) / f64::from(rate) * 2.0_f64.powf(pitch / 12.0);
        let table = CUTS.iter().position(|c| *c * step <= 1.00001).unwrap_or(CUTS.len() - 1) * PHASES;
        let amp = [0.84, 0.83, 0.54, 0.74, 0.74, 0.62, 0.68, 0.65][lane];
        let attack = rate / [4000, 4000, 4000, 1900, 220, 320, 420, 110][lane];
        let release = rate / [13, 17, 55, 180, 36, 14, 4, 2][lane];
        Self {
            key,
            start,
            end,
            reverse,
            step,
            table,
            frame: 0,
            stop: u64::MAX,
            attack,
            release,
            gain: amp * f32::from(velocity) / 127.0,
        }
    }

    fn next(&mut self, wave: &Wave, coeffs: &[Kernel]) -> Option<f32> {
        let age = self.frame;
        let after = age.saturating_sub(self.stop);
        let x = age as f64 * self.step;
        let left = (self.end - self.start) as f64 - x;
        if left <= 0.0 || after >= u64::from(self.release) {
            return None;
        }
        let pos = if self.reverse { self.end as f64 - 1.0 - x } else { self.start as f64 + x };
        let base = pos.floor() as isize;
        let phase = ((pos - pos.floor()) * PHASES as f64) as usize;
        let src = wave.pcm.as_ref();
        let y = if self.step == 1.0 {
            src[base as usize]
        } else {
            let k = &coeffs[self.table + phase.min(PHASES - 1)];
            let a = base - 15;
            if a >= self.start as isize && a + TAPS as isize <= self.end as isize {
                src[a as usize..][..TAPS].iter().zip(k).map(|(x, c)| x * c).sum()
            } else {
                k.iter()
                    .enumerate()
                    .filter_map(|(j, c)| {
                        let i = (a + j as isize) as usize;
                        (self.start..self.end).contains(&i).then(|| c * src[i])
                    })
                    .sum()
            }
        };
        let into = (age as f32 / self.attack as f32).min(1.0);
        let envelope = (1.0 - after as f32 / self.release as f32).min(1.0);
        let edge = (left / (self.step * 48.0)).min(1.0) as f32;
        self.frame += 1;
        Some(y * self.gain * into * envelope * envelope * edge)
    }
}

/// One sampler voice per lane, with a short de-click overlap at each retrigger.
pub struct Player {
    kit: Kit,
    coeffs: &'static [Kernel],
    rate: u32,
    current: [Option<Voice>; 8],
    retiring: [Option<Voice>; 8],
}

impl Player {
    pub fn new(kit: Kit, rate: u32) -> Result<Self> {
        if !RATES.contains(&rate) {
            return Err("Choose 32000, 44100 or 48000 Hz.".into());
        }
        Ok(Self { kit, coeffs: tables(), rate, current: [None; 8], retiring: [None; 8] })
    }

    pub fn midi(&mut self, status: u8, key: u8, velocity: u8) {
        let i = usize::from(status & 15);
        if i >= 8 || key > 127 || velocity > 127 {
            return;
        }
        let on = status & 0xf0 == 0x90 && velocity != 0;
        if on {
            self.retiring[i] = self.current[i].take().map(|mut old| {
                let reduced = self.rate / 500;
                let remaining = 1.0 - old.frame.saturating_sub(old.stop) as f32 / old.release as f32;
                old.gain *= remaining.max(0.0).powi(2);
                old.release = reduced;
                old.stop = old.frame;
                old
            });
            self.current[i] = Some(Voice::new(&self.kit.slots[i], self.rate, i, key, velocity));
        } else if matches!(status & 0xf0, 0x80 | 0x90) {
            if let Some(v) = &mut self.current[i]
                && v.key == key
            {
                v.stop = v.stop.min(v.frame);
            }
        } else if status & 0xf0 == 0xb0 && matches!(key, 120 | 123) {
            self.current[i] = None;
            self.retiring[i] = None;
        }
    }

    pub fn parts(&mut self) -> [f32; 8] {
        std::array::from_fn(|i| {
            let mut sum = 0.0;
            for slot in [&mut self.current[i], &mut self.retiring[i]] {
                if let Some(v) = slot {
                    if let Some(y) = v.next(&self.kit.slots[i], self.coeffs) {
                        sum += y;
                    } else {
                        *slot = None;
                    }
                }
            }
            // Cap sample peaks even on hard cuts.
            let a = sum.abs();
            if a > 0.76 { sum.signum() * (0.76 + 0.11 * tanhf((a - 0.76) / 0.11)) } else { sum }
        })
    }
}

pub struct Render {
    player: Player,
    notes: Vec<(u64, u8, u8, u8)>,
    index: usize,
    cursor: u64,
    duration: u64,
    music: u64,
    looping: bool,
}

impl Render {
    /// Audition the step in the inspector before committing it to a pattern.
    pub fn audition(kit: Kit, rate: u32, lane: u8, step: crate::Step, bpm: u16) -> Result<Self> {
        if !vs_engine::TEMPI.contains(&bpm) {
            return Err("Tempo outside the sequencer range.".into());
        }
        let mut notes = Vec::new();
        let mut end = 0;
        for note in step.strikes(0, lane)? {
            end = note.start + note.length;
            notes.push((tick_frame(note.start, bpm, rate), 0x90 + lane, note.key, note.velocity));
            notes.push((tick_frame(end, bpm, rate), 0x80 + lane, note.key, 0));
        }
        Self::scheduled(kit, rate, notes, tick_frame(end + 1, bpm, rate), false)
    }

    pub fn new(song: &Song, kit: Kit, rate: u32, bar: Option<u16>, looping: bool) -> Result<Self> {
        let mut notes = Vec::new();
        if bar.is_some_and(|b| b >= song.bars()) {
            return Err("Bar outside song.".into());
        }
        let begin = bar.map_or(0, |b| u32::from(b) * TICKS_PER_BAR);
        let end = if bar.is_some() { begin + TICKS_PER_BAR } else { song.end() };
        let frame = |tick| tick_frame(tick - begin, song.bpm(), rate);
        for e in song
            .events()
            .iter()
            .filter(|e| e.channel() < 8 && e.tick >= begin && e.tick < end && e.key().is_some())
        {
            notes.push((frame(e.tick), e.status, e.a, e.b));
        }
        if !notes.iter().any(|(_, s, _, b)| s & 0xf0 == 0x90 && *b > 0) {
            return Err("No notes on tracker lanes 1–8.".into());
        }
        Self::scheduled(kit, rate, notes, frame(end), looping)
    }

    fn scheduled(
        kit: Kit,
        rate: u32,
        notes: Vec<(u64, u8, u8, u8)>,
        music: u64,
        looping: bool,
    ) -> Result<Self> {
        Ok(Self {
            notes,
            player: Player::new(kit, rate)?,
            index: 0,
            cursor: 0,
            duration: music + (vs_engine::PRINT_TAIL.as_secs_f64() * f64::from(rate)).round() as u64,
            music,
            looping,
        })
    }
    pub fn frames(&self) -> u64 {
        self.duration
    }
    pub fn elapsed(&self) -> u64 {
        self.cursor
    }
    /// The Arrange ruler starts at a MIDI tick with no held keys. Keep the
    /// full schedule so a loop still returns to the beginning of the song.
    pub fn locate(&mut self, frame: u64) -> Result<()> {
        if frame >= self.music {
            return Err("Position outside song.".into());
        }
        self.rewind();
        self.cursor = frame;
        self.index = self.notes.partition_point(|&(at, ..)| at < frame);
        Ok(())
    }
    pub(crate) fn set_looping(&mut self, looping: bool) {
        self.looping = looping;
    }
    pub fn sounds(&self, bus: Bus) -> bool {
        self.notes.iter().any(|&(_, status, _, v)| {
            let lane = status & 15;
            status & 0xf0 == 0x90
                && v > 0
                && match bus {
                    Bus::Mix | Bus::Mono => true,
                    Bus::Pair(p) => lane / 2 == p,
                    Bus::Solo(i) => lane == i,
                }
        })
    }
    pub fn rate(&self) -> u32 {
        self.player.rate
    }
    pub(crate) fn rewind(&mut self) {
        self.index = 0;
        self.cursor = 0;
        self.player.current = [None; 8];
        self.player.retiring = [None; 8];
    }
    pub fn next_parts(&mut self) -> Option<[f32; 8]> {
        if self.cursor == self.music {
            for i in 0..8 {
                if let Some(v) = &mut self.player.current[i] {
                    v.stop = v.stop.min(v.frame);
                }
            }
            if self.looping {
                self.index = 0;
                self.cursor = 0;
            }
        }
        if self.cursor >= self.duration {
            return None;
        }
        while let Some(&(frame, status, a, b)) = self.notes.get(self.index) {
            if frame > self.cursor {
                break;
            }
            self.player.midi(status, a, b);
            self.index += 1;
        }
        self.cursor += 1;
        Some(self.player.parts())
    }
}

fn quantize(x: f32) -> i32 {
    (x * 8388607.0).round() as i32
}
type Writer = hound::WavWriter<BufWriter<File>>;
fn wav(path: &Path, rate: u32, channels: u16) -> Result<Writer> {
    let spec = hound::WavSpec {
        channels,
        sample_rate: rate,
        bits_per_sample: 24,
        sample_format: hound::SampleFormat::Int,
    };
    hound::WavWriter::create(path, spec).map_err(|e| e.to_string())
}

/// One pass through the instrument bank feeds every file. No per-file gain.
pub fn export(song: &Song, kit: Kit, rate: u32, folder: &Path) -> Result<u64> {
    if let Some(message) = song.too_big_for_atari() {
        return Err(message);
    }
    if song.events().iter().any(|e| e.channel() >= 8 && e.key().is_some_and(|(_, v)| v > 0)) {
        return Err("Move notes from channels 9–16 into lanes 1–8 before printing.".into());
    }
    let names = kit.names.clone();
    let mut render = Render::new(song, kit.clone(), rate, None, false)?;
    fs::create_dir(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let samples = kit.snapshot(folder)?;
    let mut tracks = Vec::new();
    for (i, name) in LANES.iter().enumerate() {
        tracks.push(wav(&folder.join(format!("{:02}-{name}.wav", i + 1)), rate, 1)?);
    }
    let mut pairs = Vec::new();
    for i in 0..4 {
        pairs.push(wav(&folder.join(format!("Pair-{:02}-{:02}.wav", 2 * i + 1, 2 * i + 2)), rate, 2)?);
    }
    let mut mix = wav(&folder.join("Mix.wav"), rate, 2)?;
    let mut peaks = [0.0f32; 8];
    while let Some(samples) = render.next_parts() {
        for (i, x) in samples.iter().enumerate() {
            peaks[i] = peaks[i].max(x.abs());
            let v = quantize(*x);
            tracks[i].write_sample(v).map_err(|e| e.to_string())?;
            pairs[i / 2].write_sample(v).map_err(|e| e.to_string())?;
        }
        for v in Bus::Mix.stereo(samples) {
            mix.write_sample(quantize(v)).map_err(|e| e.to_string())?;
        }
    }
    for file in tracks.into_iter().chain(pairs).chain([mix]) {
        file.finalize().map_err(|e| e.to_string())?;
    }
    fs::write(folder.join("SONG1.MID"), song.to_midi()).map_err(|e| e.to_string())?;
    let details = serde_json::json!({"rate_hz":rate,"bits":24,"bars":song.bars(),"bpm":song.bpm(),
        "frames":render.frames(),"lanes":LANES,"voices":names,"peak":peaks,"lead_frames":0,
        "print_pairs":[[1,2],[3,4],[5,6],[7,8]],"custom_samples":samples});
    let manifest = folder.join("session.json.partial");
    fs::write(&manifest, serde_json::to_vec_pretty(&details).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    fs::rename(manifest, folder.join("session.json")).map_err(|e| e.to_string())?;
    Ok(render.frames())
}
