//! Strikes of the pads in the Tracker's render, sample for sample against a
//! player that is fed by hand. No sound device is opened.
use isobront_engine::{Command, Engine, Song, SongCommand};
use isobront_tracker::{Kit, Player, ROOTS, Render, Step, edit, tick_frame};
use std::{ops::Range, time::Duration};

const RATE: u32 = 44100;
const BPM: u16 = 172;
/// A strike that is played at once.
const NOW: Duration = Duration::ZERO;
/// What a player is given by hand: the frame, the status, the key and the velocity.
type Hand = (u64, u8, u8, u8);

fn change(engine: &mut Engine, change: SongCommand) {
    engine.command(Command::Song(change), Duration::ZERO).unwrap();
}

/// A song of four bars at this tempo with these cells: bar, row, lane and step.
fn song(bpm: u16, cells: &[(u16, usize, usize, Step)]) -> Song {
    let mut engine = Engine::new(16);
    if engine.state().session.song.bpm() != bpm {
        change(&mut engine, SongCommand::Tempo { bpm });
    }
    for &(bar, row, lane, step) in cells {
        let cell = edit(&engine.state().session.song, bar, row, lane, Some(step)).unwrap();
        change(&mut engine, cell);
    }
    (*engine.state().session.song).clone()
}

fn frame(tick: u32) -> u64 {
    tick_frame(tick, BPM, RATE)
}

/// The gate of the brush.
fn gate() -> u64 {
    frame(5)
}

fn sixteenth() -> u64 {
    frame(6)
}

/// One bar that goes round.
fn round() -> u64 {
    frame(96)
}

fn player() -> Player {
    Player::new(Kit::default(), RATE).unwrap()
}

/// The first bar of the song, for a stream that stays open.
fn live(song: &Song) -> Render {
    Render::live(song, Kit::default(), RATE, Some(0)).unwrap()
}

/// The brush's step with this velocity.
fn hit(lane: usize, velocity: u8) -> Step {
    Step { velocity, ..Step::brush(lane) }
}

/// A note by hand: where it begins and where it ends.
fn note(lane: u8, key: u8, velocity: u8, on: u64, off: u64) -> [Hand; 2] {
    [(on, 0x90 + lane, key, velocity), (off, 0x80 + lane, key, 0)]
}

/// Plays these frames of the render beside a player that is fed by hand.
/// `act` comes before each frame. Every part of every frame is the same.
fn beside(
    render: &mut Render,
    by_hand: &mut Player,
    frames: Range<u64>,
    hand: &[Hand],
    mut act: impl FnMut(&mut Render, u64),
) {
    for frame in frames {
        act(render, frame);
        for &(at, status, key, velocity) in hand {
            if at == frame {
                by_hand.midi(status, key, velocity);
            }
        }
        assert_eq!(render.next_parts(), Some(by_hand.parts()), "frame {frame}");
    }
}

#[test]
fn a_strike_sounds_as_the_same_note_of_a_song() {
    for lane in 0..8u8 {
        let brush = hit(usize::from(lane), 93);
        let written = song(BPM, &[(0, 0, usize::from(lane), brush)]);
        let mut of_song = Render::new(&written, Kit::default(), RATE, None, true).unwrap();
        let mut struck = Render::live(&song(BPM, &[]), Kit::default(), RATE, None).unwrap();
        assert!(struck.blow(lane, brush.key, 93, NOW));
        let mut heard = false;
        for frame in 0..u64::from(RATE) {
            // A sound that lasts is let go by the finger: here where the brush's note ends.
            if lane >= 4 && frame == gate() {
                assert!(struck.blow(lane, brush.key, 0, NOW));
            }
            let parts = struck.next_parts();
            heard |= parts.unwrap()[usize::from(lane)] != 0.0;
            assert_eq!(parts, of_song.next_parts(), "lane {lane} frame {frame}");
        }
        assert!(heard, "lane {lane}");
    }
}

