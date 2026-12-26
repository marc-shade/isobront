//! Which tick of the song is heard at a given time, and how an output keeps
//! the time on a device that does not.
use crate::render::{frame_tick, tick_frame};
use std::time::{Duration, Instant};

/// The round that a render plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Round {
    pub bpm: u16,
    pub rate: u32,
    /// The first tick and the end.
    pub begin: u32,
    pub end: u32,
}

/// What the output thread notes behind each block of a song that plays.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Mark {
    pub round: Round,
    pub looping: bool,
    /// The song went round since it began, also if this round is its last.
    pub again: bool,
    /// When the block was written.
    pub at: Instant,
    /// The frame of the round behind the block.
    pub frame: u64,
    /// The frames that the device still held then.
    pub waits: u64,
    /// The frames since the song began at its place.
    pub since: u64,
}

impl Mark {
    /// The tick of the song that was heard at this time. A delay behind the
    /// device, in a display or a receiver, is not known and not counted.
    pub fn heard(&self, at: Instant) -> Option<u32> {
        let Round { bpm, rate, begin, end } = self.round;
        let frames = |time: Duration| (time.as_secs_f64() * f64::from(rate)).round() as u64;
        // How far the frame that was heard then lies before the end of the block.
        let behind = match at.checked_duration_since(self.at) {
            Some(later) => self.waits.saturating_sub(frames(later)),
            None => self.waits + frames(self.at - at),
        };
        if behind > self.since {
            return None;
        }
        let music = tick_frame(end - begin, bpm, rate);
        // Before the first frame of a later round the one before it was heard.
        let frame = if self.looping || self.again && behind > self.frame {
            (self.frame + music - behind % music) % music
        } else {
            self.frame.checked_sub(behind)?
        };
        (frame < music).then(|| begin + frame_tick(frame, bpm, rate))
    }
}

/// Keeps an output that stays open by the clock. A device that holds frames
/// keeps the time itself; one that holds nothing takes them at any speed.
pub(crate) struct Pace {
    due: Instant,
}

impl Pace {
    pub fn new(now: Instant) -> Self {
        Self { due: now }
    }

    /// How long the next block has to wait.
    pub fn wait(&self, now: Instant) -> Duration {
        self.due.saturating_duration_since(now)
    }

