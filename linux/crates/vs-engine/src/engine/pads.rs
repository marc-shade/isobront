//! The drum pads of a Maschine Mikro: what each pad plays. Nothing here knows
//! the device or the sound. Its thread keeps one of these while the pads play.

use super::mikro::Button;
use crate::pattern::ROOTS;

/// The steps of a minor scale up to the octave, for pads 9 to 16.
pub const SCALE: [u8; 8] = [0, 2, 3, 5, 7, 8, 10, 12];
/// The lane whose keys choose a slice of the break. Its pads play slices.
const BREAK: u8 = 3;
/// The highest pressure of a strike that plays the softest note, and the
/// loudest. Of Marc's strikes on 2026-12-24 the soft ones had their highest
/// early value near 250, the normal ones from 1400 to 1850, the hard ones
/// from 2770 to 3460. The pressure has 12 bits; none reached 4095.
const SOFT: u32 = 200;
const HARD: u32 = 3400;

/// A pad that was struck, and what it plays. Pads and lanes count from 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Strike {
    pub pad: u8,
    pub lane: u8,
    pub key: u8,
    pub velocity: u8,
}

/// What the hands did on the pads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drummed {
    Struck(Strike),
    /// A note that sounds for as long as its pad is down was let go.
    Lifted {
        pad: u8,
        lane: u8,
        key: u8,
    },
    /// ERASE was held: nothing sounds. Without a key the whole lane is meant.
    Erase {
        pad: u8,
        lane: u8,
        key: Option<u8>,
    },
}

/// What a pad plays now.
pub struct Pads {
    /// The lane that pads 9 to 16 play: the one of pads 1 to 8 struck last.
    sound: u8,
    shift: bool,
    erase: bool,
    /// The lane and key of the note that each pad holds.
    held: [Option<(u8, u8)>; 16],
}

/// The drums ring out by themselves. The other lanes sound while the pad is down.
pub(super) const fn lasts(lane: u8) -> bool {
    lane >= 4
}

impl Pads {
    pub const fn new(sound: u8) -> Self {
        Self { sound: if sound < 8 { sound } else { 0 }, shift: false, erase: false, held: [None; 16] }
    }

    pub const fn sound(&self) -> u8 {
        self.sound
    }

    /// SHIFT and ERASE change what a strike does.
    pub const fn pressed(&mut self, button: Button, down: bool) {
        match button {
            Button::Shift => self.shift = down,
            Button::Erase => self.erase = down,
            _ => {}
        }
    }

    /// The lane and key of a pad as things stand.
    fn plays(&self, pad: u8) -> (u8, u8) {
        if pad < 8 {
            return (pad, ROOTS[usize::from(pad)]);
        }
        let (lane, n) = (self.sound, pad - 8);
        let key = if lane == BREAK {
            60 + n + if self.shift { 8 } else { 0 }
        } else {
            ROOTS[usize::from(lane)] + SCALE[usize::from(n)] + if self.shift { 12 } else { 0 }
        };
        (lane, key)
    }

    /// A pad was struck, and `pressure` is the highest of its first moments.
    /// A note that the pad still held is let go first: its release was lost.
    pub fn struck(&mut self, pad: u8, pressure: u16) -> Vec<Drummed> {
        if pad >= 16 {
            return Vec::new();
        }
        let (lane, key) = self.plays(pad);
        if self.erase {
            return vec![Drummed::Erase { pad, lane, key: (pad >= 8).then_some(key) }];
        }
        let mut said: Vec<Drummed> = self.lifted(pad).into_iter().collect();
        if pad < 8 {
            self.sound = pad;
        }
        if lasts(lane) {
            self.held[usize::from(pad)] = Some((lane, key));
        }
        said.push(Drummed::Struck(Strike { pad, lane, key, velocity: velocity(pressure) }));
        said
    }

    /// A pad was let go. That ends the note that it held, if it held one.
    pub fn lifted(&mut self, pad: u8) -> Option<Drummed> {
        let (lane, key) = self.held.get_mut(usize::from(pad))?.take()?;
        Some(Drummed::Lifted { pad, lane, key })
    }

    /// Nothing is known to be down any more: every held note ends, and
    /// neither SHIFT nor ERASE is held.
    pub fn let_go(&mut self) -> Vec<Drummed> {
        (self.shift, self.erase) = (false, false);
        (0..16).filter_map(|pad| self.lifted(pad)).collect()
    }
}

/// How loud a strike is, from 1 to 127. The square root spreads the soft
/// strikes: twice the pressure is not twice as loud.
pub fn velocity(pressure: u16) -> u8 {
    let over = u32::from(pressure).clamp(SOFT, HARD) - SOFT;
    1 + (over * 126 * 126 / (HARD - SOFT)).isqrt() as u8
}