#[test]
fn a_one_shot_has_the_gate_of_the_brush() {
    for lane in 0..4u8 {
        let mut render = live(&song(BPM, &[]));
        let (mut by_hand, mut longer) = (player(), player());
        let mut ends_there = false;
        for frame in 0..u64::from(RATE) {
            if frame == 1000 {
                assert!(render.blow(lane, 62, 100, NOW));
                by_hand.midi(0x90 + lane, 62, 100);
                longer.midi(0x90 + lane, 62, 100);
            }
            // The finger goes up early, or late: neither ends the sound.
            if frame == 1010 || frame == 1000 + 2 * gate() {
                assert!(!render.blow(lane, 62, 0, NOW));
            }
            if frame == 1000 + gate() {
                by_hand.midi(0x80 + lane, 62, 0);
            }
            if frame == 1001 + gate() {
                longer.midi(0x80 + lane, 62, 0);
            }
            let parts = by_hand.parts();
            ends_there |= parts != longer.parts();
            assert_eq!(render.next_parts(), Some(parts), "lane {lane} frame {frame}");
        }
        assert!(ends_there, "lane {lane}: the end of the gate is not heard");
    }
}

#[test]
fn a_held_note_ends_when_it_is_let_go() {
    for lane in 4..8u8 {
        let key = ROOTS[usize::from(lane)] + 3;
        let mut render = live(&song(BPM, &[]));
        let mut by_hand = player();
        let (down, up) = (500, 500 + 10 * gate());
        let hand = note(lane, key, 90, down, up);
        beside(&mut render, &mut by_hand, 0..2 * u64::from(RATE), &hand, |render, frame| {
            if frame == down {
                assert!(render.blow(lane, key, 90, NOW));
            }
            // Another key of that sound is let go: the one that sounds stays.
            if frame == down + 100 {
                assert!(!render.blow(lane, key + 1, 0, NOW));
            }
            if frame == up {
                assert!(render.blow(lane, key, 0, NOW));
            }
            // It is let go once.
            if frame == up + 100 {
                assert!(!render.blow(lane, key, 0, NOW));
            }
        });
    }
}

#[test]
fn an_empty_song_is_silent_and_goes_round() {
    let empty = song(BPM, &[]);
    let refused = Render::new(&empty, Kit::default(), RATE, None, true).err();
    assert_eq!(refused.as_deref(), Some("No notes on tracker lanes 1–8."));
    let mut render = Render::live(&empty, Kit::default(), RATE, Some(1)).unwrap();
    for played in 1..=2 * round() + 10 {
        assert_eq!(render.next_parts(), Some([0.0; 8]));
        assert_eq!(render.elapsed(), (played - 1) % round() + 1);
    }
    let outside = Render::live(&empty, Kit::default(), RATE, Some(4)).err();
    assert_eq!(outside.as_deref(), Some("Bar outside song."));
    let rate = Render::live(&empty, Kit::default(), 22050, None).err();
    assert_eq!(rate.as_deref(), Some("Choose 32000, 44100 or 48000 Hz."));
}

#[test]
fn a_song_with_notes_goes_round_as_well() {
    let mut render = live(&song(BPM, &[(0, 0, 0, hit(0, 100)), (0, 4, 1, hit(1, 100))]));
    let first: Vec<_> = (0..round()).map(|_| render.next_parts().unwrap()).collect();
    assert!(first.iter().any(|parts| parts[0] != 0.0) && first.iter().any(|parts| parts[1] != 0.0));
    for (frame, parts) in first.iter().enumerate() {
        assert_eq!(render.next_parts(), Some(*parts), "frame {frame}");
    }
}

