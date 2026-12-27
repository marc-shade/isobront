//! Numbers of what the sampler plays: a spectrum, the energy in five bands,
//! and decibels. Sines and logarithms come from `libm`, so that every
//! computer gives the same numbers.
use std::{
    array,
    f64::consts::{PI, TAU},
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
