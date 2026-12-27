//! Numbers of what the sampler plays: a spectrum, the energy in five bands,
//! and decibels. Sines and logarithms come from `libm`, so that every
//! computer gives the same numbers.
use std::{
    array,
    f64::consts::{PI, TAU},
    ops::Range,
    sync::OnceLock,
};

pub(crate) const RATE: u32 = 44100;

/// The factors of the transform, e^(-2 pi i k / n) for each k below n / 2.
fn factors(n: usize) -> &'static [[f64; 2]] {
    // One place for each power of two. Each is filled once.
    static MADE: [OnceLock<Vec<[f64; 2]>>; usize::BITS as usize] =
        [const { OnceLock::new() }; usize::BITS as usize];
    MADE[n.trailing_zeros() as usize].get_or_init(|| {
        let factor = |k| {
            let (sin, cos) = libm::sincos(-TAU * k as f64 / n as f64);
            [cos, sin]
        };
        (0..n / 2).map(factor).collect()
    })
}

/// The energy at each line k * RATE / n for k from 0 to n / 2. n = x.len() is a power of two.
/// The sum is the energy of `x`.
pub(crate) fn spectrum(x: &[f64]) -> Vec<f64> {
    let n = x.len();
    assert!(n.is_power_of_two(), "{n} frames for a spectrum");
    let factors = factors(n);
    // The transform for powers of two: the frames in the order of their
    // reversed indices, then each stage makes one block of two.
    let reversed = |i: usize| (i.reverse_bits() >> 1) >> (usize::BITS - 1 - n.trailing_zeros());
    let mut y: Vec<[f64; 2]> = (0..n).map(|i| [x[reversed(i)], 0.0]).collect();
    let mut half = 1;
    while half < n {
        for block in y.chunks_exact_mut(2 * half) {
            let (first, second) = block.split_at_mut(half);
            let turns = factors.iter().step_by(n / (2 * half));
            for ((a, b), [cos, sin]) in first.iter_mut().zip(second).zip(turns) {
                let turned = [b[0] * cos - b[1] * sin, b[0] * sin + b[1] * cos];
                *b = [a[0] - turned[0], a[1] - turned[1]];
                *a = [a[0] + turned[0], a[1] + turned[1]];
            }
        }
        half *= 2;
    }
    let energy = |k: usize| {
        let [re, im] = y[k];
        // A line in between stands for its mirror image in the upper half too.
        let lines = if k == 0 || 2 * k == n { 1.0 } else { 2.0 };
        lines * (re * re + im * im) / n as f64
    };
    (0..=n / 2).map(energy).collect()
}

/// The energy at each line of a whole stream of samples. Every moment has the
/// same weight.
pub(crate) struct Lines {
    /// Half a sine over a window. The next window begins half a window later:
    /// the squares of the two add up to 1 everywhere, so that no energy is lost.
    shape: Vec<f64>,
    /// The frames that need one more window or two. Zeros come first.
    held: Vec<f64>,
    lines: Vec<f64>,
}

impl Lines {
    /// With windows of `n` frames, a power of two.
    pub(crate) fn new(n: usize) -> Self {
        let shape = (0..n).map(|i| libm::sin(PI * (i as f64 + 0.5) / n as f64)).collect();
        Self { shape, held: vec![0.0; n / 2], lines: vec![0.0; n / 2 + 1] }
    }

    pub(crate) fn push(&mut self, x: f64) {
        self.held.push(x);
        if self.held.len() == self.shape.len() {
            self.window();
        }
    }

    fn window(&mut self) {
        let shaped: Vec<f64> = self.held.iter().zip(&self.shape).map(|(x, w)| x * w).collect();
        self.lines.iter_mut().zip(spectrum(&shaped)).for_each(|(sum, energy)| *sum += energy);
        self.held.drain(..self.shape.len() / 2);
    }

    /// The lines k * RATE / n for k from 0 to n / 2. Their sum is the energy
    /// of all that was pushed.
    pub(crate) fn finish(mut self) -> Vec<f64> {
        // The last frames are in the second half of a window, then in the first.
        for _ in 0..2 {
            self.held.resize(self.shape.len(), 0.0);
            self.window();
        }
        self.lines
    }
}

/// Energy below 60 Hz, below 250, below 1000, below 4000, and above, of a stream of samples.
pub(crate) struct Bands(Lines);

impl Bands {
    /// Its lines are 1.3 Hz apart. The bass keys A#1 and B1 are 1.7 Hz from 60 Hz.
    const WINDOW: usize = 32768;

    pub(crate) fn new() -> Self {
        Self(Lines::new(Self::WINDOW))
    }

    pub(crate) fn push(&mut self, x: f64) {
        self.0.push(x);
    }