#[test]
fn a_changed_song_is_taken_over_where_it_plays() {
    let sub = Step { gate: 40, ..hit(4, 100) };
    let reese = Step { gate: 60, ..hit(5, 100) };
    let keys = |gate| Step { gate, ..hit(6, 100) };
    let before = song(
        BPM,
        &[
            (0, 0, 0, hit(0, 100)),
            (0, 0, 4, sub),
            (0, 0, 5, reese),
            (0, 1, 6, keys(30)),
            (0, 2, 2, hit(2, 100)),
            (0, 6, 2, hit(2, 100)),
        ],
    );
    // The Sub is gone, the Keys end sooner, a Snare came and the second Hats went.
    let after = song(
        BPM,
        &[
            (0, 0, 0, hit(0, 100)),
            (0, 0, 5, reese),
            (0, 1, 6, keys(10)),
            (0, 2, 2, hit(2, 100)),
            (0, 5, 1, hit(1, 100)),
        ],
    );
    let at = frame(20) + 77;
    let mut hand = Vec::new();
    hand.extend(note(0, 60, 100, 0, gate()));
    hand.extend(note(2, 60, 100, frame(12), frame(17)));
    // What sounds and is not in the song any more is let go there.
    hand.extend(note(4, 29, 100, 0, at));
    hand.extend(note(6, 53, 100, frame(6), at));
    // What is still in the song goes on to its end.
    hand.extend(note(5, 41, 100, 0, frame(60)));
    hand.extend(note(1, 60, 100, frame(30), frame(35)));
    let mut render = live(&before);
    let mut by_hand = player();
    let refusal = Err("The song has another tempo or length now.".to_string());
    beside(&mut render, &mut by_hand, 0..round(), &hand, |render, frame| {
        if frame == at {
            render.take_over(live(&after)).unwrap();
            assert_eq!(render.elapsed(), at);
        }
        // Another tempo, another length, another bar or another rate is not taken, and it plays on.
        if frame == at + 1000 {
            let whole = Render::live(&after, Kit::default(), RATE, None).unwrap();
            let second = Render::live(&after, Kit::default(), RATE, Some(1)).unwrap();
            let faster = Render::live(&after, Kit::default(), 48000, Some(0)).unwrap();
            let cells = [(0, 5, 1, hit(1, 100))];
            assert_eq!(render.take_over(live(&song(BPM + 1, &cells))), refusal);
            assert_eq!(render.take_over(whole), refusal);
            assert_eq!(render.take_over(second), refusal);
            assert_eq!(render.take_over(faster), refusal);
            assert_eq!(render.elapsed(), at + 1000);
        }
    });
}

#[test]
fn a_strike_that_went_into_the_song_is_not_heard_twice() {
    let struck = frame(40) + 300;
    // GRID put the Snare on the next sixteenth, which lies ahead.
    let caught = song(BPM, &[(0, 7, 1, hit(1, 100))]);
    let mut hand = note(1, 60, 100, struck, struck + gate()).to_vec();
    // The round after, the song plays it.
    hand.extend(note(1, 60, 100, round() + frame(42), round() + frame(47)));
    let mut render = live(&song(BPM, &[]));
    beside(&mut render, &mut player(), 0..round() + frame(60), &hand, |render, frame| {
        if frame == struck {
            assert!(render.blow(1, 60, 100, NOW));
        }
        if frame == struck + 200 {
            render.take_over(live(&caught)).unwrap();
        }
    });

    // A Reese that is held, while the song has it with the brush's gate.
    let caught = song(BPM, &[(0, 7, 5, Step { key: 43, ..hit(5, 100) })]);
    let mut hand = note(5, 43, 100, struck, struck + 20_000).to_vec();
    hand.extend(note(5, 43, 100, round() + frame(42), round() + frame(47)));
    let mut render = live(&song(BPM, &[]));
    beside(&mut render, &mut player(), 0..round() + frame(60), &hand, |render, frame| {
        if frame == struck {
            assert!(render.blow(5, 43, 100, NOW));
        }
        if frame == struck + 200 {
            render.take_over(live(&caught)).unwrap();
        }
        if frame == struck + 20_000 {
            assert!(render.blow(5, 43, 0, NOW));
        }
    });
}

#[test]
fn the_end_of_a_note_in_the_song_does_not_end_a_strike() {
    // Without GRID the note lies where the strike was heard: behind. Its end
    // comes 300 frames before the strike's own.
    let struck = frame(40) + 300;
    let caught = song(BPM, &[(0, 6, 1, Step { delay: 4, ..hit(1, 100) })]);
    let mut hand = note(1, 60, 100, struck, struck + gate()).to_vec();
    hand.extend(note(1, 60, 100, round() + frame(40), round() + frame(45)));
    let mut render = live(&song(BPM, &[]));
    beside(&mut render, &mut player(), 0..round() + frame(60), &hand, |render, frame| {
        if frame == struck {
            assert!(render.blow(1, 60, 100, NOW));
        }
        if frame == struck + 200 {
            render.take_over(live(&caught)).unwrap();
        }
    });

    // A long Reese of the song, and the same key struck and held over its end.
    let written = song(BPM, &[(0, 0, 5, Step { gate: 60, ..hit(5, 100) })]);
    let (down, up) = (frame(20) + 50, frame(80));
    let hand = [(0, 0x95, 41, 100), (down, 0x95, 41, 90), (up, 0x85, 41, 0)];
    let mut render = live(&written);
    beside(&mut render, &mut player(), 0..round(), &hand, |render, frame| {
        if frame == down {
            assert!(render.blow(5, 41, 90, NOW));
        }
        if frame == up {
            assert!(render.blow(5, 41, 0, NOW));
        }
    });
}

