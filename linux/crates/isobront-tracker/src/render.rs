//! Sample-locked rendering. Every strike uses its absolute MIDI tick, including
//! the last bar. The WAV writer and the ALSA worker consume the same frames.
//! A render can also hand its notes to the instruments of the tracks.
use super::{Kit, LANES, RATES, ROOTS, Result, Step};
use crate::{clock::Round, kit::Wave};
// Keep the 24-bit rounding of the mix and peak limiter stable across Linux
// hosts. Their system tanhf functions can disagree in the last sample bit.
use isobront_engine::{PrintPlan, Song, TICKS_PER_BAR, TICKS_PER_BEAT};
use isobront_link::Feed;
use libm::tanhf;
use std::{
    f64::consts::PI,
    fs::{self, File},
    io::BufWriter,
    path::Path,
    sync::OnceLock,
    time::{Duration, Instant},
};

/// A strike that waited longer than this is not played any more.
const OLD: Duration = Duration::from_millis(250);

pub fn tick_frame(tick: u32, bpm: u16, rate: u32) -> u64 {
    let denom = u64::from(bpm) * u64::from(TICKS_PER_BEAT);
    (u64::from(tick) * 60 * u64::from(rate) + denom / 2) / denom
}

/// The tick that plays at this frame: the last one that began there or before.
pub(crate) fn frame_tick(frame: u64, bpm: u16, rate: u32) -> u32 {
    let denom = u64::from(bpm) * u64::from(TICKS_PER_BEAT);
    (((frame + 1) * denom - denom / 2 - 1) / (60 * u64::from(rate))) as u32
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
    /// This lane is heard on it.
    pub fn has(self, lane: u8) -> bool {
        match self {
            Self::Mix | Self::Mono => true,
            Self::Pair(p) => lane / 2 == p,
            Self::Solo(i) => lane == i,
        }
    }
    pub fn stereo(self, parts: [f32; 8]) -> [f32; 2] {
        match self {
            Self::Mono => {
                let [left, right] = Self::Mix.stereo(parts);
                [(left + right) * 0.5, 0.0]
            }
            Self::Mix => Self::pushed(parts).map(|v| tanhf(v) * 0.89),
            Self::Pair(n) if n < 4 => {
                let i = usize::from(n) * 2;
                [parts[i], parts[i + 1]]
            }
            Self::Solo(n) if n < 8 => [parts[usize::from(n)]; 2],
            _ => panic!("invalid output bus"),
        }
    }

    /// The two sides of the mix as they go into the peak limiter.
    pub(crate) fn pushed(parts: [f32; 8]) -> [f32; 2] {
        let mut lr = [0.0; 2];
        for (lane, &x) in parts.iter().enumerate() {
            let pan = [0.0, 0.04, -0.26, 0.18, 0.0, 0.04, -0.29, 0.35][lane];
            lr[0] += x * (1.0 - pan);
            lr[1] += x * (1.0 + pan);
        }
        lr.map(|v| v * 0.74)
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

/// The samples that a strike of this key plays when nothing ends it, in their
/// order, and how many of them it plays in a second.
pub(crate) fn struck(kit: &Kit, lane: usize, key: u8) -> (Vec<f64>, f64) {
    let (wave, rate) = (&kit.slots[lane], RATES[0]);
    let voice = Voice::new(wave, rate, lane, key, 127);
    let mut samples: Vec<f64> = wave.pcm[voice.start..voice.end].iter().map(|&x| x.into()).collect();
    if voice.reverse {
        samples.reverse();
    }
    (samples, voice.step * f64::from(rate))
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

/// A message of the song: its frame, the status, the key and the velocity.
type Timed = (u64, u8, u8, u8);

/// Who began the last sound of a lane.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Owner {
    Nobody,
    /// A note of the song, which began at this frame of the round.
    Song {
        key: u8,
        since: u64,
    },
    /// A strike on a pad. A one-shot ends by itself at this frame of the clock.
    Strike {
        key: u8,
        ends: Option<u64>,
    },
}

/// The way of the notes to the instruments of the lanes, and how loud the
/// samples of the lanes are beside them.
struct Outlet {
    feed: Feed,
    /// Only the lanes that are heard here strike.
    bus: Bus,
    /// The key that each lane struck and did not release yet.
    held: [Option<u8>; 8],
    /// What was struck since the last block: the frame of the clock, the lane,
    /// the key, and the velocity, which is 0 for a release.
    notes: Vec<(u64, u8, u8, u8)>,
    level: [f32; 8],
}

impl Outlet {
    /// A sampler voice gets this at this frame of the clock.
    fn midi(&mut self, clock: u64, status: u8, key: u8, velocity: u8) {
        let lane = status & 15;
        let i = usize::from(lane);
        if status & 0xf0 == 0x90 && velocity > 0 {
            self.end(clock, i);
            if self.bus.has(lane) && self.feed.plays(i) {
                self.held[i] = Some(key);
                self.notes.push((clock, lane, key, velocity));
            }
        } else if self.held[i] == Some(key) {
            self.end(clock, i);
        }
    }

    /// The lane releases what it struck.
    fn end(&mut self, clock: u64, lane: usize) {
        if let Some(key) = self.held[lane].take() {
            self.notes.push((clock, lane as u8, key, 0));
        }
    }

    /// Takes the samples away from the lanes that do not play them. A change
    /// in a song that plays takes some milliseconds, so that it does not click.
    fn level(&mut self, parts: &mut [f32; 8]) {
        for (i, (part, level)) in parts.iter_mut().zip(&mut self.level).enumerate() {
            let step = if self.feed.samples(i) { FADE } else { -FADE };
            *level = (*level + step).clamp(0.0, 1.0);
            *part *= *level;
        }
    }
}

/// How much louder or softer the samples of a lane get with each frame.
const FADE: f32 = 1.0 / 256.0;

pub struct Render {
    player: Player,
    outlet: Option<Outlet>,
    notes: Vec<Timed>,
    index: usize,
    cursor: u64,
    duration: u64,
    music: u64,
    looping: bool,
    bpm: u16,
    /// The first tick of the round and its end.
    begin: u32,
    end: u32,
    owners: [Owner; 8],
    /// The frames that were played, also while the song rested.
    clock: u64,
    /// The last strike on each lane: its key, and when it was.
    struck: [Option<(u8, u64)>; 8],
    /// Notes that are left out at their next place: frame, status and key.
    skip: Vec<(u64, u8, u8)>,
}

impl Render {
    /// Audition the step in the inspector before committing it to a pattern.
    pub fn audition(kit: Kit, rate: u32, lane: u8, step: crate::Step, bpm: u16) -> Result<Self> {
        if !isobront_engine::TEMPI.contains(&bpm) {
            return Err("Tempo outside the sequencer range.".into());
        }
        let mut notes = Vec::new();
        let mut end = 0;
        for note in step.strikes(0, lane)? {
            end = note.start + note.length;
            notes.push((tick_frame(note.start, bpm, rate), 0x90 + lane, note.key, note.velocity));
            notes.push((tick_frame(end, bpm, rate), 0x80 + lane, note.key, 0));
        }
        Self::scheduled(kit, rate, notes, (bpm, 0, end + 1), false)
    }

    pub fn new(song: &Song, kit: Kit, rate: u32, bar: Option<u16>, looping: bool) -> Result<Self> {
        let (notes, begin, end) = Self::notes_of(song, rate, bar)?;
        if !notes.iter().any(|(_, s, _, b)| s & 0xf0 == 0x90 && *b > 0) {
            return Err("No notes on tracker lanes 1–8.".into());
        }
        Self::scheduled(kit, rate, notes, (song.bpm(), begin, end), looping)
    }

    /// The song for an output that stays open: it goes round, and a song
    /// without a note is silent.
    pub fn live(song: &Song, kit: Kit, rate: u32, bar: Option<u16>) -> Result<Self> {
        let (notes, begin, end) = Self::notes_of(song, rate, bar)?;
        Self::scheduled(kit, rate, notes, (song.bpm(), begin, end), true)
    }

    /// The notes of the song, or of one bar, at their frames, with the first
    /// tick and the end.
    fn notes_of(song: &Song, rate: u32, bar: Option<u16>) -> Result<(Vec<Timed>, u32, u32)> {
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
        Ok((notes, begin, end))
    }

    /// `round`: the tempo, the first tick and the end.
    fn scheduled(
        kit: Kit,
        rate: u32,
        notes: Vec<Timed>,
        round: (u16, u32, u32),
        looping: bool,
    ) -> Result<Self> {
        let (bpm, begin, end) = round;
        let music = tick_frame(end - begin, bpm, rate);
        Ok(Self {
            notes,
            player: Player::new(kit, rate)?,
            outlet: None,
            index: 0,
            cursor: 0,
            duration: music + (isobront_engine::PRINT_TAIL.as_secs_f64() * f64::from(rate)).round() as u64,
            music,
            looping,
            bpm,
            begin,
            end,
            owners: [Owner::Nobody; 8],
            clock: 0,
            struck: [None; 8],
            skip: Vec::new(),
        })
    }
    /// From now on the lanes also strike the instruments that they play on,
    /// and only those of their samples are heard that are wanted. `bus` is
    /// where the frames go. A pass and a file have all samples and no
    /// instrument, so they do without this.
    pub fn with_instruments(mut self, feed: Feed, bus: Bus) -> Self {
        let level = std::array::from_fn(|lane| f32::from(u8::from(feed.samples(lane))));
        self.outlet = Some(Outlet { feed, bus, held: [None; 8], notes: Vec::new(), level });
        self
    }

    /// The frames so far went to a device at `written`, which held so many of
    /// them then. So the notes in them are heard when those frames are.
    pub(crate) fn strike(&mut self, written: Instant, waits: u64) {
        let Some(outlet) = &mut self.outlet else { return };
        outlet.feed.goes_on(written);
        for (clock, lane, key, velocity) in outlet.notes.drain(..) {
            let ahead = waits.saturating_sub(self.clock - clock);
            let at = written + Duration::from_secs_f64(ahead as f64 / f64::from(self.player.rate));
            outlet.feed.note(at, lane, key, velocity);
        }
    }

    /// For the voice of a lane, and for its instrument.
    fn midi(&mut self, status: u8, key: u8, velocity: u8) {
        self.player.midi(status, key, velocity);
        if let Some(outlet) = &mut self.outlet {
            outlet.midi(self.clock, status, key, velocity);
        }
    }

    /// The instrument of a lane releases what it plays. The voice ends in
    /// its own way.
    fn release(&mut self, lane: usize) {
        if let Some(outlet) = &mut self.outlet {
            outlet.end(self.clock, lane);
        }
    }

    fn parts(&mut self) -> [f32; 8] {
        let mut parts = self.player.parts();
        if let Some(outlet) = &mut self.outlet {
            outlet.level(&mut parts);
        }
        parts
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
        // The notes of the song are cut. What was struck goes on.
        for lane in 0..8 {
            if !matches!(self.owners[lane], Owner::Strike { .. }) {
                self.player.current[lane] = None;
                self.player.retiring[lane] = None;
                self.release(lane);
            }
        }
        self.skip.clear();
        self.cursor = frame;
        self.index = self.notes.partition_point(|&(at, ..)| at < frame);
        Ok(())
    }
    /// The round that it plays.
    pub(crate) fn round(&self) -> Round {
        Round { bpm: self.bpm, rate: self.rate(), begin: self.begin, end: self.end }
    }
    pub(crate) fn looping(&self) -> bool {
        self.looping
    }
    /// It goes round from now on, or ends at the end of this round.
    pub fn set_looping(&mut self, looping: bool) {
        self.looping = looping;
    }
    pub fn sounds(&self, bus: Bus) -> bool {
        self.notes.iter().any(|&(_, status, _, v)| status & 0xf0 == 0x90 && v > 0 && bus.has(status & 15))
    }
    pub fn rate(&self) -> u32 {
        self.player.rate
    }
    pub(crate) fn rewind(&mut self) {
        self.index = 0;
        self.cursor = 0;
        self.skip.clear();
        self.player.current = [None; 8];
        self.player.retiring = [None; 8];
        (0..8).for_each(|lane| self.release(lane));
    }
    pub fn next_parts(&mut self) -> Option<[f32; 8]> {
        if self.cursor == self.music {
            for i in 0..8 {
                // A strike is no note of the song: the end of the round does not let it go.
                if matches!(self.owners[i], Owner::Strike { .. }) {
                    continue;
                }
                if let Some(v) = &mut self.player.current[i] {
                    v.stop = v.stop.min(v.frame);
                }
                self.release(i);
            }
        }
        // Later than there only if it was to end, and is to go round since.
        if self.looping && self.cursor >= self.music {
            self.index = 0;
            self.cursor = 0;
        }
        if self.cursor >= self.duration {
            return None;
        }
        self.gates();
        while let Some(&note) = self.notes.get(self.index) {
            if note.0 > self.cursor {
                break;
            }
            self.sing(note);
            self.index += 1;
        }
        self.skip.retain(|&(at, ..)| at != self.cursor);
        self.cursor += 1;
        self.clock += 1;
        Some(self.parts())
    }

    /// A note of the song begins or ends.
    fn sing(&mut self, (at, status, key, velocity): Timed) {
        let lane = usize::from(status & 15);
        if status & 0xf0 == 0x90 && velocity > 0 {
            // A strike that went into the song is heard once.
            if self.skip.contains(&(at, status, key)) {
                return;
            }
            self.owners[lane] = Owner::Song { key, since: at };
        } else if matches!(self.owners[lane], Owner::Strike { .. }) {
            // The song's note ended under a strike, which goes on.
            return;
        }
        self.midi(status, key, velocity);
    }

    /// A one-shot that was struck ends by itself.
    fn gates(&mut self) {
        for (lane, owner) in self.owners.into_iter().enumerate() {
            if let Owner::Strike { key, ends } = owner
                && ends == Some(self.clock)
            {
                self.midi(0x80 + lane as u8, key, 0);
            }
        }
    }

    /// A pad was struck `age` ago, or with velocity 0 it was let go. True: it
    /// sounds, or the sound that it held ends.
    pub fn blow(&mut self, lane: u8, key: u8, velocity: u8, age: Duration) -> bool {
        let i = usize::from(lane);
        if i >= 8 || key > 127 || velocity > 127 {
            return false;
        }
        if velocity == 0 {
            // Only a sound that lasts is let go, and only by its own pad. It is
            // never too late for that.
            if self.owners[i] != (Owner::Strike { key, ends: None }) {
                return false;
            }
            self.owners[i] = Owner::Nobody;
            self.midi(0x80 + lane, key, 0);
            return true;
        }
        if age > OLD {
            return false;
        }
        // Lanes 1 to 4 ring for the gate of the brush, whatever the finger does.
        let gate = tick_frame(u32::from(Step::brush(i).gate), self.bpm, self.rate());
        self.owners[i] = Owner::Strike { key, ends: (i < 4).then_some(self.clock + gate) };
        self.struck[i] = Some((key, self.clock));
        self.midi(0x90 + lane, key, velocity);
        true
    }

    /// One frame while the song rests: the strikes alone.
    pub fn rest_parts(&mut self) -> [f32; 8] {
        self.gates();
        self.clock += 1;
        self.parts()
    }

    /// The song rests: its notes are let go. Strikes go on.
    pub fn rest(&mut self) {
        for (lane, owner) in self.owners.into_iter().enumerate() {
            if let Owner::Song { key, .. } = owner {
                self.midi(0x80 + lane as u8, key, 0);
            }
        }
    }

    /// The song begins again at its first step.
    pub fn restart(&mut self) {
        self.rest();
        self.index = 0;
        self.cursor = 0;
        self.skip.clear();
    }

    /// Other notes for the same round, taken over at the place that plays.
    /// What sounds goes on, and a strike that went into the song is not heard
    /// a second time.
    pub fn take_over(&mut self, other: Self) -> Result<()> {
        if other.round() != self.round() {
            return Err("The song has another tempo or length now.".into());
        }
        let old = std::mem::replace(&mut self.notes, other.notes);
        self.index = self.notes.partition_point(|&(at, ..)| at < self.cursor);
        for (lane, owner) in self.owners.into_iter().enumerate() {
            let Owner::Song { key, since } = owner else { continue };
            // The note is still there if it begins at the same frame and ends ahead.
            let (on, off) = (0x90 + lane as u8, 0x80 + lane as u8);
            let begins = self
                .notes
                .iter()
                .position(|&(at, status, k, v)| (at, status, k) == (since, on, key) && v > 0);
            let lasts = begins.is_some_and(|here| {
                let mut later = self.notes[here + 1..].iter();
                let end =
                    later.find(|&&(_, status, k, v)| k == key && (status == off || (status == on && v == 0)));
                end.is_none_or(|&(at, ..)| at >= self.cursor)
            });
            if !lasts {
                self.midi(off, key, 0);
            }
        }
        // A note that came into the song just after a strike on its lane and
        // key is that strike. It is not played at its next place.
        let sixteenth = tick_frame(TICKS_PER_BEAT / 4, self.bpm, self.rate());
        for &(at, status, key, velocity) in &self.notes {
            let struck = self.struck[usize::from(status & 15)];
            let fresh = struck.is_some_and(|(k, then)| k == key && self.clock - then < sixteenth);
            // In a round that goes on, its start lies ahead of its end.
            let ahead = match at.checked_sub(self.cursor) {
                None if self.looping => Some(at + self.music - self.cursor),
                ahead => ahead,
            };
            // A release that is put on the list as well is never looked for.
            if fresh
                && ahead.is_some_and(|ahead| ahead < sixteenth)
                && !old.contains(&(at, status, key, velocity))
            {
                self.skip.push((at, status, key));
            }
        }
        Ok(())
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

/// A song that would lose notes in a print is refused.
pub(crate) fn printable(song: &Song) -> Result<()> {
    if let Some(message) = song.too_big_for_atari() {
        return Err(message);
    }
    if song.events().iter().any(|e| e.channel() >= 8 && e.key().is_some_and(|(_, v)| v > 0)) {
        return Err("Move notes from channels 9–16 into lanes 1–8 before printing.".into());
    }
    Ok(())
}

/// One pass through the instrument bank feeds every file. No per-file gain.
pub fn export(song: &Song, kit: Kit, rate: u32, folder: &Path) -> Result<u64> {
    printable(song)?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use isobront_engine::{Command, Engine, SongCommand, TEMPI};
    use isobront_link::{Instruments, Part, Track};
    use std::{io::Read, os::unix::fs::OpenOptionsExt};

    #[test]
    fn a_frame_knows_its_tick() {
        for rate in RATES {
            for bpm in TEMPI.step_by(11).chain([84, 120, 172, 250]) {
                for tick in 0..2000 {
                    let frame = tick_frame(tick, bpm, rate);
                    assert_eq!(frame_tick(frame, bpm, rate), tick, "{rate} Hz, {bpm} bpm");
                    assert_eq!(frame_tick(frame + 1, bpm, rate), tick);
                    assert_eq!(frame_tick(tick_frame(tick + 1, bpm, rate) - 1, bpm, rate), tick);
                }
            }
        }
    }

    /// The first bar of a song at 172 bpm with the brush's Kick on these steps.
    fn kicks(rows: &[usize], looping: bool) -> Render {
        let mut engine = Engine::new(16);
        engine.command(Command::Song(SongCommand::Tempo { bpm: 172 }), Duration::ZERO).unwrap();
        for &row in rows {
            let cell = crate::edit(&engine.state().session.song, 0, row, 0, Some(Step::brush(0))).unwrap();
            engine.command(Command::Song(cell), Duration::ZERO).unwrap();
        }
        Render::new(&engine.state().session.song, Kit::default(), 44100, Some(0), looping).unwrap()
    }

    /// What is switched while the song plays counts at its end. While its last
    /// sound fades the song begins again at once.
    #[test]
    fn a_song_can_be_told_to_go_round_until_its_last_sound_is_over() {
        let mut render = kicks(&[0], false);
        let (round, tail) = (render.music, render.duration - render.music);
        for late in [0, 1, tail - 1] {
            for _ in 0..round + late {
                assert!(render.next_parts().is_some());
            }
            render.set_looping(true);
            assert!(render.next_parts().is_some());
            assert_eq!(render.elapsed(), 1, "{late} frames after the end");
            // It goes round without a gap, until it is told to end.
            for frame in 1..2 * round + 5 {
                assert!(render.next_parts().is_some());
                assert_eq!(render.elapsed(), frame % round + 1);
            }
            render.set_looping(false);
            render.restart();
        }
        // Then it ends for good.
        while render.next_parts().is_some() {}
        assert_eq!(render.elapsed(), render.frames());
    }

    #[test]
    fn the_start_of_a_song_that_ends_does_not_lie_ahead() {
        // A bar that is played once. A Kick is struck just before its end, and
        // a note on the first step comes into the song.
        let mut render = kicks(&[8], false);
        let mut by_hand = Player::new(Kit::default(), 44100).unwrap();
        let frame = |tick| tick_frame(tick, 172, 44100);
        let (end, gate) = (frame(96), frame(5));
        for at in 0..end + frame(24) {
            if at == end - 1000 {
                assert!(render.blow(0, 60, 104, Duration::ZERO));
                by_hand.midi(0x90, 60, 104);
            }
            if at == end - 800 {
                render.take_over(kicks(&[0, 8], false)).unwrap();
                // From now on it goes round: the note of the first step is played.
                render.set_looping(true);
            }
            if at == frame(48) || at == end {
                by_hand.midi(0x90, 60, 104);
            }
            if at == frame(53) || at == end + gate {
                by_hand.midi(0x80, 60, 0);
            }
            assert_eq!(render.next_parts(), Some(by_hand.parts()), "frame {at}");
        }
    }

    /// Instruments for these lanes, on a port that nobody has. The others
    /// have their samples. `both`: these have them as well.
    fn band(lanes: &[usize], both: bool) -> Instruments {
        let mut band = Instruments::default();
        band.choose(on("/nowhere/port", lanes, both)).unwrap();
        band
    }

    fn on(port: &str, lanes: &[usize], both: bool) -> [Track; 8] {
        std::array::from_fn(|lane| match lanes.contains(&lane) {
            true => Track { samples: both, part: Some(Part { port: port.into(), channel: 0, key: None }) },
            false => Track::default(),
        })
    }

    fn step(row: usize, lane: usize, gate: u8) -> (usize, usize, Step) {
        (row, lane, Step { velocity: 100, gate, ..Step::brush(lane) })
    }

    /// The first bar with these steps, which goes round.
    fn bar(steps: &[(usize, usize, Step)]) -> Render {
        let mut engine = Engine::new(16);
        for &(row, lane, step) in steps {
            let cell = crate::edit(&engine.state().session.song, 0, row, lane, Some(step)).unwrap();
            engine.command(Command::Song(cell), Duration::ZERO).unwrap();
        }
        Render::live(&engine.state().session.song, Kit::default(), 44100, Some(0)).unwrap()
    }

    /// Plays so many frames, with `act` before each one. Returns what the
    /// lanes strike and release: the tick, the lane, the key and the velocity.
    fn struck(
        render: &mut Render,
        frames: u64,
        mut act: impl FnMut(&mut Render, u64),
    ) -> Vec<(u32, u8, u8, u8)> {
        for at in 0..frames {
            act(render, at);
            render.next_parts();
        }
        let bpm = render.bpm;
        let notes = render.outlet.as_mut().unwrap().notes.drain(..);
        notes.map(|(at, lane, key, velocity)| (frame_tick(at, bpm, 44100), lane, key, velocity)).collect()
    }

    /// The frame of a tick at the tempo of a new song.
    fn at(tick: u32) -> u64 {
        tick_frame(tick, Song::default().bpm(), 44100)
    }

    #[test]
    fn an_instrument_gets_the_notes_of_its_lanes() {
        let steps = [step(0, 0, 5), step(4, 1, 5), step(12, 5, 60), step(8, 0, 5), step(9, 6, 2)];
        let mut band = band(&[0, 5, 6], false);
        let mut render = bar(&steps).with_instruments(band.feed(), Bus::Mix);
        let round = [
            (0, 0, 60, 100),
            (5, 0, 60, 0),
            (48, 0, 60, 100),
            (53, 0, 60, 0),
            (54, 6, 53, 100),
            (56, 6, 53, 0),
            (72, 5, 41, 100),
        ];
        // The end of the round releases what is longer, and the song goes round.
        let again = round.map(|(tick, lane, key, velocity)| (tick + 96, lane, key, velocity));
        let expected: Vec<_> = round.into_iter().chain([(96, 5, 41, 0)]).chain(again).collect();
        assert_eq!(struck(&mut render, at(96 + 90), |_, _| ()), expected);
        // Where only some lanes are heard, only those strike.
        for (bus, lanes) in [(Bus::Solo(5), 5..=5), (Bus::Pair(3), 6..=6), (Bus::Mono, 0..=7)] {
            let mut render = bar(&steps).with_instruments(band.feed(), bus);
            let mut expected = round.to_vec();
            expected.retain(|note| lanes.contains(&note.1));
            assert_eq!(struck(&mut render, at(90), |_, _| ()), expected, "{bus:?}");
        }
        // A note that would be longer ends with the next one, and only once.
        let (row, lane, next) = step(4, 5, 10);
        let longer = [step(0, 5, 30), (row, lane, Step { key: 43, ..next })];
        let mut render = bar(&longer).with_instruments(band.feed(), Bus::Mix);
        let expected = [(0, 5, 41, 100), (24, 5, 41, 0), (24, 5, 43, 100), (34, 5, 43, 0)];
        assert_eq!(struck(&mut render, at(90), |_, _| ()), expected);
        // Without an end the last note is released where the song ends.
        let mut render = bar(&steps).with_instruments(band.feed(), Bus::Solo(5));
        render.set_looping(false);
        assert_eq!(struck(&mut render, at(120), |_, _| ()), [(72, 5, 41, 100), (96, 5, 41, 0)]);
    }

    #[test]
    fn an_instrument_is_released_wherever_the_sampler_lets_go() {
        let long = [step(0, 5, 90), step(0, 6, 90)];
        let mut band = band(&[0, 5, 6, 7], false);
        let mut start = || bar(&long).with_instruments(band.feed(), Bus::Mix);
        let both = |tick, velocity| [(tick, 5, 41, velocity), (tick, 6, 53, velocity)];
        let began = both(0, 100);
        let struck_when = |mut render: Render, act: &mut dyn FnMut(&mut Render)| {
            struck(&mut render, at(30), |render, frame| {
                if frame == at(20) {
                    act(render);
                }
            })
        };
        // The song rests, begins again, or goes on elsewhere.
        assert_eq!(struck_when(start(), &mut Render::rest), [began, both(20, 0)].concat());
        let again = [began, both(20, 0), both(20, 100)].concat();
        assert_eq!(struck_when(start(), &mut Render::restart), again);
        let elsewhere = &mut |render: &mut Render| render.locate(at(48)).unwrap();
        assert_eq!(struck_when(start(), elsewhere), [began, both(20, 0)].concat());
        // One of the notes is taken out of the song.
        let one = &mut |render: &mut Render| render.take_over(bar(&long[..1])).unwrap();
        assert_eq!(struck_when(start(), one), [&began[..], &[(20, 6, 53, 0)]].concat());
        // Pads: one takes the lane from the song, one is held until it is let
        // go, and one ends by itself. The song goes elsewhere meanwhile.
        let mut render = start();
        let told = struck(&mut render, at(40), |render, frame| {
            for (tick, lane, key, velocity) in
                [(10, 5, 43, 90), (11, 7, 65, 80), (12, 0, 60, 70), (30, 5, 43, 0)]
            {
                if frame == at(tick) {
                    assert!(render.blow(lane, key, velocity, Duration::ZERO));
                }
            }
            if frame == at(20) {
                render.locate(at(48)).unwrap();
            }
        });
        let pads = [(10, 5, 41, 0), (10, 5, 43, 90), (11, 7, 65, 80), (12, 0, 60, 70), (17, 0, 60, 0)];
        assert_eq!(told, [&began[..], &pads, &[(20, 6, 53, 0), (30, 5, 43, 0)]].concat());
    }

    #[test]
    fn a_lane_without_its_samples_is_silent_and_the_others_are_as_they_were() {
        let steps = [step(0, 0, 5), step(0, 5, 90), step(0, 6, 90)];
        let mut plain = bar(&steps);
        let alone = band(&[5], false).feed();
        let mut without = bar(&steps).with_instruments(alone, Bus::Mix);
        let mut also = bar(&steps).with_instruments(band(&[5], true).feed(), Bus::Mix);
        for at in 0..20_000 {
            let mut parts = plain.next_parts().unwrap();
            assert_eq!(also.next_parts(), Some(parts), "frame {at}");
            parts[5] = 0.0;
            assert_eq!(without.next_parts(), Some(parts), "frame {at}");
        }
        // The user takes the samples away, and gives them back, while it plays.
        let mut band = band(&[], false);
        let mut render = bar(&steps).with_instruments(band.feed(), Bus::Mix);
        let mut plain = bar(&steps);
        for at in 0..20_000_u32 {
            match at {
                8000 => band.choose(on("/nowhere/port", &[5], false)).unwrap(),
                14_000 => band.choose(Default::default()).unwrap(),
                _ => {}
            }
            let (parts, has) = (plain.next_parts().unwrap(), render.next_parts().unwrap());
            let level = match at {
                0..8000 => 1.0,
                8000..14_000 => 1.0 - ((at - 7999) as f32 / 256.0).min(1.0),
                _ => ((at - 13_999) as f32 / 256.0).min(1.0),
            };
            assert_eq!(has[5], parts[5] * level, "frame {at}");
            assert_eq!([&has[..5], &has[6..]], [&parts[..5], &parts[6..]], "frame {at}");
        }
    }

    /// The device holds frames that are not heard yet, and the instrument
    /// waits as long.
    #[test]
    fn a_note_is_struck_when_its_frame_is_heard() {
        let dir = std::env::temp_dir().join(format!("isobront-render-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let port = dir.join("port");
        assert!(std::process::Command::new("mkfifo").arg(&port).status().unwrap().success());
        let mut end = File::options().read(true).write(true).custom_flags(0o4000).open(&port).unwrap();
        let mut band = Instruments::default();
        band.choose(on(port.to_str().unwrap(), &[0, 1], true)).unwrap();
        // The port is open after the first look.
        let (mut probe, mut block, began) = (band.feed(), [0; 3], Instant::now());
        while end.read(&mut block).is_err() {
            assert!(began.elapsed() < Duration::from_secs(5));
            probe.note(Instant::now(), 0, 1, 1);
            std::thread::sleep(Duration::from_millis(20));
        }
        drop(probe);
        std::thread::sleep(Duration::from_millis(30));
        while end.read(&mut block).is_ok() {}
        let mut render = bar(&[step(0, 0, 5), step(2, 1, 5)]).with_instruments(band.feed(), Bus::Mix);
        for _ in 0..=at(12) {
            render.next_parts();
        }
        // The Snare is in the last frame, and the device holds 0.4 s and that one.
        let written = Instant::now();
        render.strike(written, 17_641);
        let (snare, ago) = (written + Duration::from_millis(400), |frames: u64| {
            Duration::from_secs_f64(frames as f64 / 44100.0)
        });
        let mut bytes = Vec::new();
        for (note, due) in [
            ([0x90, 60, 100], snare - ago(at(12))),
            ([0x80, 60, 0], snare - ago(at(12) - at(5))),
            ([0x90, 60, 100], snare),
        ] {
            while bytes.len() < 3 {
                assert!(written.elapsed() < Duration::from_secs(5), "{note:?}");
                // The output goes on. One that writes nothing more hangs.
                render.strike(Instant::now(), 0);
                // The pipe never ends. So this stops when it is empty.
                let _ = end.read_to_end(&mut bytes);
                // The sign of life that an instrument gets is no note.
                bytes.retain(|&byte| byte != 0xfe);
            }
            let now = Instant::now();
            assert_eq!(bytes.drain(..3).collect::<Vec<_>>(), note);
            assert!(now >= due && now < due + Duration::from_millis(120), "{now:?} {due:?}");
        }
        drop((render, band));
        fs::remove_dir_all(&dir).unwrap();
    }
}
