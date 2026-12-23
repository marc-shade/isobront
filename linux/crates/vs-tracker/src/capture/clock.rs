//! Which frame was at the input at a given moment, and how fast it really runs.
use std::{collections::VecDeque, time::Instant};

/// So many seconds say where the input is now. Few, so that a slow drift
/// between the two clocks does not count.
const RECENT: usize = 3;
/// A shorter time says too little about the rate.
const MEASURE: f64 = 10.0;
/// But a quite different rate shows at once. The usual rates are further apart.
const QUITE: f64 = 0.03;

/// A reading of the frame counter always comes late, never early: the thread
/// had to wait, or the device tells its place only now and then. So the
/// earliest reading of each second is the true one.
#[derive(Clone, Copy)]
struct Mark {
    second: i64,
    frame: u64,
    time: f64,
    /// When frame 0 was at the input, by this reading.
    zero: f64,
}

pub(super) struct InputClock {
    rate: f64,
    origin: Instant,
    first: Option<Mark>,
    recent: VecDeque<Mark>,
}

impl InputClock {
    /// `origin` is when the input was told to start. A device can take some
    /// milliseconds to do so, and the first reading knows better.
    pub fn new(rate: u32, origin: Instant) -> Self {
        Self { rate: f64::from(rate), origin, first: None, recent: VecDeque::new() }
    }

    /// Seconds since the origin, which a moment can be before.
    fn time(&self, at: Instant) -> f64 {
        match at.checked_duration_since(self.origin) {
            Some(after) => after.as_secs_f64(),
            None => -self.origin.duration_since(at).as_secs_f64(),
        }
    }

    /// `frame` was at the input at the moment `at`, or a little later one was.
    pub fn note(&mut self, frame: u64, at: Instant) {
        let time = self.time(at);
        let mark = Mark { second: time.floor() as i64, frame, time, zero: time - frame as f64 / self.rate };
        match self.recent.back_mut() {
            Some(last) if last.second == mark.second => {
                if mark.zero < last.zero {
                    *last = mark;
                }
            }
            _ => {
                if self.first.is_none() {
                    self.first = self.recent.back().copied();
                }
                self.recent.push_back(mark);
                if self.recent.len() > RECENT {
                    self.recent.pop_front();
                }
            }
        }
    }

    pub fn frame_at(&self, at: Instant) -> u64 {
        let time = self.time(at);
        let zero = self.recent.iter().map(|mark| mark.zero).fold(f64::INFINITY, f64::min);
        let zero = if zero.is_finite() { zero } else { 0.0 };
        ((time - zero) * self.rate).round().max(0.0) as u64
    }

    /// Frames in a second of this computer, once enough of them have passed.
    /// Good to 0.1 percent, and better when the input runs as it was set.
    pub fn measured(&self) -> Option<f64> {
        let first = self.first?;
        // The last second is still going on.
        let last = self.recent.iter().rev().nth(1)?;
        let time = last.time - first.time;
        let rate = (last.frame - first.frame) as f64 / time;
        let quite = time >= 1.0 && (rate / self.rate - 1.0).abs() > QUITE;
        (quite || time >= MEASURE).then_some(rate)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Readings every 10 ms that come up to 8 ms late, but for one in 20.
    fn run(set: u32, real: f64, seconds: u32) -> (InputClock, Instant) {
        let origin = Instant::now();
        let mut clock = InputClock::new(set, origin);
        for i in 0..seconds * 100 {
            let time = f64::from(i) / 100.0;
            let late = if i % 20 == 7 { 0.0 } else { f64::from(i * 7919 % 800) / 100_000.0 };
            clock.note((time * real) as u64, origin + Duration::from_secs_f64(time + late));
        }
        (clock, origin)
    }

    #[test]
    fn late_readings_do_not_move_it() {
        let (clock, origin) = run(44100, 44100.0, 4);
        for ms in [2500, 3000, 3999, 4500] {
            let frame = clock.frame_at(origin + Duration::from_millis(ms));
            assert!(frame.abs_diff(ms * 441 / 10) <= 1, "{ms} ms: {frame}");
        }
    }

    #[test]
    fn it_follows_a_drift() {
        // 100 parts per million off for two minutes would be 12 ms. A fast
        // input makes later readings the earliest, and a slow one does not.
        for (real, frames) in [(48004.8, 120 * 48000 + 576), (47995.2, 120 * 48000 - 576)] {
            let (clock, origin) = run(48000, real, 120);
            let frame = clock.frame_at(origin + Duration::from_secs(120));
            assert!(frame.abs_diff(frames) < 24, "{real}: {frame}");
        }
    }

    #[test]
    fn it_finds_the_real_rate() {
        // A small difference needs time, and a wrong setting does not.
        assert_eq!(run(48000, 48100.0, 9).0.measured(), None);
        for (set, real) in [(48000, 44100.0), (44100, 48000.0), (48000, 96000.0)] {
            let measured = run(set, real, 4).0.measured().unwrap();
            assert!((measured / real - 1.0).abs() < 0.002, "{measured}");
        }
        assert_eq!(run(48000, 44100.0, 1).0.measured(), None);
        for (set, real, off) in [(48000, 44100.0, 44.0), (44100, 44100.0, 1.0), (44100, 44104.4, 1.0)] {
            let measured = run(set, real, 15).0.measured().unwrap();
            assert!((measured - real).abs() < off, "{measured}");
        }
    }

    #[test]
    fn a_moment_before_its_origin_is_a_moment_too() {
        let zero = Instant::now();
        let mut clock = InputClock::new(44100, zero + Duration::from_millis(5));
        for i in 0..20 {
            clock.note(i * 441, zero + Duration::from_millis(i * 10));
        }
        assert_eq!(clock.frame_at(zero), 0);
        assert_eq!(clock.frame_at(zero + Duration::from_millis(3)), 132);
    }

    #[test]
    fn the_start_counts_until_there_is_a_reading() {
        let origin = Instant::now();
        let after = |ms| origin + Duration::from_millis(ms);
        let mut clock = InputClock::new(44100, origin);
        assert_eq!(clock.frame_at(after(1000)), 44_100);
        // The device needed 5 ms to start.
        clock.note(441, after(15));
        assert_eq!(clock.frame_at(after(1005)), 44_100);
    }
}