    /// The five parts. Their sum is the energy of all that was pushed.
    pub(crate) fn finish(self) -> [f64; 5] {
        let mut parts = [0.0; 5];
        for (k, energy) in self.0.finish().into_iter().enumerate() {
            let hz = k as f64 * f64::from(RATE) / Self::WINDOW as f64;
            parts[[60.0, 250.0, 1000.0, 4000.0].iter().filter(|&&border| hz >= border).count()] += energy;
        }
        parts
    }
}

/// Two poles and two zeros. The numbers of the last two samples are held.
struct Filter {
    b: [f64; 3],
    a: [f64; 2],
    held: [f64; 2],
}

impl Filter {
    /// The response of a filter whose table is for 48,000 Hz, at our rate.
    fn new(b: [f64; 3], a: [f64; 3]) -> Self {
        // From powers of 1/z to powers of w = (1 - 1/z) / (1 + 1/z), and back. At the tone f,
        // w is i * tan(PI * f / rate): the ratio of the two tangents at the corner of the filter
        // takes w from one rate to the other.
        let turned = |[x, y, z]: [f64; 3]| [x + y + z, 2.0 * (x - z), x - y + z];
        let corner = libm::sqrt(turned(a)[0] / turned(a)[2]);
        let ratio = corner / libm::tan(libm::atan(corner) * 48000.0 / f64::from(RATE));
        let moved = |c| {
            let [x, y, z] = turned(c);
            turned([x, y * ratio, z * ratio * ratio])
        };
        let (b, [first, a @ ..]) = (moved(b), moved(a));
        Self { b: b.map(|x| x / first), a: a.map(|x| x / first), held: [0.0; 2] }
    }

    fn next(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.held[0];
        self.held = [self.b[1] * x - self.a[0] * y + self.held[1], self.b[2] * x - self.a[1] * y];
        y
    }
}

/// How loud a stereo sound seems, after ITU-R BS.1770: with less of the low
/// tones and more of the high ones, and without the time in which it is silent
/// or far softer than the rest.
pub(crate) struct Loudness {
    /// For each side the head, which makes high tones louder, and the ear, which hears low ones less.
    sides: [[Filter; 2]; 2],
    /// The energy of both sides in each step, and in the one that has begun.
    steps: Vec<f64>,
    begun: (u64, f64),
}

impl Loudness {
    /// 100 ms. A block has four, and the next block begins one later.
    const STEP: u64 = RATE as u64 / 10;

    pub(crate) fn new() -> Self {
        let side = || {
            [
                Filter::new(
                    [1.53512485958697, -2.69169618940638, 1.19839281085285],
                    [1.0, -1.69065929318241, 0.73248077421585],
                ),
                Filter::new([1.0, -2.0, 1.0], [1.0, -1.99004745483398, 0.99007225036621]),
            ]
        };
        Self { sides: [side(), side()], steps: Vec::new(), begun: (0, 0.0) }
    }

    pub(crate) fn push(&mut self, sides: [f64; 2]) {
        for (filters, x) in self.sides.iter_mut().zip(sides) {
            let x = filters.iter_mut().fold(x, |x, filter| filter.next(x));
            self.begun.1 += x * x;
        }
        self.begun.0 += 1;
        if self.begun.0 == Self::STEP {
            self.steps.push(self.begun.1);
            self.begun = (0, 0.0);
        }
    }

    /// The loudness of these frames, in LUFS with one decimal. None when no
    /// block of them is above -70.
    pub(crate) fn between(&self, frames: Range<u64>) -> Option<f64> {
        let steps = frames.start.div_ceil(Self::STEP) as usize..(frames.end / Self::STEP) as usize;
        let block = |steps: &[f64]| steps.iter().sum::<f64>() / (4 * Self::STEP) as f64;
        let blocks: Vec<f64> = self.steps.get(steps)?.windows(4).map(block).collect();
        // The mean of the blocks with more energy than this.
        let mean = |least: f64| {
            let loud: Vec<f64> = blocks.iter().copied().filter(|&energy| energy > least).collect();
            (!loud.is_empty()).then(|| loud.iter().sum::<f64>() / loud.len() as f64)
        };
        let silence = libm::pow(10.0, (-70.0 + 0.691) / 10.0);
        // 10 below the mean is a tenth of its energy.
        let energy = mean(silence.max(mean(silence)? / 10.0))?;
        Some((10.0 * (10.0 * libm::log10(energy) - 0.691)).round() / 10.0 + 0.0)
    }
}

/// Whole percent of the sum. None when there is no energy.
pub(crate) fn percent(parts: [f64; 5]) -> Option<[u32; 5]> {
    let sum: f64 = parts.iter().sum();
    (sum > 0.0).then(|| array::from_fn(|i| (100.0 * parts[i] / sum).round() as u32))
}