#[test]
fn a_note_of_the_song_takes_the_sound_from_a_strike() {
    // The Reese is held, and the song plays the same key on the second step.
    let written = song(BPM, &[(0, 1, 5, hit(5, 100))]);
    let hand = [(100, 0x95, 41, 90), (frame(6), 0x95, 41, 100), (frame(11), 0x85, 41, 0)];
    let up = frame(8);
    let mut render = live(&written);
    beside(&mut render, &mut player(), 0..round(), &hand, |render, frame| {
        if frame == 100 {
            assert!(render.blow(5, 41, 90, NOW));
        }
        // The finger goes up while the song's note sounds: that note goes on.
        if frame == up {
            assert!(!render.blow(5, 41, 0, NOW));
        }
    });

    // A Snare is struck just before the song's own. The strike's gate does not end the song's.
    let struck = frame(40) + 300;
    let before = song(BPM, &[(0, 7, 1, hit(1, 100))]);
    let mut hand = vec![(struck, 0x91, 60, 100)];
    hand.extend(note(1, 60, 100, frame(42), frame(47)));
    let mut render = live(&before);
    beside(&mut render, &mut player(), 0..round(), &hand, |render, frame| {
        if frame == struck {
            assert!(render.blow(1, 60, 100, NOW));
        }
    });
}

#[test]
fn a_note_that_was_in_the_song_before_is_played() {
    let struck = frame(40) + 300;
    let before = song(BPM, &[(0, 7, 1, hit(1, 100))]);
    // Something else changed: a Kick came.
    let after = song(BPM, &[(0, 7, 1, hit(1, 100)), (0, 12, 0, hit(0, 100))]);
    let mut hand = vec![(struck, 0x91, 60, 100)];
    hand.extend(note(1, 60, 100, frame(42), frame(47)));
    hand.extend(note(0, 60, 100, frame(72), frame(77)));
    let mut render = live(&before);
    beside(&mut render, &mut player(), 0..round(), &hand, |render, frame| {
        if frame == struck {
            assert!(render.blow(1, 60, 100, NOW));
        }
        if frame == struck + 200 {
            render.take_over(live(&after)).unwrap();
        }
    });
}

#[test]
fn only_a_fresh_strike_and_a_near_note_are_matched() {
    let caught = song(BPM, &[(0, 8, 1, hit(1, 100))]);
    let there = frame(48);
    let cases = [
        // The strike was less than a sixteenth ago, and a sixteenth ago.
        (there - 100 - (sixteenth() - 1), there - 100, true),
        (there - 100 - sixteenth(), there - 100, false),
        // The note lies less than a sixteenth ahead, and a sixteenth ahead.
        (there - (sixteenth() - 1) - 10, there - (sixteenth() - 1), true),
        (there - sixteenth() - 10, there - sixteenth(), false),
    ];
    for (struck, taken, left_out) in cases {
        let mut hand = note(1, 60, 100, struck, struck + gate()).to_vec();
        if !left_out {
            hand.extend(note(1, 60, 100, there, frame(53)));
        }
        hand.extend(note(1, 60, 100, round() + there, round() + frame(53)));
        let mut render = live(&song(BPM, &[]));
        beside(&mut render, &mut player(), 0..round() + frame(60), &hand, |render, frame| {
            if frame == struck {
                assert!(render.blow(1, 60, 100, NOW));
            }
            if frame == taken {
                render.take_over(live(&caught)).unwrap();
            }
        });
    }
}

