//! A local, confirmed stereo pass uses the normal record interlock, plus a
//! snapshot of the exact song, V-Tracks and sources the player was cued for.
use crate::{Link, Playback, Record, State, Value};
use std::time::Duration;
use vs_proto::{Param, Setup, Strip, SyncGen};

pub const PRINT_LEAD: Duration = Duration::from_secs(2);
pub const PRINT_TAIL: Duration = Duration::from_millis(750);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrintTarget {
    /// Zero based. The left channel goes to 2 * pair.
    pub pair: u8,
    pub digital: bool,
    pub rate: u32,
    pub takes: [u8; 2],
    pub epoch: u64,
    pub revision: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrintRun {
    pub target: PrintTarget,
    pub command: u64,
    /// Elapsed time on the local link when MIDI Start was received.
    pub started: Option<Duration>,
    pub deadline: Duration,
}

impl PrintTarget {
    pub fn read(state: &State, pair: u8, digital: bool, rate: u32) -> Result<Self, &'static str> {
        if pair > 3 || ![32000, 44100, 48000].contains(&rate) {
            return Err("Choose a valid pair and song rate.");
        }
        if state.link != Link::Online {
            return Err("Connect the VS-1680 for a synchronized pass.");
        }
        if !state.at_rest() || state.record != Record::Off || state.print.is_some() {
            return Err("Wait for the VS to report Stop.");
        }
        if state.session.playback != Playback::Stopped || state.session.moves || state.session.capture {
            return Err("Stop MIDI playback and turn off Moves and Capture in Arrange.");
        }
        let pos = state.position.ok_or("Read the VS song position.")?;
        if pos.blocks != 0 || state.position_counted {
            return Err("Return the VS to zero and wait for its position.");
        }
        if pos.sample_rate != rate {
            return Err("Match the playback rate to the VS song.");
        }
        if state.setup(Setup::Sync) != Value::Reported(SyncGen::Clock as u8) {
            return Err("Set the VS sync generator to MIDI clock, then Read VS.");
        }
        if state.setup(Setup::Mmc) != Value::Reported(2) || state.setup(Setup::Thru) != Value::Reported(0) {
            return Err("Set MMC to Slave and MIDI OUT/THRU to Out, then Read VS.");
        }
        let first = 2 * pair;
        if state.armed() != 3 << first {
            return Err("Arm only the selected two tracks in Mixer.");
        }
        let routes = state.routes().ok_or("Wait for the VS routing. Use Read VS to refresh.")?;
        let mut takes = [0; 2];
        for side in 0..2 {
            let track = first + side;
            let input = (if digital { 8 } else { 0 }) + side;
            if !Strip::all().all(|s| routes.get(track, s) == (s == Strip::Input(input))) {
                return Err("In Routing, feed each selected bus from its one indicated input only.");
            }
            let Value::Reported(take @ 0..=15) = state.strip(Strip::Track(track))[Param::Take] else {
                return Err("Read the selected V-Tracks from the recorder.");
            };
            takes[usize::from(side)] = take;
        }
        let song = &state.session.song;
        if song.too_big_for_atari().is_some() {
            return Err("Fit the score in the Atari's 128 bars and 4096 events.");
        }
        let mut present = 0_u16;
        for event in song.events() {
            if event.key().is_some_and(|(_, v)| v > 0) {
                present |= 1 << event.channel();
            }
        }
        if present > 255 {
            return Err("Move notes from channels 9 to 16 into tracker lanes first.");
        }
        if present & (3 << first) != 3 << first {
            return Err("Both lanes need notes before recording this pair.");
        }
        Ok(Self { pair, digital, rate, takes, epoch: state.epoch, revision: state.session.revision })
    }

    pub fn matches(self, state: &State) -> bool {
        Self::read(state, self.pair, self.digital, self.rate) == Ok(self)
    }
}

impl PrintRun {
    pub(crate) fn waiting(state: &State, target: PrintTarget, now: Duration) -> Self {
        Self { target, command: state.commands + 1, started: None, deadline: now + Duration::from_secs(3) }
    }

    pub(crate) fn start(&mut self, song: &crate::Song, now: Duration) {
        self.started = Some(now);
        // Give ALSA a second after the release tails before sending Stop.
        let music = Duration::from_secs_f64(f64::from(song.bars()) * 240.0 / f64::from(song.bpm()));
        self.deadline = now + PRINT_LEAD + music + PRINT_TAIL + Duration::from_secs(1);
    }
}