/// Decibels below full scale with one decimal. None below -100 dB.
pub(crate) fn db(x: f64) -> Option<f64> {
    // Plus zero: just below full scale is 0 without a sign.
    (x >= 1.0e-5).then(|| (200.0 * libm::log10(x)).round() / 10.0 + 0.0)
}

/// Seconds are told with two decimals.
pub(crate) fn hundredths(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(hz: f64, amplitude: f64, frames: usize) -> Vec<f64> {
        (0..frames).map(|i| amplitude * (TAU * hz * i as f64 / f64::from(RATE)).sin()).collect()
    }

    fn energy(x: &[f64]) -> f64 {
        x.iter().map(|x| x * x).sum()
    }

    fn bands(x: &[f64]) -> [f64; 5] {
        let mut bands = Bands::new();
        x.iter().for_each(|&x| bands.push(x));
        bands.finish()
    }

    #[test]
    fn the_spectrum_is_the_sum_that_defines_it() {
        let numbers =
            [0.3, -0.7, 0.25, 1.0, 0.0, -0.1, 0.9, 0.45, -1.0, 0.6, 0.05, -0.33, 0.8, -0.95, 0.2, 0.11];
        for n in [1, 2, 16] {
            let x = &numbers[..n];
            let lines = spectrum(x);
            assert_eq!(lines.len(), n / 2 + 1);
            for (k, line) in lines.iter().enumerate() {
                let turn = |i: usize| TAU * (i * k) as f64 / n as f64;
                let re: f64 = x.iter().enumerate().map(|(i, x)| x * turn(i).cos()).sum();
                let im: f64 = x.iter().enumerate().map(|(i, x)| x * turn(i).sin()).sum();
                // The lines between the first and the last one stand for two each.
                let twice = if k == 0 || 2 * k == n { 1.0 } else { 2.0 };
                let defined = twice * (re * re + im * im) / n as f64;
                assert!((line - defined).abs() < 1e-12, "{n} numbers, line {k}: {line} and {defined}");
            }
            assert!((lines.iter().sum::<f64>() - energy(x)).abs() < 1e-12, "{n} numbers");
        }
    }

    #[test]
    #[should_panic(expected = "3 frames for a spectrum")]
    fn a_spectrum_of_another_length_is_refused() {
        spectrum(&[0.5; 3]);
    }

    #[test]
    fn a_tone_is_in_its_band_and_no_energy_is_lost() {
        for (band, hz) in [30.0, 120.0, 500.0, 2000.0, 9000.0].into_iter().enumerate() {
            let parts = bands(&sine(hz, 0.5, 44100));
            assert_eq!(percent(parts).unwrap()[band], 100, "{hz} Hz: {parts:?}");
        }
        for frames in [1, 4096, 5000, 100_000] {
            // Without the first frame, which is zero: one frame alone would have no energy.
            let tones = sine(440.0, 0.5, frames + 1).into_iter().zip(sine(5000.0, 0.3, frames + 1));
            let x: Vec<f64> = tones.skip(1).map(|(a, b)| a + b).collect();
            let (parts, whole) = (bands(&x).iter().sum::<f64>(), energy(&x));
            assert!((parts / whole - 1.0).abs() < 1e-9, "{frames} frames: {parts} of {whole}");
        }
        // On both sides of each border.
        for (band, hz) in
            [(0, 50.0), (1, 70.0), (1, 240.0), (2, 260.0), (2, 980.0), (3, 1020.0), (3, 3950.0), (4, 4050.0)]
        {
            let parts = bands(&sine(hz, 0.5, 44100));
            let share = parts[band] / parts.iter().sum::<f64>();
            assert!(share >= 0.98, "{hz} Hz has {share} in band {band}");
        }
        // The keys nearest to a border: A#1 and B1 beside 60 Hz, B3 below 250 Hz.
        for (band, hz) in [(0, 58.27), (1, 61.74), (1, 246.94)] {
            let parts = bands(&sine(hz, 0.5, 3 * 44100));
            let share = parts[band] / parts.iter().sum::<f64>();
            assert!(share >= 0.98, "{hz} Hz has {share} in band {band}");
        }
    }

    /// The loudness of a part of a stream with a sound on each side.
    fn loudness([left, right]: [&[f64]; 2], part: Range<usize>) -> Option<f64> {
        let mut loudness = Loudness::new();
        left.iter().zip(right).for_each(|(&left, &right)| loudness.push([left, right]));
        loudness.between(part.start as u64..part.end as u64)
    }

    /// Of the whole stream, within a tenth.
    #[track_caller]
    fn seems([left, right]: [&[f64]; 2], expected: f64) {
        let lufs = loudness([left, right], 0..left.len()).expect("a loudness");
        assert!((lufs - expected).abs() < 0.1001, "{lufs}, not {expected}");
    }

    #[test]
    fn a_sine_is_as_loud_as_the_standard_says() {
        // "If a 0 dB FS, 997 Hz sine wave is applied to the left, centre, or right channel
        // input, the indicated loudness will equal -3.01."
        let (sound, silence) = (sine(997.0, 1.0, 44100), vec![0.0; 44100]);
        for sides in [[&sound[..], &silence], [&silence, &sound]] {
            assert_eq!(loudness(sides, 0..44100), Some(-3.0));
        }
        assert_eq!(loudness([&sound, &sound], 0..44100), Some(0.0));
        let soft = sine(997.0, 0.1, 44100);
        assert_eq!(loudness([&soft, &soft], 0..44100), Some(-20.0));
        assert_eq!(loudness([&silence, &silence], 0..44100), None);
    }

    #[test]
    fn low_tones_seem_softer_and_high_ones_louder() {
        // What the two filters of the standard, in its table for 48,000 Hz, do to a sine.
        let power = |c: [f64; 3], w: f64| {
            let [x, y, z] = c;
            x * x + y * y + z * z + 2.0 * (x * y + y * z) * w.cos() + 2.0 * x * z * (2.0 * w).cos()
        };
        for hz in [25.0, 38.0, 60.0, 100.0, 400.0, 1700.0, 3000.0, 10000.0] {
            let w = TAU * hz / 48000.0;
            let gain = power([1.53512485958697, -2.69169618940638, 1.19839281085285], w)
                / power([1.0, -1.69065929318241, 0.73248077421585], w)
                * power([1.0, -2.0, 1.0], w)
                / power([1.0, -1.99004745483398, 0.99007225036621], w);
            let sound = sine(hz, 0.5, 2 * 44100);
            // On both sides the energy is that of one side at full scale, a quarter of it each time.
            seems([&sound, &sound], 10.0 * (0.25 * gain).log10() - 0.691);
        }
    }

    #[test]
    fn silence_and_what_is_far_softer_do_not_count() {
        let sound = |amplitude: f64| sine(997.0, amplitude, 441_000);
        let of = |parts: &[f64]| {
            let x: Vec<f64> = parts.iter().flat_map(|&amplitude| sound(amplitude)).collect();
            loudness([&x, &x], 0..x.len()).unwrap()
        };
        // 97 whole blocks of 400 ms, and three that end in what follows: 98.5 parts of 100.
        assert_eq!(of(&[1.0, 0.0]), -0.1);
        assert_eq!(of(&[0.0, 1.0]), -0.1);
        // 20 dB softer is too soft to count, 6 dB softer counts: 97 blocks at 1, 97 at 1/4, and
        // three between them, of 197.
        assert_eq!(of(&[1.0, 0.1]), -0.1);
        assert_eq!(of(&[1.0, 0.5]), -2.0);
        // Below -70 nothing counts.
        let [soft, softer] = [0.0004, 0.0003].map(sound);
        assert_eq!(loudness([&soft, &soft], 0..441_000), Some(-68.0));
        assert_eq!(loudness([&softer, &softer], 0..441_000), None);
    }

    #[test]
    fn a_part_has_the_loudness_of_its_own_time() {
        let mut x = sine(997.0, 1.0, 88200);
        x.extend(sine(997.0, 0.1, 88200));
        let part = |part| loudness([&x, &x], part);
        assert_eq!((part(0..88200), part(88200..176_400)), (Some(0.0), Some(-20.0)));
        // Only whole steps of 100 ms that lie in the part: four make a block.
        assert_eq!((part(4410..4 * 4410), part(4410..5 * 4410)), (None, Some(0.0)));
        assert_eq!((part(4411..5 * 4410), part(4410..5 * 4410 - 1)), (None, None));
        assert_eq!((part(0..0), part(176_400..176_400)), (None, None));
    }

    #[test]
    fn silence_is_no_number() {
        assert_eq!((db(1.0), db(0.5), db(1.0e-5)), (Some(0.0), Some(-6.0), Some(-100.0)));
        assert_eq!((db(0.9e-5), db(0.0)), (None, None));
        // Just below full scale is 0 without a sign.
        assert_eq!(db(0.9999).map(|db| db.to_string()).as_deref(), Some("0"));
        assert_eq!(percent([0.0; 5]), None);
        assert_eq!(percent([1.0, 1.0, 0.0, 2.0, 0.0]), Some([25, 25, 0, 50, 0]));
        assert_eq!(percent([1.0, 0.0, 1.0, 0.0, 1.0]), Some([33, 0, 33, 0, 33]));
    }
}