#[test]
fn a_note_of_another_key_or_lane_is_played() {
    let struck = frame(40) + 300;
    // The Hats are struck at key 60, and a note of key 62 comes to the next step.
    let other_key = song(BPM, &[(0, 7, 2, Step { key: 62, ..hit(2, 100) })]);
    let mut hand = vec![(struck, 0x92, 60, 100)];
    hand.extend(note(2, 62, 100, frame(42), frame(47)));
    let mut render = live(&song(BPM, &[]));
    beside(&mut render, &mut player(), 0..frame(60), &hand, |render, frame| {
        if frame == struck {
            assert!(render.blow(2, 60, 100, NOW));
        }
        if frame == struck + 200 {
            render.take_over(live(&other_key)).unwrap();
        }
    });

    // The Hats are struck, and a Snare of the same key comes to the next step.
    let other_lane = song(BPM, &[(0, 7, 1, hit(1, 100))]);
    let mut hand = note(2, 60, 100, struck, struck + gate()).to_vec();
    hand.extend(note(1, 60, 100, frame(42), frame(47)));
    let mut render = live(&song(BPM, &[]));
    beside(&mut render, &mut player(), 0..frame(60), &hand, |render, frame| {
        if frame == struck {
            assert!(render.blow(2, 60, 100, NOW));
        }
        if frame == struck + 200 {
            render.take_over(live(&other_lane)).unwrap();
        }
    });
}

#[test]
fn a_note_stays_left_out_when_the_song_changes_again() {
    let struck = frame(40) + 300;
    let caught = song(BPM, &[(0, 7, 1, hit(1, 100))]);
    // A Kick comes to the song before the Snare's place is reached.
    let more = song(BPM, &[(0, 7, 1, hit(1, 100)), (0, 12, 0, hit(0, 100))]);
    let mut hand = note(1, 60, 100, struck, struck + gate()).to_vec();
    hand.extend(note(0, 60, 100, frame(72), frame(77)));
    let mut render = live(&song(BPM, &[]));
    beside(&mut render, &mut player(), 0..round(), &hand, |render, frame| {
        if frame == struck {
            assert!(render.blow(1, 60, 100, NOW));
        }
        if frame == struck + 200 {
            render.take_over(live(&caught)).unwrap();
        }
        if frame == struck + 500 {
            render.take_over(live(&more)).unwrap();
        }
    });
}

#[test]
fn a_strike_at_the_end_of_the_round_is_matched_with_its_first_step() {
    // GRID put the Kick on the first step of the round that begins.
    let struck = round() - 1000;
    let caught = song(BPM, &[(0, 0, 0, hit(0, 100))]);
    let mut hand = note(0, 60, 100, struck, struck + gate()).to_vec();
    hand.extend(note(0, 60, 100, 2 * round(), 2 * round() + gate()));
    let mut render = live(&song(BPM, &[]));
    beside(&mut render, &mut player(), 0..2 * round() + frame(48), &hand, |render, frame| {
        if frame == struck {
            assert!(render.blow(0, 60, 100, NOW));
        }
        if frame == struck + 200 {
            render.take_over(live(&caught)).unwrap();
        }
    });
}

#[test]
fn a_note_is_left_out_only_at_its_next_place() {
    let struck = frame(40) + 300;
    let caught = song(BPM, &[(0, 7, 1, hit(1, 100))]);
    // The note is taken back before it plays, and put in again a round later.
    let mut hand = note(1, 60, 100, struck, struck + gate()).to_vec();
    hand.extend(note(1, 60, 100, round() + frame(42), round() + frame(47)));
    let again = round() + frame(30);
    let mut render = live(&song(BPM, &[]));
    beside(&mut render, &mut player(), 0..round() + frame(60), &hand, |render, frame| {
        if frame == struck {
            assert!(render.blow(1, 60, 100, NOW));
        }
        if frame == struck + 200 || frame == again {
            render.take_over(live(&caught)).unwrap();
        }
        if frame == struck + 400 {
            render.take_over(live(&song(BPM, &[]))).unwrap();
        }
    });

    // The place is moved past the note: the round after, it is played.
    let jump = struck + 400;
    // Moving the place does not end what was struck.
    let mut hand = note(1, 60, 100, struck, struck + gate()).to_vec();
    // The frames go on by hand, and the song is at its step 9 from the jump on.
    let there = frame(48);
    let later = |tick: u32| jump + round() - there + frame(tick);
    hand.extend(note(1, 60, 100, later(42), later(47)));
    let mut render = live(&song(BPM, &[]));
    beside(&mut render, &mut player(), 0..later(60), &hand, |render, frame| {
        if frame == struck {
            assert!(render.blow(1, 60, 100, NOW));
        }
        if frame == struck + 200 {
            render.take_over(live(&caught)).unwrap();
        }
        if frame == jump {
            render.locate(there).unwrap();
        }
    });

    // The song begins again before the note's place: there it is played.
    let mut hand = note(1, 60, 100, struck, struck + gate()).to_vec();
    hand.extend(note(1, 60, 100, jump + frame(42), jump + frame(47)));
    let mut render = live(&song(BPM, &[]));
    beside(&mut render, &mut player(), 0..jump + frame(60), &hand, |render, frame| {
        if frame == struck {
            assert!(render.blow(1, 60, 100, NOW));
        }
        if frame == struck + 200 {
            render.take_over(live(&caught)).unwrap();
        }
        if frame == jump {
            render.restart();
        }
    });
}

