//! PAD MODE of a Maschine Mikro: its pads play the Tracker's sounds on this
//! computer, and what they play goes into the song. The sound itself is made
//! elsewhere. Here is what the engine does with what it is told about it.
//! A song that plays here goes on in the other modes, and PLAY ends it.

use super::{
    Engine,
    mikro::{Local, MikroMode},
    pads::{Drummed, Strike, lasts},
};
use crate::{
    Note, Song, SongCommand, State, TICKS_PER_BAR, TICKS_PER_BEAT,
    pattern::{self, Cell, Pattern, Step, UNCHANGED},
};
use std::time::Duration;

/// A sixteenth, in ticks.
const SIXTEENTH: u32 = 6;
/// The longest gate that a step can say.
const LONGEST: u32 = 95;
const NO_OUTPUT: &str = "No output is open for the pads.";

/// A captured note whose pad is still down.
#[derive(Clone, Copy)]
struct Caught {
    bar: u16,
    row: usize,
    lane: u8,
    step: Step,
    /// The tick that was heard when it was struck.
    struck: u32,
    /// When that was told.
    at: Duration,
}

/// What PAD MODE keeps between the things that it is told.
#[derive(Default)]
pub(super) struct Drums {
    /// PLAY was pressed: the song here is to play, or to stop.
    wish: Option<bool>,
    /// The last PLAY was to end what plays here, and it was not seen to end
    /// yet. The next one is not for it any more.
    ends: bool,
    /// When it was seen that what played here had ended by itself.
    ended: Option<Duration>,
    /// The captured notes of the pads that are still down.
    caught: [Option<Caught>; 16],
}

impl State {
    /// The pads play: PAD MODE is on, a Mikro is there, and the recorder
    /// does not record.
    pub fn pads(&self) -> bool {
        self.mikro.open && self.mikro.mode == MikroMode::Pads && !self.record.is_on()
    }

    /// What PLAY of the Mikro ends on this computer without PAD MODE, if it
    /// does that now. A recorder that runs comes first.
    pub(super) fn play_ends(&self) -> Option<&'static str> {
        let local = &self.mikro.local;
        let here = local.plays() && !self.runs();
        here.then_some(if local.span.is_some() { "PLAY stops the song" } else { "PLAY stops the sound" })
    }
}

/// The bar and the row of the cell that begins at this tick.
fn cell_at(at: u32) -> (u16, usize) {
    let bar = u16::try_from(at / TICKS_PER_BAR).unwrap_or(u16::MAX);
    (bar, (at % TICKS_PER_BAR / SIXTEENTH) as usize)
}

/// How long a note of this key can be that starts at `start`, in the cell
/// at `at`. It ends a tick before the key is struck again behind the cell,
/// and a tick before the song does.
fn room(song: &Song, lane: u8, key: u8, at: u32, start: u32) -> u32 {
    let behind = at.saturating_add(SIXTEENTH);
    let again =
        song.notes(lane, behind, song.end()).into_iter().filter(|n| n.key == key && n.start >= behind);
    let until = again.map(|n| n.start).min().unwrap_or(song.end());
    until.saturating_sub(start.saturating_add(1))
}

/// The song with the note of this key that began before the cell at `at`
/// and still sounds at `start` ended a tick before that: the same key
/// struck again ends the note before. None if no such note is there, or if
/// its cell does not say it plainly.
fn ended_before(song: &Song, lane: u8, key: u8, at: u32, start: u32) -> Option<Song> {
    let old = song.notes(lane, start, start + 1).into_iter().find(|n| n.key == key && n.start < at)?;
    let (bar, row) = cell_at(old.start);
    let Some(Cell::Hit(step)) = Pattern::read(song, bar).steps[row].get(usize::from(lane)).copied() else {
        return None;
    };
    // A gate that no step can say is refused where the cell is edited.
    let gate = u8::try_from(start - old.start - 1).ok()?;
    let shorter = Step { gate, ..step };
    let Ok(SongCommand::Notes { remove, add }) = pattern::edit(song, bar, row, lane.into(), Some(shorter))
    else {
        return None;
    };
    let mut song = song.clone();
    song.edit(&remove, &add).then_some(song)
}

/// How long a round of this many ticks takes.
fn time_of(ticks: u32, bpm: u16) -> Duration {
    let a_minute = u64::from(bpm) * u64::from(TICKS_PER_BEAT);
    Duration::from_micros(u64::from(ticks) * 60_000_000 / a_minute)
}

