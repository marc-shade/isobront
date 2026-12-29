//! A local Tracker pass uses the normal record interlock, plus a snapshot
//! of the song, V-Tracks, output layout and sources reviewed by the user.
use crate::{Link, Playback, Record, Song, State, Value};
use isobront_proto::{Param, Routes, Setup, Strip, SyncGen, TrackStatus};
use std::{ops::Range, time::Duration};

pub const PRINT_LEAD: Duration = Duration::from_secs(2);
pub const PRINT_TAIL: Duration = Duration::from_millis(750);

/// All indices are zero based. Mono uses only the left input. In Individual,
/// the lane pair is fixed within a bank of eight recorder tracks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrintPlan {
    Mono { track: u8 },
    Stereo { pair: u8 },
    Individual { pair: u8, bank: u8 },
}

impl PrintPlan {
    pub fn tracks(self) -> Range<u8> {
        let (first, count) = match self {
            Self::Mono { track } if track < 16 => (track, 1),
            Self::Stereo { pair } if pair < 8 => (pair * 2, 2),
            Self::Individual { pair, bank } if pair < 4 && bank < 2 => (bank * 8 + pair * 2, 2),
            _ => return 0..0,
        };
        first..first + count
    }

    pub fn mask(self) -> u16 {
        self.tracks().fold(0, |mask, track| mask | (1 << track))
    }

    /// Keep a lane on its usual side when its partner is empty. In
    /// particular, a right-only pass must never arm the left destination.
    pub fn destinations(self, song: &Song) -> u16 {
        let tracks = self.mask();
        match self {
            Self::Individual { bank, .. } if tracks != 0 => {
                tracks & ((note_channels(song) & 0xff) << (8 * bank))
            }
            _ => tracks,
        }
    }

    pub fn feeds(self, digital: bool) -> impl Iterator<Item = (u8, Strip)> {
        self.tracks().zip((if digital { 8..10 } else { 0..2 }).map(Strip::Input))
    }
}

fn note_channels(song: &Song) -> u16 {
    let mut present = 0_u16;
    for event in song.events() {
        if event.key().is_some_and(|(_, v)| v > 0) {
            present |= 1 << event.channel();
        }
    }
    present
}

/// Snapshot for a separate, non-recording setup confirmation. Keeping the
/// complete routing makes the saved routing and the reviewed changes agree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrintSetup {
    pub plan: PrintPlan,
    pub destinations: u16,
    pub digital: bool,
    pub routes: Routes,
    pub armed: u16,
    pub takes: [u8; 2],
    status: [u8; 16],
    epoch: u64,
    revision: u64,
}