#[test]
fn a_strike_sounds_on_over_the_end_of_the_round() {
    // The song's Sub lasts to the end of the bar, where the round lets it go.
    let written = song(BPM, &[(0, 15, 4, Step { gate: 6, ..hit(4, 100) })]);
    let (down, up) = (round() - 3000, round() + 3000);
    let kick = round() - 100;
    let mut hand = Vec::new();
    hand.extend(note(4, 29, 100, frame(90), round()));
    hand.extend(note(6, 53, 90, down, up));
    hand.extend(note(0, 60, 100, kick, kick + gate()));
    hand.extend(note(4, 29, 100, round() + frame(90), 2 * round()));
    let mut render = live(&written);
    beside(&mut render, &mut player(), 0..2 * round() + 5000, &hand, |render, frame| {
        if frame == down {
            assert!(render.blow(6, 53, 90, NOW));
        }
        if frame == kick {
            assert!(render.blow(0, 60, 100, NOW));
        }
        if frame == up {
            assert!(render.blow(6, 53, 0, NOW));
        }
    });
}

#[test]
fn an_old_strike_is_dropped() {
    let mut render = live(&song(BPM, &[]));
    let mut by_hand = player();
    // More than 250 ms after the pad was struck nothing is played.
    assert!(!render.blow(0, 60, 100, Duration::from_millis(251)));
    beside(&mut render, &mut by_hand, 0..1000, &[], |_, _| ());
    let mut hand = note(0, 60, 100, 1000, 1000 + gate()).to_vec();
    // A release is never too old: what is held ends.
    hand.extend(note(5, 41, 100, 2000, 9000));
    beside(&mut render, &mut by_hand, 1000..30_000, &hand, |render, frame| {
        if frame == 1000 {
            assert!(render.blow(0, 60, 100, Duration::from_millis(250)));
        }
        if frame == 2000 {
            assert!(render.blow(5, 41, 100, NOW));
        }
        if frame == 9000 {
            assert!(render.blow(5, 41, 0, Duration::from_secs(5)));
        }
    });
}

#[test]
fn nothing_out_of_range_is_played() {
    let mut render = live(&song(BPM, &[]));
    assert!(!render.blow(8, 60, 100, NOW));
    assert!(!render.blow(0, 128, 100, NOW));
    assert!(!render.blow(0, 60, 128, NOW));
    beside(&mut render, &mut player(), 0..1000, &[], |_, _| ());
}

#[test]
fn the_strikes_sound_while_the_song_rests() {
    // The song has a Kick on its first step. It is not played while the song rests.
    let mut render = live(&song(BPM, &[(0, 0, 0, hit(0, 100))]));
    let mut by_hand = player();
    for frame in 0..20_000 {
        if frame == 100 {
            assert!(render.blow(1, 60, 100, NOW));
            by_hand.midi(0x91, 60, 100);
        }
        if frame == 100 + gate() {
            by_hand.midi(0x81, 60, 0);
        }
        assert_eq!(render.rest_parts(), by_hand.parts(), "frame {frame}");
        assert_eq!(render.elapsed(), 0);
    }
}

