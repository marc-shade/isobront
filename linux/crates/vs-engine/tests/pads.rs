//! The drum pads of the Maschine Mikro, and the Tracker's bar that they play into.
use std::time::Duration;
use vs_engine::{
    Button, Command, Drummed, Engine, Pads, SCALE, Strike,
    pattern::{Cell, LANES, Pattern, ROOTS, Step, edit},
    velocity,
};

#[test]
fn the_engine_edits_a_bar_as_the_tracker_does() {
    let mut engine = Engine::new(16);
    let step = Step { velocity: 90, ..Step::brush(1) };
    let change = edit(&engine.state().session.song, 0, 4, 1, Some(step)).unwrap();
    engine.command(Command::Song(change), Duration::ZERO).unwrap();
    let song = &engine.state().session.song;
    assert_eq!(Pattern::read(song, 0).steps[4][1], Cell::Hit(step));
    assert_eq!(edit(song, 0, 4, 1, Some(step)), Err("Cell unchanged.".to_owned()));
    assert_eq!(edit(song, 0, 16, 1, None), Err("Outside the song.".to_owned()));
    assert_eq!((LANES[1], ROOTS[1], LANES[4], ROOTS[4]), ("Snare", 60, "Sub", 29));
}

fn struck(pads: &mut Pads, pad: u8) -> Strike {
    match pads.struck(pad, 4095).as_slice() {
        [Drummed::Struck(strike)] => *strike,
        other => panic!("pad {pad}: {other:?}"),
    }
}

#[test]
fn every_pad_plays_its_lane_and_key() {
    let mut pads = Pads::new(0);
    for lane in 0..8u8 {
        let root = ROOTS[usize::from(lane)];
        // Pads 1 to 8 play the eight sounds at their own key, also with SHIFT,
        // and the one that was struck last is the sound of pads 9 to 16.
        pads.pressed(Button::Shift, lane % 2 == 1);
        let strike = struck(&mut pads, lane);
        assert_eq!((strike.pad, strike.lane, strike.key), (lane, lane, root));
        assert_eq!(pads.sound(), lane);
        pads.pressed(Button::Shift, false);
        pads.lifted(lane);
        for n in 0..8u8 {
            // A minor scale, and for the Break its slices 1 to 8.
            let key = if lane == 3 { 60 + n } else { root + SCALE[usize::from(n)] };
            let strike = struck(&mut pads, 8 + n);
            assert_eq!((strike.pad, strike.lane, strike.key), (8 + n, lane, key), "sound {lane}");
            pads.lifted(8 + n);
            // With SHIFT the octave above, and the slices 9 to 16.
            pads.pressed(Button::Shift, true);
            let strike = struck(&mut pads, 8 + n);
            assert_eq!(
                (strike.lane, strike.key),
                (lane, key + if lane == 3 { 8 } else { 12 }),
                "sound {lane}"
            );
            pads.pressed(Button::Shift, false);
            pads.lifted(8 + n);
        }
    }
    assert_eq!(SCALE, [0, 2, 3, 5, 7, 8, 10, 12]);
}

#[test]
fn a_sound_that_lasts_is_let_go_with_its_pad() {
    let mut pads = Pads::new(0);
    // The drums ring out by themselves.
    for lane in 0..4u8 {
        struck(&mut pads, lane);
        assert_eq!(pads.lifted(lane), None, "lane {lane}");
        struck(&mut pads, 8);
        assert_eq!(pads.lifted(8), None, "lane {lane} on a blue pad");
    }
    // Sub, Reese, Keys and Air sound for as long as the pad is down.
    for lane in 4..8u8 {
        let low = struck(&mut pads, lane);
        let high = struck(&mut pads, 10);
        assert_eq!(pads.lifted(lane), Some(Drummed::Lifted { pad: lane, lane, key: low.key }));
        assert_eq!(pads.lifted(lane), None, "it was let go already");
        // The note is the one that was struck, whatever SHIFT and the sound are by now.
        pads.pressed(Button::Shift, true);
        struck(&mut pads, 0);
        assert_eq!(pads.lifted(10), Some(Drummed::Lifted { pad: 10, lane, key: high.key }));
        pads.pressed(Button::Shift, false);
    }
    assert_eq!(pads.lifted(16), None, "there is no such pad");
}