impl PrintSetup {
    pub fn read(state: &State, plan: PrintPlan, digital: bool) -> Result<Self, &'static str> {
        if plan.mask() == 0 {
            return Err("Choose a valid VS destination.");
        }
        if state.link != Link::Online {
            return Err("Connect the VS-1680 for a synchronized pass.");
        }
        if !state.at_rest() || state.record != Record::Off || state.print.is_some() {
            return Err("Wait for the VS to report Stop.");
        }
        if state.session.playback != Playback::Stopped {
            return Err("Stop the sequencer before preparing the VS.");
        }
        let destinations = plan.destinations(&state.session.song);
        if destinations == 0 {
            return Err("This pair has no notes. Select a pair with music.");
        }
        if destinations.is_power_of_two() {
            let track = destinations.trailing_zeros() as u8;
            match state.strip(Strip::Track(track))[Param::Link] {
                Value::Reported(0) => {}
                Value::Reported(1) => {
                    return Err(
                        "For one track, choose an unlinked track or turn Link off on the VS and use Read VS.",
                    );
                }
                _ => return Err("Use Read VS to check the destination's Link setting."),
            }
        }
        let routes = state.routes().ok_or("Wait for the VS routing. Use Read VS to refresh.")?;
        let mut status = [0; 16];
        for (track, register) in (0..16).zip(&mut status) {
            let Value::Reported(value) = state.strip(Strip::Track(track))[Param::Status] else {
                return Err("Wait for all track statuses. Use Read VS to refresh.");
            };
            TrackStatus::from_register(value).ok_or("Unknown track status. Check the VS.")?;
            *register = value;
        }
        let mut takes = [0; 2];
        for (track, selected) in plan.tracks().zip(&mut takes) {
            if destinations & (1 << track) == 0 {
                continue;
            }
            let Value::Reported(take @ 0..=15) = state.strip(Strip::Track(track))[Param::Take] else {
                return Err("Read the selected V-Tracks from the recorder.");
            };
            *selected = take;
        }
        Ok(Self {
            plan,
            destinations,
            digital,
            routes,
            armed: state.armed(),
            takes,
            status,
            epoch: state.epoch,
            revision: state.session.revision,
        })
    }

    /// Only the intended destination busses change. Other rows, takes,
    /// channel levels and the recorder's clock settings remain untouched.
    pub fn changes(&self) -> impl Iterator<Item = (u8, Strip, bool)> + '_ {
        self.plan.feeds(self.digital).filter(|(track, _)| self.destinations & (1 << track) != 0).flat_map(
            move |(track, input)| {
                Strip::all().filter_map(move |strip| {
                    let wanted = strip == input;
                    (self.routes.get(track, strip) != wanted).then_some((track, strip, wanted))
                })
            },
        )
    }

    pub fn ready(&self) -> bool {
        self.armed == self.destinations && self.changes().next().is_none()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrintTarget {
    pub plan: PrintPlan,
    pub destinations: u16,
    pub digital: bool,
    pub rate: u32,
    /// In output order. A side with no destination is unused.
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
    pub fn read(state: &State, plan: PrintPlan, digital: bool, rate: u32) -> Result<Self, &'static str> {
        if ![32000, 44100, 48000].contains(&rate) {
            return Err("Choose a valid song rate.");
        }
        let setup = PrintSetup::read(state, plan, digital)?;
        if state.session.moves || state.session.capture {
            return Err("Turn off Moves and Capture in Arrange (6).");
        }
        let pos = state.position.ok_or("Read the VS song position.")?;
        if pos.blocks != 0 || state.position_counted {
            return Err("Return the VS to zero (Z) and wait for its position.");
        }
        if pos.sample_rate != rate {
            return Err("Match the playback rate to the VS song.");
        }
        if state.setup(Setup::Sync) != Value::Reported(SyncGen::Clock as u8) {
            return Err("Choose MIDI Clock in Session (7), then Read VS.");
        }
        if state.setup(Setup::Mmc) != Value::Reported(2) || state.setup(Setup::Thru) != Value::Reported(0) {
            return Err("Set MMC to Slave and MIDI OUT/THRU to Out, then Read VS.");
        }
        if setup.armed != setup.destinations {
            return Err("Arm only the selected destination in Mixer or use Route & arm.");
        }
        if !setup.ready() {
            return Err(
                "Each selected bus needs its one indicated input only. Check Routing or use Route & arm.",
            );
        }
        let song = &state.session.song;
        if song.too_big_for_atari().is_some() {
            return Err("Fit the score in the Atari's 128 bars and 4096 events.");
        }
        let present = note_channels(song);
        if present == 0 {
            return Err("Load a song or add notes before recording.");
        }
        if present > 255 {
            return Err("Move notes from channels 9 to 16 into tracker lanes first.");
        }
        Ok(Self {
            plan,
            destinations: setup.destinations,
            digital,
            rate,
            takes: setup.takes,
            epoch: state.epoch,
            revision: state.session.revision,
        })
    }

    pub fn matches(self, state: &State) -> bool {
        Self::read(state, self.plan, self.digital, self.rate) == Ok(self)
    }

    /// What a pass was agreed to still stands a moment later, when its
    /// Record goes out: the song, and the V-Tracks and inputs of its tracks
    /// as the recorder said them since. The transport is not looked at.
    pub(crate) fn stands(self, state: &State) -> bool {
        let mine = |track: &u8| self.destinations & (1 << track) != 0;
        let mut takes = self.plan.tracks().zip(self.takes).filter(|(track, _)| mine(track));
        let mut feeds = self.plan.feeds(self.digital).filter(|(track, _)| mine(track));
        let Some(routes) = state.routes() else { return false };
        self.epoch == state.epoch
            && self.revision == state.session.revision
            && takes
                .all(|(track, take)| state.strip(Strip::Track(track))[Param::Take] == Value::Reported(take))
            && feeds
                .all(|(track, input)| Strip::all().all(|strip| routes.get(track, strip) == (strip == input)))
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