impl Engine {
    /// What the hands did on the pads, as the Mikro's thread tells it.
    /// `sounded`: an output took the strike. `heard`: the tick of the song
    /// that was heard at that moment.
    pub fn mikro_drummed(&mut self, drummed: Drummed, sounded: bool, heard: Option<u32>, now: Duration) {
        self.now = now;
        // A change belongs to the tick of the song that sounds now.
        self.run_song();
        if !self.state.mikro.open {
            return;
        }
        // The thread plays this sound from now on, also if nobody heard the strike.
        if let Drummed::Struck(Strike { lane: lane @ 0..8, .. }) = drummed {
            self.state.mikro.sound = lane;
        }
        if !self.state.pads() {
            return;
        }
        match drummed {
            Drummed::Struck(strike) => {
                if let (true, true, Some(tick)) = (sounded, self.state.mikro.capture, heard) {
                    self.catch(strike, tick);
                }
            }
            Drummed::Lifted { pad, .. } => self.lengthen(pad, heard),
            Drummed::Erase { lane, key, .. } => match heard {
                Some(tick) => self.erase(lane, key, tick),
                None => self.mikro_says("The song does not play."),
            },
        }
    }

    /// What the output of this computer said at this look. The tick is kept
    /// by the beat: the display shows no more, and a strike comes with its own.
    pub fn mikro_sound(&mut self, local: Local) {
        let heard = local.heard.map(|tick| tick / TICKS_PER_BEAT * TICKS_PER_BEAT);
        let there = self.state.mikro.open;
        let local = if there { Local { heard, ..local } } else { Local::default() };
        let played = std::mem::replace(&mut self.state.mikro.local, local).plays();
        if !self.state.mikro.local.plays() {
            let drums = &mut self.player.drums;
            if played && !drums.ends {
                drums.ended = Some(self.now);
            }
            drums.ends = false;
        }
    }

    /// PLAY was pressed: the song here is to play, or what plays here is to
    /// stop. It is told once.
    pub fn take_song_wish(&mut self) -> Option<bool> {
        self.player.drums.wish.take()
    }

    /// The output was told the wish and did not take it: it went away since
    /// PLAY was pressed. In another mode there is nothing left to end then.
    pub fn mikro_song_not_taken(&mut self) {
        self.player.drums.ends = false;
        if self.state.mikro.mode == MikroMode::Pads {
            self.mikro_says(NO_OUTPUT);
        }
    }

    /// PLAY in PAD MODE, while nothing of the recorder runs. A second press
    /// before anybody looked takes the first one back.
    pub(super) fn wish_song(&mut self) {
        let local = &self.state.mikro.local;
        if !local.open {
            let why = local.why.clone().unwrap_or_else(|| NO_OUTPUT.into());
            return self.mikro_says(why);
        }
        let plays = local.span.is_some();
        let drums = &mut self.player.drums;
        drums.wish = Some(!drums.wish.unwrap_or(plays));
        drums.ends = drums.wish == Some(false);
    }

    /// PLAY in another mode, pressed at `at`, while nothing of the recorder
    /// runs. It is for what plays here, or for what played here when it was
    /// pressed. False if it is for the recorder.
    pub(super) fn ends_here(&mut self, at: Duration) -> bool {
        let plays = self.state.mikro.local.plays();
        let drums = &mut self.player.drums;
        if plays && !drums.ends {
            (drums.wish, drums.ends) = (Some(false), true);
            return true;
        }
        drums.ended.is_some_and(|ended| at < ended)
    }

    /// REC in PAD MODE. A note whose pad is still down keeps its length.
    pub(super) fn capture_pads(&mut self, on: bool) {
        self.end_drum_take();
        self.player.drums.caught = [None; 16];
        self.state.mikro.capture = on;
    }

    /// PAD MODE is left, or the Mikro went away. No song begins any more. One
    /// that plays goes on, unless PLAY has ended it.
    pub(super) fn drums_rest(&mut self) {
        self.capture_pads(false);
        self.player.drums.wish.take_if(|play| *play);
        self.state.mikro.held = 0;
    }

    /// A pad went down or up in PAD MODE. The thread of the Mikro plays it.
    pub(super) fn pad_moved(&mut self, pad: u8, down: bool) {
        if down {
            self.uncover(None, self.now);
        }
        let held = &mut self.state.mikro.held;
        *held = if down { *held | 1 << pad } else { *held & !(1 << pad) };
    }

    /// The cell of a strike that was heard at this tick, and its delay there.
    fn place(&self, tick: u32, song: &Song) -> (u32, u32) {
        let cell = |tick: u32| tick / SIXTEENTH * SIXTEENTH;
        if !self.state.mikro.grid {
            return (cell(tick), tick % SIXTEENTH);
        }
        let near = tick.saturating_add(SIXTEENTH / 2);
        let (first, end) = self.state.mikro.local.span.unwrap_or((0, song.end()));
        // Just before the round ends it is meant for the one that begins. If
        // none follows, the last sixteenth is the nearest one.
        let next = if self.state.mikro.local.once { tick } else { first };
        (cell(if tick < end && cell(near) >= end { next } else { near }), 0)
    }