    /// A block of this length was written. `waits`: the frames that the
    /// device says it holds.
    pub fn wrote(&mut self, block: Duration, waits: u64, now: Instant) {
        // A block that was late is not made up for with a burst.
        self.due = if waits > 0 { now } else { (self.due + block).max(now) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// At 120 bpm and 48 kHz a tick is 1000 frames.
    const SONG: Round = Round { bpm: 120, rate: 48000, begin: 0, end: 384 };
    const SECOND_BAR: Round = Round { begin: 96, end: 192, ..SONG };

    fn ms(count: u64) -> Duration {
        Duration::from_millis(count)
    }

    fn mark(round: Round, at: Instant, frame: u64, waits: u64, since: u64) -> Mark {
        Mark { round, looping: true, again: false, at, frame, waits, since }
    }

    #[test]
    fn heard_counts_back_what_waits_in_the_device() {
        let now = Instant::now();
        let mark = mark(SONG, now, 50_000, 2000, 50_000);
        // When the block was written, the frame 48 000 was heard.
        assert_eq!(mark.heard(now), Some(48));
        // 10 ms later 480 frames more were heard, 21 ms later 1008.
        assert_eq!(mark.heard(now + ms(10)), Some(48));
        assert_eq!(mark.heard(now + ms(21)), Some(49));
        // What was not written is not heard.
        assert_eq!(mark.heard(now + ms(5000)), Some(50));
        // A strike asks for a time that has passed.
        assert_eq!(mark.heard(now - ms(21)), Some(46));
        // A bar begins at its own tick.
        assert_eq!(Mark { round: SECOND_BAR, ..mark }.heard(now), Some(96 + 48));
        // At another tempo and rate a tick has another length.
        let fast = Round { bpm: 172, rate: 44100, ..SONG };
        assert_eq!(Mark { round: fast, ..mark }.heard(now), Some(74));
    }

    #[test]
    fn heard_goes_round_with_the_song() {
        let now = Instant::now();
        // One bar: 96 000 frames. The block ended 500 frames into the next round.
        let mark = mark(SECOND_BAR, now, 500, 2000, 500_000);
        assert_eq!(mark.heard(now), Some(96 + 94));
        assert_eq!(mark.heard(now + ms(40)), Some(96));
        // More than a round back.
        assert_eq!(mark.heard(now - ms(3000)), Some(96 + 46));
        // The block ended with the round.
        assert_eq!(Mark { frame: 96_000, waits: 0, ..mark }.heard(now), Some(96));
        assert_eq!(Mark { frame: 96_000, waits: 1, ..mark }.heard(now), Some(96 + 95));
        // A song that does not go round is heard to its end, and not in its tail.
        let once = Mark { looping: false, frame: 96_400, waits: 500, since: 96_400, ..mark };
        assert_eq!(once.heard(now), Some(96 + 95));
        assert_eq!(once.heard(now + ms(3)), None);
        assert_eq!(Mark { frame: 400, since: 400, ..once }.heard(now - ms(1)), None);
        // It went round, and this round is its last. What is still heard of the
        // round before is its end. In the tail nothing is.
        let last = Mark { again: true, frame: 500, waits: 2000, since: 500_000, ..once };
        assert_eq!(last.heard(now), Some(96 + 94));
        assert_eq!(last.heard(now + ms(40)), Some(96));
        assert_eq!(Mark { frame: 96_400, waits: 100, ..last }.heard(now), None);
        // A mark that cannot be: more frames since the song began than it has played.
        assert_eq!(Mark { frame: 400, since: 1000, ..once }.heard(now), None);
    }

    #[test]
    fn nothing_is_heard_before_the_first_frame() {
        let now = Instant::now();
        // The song began 1000 frames ago, and 2000 frames wait.
        let mark = mark(SONG, now, 1000, 2000, 1000);
        assert_eq!(mark.heard(now), None);
        assert_eq!(mark.heard(now + ms(20)), None);
        assert_eq!(mark.heard(now + ms(21)), Some(0));
        // 1000 frames later the first frame itself is heard.
        assert_eq!(mark.heard(now + Duration::from_micros(20_833)), Some(0));
        assert_eq!(mark.heard(now + Duration::from_micros(20_800)), None);
        assert_eq!(mark.heard(now - ms(5)), None);
        // It began at a later place: there the first frame is heard.
        let later = Mark { frame: 49_000, ..mark };
        assert_eq!(later.heard(now + ms(20)), None);
        assert_eq!(later.heard(now + ms(21)), Some(48));
    }

    #[test]
    fn the_clock_keeps_a_device_that_holds_nothing() {
        let start = Instant::now();
        let block = Duration::from_micros(2900);
        let mut pace = Pace::new(start);
        // The first block goes at once, the next one a block later.
        assert_eq!(pace.wait(start), Duration::ZERO);
        pace.wrote(block, 0, start);
        assert_eq!(pace.wait(start), block);
        assert_eq!(pace.wait(start + block / 2), block / 2);
        assert_eq!(pace.wait(start + block), Duration::ZERO);
        assert_eq!(pace.wait(start + 2 * block), Duration::ZERO);
        // A block that is a little late is made up for.
        pace.wrote(block, 0, start + block + block / 4);
        assert_eq!(pace.wait(start + block + block / 4), block * 3 / 4);
        // One that is very late is not: no blocks follow in a burst.
        pace.wrote(block, 0, start + 5 * block);
        assert_eq!(pace.wait(start + 5 * block), Duration::ZERO);
        pace.wrote(block, 0, start + 5 * block);
        assert_eq!(pace.wait(start + 5 * block), block);
    }

    #[test]
    fn a_device_that_holds_frames_keeps_the_time_itself() {
        let start = Instant::now();
        let block = Duration::from_micros(2900);
        let mut pace = Pace::new(start);
        for _ in 0..3 {
            pace.wrote(block, 0, start);
        }
        assert_eq!(pace.wait(start), 3 * block);
        pace.wrote(block, 128, start);
        assert_eq!(pace.wait(start), Duration::ZERO);
    }
}