#[test]
fn the_song_rests_and_begins_again_while_a_strike_goes_on() {
    let written = song(BPM, &[(0, 0, 0, hit(0, 100)), (0, 0, 5, Step { gate: 60, ..hit(5, 100) })]);
    let mut render = live(&written);
    let mut by_hand = player();
    // The song plays, and the Keys are struck and held.
    let mut hand = note(0, 60, 100, 0, gate()).to_vec();
    hand.push((0, 0x95, 41, 100));
    hand.push((5000, 0x96, 53, 90));
    // Where the song rests its Reese is let go.
    hand.push((10_000, 0x85, 41, 0));
    beside(&mut render, &mut by_hand, 0..10_000, &hand, |render, frame| {
        if frame == 5000 {
            assert!(render.blow(6, 53, 90, NOW));
        }
    });
    render.rest();
    by_hand.midi(0x85, 41, 0);
    for frame in 10_000..15_000 {
        assert_eq!(render.rest_parts(), by_hand.parts(), "frame {frame}");
        assert_eq!(render.elapsed(), 10_000);
    }
    // It begins again from its first step. The Keys are still held.
    render.restart();
    assert_eq!(render.elapsed(), 0);
    let mut hand = note(0, 60, 100, 15_000, 15_000 + gate()).to_vec();
    hand.push((15_000, 0x95, 41, 100));
    hand.extend(note(6, 53, 90, 0, 20_000));
    // And once more while it plays: the Reese is let go and struck again.
    hand.push((25_000, 0x85, 41, 0));
    hand.extend(note(0, 60, 100, 25_000, 25_000 + gate()));
    hand.push((25_000, 0x95, 41, 100));
    beside(&mut render, &mut by_hand, 15_000..40_000, &hand, |render, frame| {
        if frame == 20_000 {
            assert!(render.blow(6, 53, 0, NOW));
        }
        if frame == 25_000 {
            render.restart();
        }
    });
}

#[test]
fn another_place_cuts_the_song_and_keeps_what_was_struck() {
    let written = song(BPM, &[(0, 0, 5, Step { gate: 60, ..hit(5, 100) })]);
    let mut render = live(&written);
    let mut by_hand = player();
    // The Reese of the song sounds. The Keys are struck and held, and a Snare is struck.
    let mut hand = vec![(0, 0x95, 41, 100)];
    hand.extend(note(6, 53, 90, 2000, 9000));
    hand.extend(note(1, 60, 100, 4900, 4900 + gate()));
    // At the other place the song's note is cut.
    hand.push((5000, 0xb5, 120, 0));
    beside(&mut render, &mut by_hand, 0..12_000, &hand, |render, at| {
        if at == 2000 {
            assert!(render.blow(6, 53, 90, NOW));
        }
        if at == 4900 {
            assert!(render.blow(1, 60, 100, NOW));
        }
        if at == 5000 {
            render.locate(frame(48)).unwrap();
            assert_eq!(render.elapsed(), frame(48));
        }
        if at == 9000 {
            assert!(render.blow(6, 53, 0, NOW));
        }
    });
}

#[test]
fn a_note_that_ends_behind_the_round_goes_on_when_the_song_is_taken_over() {
    // The Reese begins at step 13 and is longer than the rest of the bar.
    let reese = (0, 12, 5, Step { gate: 60, ..hit(5, 100) });
    let mut render = live(&song(BPM, &[reese]));
    let mut hand = vec![(frame(72), 0x95, 41, 100)];
    // A Kick comes into the song while it sounds. The end of the round lets it go.
    hand.extend(note(0, 60, 100, frame(84), frame(89)));
    hand.push((round(), 0x85, 41, 0));
    beside(&mut render, &mut player(), 0..round() + 2000, &hand, |render, at| {
        if at == frame(80) {
            render.take_over(live(&song(BPM, &[reese, (0, 14, 0, hit(0, 100))]))).unwrap();
        }
    });
}

#[test]
fn a_song_that_begins_again_lets_its_notes_go() {
    // The Keys begin at step 5. The song begins again while they sound.
    let mut render = live(&song(BPM, &[(0, 4, 6, Step { gate: 60, ..hit(6, 100) })]));
    let again = frame(40);
    let mut hand = note(6, 53, 100, frame(24), again).to_vec();
    hand.extend(note(6, 53, 100, again + frame(24), again + frame(84)));
    beside(&mut render, &mut player(), 0..again + frame(90), &hand, |render, at| {
        if at == again {
            render.restart();
        }
    });
}
