//! What the pads of the Maschine Mikro and its PLAY reach: the output that
//! the Tracker has open. The window says which one it is. The link asks from
//! its own threads, also while it has the engine. So nothing here waits for
//! the window or for the engine.
use std::{
    sync::{Mutex, MutexGuard},
    time::Instant,
};
use vs_engine::Local;
use vs_link::Sounds;
use vs_tracker::{Bus, Live};

#[derive(Default)]
pub(super) struct Pads(Mutex<Output>);

/// The open output, or why there is none.
#[derive(Default)]
pub(super) struct Output {
    pub(super) live: Option<Live>,
    /// Which lanes it plays.
    pub(super) bus: Option<Bus>,
    /// It plays the song. The ticks of a single strike are not those of the song.
    pub(super) song: bool,
    pub(super) why: Option<String>,
}

impl Pads {
    pub(super) fn set(&self, output: Output) {
        *self.output() = output;
    }

    fn output(&self) -> MutexGuard<'_, Output> {
        self.0.lock().unwrap()
    }
}

impl Sounds for Pads {
    /// A strike that nobody can hear was not taken. A release always goes on.
    fn play(&self, lane: u8, key: u8, velocity: u8) -> bool {
        let output = self.output();
        let sounds = match output.bus {
            Some(Bus::Pair(pair)) => lane / 2 == pair,
            Some(Bus::Solo(only)) => lane == only,
            _ => true,
        };
        (sounds || velocity == 0) && output.live.as_ref().is_some_and(|live| live.play(lane, key, velocity))
    }

    /// A preview has no song that begins or rests. It ends instead.
    fn song(&self, play: bool) -> bool {
        self.output().live.as_ref().is_some_and(|live| live.song(play) || live.end())
    }

    fn at(&self, time: Instant) -> Local {
        let output = self.output();
        let Some(live) = output.live.as_ref().filter(|live| live.open()) else {
            return Local { why: output.why.clone(), ..Local::default() };
        };
        let song = output.song.then_some(live);
        Local {
            open: true,
            heard: song.and_then(|live| live.heard(time)),
            span: song.and_then(Live::span),
            why: None,
        }
    }
}