    /// Puts a strike into the song at the place where it was heard.
    fn catch(&mut self, strike: Strike, tick: u32) {
        let mut song = (*self.state.session.song).clone();
        let Strike { pad, lane, key, velocity } = strike;
        let (at, delay) = self.place(tick, &song);
        let (mut start, mut gate) = (at + delay, room(&song, lane, key, at, at + delay));
        if gate == 0 && delay > 0 {
            // The next tick has this key again, or the song ends there.
            (start, gate) = (start - 1, 1);
        }
        if let Some(shorter) = ended_before(&song, lane, key, at, start) {
            song = shorter;
        }
        let brush = u32::from(Step::brush(0).gate);
        let step = Step { key, velocity, gate: gate.min(brush) as u8, delay: (start - at) as u8, hits: 1 };
        let (bar, row) = cell_at(at);
        match pattern::edit(&song, bar, row, lane.into(), Some(step)) {
            Ok(SongCommand::Notes { remove, add }) if song.edit(&remove, &add) => self.drum_song(song),
            // The Tracker's edit is notes that fit, so this does not happen.
            Ok(_) => return,
            Err(why) if why == UNCHANGED => {}
            Err(why) => return self.mikro_says(why),
        }
        if let (true, Some(caught)) = (lasts(lane), self.player.drums.caught.get_mut(usize::from(pad))) {
            *caught = Some(Caught { bar, row, lane, step, struck: tick, at: self.now });
        }
    }

    /// The pad of a captured note was let go while this tick was heard: the
    /// note is as long as the pad was down.
    fn lengthen(&mut self, pad: u8, heard: Option<u32>) {
        let caught = self.player.drums.caught.get_mut(usize::from(pad)).and_then(Option::take);
        let (Some(Caught { bar, row, lane, step, struck, at: told }), Some(tick)) = (caught, heard) else {
            return;
        };
        let song = self.state.session.song.clone();
        if Pattern::read(&song, bar).steps[row][usize::from(lane)] != Cell::Hit(step) {
            // Somebody put something else there meanwhile.
            return;
        }
        let at = u32::from(bar) * TICKS_PER_BAR + row as u32 * SIXTEENTH;
        let start = at + u32::from(step.delay);
        let (first, end) = self.state.mikro.local.span.unwrap_or((0, song.end()));
        let round = end.saturating_sub(first);
        // After a whole round the tick says little about how long it was.
        let long = self.now.saturating_sub(told) >= time_of(round, song.bpm());
        let held = match tick.checked_sub(struck) {
            _ if long => LONGEST,
            Some(held) => held,
            None => tick.saturating_add(round).saturating_sub(struck),
        };
        let mut most = room(&song, lane, step.key, at, start);
        if (first..end).contains(&start) {
            most = most.min(end - start);
        }
        let gate = held.min(LONGEST).min(most).max(1) as u8;
        match pattern::edit(&song, bar, row, lane.into(), Some(Step { gate, ..step })) {
            Ok(SongCommand::Notes { remove, add }) => {
                let mut song = (*song).clone();
                if song.edit(&remove, &add) {
                    self.drum_song(song);
                }
            }
            Ok(_) => {}
            Err(why) if why == UNCHANGED => {}
            Err(why) => self.mikro_says(why),
        }
    }

    /// ERASE and a pad: takes the lane, or one key of it, out of the bar
    /// that is heard. A cell that the Tracker cannot edit stays, and the
    /// display says so.
    fn erase(&mut self, lane: u8, key: Option<u8>, tick: u32) {
        let mut song = (*self.state.session.song).clone();
        let (bar, _) = cell_at(tick);
        let (mut gone, mut stays): (Vec<Note>, Option<String>) = (Vec::new(), None);
        for (row, cells) in Pattern::read(&song, bar).steps.iter().enumerate() {
            let at = u32::from(bar) * TICKS_PER_BAR + row as u32 * SIXTEENTH;
            let meant = match cells.get(usize::from(lane)) {
                Some(Cell::Hit(step)) => key.is_none_or(|key| key == step.key),
                Some(Cell::Complex) => {
                    let notes = song.notes(lane, at, at + SIXTEENTH);
                    notes.iter().any(|n| n.start >= at && key.is_none_or(|key| key == n.key))
                }
                Some(Cell::Empty) | None => false,
            };
            if !meant {
                continue;
            }
            match pattern::edit(&song, bar, row, lane.into(), None) {
                Ok(SongCommand::Notes { remove, .. }) => gone.extend(remove),
                Ok(_) => {}
                Err(why) => stays = Some(why),
            }
        }
        if song.edit(&gone, &[]) {
            self.drum_song(song);
        }
        if let Some(why) = stays {
            self.mikro_says(why);
        }
    }
}