#[test]
fn a_pad_that_is_struck_again_lets_its_old_note_go_first() {
    let mut pads = Pads::new(5);
    let first = struck(&mut pads, 12);
    // Its release was lost, and SHIFT went down meanwhile.
    pads.pressed(Button::Shift, true);
    let again = pads.struck(12, 4095);
    let second = Strike { key: first.key + 12, ..first };
    assert_eq!(again, [Drummed::Lifted { pad: 12, lane: 5, key: first.key }, Drummed::Struck(second)]);
    assert_eq!(pads.lifted(12), Some(Drummed::Lifted { pad: 12, lane: 5, key: second.key }));
}

#[test]
fn erase_and_a_pad_name_what_goes_and_play_nothing() {
    let mut pads = Pads::new(6);
    pads.pressed(Button::Erase, true);
    // Pads 1 to 8: the whole sound. It does not become the sound of pads 9 to 16.
    assert_eq!(pads.struck(1, 4095), [Drummed::Erase { pad: 1, lane: 1, key: None }]);
    assert_eq!(pads.sound(), 6);
    // Pads 9 to 16: that note of the sound.
    let key = ROOTS[6] + SCALE[2];
    assert_eq!(pads.struck(10, 4095), [Drummed::Erase { pad: 10, lane: 6, key: Some(key) }]);
    assert_eq!(pads.lifted(10), None, "nothing sounds, so nothing is let go");
    pads.pressed(Button::Erase, false);
    assert_eq!(struck(&mut pads, 10).key, key);
    assert!(pads.struck(16, 4095).is_empty(), "there is no such pad");
}

#[test]
fn letting_go_ends_every_note_that_is_held_and_shift_and_erase() {
    let mut pads = Pads::new(4);
    let (a, b) = (struck(&mut pads, 9), struck(&mut pads, 15));
    struck(&mut pads, 1);
    pads.pressed(Button::Shift, true);
    pads.pressed(Button::Erase, true);
    let lifted = |strike: Strike| Drummed::Lifted { pad: strike.pad, lane: strike.lane, key: strike.key };
    assert_eq!(pads.let_go(), [lifted(a), lifted(b)]);
    assert!(pads.let_go().is_empty(), "once");
    // Neither SHIFT nor ERASE is held any more.
    assert_eq!(struck(&mut pads, 9).key, ROOTS[1] + SCALE[1]);
}

#[test]
fn a_harder_strike_is_louder() {
    assert_eq!(velocity(0), 1, "never silent: a strike was told");
    assert_eq!(velocity(4095), 127);
    assert_eq!(velocity(u16::MAX), 127);
    let all: Vec<u8> = (0..=4095).map(velocity).collect();
    assert!(all.windows(2).all(|pair| pair[0] <= pair[1]), "never softer for more pressure");
    assert!(all.iter().all(|v| (1..=127).contains(v)));
    // Marc's strikes on 2026-12-24, by the highest of their first seven values:
    // soft ones are quiet, normal ones in the middle, hard ones loud.
    for soft in [232, 252, 300] {
        assert!((8..32).contains(&velocity(soft)), "{soft}");
    }
    for normal in [1442, 1588, 1834, 1837] {
        assert!((64..104).contains(&velocity(normal)), "{normal}");
    }
    for hard in [2770, 2968, 3270, 3457] {
        assert!(velocity(hard) >= 112, "{hard}");
    }
    assert_eq!(velocity(3457), 127, "the hardest of them is as loud as it gets");
}
