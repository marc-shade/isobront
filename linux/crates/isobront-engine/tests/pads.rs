//! The drum pads of the Maschine Mikro, and the Tracker's bar that they play into.
mod common;
use common::{Bench, DEVICE};
use isobront_engine::{
    Button, Command, Drummed, Engine, Local, MikroMode, Motion, Note, Pads, Page, Refusal, SCALE, Song,
    SongCommand, Strike, Touch,
    pattern::{Cell, LANES, Pattern, ROOTS, Step, edit},
    velocity,
};
use isobront_proto::Strip;
use std::time::Duration;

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

// ---- PAD MODE ----

/// A 44.1 kHz song has this many blocks a millisecond.
const PLAYS: f64 = 2.756;
/// The whole of a new song, as the round that plays on this computer.
const ROUND: (u32, u32) = (0, 384);
/// How loud a strike of the pressure 1600 is.
const LOUD: u8 = 84;

fn touch(b: &mut Bench, touch: Touch) {
    b.engine.mikro_touched(touch, b.now);
    b.run(10);
}

fn tap(b: &mut Bench, button: Button) {
    touch(b, Touch::Press(button));
    touch(b, Touch::Release(button));
}

/// What the output of this computer said at a look: it is open, this tick of
/// the song is heard, and this round plays.
fn output(b: &mut Bench, heard: Option<u32>, span: Option<(u32, u32)>) {
    b.engine.mikro_sound(Local { open: true, heard, span, ..Local::default() });
}

/// A recorder, a Mikro in PAD MODE and an open output that rests.
fn drums() -> (Bench, Pads) {
    let mut b = Bench::online();
    b.engine.mikro_open(true, b.now);
    tap(&mut b, Button::PadMode);
    output(&mut b, None, None);
    b.sent.clear();
    (b, Pads::new(0))
}

/// The same with capture on, while the song goes round.
fn capturing() -> (Bench, Pads) {
    let (mut b, pads) = drums();
    tap(&mut b, Button::Rec);
    output(&mut b, Some(0), Some(ROUND));
    (b, pads)
}

/// The engine is told what the device's thread made of the pads.
fn tell(b: &mut Bench, said: Vec<Drummed>, sounded: bool, heard: Option<u32>) {
    for drummed in said {
        b.engine.mikro_drummed(drummed, sounded, heard, b.now);
    }
}

/// A pad is struck while this tick of the song is heard, and it sounds.
fn hit(b: &mut Bench, pads: &mut Pads, pad: u8, heard: Option<u32>) {
    b.engine.mikro_touched(Touch::Hit { pad, pressure: 1600 }, b.now);
    tell(b, pads.struck(pad, 1600), true, heard);
    b.run(10);
}

fn lift(b: &mut Bench, pads: &mut Pads, pad: u8, heard: Option<u32>) {
    b.engine.mikro_touched(Touch::Lift(pad), b.now);
    tell(b, pads.lifted(pad).into_iter().collect(), true, heard);
    b.run(10);
}

fn song(b: &Bench) -> &Song {
    &b.engine.state().session.song
}

fn cell(b: &Bench, bar: u16, row: usize, lane: usize) -> Cell {
    Pattern::read(song(b), bar).steps[row][lane]
}

/// The brush of a lane, as loud as the strikes here.
fn brushed(lane: usize) -> Step {
    Step { velocity: LOUD, ..Step::brush(lane) }
}

/// Every note of a lane: where it starts, how long it is, and its key.
fn notes(b: &Bench, lane: u8) -> Vec<(u32, u32, u8)> {
    song(b).notes(lane, 0, u32::MAX).iter().map(|n| (n.start, n.length, n.key)).collect()
}

/// Puts a step into the song as the Tracker's window does.
fn put(b: &mut Bench, bar: u16, row: usize, lane: usize, step: Step) {
    let change = edit(song(b), bar, row, lane, Some(step)).unwrap();
    b.engine.command(Command::Song(change), b.now).unwrap();
}

fn undo(b: &mut Bench) -> Result<(), Refusal> {
    b.engine.command(Command::Song(SongCommand::Undo), b.now).map(|_| ())
}

fn message(b: &Bench) -> &str {
    b.engine.state().mikro.message.as_deref().unwrap_or_default()
}

fn lamp(b: &Bench, button: Button) -> u8 {
    b.engine.mikro_lamps().buttons[Button::ALL.iter().position(|b| *b == button).unwrap()]
}

/// The lamps of the pads: the warm ones, and the blue ones of pads 9 to 16.
fn pad_lamps(b: &Bench) -> ([u8; 16], [u8; 8]) {
    let lamps = b.engine.mikro_lamps();
    (lamps.warm, lamps.blue)
}

/// The lines of the display, without the blanks at their ends.
fn lines(b: &Bench) -> Vec<String> {
    b.engine.state().page().text().lines().map(|line| line.trim_end().to_owned()).collect()
}

/// What the transport was told since the last time.
fn told(b: &mut Bench) -> Vec<&'static str> {
    let name = |m: &[u8]| match m {
        [0xF0, 0x7F, DEVICE, 6, code, ..] => Some(match code {
            1 => "stop",
            3 => "play",
            5 => "rewind",
            7 => "punch out",
            0x44 => "locate",
            _ => "something else",
        }),
        _ => None,
    };
    b.sent.drain(..).filter_map(|(_, m)| name(&m)).collect()
}

fn plays(b: &mut Bench) {
    b.speed = PLAYS;
    b.run(1500);
    assert_eq!(b.engine.state().motion, Motion::Playing);
    b.sent.clear();
}

/// Records on track 3.
fn records(b: &mut Bench) {
    b.arm(0b100);
    b.engine.command(Command::Record { tracks: 0b100 }, b.now).unwrap();
    plays(b);
    assert!(b.engine.state().record.is_on());
}

#[test]
fn pad_mode_is_entered_and_left() {
    let mut b = Bench::online();
    b.engine.mikro_open(true, b.now);
    assert!(!b.engine.state().pads());
    tap(&mut b, Button::PadMode);
    let mikro = &b.engine.state().mikro;
    assert_eq!(
        (mikro.mode, mikro.sound, mikro.grid, mikro.capture, mikro.held),
        (MikroMode::Pads, 0, true, false, 0)
    );
    assert!(b.engine.state().pads());
    assert_eq!(MikroMode::Pads.text(), "play drums");
    assert_eq!(serde_json::to_string(&MikroMode::Pads).unwrap(), "\"pads\"", "as the settings keep it");
    // A pad chooses no track now. That it is down is known, for its lamp.
    touch(&mut b, Touch::Hit { pad: 12, pressure: 900 });
    assert_eq!((b.engine.state().selected, b.engine.state().mikro.held), (Strip::Track(0), 1 << 12));
    touch(&mut b, Touch::Lift(12));
    assert_eq!(b.engine.state().mikro.held, 0);
    // After lost reports nothing is known to be down.
    touch(&mut b, Touch::Hit { pad: 3, pressure: 900 });
    b.engine.mikro_let_go(b.now);
    assert_eq!(b.engine.state().mikro.held, 0);
    // It has sixteen pads. A report that names another one is nothing.
    touch(&mut b, Touch::Hit { pad: 16, pressure: 900 });
    touch(&mut b, Touch::Lift(200));
    assert_eq!(b.engine.state().mikro.held, 0);
    // PAD MODE once more changes nothing.
    tap(&mut b, Button::Rec);
    tap(&mut b, Button::Grid);
    tap(&mut b, Button::PadMode);
    let mikro = &b.engine.state().mikro;
    assert_eq!((mikro.mode, mikro.grid, mikro.capture), (MikroMode::Pads, false, true));
    // Another mode leaves it. That ends capture, and no pad counts as down.
    touch(&mut b, Touch::Hit { pad: 9, pressure: 900 });
    tap(&mut b, Button::Select);
    let state = b.engine.state();
    assert_eq!((state.mikro.mode, state.mikro.capture, state.mikro.held), (MikroMode::Select, false, 0));
    assert!(!state.pads());
    touch(&mut b, Touch::Hit { pad: 4, pressure: 900 });
    assert_eq!(b.engine.state().selected, Strip::Track(4), "the pads choose a track again");
    // GRID stays as it was set, and capture is off when it is entered again.
    tap(&mut b, Button::PadMode);
    let mikro = &b.engine.state().mikro;
    assert_eq!((mikro.mode, mikro.grid, mikro.capture), (MikroMode::Pads, false, false));
    for (button, mode) in [(Button::Mute, MikroMode::Mute), (Button::Solo, MikroMode::Solo)] {
        tap(&mut b, button);
        assert_eq!(b.engine.state().mikro.mode, mode);
        tap(&mut b, Button::PadMode);
        assert!(b.engine.state().pads());
    }
    // In another mode GRID is not switched.
    tap(&mut b, Button::Select);
    tap(&mut b, Button::Grid);
    assert!(!b.engine.state().mikro.grid);
    // REC was held to arm a track when PAD MODE was pressed. Letting it go
    // asks nothing, and nothing is captured.
    touch(&mut b, Touch::Press(Button::Rec));
    assert!(b.engine.state().mikro.arming);
    tap(&mut b, Button::PadMode);
    assert!(!b.engine.state().mikro.arming);
    touch(&mut b, Touch::Release(Button::Rec));
    b.run(500);
    let state = b.engine.state();
    assert!(state.question.is_none() && !state.mikro.capture);
    // Another mode takes nothing from REC that is held: a pad still arms its track.
    tap(&mut b, Button::Select);
    touch(&mut b, Touch::Press(Button::Rec));
    tap(&mut b, Button::Mute);
    touch(&mut b, Touch::Hit { pad: 8, pressure: 900 });
    b.run(300);
    assert_eq!((b.engine.state().armed(), b.engine.state().mikro.mode), (1 << 8, MikroMode::Mute));

    // The mode is kept from the last time, and it holds once a Mikro is there.
    let mut b = Bench::online();
    b.engine.mikro_chosen(true, MikroMode::Pads);
    assert!(!b.engine.state().pads(), "no Mikro is plugged in");
    b.engine.mikro_open(true, b.now);
    assert!(b.engine.state().pads());
    // One that goes away takes capture, and what the output said, with it.
    tap(&mut b, Button::Rec);
    output(&mut b, Some(50), Some(ROUND));
    touch(&mut b, Touch::Hit { pad: 9, pressure: 900 });
    b.engine.mikro_open(false, b.now);
    let state = b.engine.state();
    assert!(!state.pads());
    assert_eq!((state.mikro.capture, state.mikro.held, &state.mikro.local), (false, 0, &Local::default()));
    // What an output says while no Mikro is there is not kept.
    output(&mut b, Some(50), Some(ROUND));
    assert_eq!(b.engine.state().mikro.local, Local::default());
    // Nor is a strike that was on its way.
    tell(&mut b, Pads::new(0).struck(5, 1600), true, Some(50));
    assert_eq!(b.engine.state().mikro.sound, 0);
}

#[test]
fn a_strike_goes_in_where_it_was_heard() {
    let (mut b, mut pads) = capturing();
    assert_eq!(velocity(1600), LOUD);
    tap(&mut b, Button::Grid);
    assert!(!b.engine.state().mikro.grid);
    // The snare while tick 271 is heard: bar 3, its 14th sixteenth, one tick late.
    hit(&mut b, &mut pads, 1, Some(271));
    assert_eq!(cell(&b, 2, 13, 1), Cell::Hit(Step { delay: 1, ..brushed(1) }));
    let snare = Note { start: 271, length: 5, channel: 1, key: 60, velocity: LOUD };
    assert_eq!(song(&b).notes(1, 0, 384), [snare]);
    // A blue pad plays the sound that was struck last, at its step of the scale.
    hit(&mut b, &mut pads, 10, Some(48));
    assert_eq!(cell(&b, 0, 8, 1), Cell::Hit(Step { key: 63, ..brushed(1) }));
    // A strike into a cell that has a step replaces it: the last one counts.
    hit(&mut b, &mut pads, 1, Some(275));
    assert_eq!(cell(&b, 2, 13, 1), Cell::Hit(Step { delay: 5, ..brushed(1) }));
    assert_eq!(notes(&b, 1), [(48, 5, 63), (275, 5, 60)]);
    assert_eq!(message(&b), "");
    let session = &b.engine.state().session;
    assert!(session.unsaved && session.can_undo);
}

#[test]
fn with_grid_it_goes_to_the_nearest_sixteenth() {
    let (mut b, mut pads) = capturing();
    assert!(b.engine.state().mikro.grid, "it is on at first");
    // A little early or late it is this sixteenth, without a delay.
    hit(&mut b, &mut pads, 0, Some(95));
    assert_eq!(cell(&b, 1, 0, 0), Cell::Hit(brushed(0)));
    hit(&mut b, &mut pads, 1, Some(98));
    assert_eq!(cell(&b, 1, 0, 1), Cell::Hit(brushed(1)));
    // Two ticks late it is still that one. Three ticks, half a sixteenth, are the next.
    hit(&mut b, &mut pads, 2, Some(104));
    hit(&mut b, &mut pads, 3, Some(105));
    assert_eq!((cell(&b, 1, 1, 2), cell(&b, 1, 2, 3)), (Cell::Hit(brushed(2)), Cell::Hit(brushed(3))));
    assert_eq!((cell(&b, 1, 2, 2), cell(&b, 1, 1, 3)), (Cell::Empty, Cell::Empty));
    // Just before the round ends it is the first sixteenth of the round.
    hit(&mut b, &mut pads, 0, Some(382));
    assert_eq!(notes(&b, 0), [(0, 5, 60), (96, 5, 60)]);
    // The round can be one bar of the song.
    output(&mut b, Some(192), Some((192, 288)));
    hit(&mut b, &mut pads, 1, Some(286));
    assert_eq!(notes(&b, 1), [(96, 5, 60), (192, 5, 60)]);
    // One that begins between two sixteenths begins in the first of them.
    output(&mut b, Some(292), Some((292, 384)));
    hit(&mut b, &mut pads, 3, Some(382));
    assert_eq!(notes(&b, 3), [(108, 5, 60), (288, 5, 60)]);
    assert_eq!(message(&b), "");
}

/// "Play mix" plays the song once. So nothing begins behind its end.
#[test]
fn just_before_the_end_of_a_song_that_is_heard_once_a_strike_stays_in_it() {
    let (mut b, mut pads) = capturing();
    let once = Local { open: true, heard: Some(0), span: Some(ROUND), once: true, other: false, why: None };
    b.engine.mikro_sound(once.clone());
    // The last three ticks are the last sixteenth, as the ones before them.
    for (pad, tick) in [(0, 380), (1, 381), (2, 383)] {
        hit(&mut b, &mut pads, pad, Some(tick));
        assert_eq!(notes(&b, pad), [(378, 5, 60)], "{tick}");
    }
    // Everywhere else it goes to the nearest one, also behind it.
    hit(&mut b, &mut pads, 3, Some(105));
    assert_eq!(notes(&b, 3), [(108, 5, 60)]);
    // The mix can end with a bar of the song.
    b.engine.mikro_sound(Local { span: Some((96, 192)), ..once });
    hit(&mut b, &mut pads, 5, Some(191));
    assert_eq!(notes(&b, 5).iter().map(|note| note.0).collect::<Vec<_>>(), [186]);
    // Without GRID it is where it was heard, to the tick.
    tap(&mut b, Button::Grid);
    hit(&mut b, &mut pads, 4, Some(191));
    assert_eq!(notes(&b, 4).iter().map(|note| note.0).collect::<Vec<_>>(), [191]);
    assert_eq!(message(&b), "");
}

#[test]
fn nothing_goes_in_without_rec_without_a_tick_or_unsounded() {
    let (mut b, mut pads) = drums();
    output(&mut b, Some(0), Some(ROUND));
    let revision = b.engine.state().session.revision;
    // Capture is off.
    hit(&mut b, &mut pads, 0, Some(48));
    hit(&mut b, &mut pads, 4, Some(48));
    lift(&mut b, &mut pads, 4, Some(60));
    tap(&mut b, Button::Rec);
    // The song rests, or its first frame was not heard yet: there is no place.
    hit(&mut b, &mut pads, 0, None);
    // No output took the strike, so nobody heard it.
    b.engine.mikro_touched(Touch::Hit { pad: 5, pressure: 1600 }, b.now);
    tell(&mut b, pads.struck(5, 1600), false, Some(48));
    b.engine.mikro_touched(Touch::Lift(5), b.now);
    tell(&mut b, pads.lifted(5).into_iter().collect(), false, Some(60));
    let state = b.engine.state();
    assert_eq!((state.session.revision, state.session.can_undo), (revision, false));
    assert!(state.session.song.events().is_empty());
    assert_eq!(message(&b), "", "none of that is worth a sentence");
    assert_eq!(state.mikro.sound, 5, "the sound follows the strike all the same");
}

#[test]
fn two_strikes_go_in_though_the_song_changed_between_them() {
    let (mut b, mut pads) = capturing();
    let revision = b.engine.state().session.revision;
    // Two pads in the same moment. The output still plays the song from before both.
    hit(&mut b, &mut pads, 0, Some(48));
    hit(&mut b, &mut pads, 1, Some(48));
    // A roll that is faster than a window is drawn, and somebody edits the grid meanwhile.
    for tick in [54, 60] {
        hit(&mut b, &mut pads, 1, Some(tick));
    }
    put(&mut b, 3, 0, 2, Step::brush(2));
    for tick in [66, 72] {
        hit(&mut b, &mut pads, 1, Some(tick));
    }
    assert_eq!(notes(&b, 0), [(48, 5, 60)]);
    assert_eq!(notes(&b, 1), [(48, 5, 60), (54, 5, 60), (60, 5, 60), (66, 5, 60), (72, 5, 60)]);
    assert_eq!(notes(&b, 2), [(288, 5, 60)]);
    assert_eq!(b.engine.state().session.revision, revision + 7, "each of them made another song");
    assert_eq!(message(&b), "");
}

#[test]
fn a_take_is_one_step_back() {
    let (mut b, mut pads) = drums();
    output(&mut b, Some(0), Some(ROUND));
    let count = |b: &Bench| (notes(b, 0).len(), notes(b, 2).len());
    // REC on and off again without a strike leaves nothing to take back.
    tap(&mut b, Button::Rec);
    tap(&mut b, Button::Rec);
    assert!(!b.engine.state().session.can_undo);
    tap(&mut b, Button::Rec);
    for tick in [0, 24, 48] {
        hit(&mut b, &mut pads, 0, Some(tick));
    }
    tap(&mut b, Button::Rec);
    tap(&mut b, Button::Rec);
    for tick in [12, 36] {
        hit(&mut b, &mut pads, 2, Some(tick));
    }
    tap(&mut b, Button::Rec);
    assert_eq!(count(&b), (3, 2));
    // The second take goes as a whole, then the first.
    undo(&mut b).unwrap();
    assert_eq!(count(&b), (3, 0));
    undo(&mut b).unwrap();
    assert!(song(&b).events().is_empty());
    assert_eq!(undo(&mut b), Err(Refusal::NothingToUndo));
    for _ in 0..2 {
        b.engine.command(Command::Song(SongCommand::Redo), b.now).unwrap();
    }
    assert_eq!(count(&b), (3, 2));
    // Leaving PAD MODE ends a take as REC does.
    tap(&mut b, Button::Rec);
    hit(&mut b, &mut pads, 0, Some(72));
    tap(&mut b, Button::Select);
    tap(&mut b, Button::PadMode);
    tap(&mut b, Button::Rec);
    hit(&mut b, &mut pads, 0, Some(84));
    undo(&mut b).unwrap();
    assert_eq!(notes(&b, 0), [(0, 5, 60), (24, 5, 60), (48, 5, 60), (72, 5, 60)]);
}

#[test]
fn an_erase_inside_a_take_belongs_to_it() {
    let (mut b, mut pads) = drums();
    put(&mut b, 0, 0, 0, Step::brush(0));
    output(&mut b, Some(0), Some(ROUND));
    let count = |b: &Bench| [0, 1, 2].map(|lane| notes(b, lane).len());
    tap(&mut b, Button::Rec);
    hit(&mut b, &mut pads, 1, Some(24));
    pads.pressed(Button::Erase, true);
    hit(&mut b, &mut pads, 0, Some(30));
    pads.pressed(Button::Erase, false);
    hit(&mut b, &mut pads, 2, Some(36));
    tap(&mut b, Button::Rec);
    assert_eq!(count(&b), [0, 1, 1]);
    undo(&mut b).unwrap();
    assert_eq!(count(&b), [1, 0, 0], "the kick is back with the same step");
    undo(&mut b).unwrap();
    assert!(song(&b).events().is_empty());
    // A take that left the song as it was is nothing to take back.
    tap(&mut b, Button::Rec);
    hit(&mut b, &mut pads, 1, Some(24));
    pads.pressed(Button::Erase, true);
    hit(&mut b, &mut pads, 1, Some(30));
    assert!(b.engine.state().session.can_undo, "the take is still open");
    tap(&mut b, Button::Rec);
    let session = &b.engine.state().session;
    assert!(session.song.events().is_empty() && !session.can_undo);
    assert!(!session.unsaved, "it is the new song again");
}

#[test]
fn rec_and_the_modes_end_no_step_of_somebody_else() {
    let (mut b, _) = drums();
    let tempo = |b: &mut Bench, bpm| {
        b.engine.command(Command::Song(SongCommand::Tempo { bpm }), b.now).unwrap();
    };
    // Two nudges of the tempo are one step back, also with REC and another
    // mode between them.
    tempo(&mut b, 121);
    tap(&mut b, Button::Rec);
    tap(&mut b, Button::Rec);
    tap(&mut b, Button::Select);
    tempo(&mut b, 122);
    undo(&mut b).unwrap();
    assert_eq!(song(&b).bpm(), 120);
}

#[test]
fn what_was_due_before_a_change_still_sounds() {
    let mut b = Bench::new();
    b.engine.mikro_open(true, b.now);
    tap(&mut b, Button::PadMode);
    output(&mut b, Some(0), Some(ROUND));
    let mut pads = Pads::new(0);
    put(&mut b, 0, 2, 0, Step::brush(0));
    // The song also plays to the instruments. Half a second passes in which
    // nobody looked, so its tick 24 sounds by now, and the kick of tick 12
    // was due. Then ERASE and pad 1 take the kick out.
    b.engine.command(Command::Song(SongCommand::Play), b.now).unwrap();
    b.now += Duration::from_millis(500);
    pads.pressed(Button::Erase, true);
    tell(&mut b, pads.struck(0, 1600), true, Some(24));
    b.run(1);
    assert_eq!(notes(&b, 0), []);
    let kicks = b.played.iter().filter(|(_, p)| p.message[..2] == [0x90, 60]).count();
    assert_eq!(kicks, 1, "a change belongs to the tick that sounds now");
}

#[test]
fn a_held_note_is_as_long_as_it_was_held() {
    let (mut b, mut pads) = capturing();
    // The Sub, struck on the second beat and held for a beat and a half.
    hit(&mut b, &mut pads, 4, Some(24));
    assert_eq!(cell(&b, 0, 4, 4), Cell::Hit(brushed(4)), "at once, with the gate of the brush");
    lift(&mut b, &mut pads, 4, Some(60));
    assert_eq!(cell(&b, 0, 4, 4), Cell::Hit(Step { gate: 36, ..brushed(4) }));
    // That is done once. A strike that nobody heard is no note, and letting
    // it go makes nothing longer.
    b.engine.mikro_touched(Touch::Hit { pad: 4, pressure: 1600 }, b.now);
    tell(&mut b, pads.struck(4, 1600), false, Some(70));
    lift(&mut b, &mut pads, 4, Some(90));
    assert_eq!(notes(&b, 4), [(24, 36, 29)]);
    // The same for one that was held as long as the brush is.
    hit(&mut b, &mut pads, 7, Some(120));
    lift(&mut b, &mut pads, 7, Some(125));
    b.engine.mikro_touched(Touch::Hit { pad: 7, pressure: 1600 }, b.now);
    tell(&mut b, pads.struck(7, 1600), false, Some(130));
    lift(&mut b, &mut pads, 7, Some(150));
    assert_eq!(notes(&b, 7), [(120, 5, 65)]);
    // A blue pad plays a drum, and later the Sub without being heard.
    // Letting it go is not the end of the drum.
    hit(&mut b, &mut pads, 3, Some(144));
    hit(&mut b, &mut pads, 9, Some(150));
    lift(&mut b, &mut pads, 9, Some(152));
    hit(&mut b, &mut pads, 4, Some(168));
    lift(&mut b, &mut pads, 4, Some(170));
    b.engine.mikro_touched(Touch::Hit { pad: 9, pressure: 1600 }, b.now);
    tell(&mut b, pads.struck(9, 1600), false, Some(172));
    lift(&mut b, &mut pads, 9, Some(190));
    assert_eq!(notes(&b, 3), [(144, 5, 60), (150, 5, 61)], "the second slice of the break");
    let state = b.engine.state();
    assert_eq!((notes(&b, 4), state.mikro.sound), (vec![(24, 36, 29), (168, 2, 29)], 4));
    // A drum rings out by itself, however long the finger stays.
    hit(&mut b, &mut pads, 0, Some(96));
    lift(&mut b, &mut pads, 0, Some(140));
    assert_eq!(notes(&b, 0), [(96, 5, 60)]);
    // A step cannot say more than 95 ticks.
    hit(&mut b, &mut pads, 5, Some(96));
    lift(&mut b, &mut pads, 5, Some(300));
    assert_eq!(notes(&b, 5), [(96, 95, 41)]);
    // One that was let go within the same tick is one tick long.
    hit(&mut b, &mut pads, 6, Some(200));
    lift(&mut b, &mut pads, 6, Some(200));
    assert_eq!(notes(&b, 6), [(198, 1, 53)]);
    // The song stopped while the pad was down: how long it was is not known.
    hit(&mut b, &mut pads, 4, Some(300));
    lift(&mut b, &mut pads, 4, None);
    assert_eq!(notes(&b, 4), [(24, 36, 29), (168, 2, 29), (300, 5, 29)]);
    // In the next round it is struck there once more, as it is. Now it is known.
    hit(&mut b, &mut pads, 4, Some(300));
    lift(&mut b, &mut pads, 4, Some(318));
    // Capture was switched off while it was down.
    hit(&mut b, &mut pads, 4, Some(330));
    tap(&mut b, Button::Rec);
    lift(&mut b, &mut pads, 4, Some(360));
    assert_eq!(notes(&b, 4), [(24, 36, 29), (168, 2, 29), (300, 18, 29), (330, 5, 29)]);
    // Somebody put another step there while it was down. That one stays.
    tap(&mut b, Button::Rec);
    hit(&mut b, &mut pads, 7, Some(240));
    put(&mut b, 2, 8, 7, Step { velocity: 50, ..Step::brush(7) });
    lift(&mut b, &mut pads, 7, Some(280));
    assert_eq!(cell(&b, 2, 8, 7), Cell::Hit(Step { velocity: 50, ..Step::brush(7) }));
    assert_eq!(message(&b), "");
}

#[test]
fn a_note_held_around_the_end_of_the_round_ends_with_it() {
    let (mut b, mut pads) = capturing();
    // Struck 12 ticks before the song ends, and let go 12 ticks into the
    // next round. The last note of a song ends a tick before it.
    hit(&mut b, &mut pads, 7, Some(372));
    lift(&mut b, &mut pads, 7, Some(12));
    assert_eq!(notes(&b, 7), [(372, 11, 65)]);
    // Held for more than a whole round, which takes 8 seconds: the tick at
    // which it was let go says little.
    hit(&mut b, &mut pads, 10, Some(48));
    b.run(9000);
    lift(&mut b, &mut pads, 10, Some(50));
    assert_eq!(notes(&b, 7), [(48, 95, 68), (372, 11, 65)]);
    // At half the tempo a round takes 16 seconds, and 9 are less than that.
    b.engine.command(Command::Song(SongCommand::Tempo { bpm: 60 }), b.now).unwrap();
    hit(&mut b, &mut pads, 6, Some(240));
    b.run(9000);
    lift(&mut b, &mut pads, 6, Some(270));
    assert_eq!(notes(&b, 6), [(240, 30, 53)]);
    // Without GRID, two ticks into the last sixteenth: the note ends a tick
    // before the song does, however long the pad stays down.
    tap(&mut b, Button::Grid);
    hit(&mut b, &mut pads, 5, Some(380));
    lift(&mut b, &mut pads, 5, Some(10));
    assert_eq!((notes(&b, 5), message(&b)), (vec![(380, 3, 41)], ""));
    tap(&mut b, Button::Grid);
    // The round is bar 2 alone. The note ends where the round does.
    output(&mut b, Some(96), Some((96, 192)));
    hit(&mut b, &mut pads, 4, Some(180));
    lift(&mut b, &mut pads, 4, Some(100));
    assert_eq!(notes(&b, 4), [(180, 12, 29)]);
    assert_eq!(message(&b), "");
}

#[test]
fn a_strike_into_a_note_that_still_sounds_ends_it_there() {
    let (mut b, mut pads) = capturing();
    // The Sub, held for two beats.
    hit(&mut b, &mut pads, 4, Some(0));
    lift(&mut b, &mut pads, 4, Some(48));
    assert_eq!(notes(&b, 4), [(0, 48, 29)]);
    // In the next round the same key is struck on the second beat. The long
    // note ends a tick before that, as it does for the ear.
    hit(&mut b, &mut pads, 4, Some(24));
    assert_eq!(notes(&b, 4), [(0, 23, 29), (24, 5, 29)]);
    lift(&mut b, &mut pads, 4, Some(36));
    assert_eq!(notes(&b, 4), [(0, 23, 29), (24, 12, 29)]);
    // A held note is never longer than up to the next strike of its key.
    hit(&mut b, &mut pads, 4, Some(12));
    lift(&mut b, &mut pads, 4, Some(40));
    assert_eq!(notes(&b, 4), [(0, 11, 29), (12, 11, 29), (24, 12, 29)]);
    // With two of them behind it, the nearer one counts.
    hit(&mut b, &mut pads, 4, Some(0));
    assert_eq!(notes(&b, 4)[0], (0, 5, 29));
    lift(&mut b, &mut pads, 4, Some(40));
    assert_eq!((notes(&b, 4)[0], message(&b)), ((0, 11, 29), ""));
    // Another key of the sound sounds along and ends nothing.
    hit(&mut b, &mut pads, 9, Some(6));
    assert_eq!(notes(&b, 4), [(0, 11, 29), (6, 5, 31), (12, 11, 29), (24, 12, 29)]);
    lift(&mut b, &mut pads, 9, Some(11));
    // Nor does it end one that is held over it.
    hit(&mut b, &mut pads, 9, Some(72));
    lift(&mut b, &mut pads, 9, Some(77));
    hit(&mut b, &mut pads, 10, Some(60));
    lift(&mut b, &mut pads, 10, Some(90));
    assert_eq!(notes(&b, 4)[4..], [(60, 30, 32), (72, 5, 31)]);
    assert_eq!(message(&b), "");
    // All of it was one take.
    tap(&mut b, Button::Rec);
    undo(&mut b).unwrap();
    assert!(song(&b).events().is_empty());

    // A note of the key that began in the tick before cannot end earlier
    // than it began. The strike is refused with the Tracker's own sentence.
    tap(&mut b, Button::Rec);
    tap(&mut b, Button::Grid);
    hit(&mut b, &mut pads, 4, Some(5));
    lift(&mut b, &mut pads, 4, Some(20));
    tap(&mut b, Button::Grid);
    hit(&mut b, &mut pads, 4, Some(6));
    assert_eq!((message(&b), notes(&b, 4)), ("This key would overlap another note.", vec![(5, 15, 29)]));
    // Nor is one ended that no step of the Tracker says.
    let long = Note { start: 96, length: 200, channel: 4, key: 29, velocity: 100 };
    let add = SongCommand::Notes { remove: vec![], add: vec![long] };
    b.engine.command(Command::Song(add), b.now).unwrap();
    hit(&mut b, &mut pads, 4, Some(192));
    assert_eq!(message(&b), "This key would overlap another note.");
    assert_eq!(notes(&b, 4), [(5, 15, 29), (96, 200, 29)]);
}

#[test]
fn the_last_tick_before_another_note_takes_a_strike_too() {
    let (mut b, mut pads) = capturing();
    tap(&mut b, Button::Grid);
    // Two ticks before the end of the song there is room for a short note.
    hit(&mut b, &mut pads, 1, Some(380));
    assert_eq!(notes(&b, 1), [(380, 3, 60)]);
    // In its last tick there is none. The note goes a tick earlier.
    hit(&mut b, &mut pads, 0, Some(383));
    assert_eq!(notes(&b, 0), [(382, 1, 60)]);
    assert_eq!(cell(&b, 3, 15, 0), Cell::Hit(Step { gate: 1, delay: 4, ..brushed(0) }));
    // The same before a note of the same key in the next sixteenth.
    hit(&mut b, &mut pads, 2, Some(102));
    hit(&mut b, &mut pads, 2, Some(99));
    assert_eq!(notes(&b, 2), [(99, 2, 60), (102, 5, 60)]);
    hit(&mut b, &mut pads, 2, Some(101));
    assert_eq!(notes(&b, 2), [(100, 1, 60), (102, 5, 60)]);
    assert_eq!(message(&b), "");
}

#[test]
fn erase_takes_the_sound_out_of_the_bar_that_plays() {
    let (mut b, mut pads) = drums();
    for bar in 0..2 {
        for row in [0, 8] {
            put(&mut b, bar, row, 0, Step::brush(0));
        }
        for (row, key) in [(2, 60), (6, 62), (10, 60), (14, 62)] {
            put(&mut b, bar, row, 2, Step { key, ..Step::brush(2) });
        }
    }
    let hats = notes(&b, 2);
    output(&mut b, Some(96), Some(ROUND));
    let starts = |b: &Bench, lane: u8| notes(b, lane).iter().map(|n| n.0).collect::<Vec<_>>();
    // ERASE and pad 1: every kick of the bar that is heard, and nothing else.
    pads.pressed(Button::Erase, true);
    hit(&mut b, &mut pads, 0, Some(130));
    assert_eq!(starts(&b, 0), [0, 48]);
    assert_eq!(notes(&b, 2), hats);
    // That was one step.
    undo(&mut b).unwrap();
    assert_eq!(starts(&b, 0), [0, 48, 96, 144]);
    b.engine.command(Command::Song(SongCommand::Redo), b.now).unwrap();
    assert_eq!(starts(&b, 0), [0, 48]);
    // ERASE and a blue pad: that key of the sound only.
    pads.pressed(Button::Erase, false);
    hit(&mut b, &mut pads, 2, Some(130));
    assert_eq!(notes(&b, 2), hats, "capture is off");
    pads.pressed(Button::Erase, true);
    hit(&mut b, &mut pads, 9, Some(20));
    assert_eq!(
        notes(&b, 2),
        [(12, 5, 60), (60, 5, 60), (108, 5, 60), (132, 5, 62), (156, 5, 60), (180, 5, 62)]
    );
    assert_eq!(b.engine.state().mikro.sound, 2, "ERASE and a pad choose no sound");
    assert_eq!(message(&b), "");
    // Nothing of that sound is in the bar: nothing changes, and nothing is said.
    let revision = b.engine.state().session.revision;
    hit(&mut b, &mut pads, 7, Some(20));
    hit(&mut b, &mut pads, 9, Some(20));
    assert_eq!((b.engine.state().session.revision, message(&b)), (revision, ""));
    // Without capture each of them is a step back by itself.
    hit(&mut b, &mut pads, 2, Some(130));
    assert_eq!(notes(&b, 2), [(12, 5, 60), (60, 5, 60)]);
    undo(&mut b).unwrap();
    assert_eq!(
        notes(&b, 2),
        [(12, 5, 60), (60, 5, 60), (108, 5, 60), (132, 5, 62), (156, 5, 60), (180, 5, 62)]
    );
    // The song rests: no bar is heard.
    hit(&mut b, &mut pads, 0, None);
    assert_eq!(message(&b), "The song does not play.");
    assert_eq!(starts(&b, 0), [0, 48]);
}

#[test]
fn play_stops_a_recorder_that_moves_and_else_wishes_the_song() {
    let (mut b, _) = drums();
    assert_eq!(b.engine.take_song_wish(), None);
    tap(&mut b, Button::Play);
    assert_eq!(b.engine.take_song_wish(), Some(true), "nothing plays here");
    assert_eq!(b.engine.take_song_wish(), None, "it is asked for once");
    // The song goes round by now, so the next press stops it.
    output(&mut b, Some(30), Some(ROUND));
    tap(&mut b, Button::Play);
    assert_eq!(b.engine.take_song_wish(), Some(false));
    // Two presses before anybody looked: the second takes the first back.
    output(&mut b, None, None);
    tap(&mut b, Button::Play);
    tap(&mut b, Button::Play);
    assert_eq!(b.engine.take_song_wish(), Some(false));
    assert_eq!(told(&mut b), [""; 0], "the recorder was told nothing of all that");
    assert_eq!(message(&b), "");
    // A recorder that plays is stopped, as in every mode, and nothing is wished.
    plays(&mut b);
    tap(&mut b, Button::Play);
    assert_eq!((told(&mut b), b.engine.take_song_wish()), (vec!["stop"], None));
    b.speed = 0.0;
    b.run(1500);
    // One that winds too. The lower arrows stay the recorder's.
    told(&mut b);
    touch(&mut b, Touch::Press(Button::Back));
    assert_eq!(told(&mut b), ["rewind"]);
    tap(&mut b, Button::Play);
    assert_eq!((told(&mut b), b.engine.take_song_wish()), (vec!["stop"], None));
    touch(&mut b, Touch::Release(Button::Back));
    b.run(1500);
    // And one that records.
    records(&mut b);
    tap(&mut b, Button::Play);
    assert_eq!((told(&mut b), b.engine.take_song_wish()), (vec!["stop"], None));

    // No output is open: PLAY says why and wishes nothing.
    let (mut b, _) = drums();
    b.engine.mikro_sound(Local { why: Some("The sound card is busy.".into()), ..Local::default() });
    tap(&mut b, Button::Play);
    assert_eq!((b.engine.take_song_wish(), message(&b)), (None, "The sound card is busy."));
    b.engine.mikro_sound(Local::default());
    tap(&mut b, Button::Play);
    assert_eq!((b.engine.take_song_wish(), message(&b)), (None, "No output is open for the pads."));
    assert_eq!(told(&mut b), [""; 0]);

    // Without a recorder the song here plays all the same.
    let mut b = Bench::new();
    b.engine.mikro_open(true, b.now);
    tap(&mut b, Button::PadMode);
    output(&mut b, None, None);
    tap(&mut b, Button::Play);
    assert_eq!((b.engine.take_song_wish(), message(&b)), (Some(true), ""));
    // Leaving PAD MODE takes a wish back that nobody has looked at.
    tap(&mut b, Button::Play);
    tap(&mut b, Button::Select);
    assert_eq!(b.engine.take_song_wish(), None);
}

/// The worker gives the wish to the output. One that went away since the
/// press takes nothing, and the display says so.
#[test]
fn a_wish_that_no_output_took_is_said() {
    let (mut b, _) = drums();
    tap(&mut b, Button::Play);
    assert_eq!((b.engine.take_song_wish(), message(&b)), (Some(true), ""));
    b.engine.mikro_song_not_taken();
    assert_eq!(message(&b), "No output is open for the pads.");
    // Without a Mikro there is nobody to say it to.
    let mut b = Bench::online();
    b.engine.mikro_song_not_taken();
    assert_eq!(b.engine.state().mikro.message, None);
}

/// A song that plays here, while the pads do something else.
fn song_goes_on(leave: Button) -> Bench {
    let (mut b, _) = drums();
    tap(&mut b, Button::Play);
    assert_eq!(b.engine.take_song_wish(), Some(true));
    output(&mut b, Some(0), Some(ROUND));
    tap(&mut b, leave);
    assert!(!b.engine.state().pads());
    b
}

#[test]
fn after_pad_mode_play_ends_the_song_here_and_the_next_one_runs_the_recorder() {
    for leave in [Button::Select, Button::Mute, Button::Solo] {
        let mut b = song_goes_on(leave);
        assert_eq!(b.engine.take_song_wish(), None, "{leave:?}: it goes on");
        // The pads do what the mode says, and nothing of that ends the song.
        let before = b.registers.clone();
        touch(&mut b, Touch::Hit { pad: 3, pressure: 900 });
        touch(&mut b, Touch::Lift(3));
        b.run(300);
        match leave {
            Button::Select => assert_eq!(b.engine.state().selected, Strip::Track(3)),
            _ => assert_ne!(b.registers, before, "{leave:?}: the recorder took it"),
        }
        output(&mut b, Some(40), Some(ROUND));
        assert_eq!((told(&mut b), b.engine.take_song_wish()), (vec![], None), "{leave:?}");
        // One PLAY for the song, and the next one for the recorder.
        tap(&mut b, Button::Play);
        assert_eq!((told(&mut b), b.engine.take_song_wish()), (vec![], Some(false)), "{leave:?}");
        output(&mut b, None, None);
        tap(&mut b, Button::Play);
        assert_eq!((told(&mut b), b.engine.take_song_wish()), (vec!["play"], None), "{leave:?}");
        assert_eq!(message(&b), "");
    }
}

/// The second press can come before anybody looked at the output, and an
/// output that was told to end plays on for a moment.
#[test]
fn two_quick_presses_end_the_song_and_run_the_recorder() {
    let mut b = song_goes_on(Button::Select);
    tap(&mut b, Button::Play);
    tap(&mut b, Button::Play);
    assert_eq!((told(&mut b), b.engine.take_song_wish()), (vec!["play"], Some(false)));

    let mut b = song_goes_on(Button::Select);
    tap(&mut b, Button::Play);
    assert_eq!(b.engine.take_song_wish(), Some(false));
    output(&mut b, Some(80), Some(ROUND));
    tap(&mut b, Button::Play);
    assert_eq!((told(&mut b), b.engine.take_song_wish()), (vec!["play"], None));

    // Once the end was seen, a song that plays is another one.
    let mut b = song_goes_on(Button::Select);
    tap(&mut b, Button::Play);
    assert_eq!(b.engine.take_song_wish(), Some(false));
    output(&mut b, None, None);
    output(&mut b, Some(0), Some(ROUND));
    tap(&mut b, Button::Play);
    assert_eq!((told(&mut b), b.engine.take_song_wish()), (vec![], Some(false)));
}

/// PLAY was still pressed in PAD MODE, and nobody has looked since. Leaving
/// takes back a song that was to begin, and not the end of one.
#[test]
fn an_end_that_was_wished_in_pad_mode_is_not_taken_back() {
    let (mut b, _) = drums();
    output(&mut b, Some(0), Some(ROUND));
    tap(&mut b, Button::Play);
    tap(&mut b, Button::Select);
    tap(&mut b, Button::Play);
    assert_eq!((told(&mut b), b.engine.take_song_wish()), (vec!["play"], Some(false)));

    // It was asked for a moment ago, and nothing plays yet.
    let (mut b, _) = drums();
    tap(&mut b, Button::Play);
    tap(&mut b, Button::Select);
    tap(&mut b, Button::Play);
    assert_eq!((told(&mut b), b.engine.take_song_wish()), (vec!["play"], None));
}

#[test]
fn a_recorder_that_runs_is_stopped_before_the_song_here() {
    let mut b = song_goes_on(Button::Select);
    plays(&mut b);
    tap(&mut b, Button::Play);
    assert_eq!((told(&mut b), b.engine.take_song_wish()), (vec!["stop"], None));
    b.speed = 0.0;
    b.run(1500);
    assert_eq!(b.engine.state().motion, Motion::Stopped);
    told(&mut b);
    // What plays here still does. So the next one is for that.
    tap(&mut b, Button::Play);
    assert_eq!((told(&mut b), b.engine.take_song_wish()), (vec![], Some(false)));
    output(&mut b, None, None);
    tap(&mut b, Button::Play);
    assert_eq!((told(&mut b), b.engine.take_song_wish()), (vec!["play"], None));

    // A recording that somebody else started ends too, also when that PLAY
    // is told late.
    for late in [false, true] {
        let mut b = song_goes_on(Button::Select);
        records(&mut b);
        let pressed = b.now;
        b.run(100);
        if late {
            b.engine.mikro_pressed_late(Button::Play, pressed, b.now);
            b.run(20);
        } else {
            tap(&mut b, Button::Play);
        }
        assert_eq!((told(&mut b), b.engine.take_song_wish()), (vec!["stop"], None), "{late}");
    }

    // REC was pressed on the recorder, and waits for PLAY there. PLAY here
    // would begin the recording, so it takes that back, as before.
    let mut b = song_goes_on(Button::Select);
    b.engine.receive(&[0xF0, 0x7F, 0x7F, 6, 6, 0xF7], b.now);
    b.run(1000);
    let state = b.engine.state();
    assert!(state.motion == Motion::Stopped && state.record.is_on());
    told(&mut b);
    tap(&mut b, Button::Play);
    assert_eq!((told(&mut b), b.engine.take_song_wish()), (vec!["stop"], None));

    // The keyboard's song of the engine runs with the recorder: it is stopped there.
    let mut b = song_goes_on(Button::Select);
    b.engine.command(Command::Song(SongCommand::Play), b.now).unwrap();
    b.run(50);
    b.sent.clear();
    tap(&mut b, Button::Play);
    assert_eq!((told(&mut b), b.engine.take_song_wish()), (vec!["stop"], None));
}

/// The press is a moment old when it is told. The song that it was for has
/// ended by itself since. It starts no recorder.
#[test]
fn a_press_for_a_song_that_has_just_ended_starts_nothing() {
    let mut b = song_goes_on(Button::Select);
    let pressed = b.now;
    b.run(30);
    output(&mut b, None, None);
    b.run(10);
    b.engine.mikro_touched_at(Touch::Press(Button::Play), pressed, b.now);
    b.run(10);
    assert_eq!((told(&mut b), b.engine.take_song_wish()), (vec![], None));
    touch(&mut b, Touch::Release(Button::Play));
    tap(&mut b, Button::Play);
    assert_eq!(told(&mut b), ["play"], "one that is pressed later does");

    // So it is after a preview or a strike of the window.
    let mut b = Bench::online();
    b.engine.mikro_open(true, b.now);
    b.engine.mikro_sound(Local { open: true, other: true, ..Local::default() });
    let pressed = b.now;
    b.run(30);
    b.engine.mikro_sound(Local::default());
    b.run(10);
    b.engine.mikro_touched_at(Touch::Press(Button::Play), pressed, b.now);
    b.run(10);
    assert_eq!((told(&mut b), b.engine.take_song_wish()), (vec![], None));

    // Nothing played here, so a press that is told late is for the recorder.
    let mut b = Bench::online();
    b.engine.mikro_open(true, b.now);
    output(&mut b, None, None);
    let pressed = b.now;
    b.run(30);
    output(&mut b, None, None);
    b.engine.mikro_touched_at(Touch::Press(Button::Play), pressed, b.now);
    b.run(10);
    assert_eq!(told(&mut b), ["play"]);

    // Two presses, and the end was seen before the second one is told. The
    // first one ended the song, so the second is for the recorder.
    let mut b = song_goes_on(Button::Select);
    tap(&mut b, Button::Play);
    let pressed = b.now;
    b.run(30);
    output(&mut b, None, None);
    b.engine.mikro_touched_at(Touch::Press(Button::Play), pressed, b.now);
    b.run(10);
    assert_eq!((told(&mut b), b.engine.take_song_wish()), (vec!["play"], Some(false)));
}

/// A preview is ended as the song is, also while it still opens or stalls,
/// and a single strike of the window.
#[test]
fn play_ends_what_else_plays_here_before_it_runs_the_recorder() {
    let mut b = Bench::online();
    b.engine.mikro_open(true, b.now);
    for open in [true, false] {
        b.engine.mikro_sound(Local { open, other: true, ..Local::default() });
        tap(&mut b, Button::Play);
        assert_eq!((told(&mut b), b.engine.take_song_wish()), (vec![], Some(false)), "{open}");
        b.engine.mikro_sound(Local::default());
    }
    tap(&mut b, Button::Play);
    assert_eq!((told(&mut b), b.engine.take_song_wish()), (vec!["play"], None));
}

/// It ended by itself since the press. PLAY has done its work, so nothing
/// is said, and the next one is for what plays then.
#[test]
fn an_end_that_no_output_took_is_not_said() {
    let mut b = song_goes_on(Button::Mute);
    tap(&mut b, Button::Play);
    assert_eq!(b.engine.take_song_wish(), Some(false));
    b.engine.mikro_song_not_taken();
    assert_eq!(message(&b), "");
    // Something plays there all the same, and PLAY can end it.
    output(&mut b, Some(0), Some(ROUND));
    tap(&mut b, Button::Play);
    assert_eq!((told(&mut b), b.engine.take_song_wish()), (vec![], Some(false)));
    // It is said in PAD MODE, where an output is wanted.
    let (mut b, _) = drums();
    b.engine.mikro_song_not_taken();
    assert_eq!(message(&b), "No output is open for the pads.");
}

#[test]
fn without_a_recorder_play_ends_the_song_too() {
    let mut b = Bench::new();
    b.engine.mikro_open(true, b.now);
    output(&mut b, Some(0), Some(ROUND));
    assert_eq!(lamp(&b, Button::Play), 31);
    let page = lines(&b);
    assert_eq!((page[0].as_str(), page.last().unwrap().as_str()), ("No connection", "[PLAY stops the song]"));
    tap(&mut b, Button::Play);
    assert_eq!((b.engine.take_song_wish(), message(&b)), (Some(false), ""));
    output(&mut b, None, None);
    assert_eq!((lamp(&b, Button::Play), lines(&b).len()), (0, page.len() - 1));
    tap(&mut b, Button::Play);
    assert_eq!((b.engine.take_song_wish(), message(&b)), (None, "The recorder is not connected."));

    // However much is said there, all of it fits.
    b.engine.lost(&"The cable was pulled out. ".repeat(9));
    b.run(3000);
    output(&mut b, Some(0), Some(ROUND));
    let Page::Text { lines, foot } = b.engine.state().page() else { panic!() };
    assert_eq!((lines.len(), foot.as_deref()), (6, Some("PLAY stops the song")));
    assert!(lines[5].ends_with('~'), "{lines:?}");
}

#[test]
fn the_display_and_the_lamp_say_what_play_will_do() {
    let mut b = Bench::online();
    b.engine.mikro_open(true, b.now);
    let recorders = "Tobias01      Stopped";
    assert_eq!((lines(&b)[2].as_str(), lamp(&b, Button::Play)), (recorders, 3));
    output(&mut b, Some(0), Some(ROUND));
    assert_eq!(
        lines(&b),
        ["[LEVEL]  PAN  FX1", "00:00:00.0", "PLAY stops the song", "Track 1          PLAY", "100"]
    );
    assert_eq!(lamp(&b, Button::Play), 31);
    b.engine.mikro_sound(Local { other: true, ..Local::default() });
    assert_eq!((lines(&b)[2].as_str(), lamp(&b, Button::Play)), ("PLAY stops the sound", 31));
    output(&mut b, None, None);
    assert_eq!((lines(&b)[2].as_str(), lamp(&b, Button::Play)), (recorders, 3));
    // PLAY stops a recorder that runs first, so that is what stands there.
    output(&mut b, Some(0), Some(ROUND));
    plays(&mut b);
    assert_eq!((lines(&b)[2].as_str(), lamp(&b, Button::Play)), ("Tobias01      Playing", 31));
}

#[test]
fn rec_punches_out_or_switches_capture() {
    let (mut b, mut pads) = drums();
    // At the press. Nothing is armed with it, and letting it go asks nothing.
    touch(&mut b, Touch::Press(Button::Rec));
    let mikro = &b.engine.state().mikro;
    assert_eq!((mikro.capture, mikro.arming), (true, false));
    let before = b.registers.clone();
    hit(&mut b, &mut pads, 2, None);
    b.run(200);
    touch(&mut b, Touch::Release(Button::Rec));
    b.run(500);
    assert_eq!(b.registers, before, "a pad that is struck meanwhile arms no track");
    let state = b.engine.state();
    assert!(state.question.is_none() && state.mikro.capture);
    tap(&mut b, Button::Rec);
    assert!(!b.engine.state().mikro.capture);
    // While the recorder records REC punches out, as in every mode, and
    // capture stays as it is.
    records(&mut b);
    tap(&mut b, Button::Rec);
    assert_eq!(told(&mut b), ["punch out"]);
    assert!(!b.engine.state().mikro.capture);
}

#[test]
fn while_it_records_no_pad_is_wanted() {
    let (mut b, mut pads) = capturing();
    put(&mut b, 0, 0, 0, Step::brush(0));
    records(&mut b);
    let state = b.engine.state();
    assert!(!state.pads() && state.mikro.capture);
    // A strike that was on its way is not put into the song and chooses no track.
    hit(&mut b, &mut pads, 1, Some(48));
    assert_eq!((notes(&b, 1), b.engine.state().selected), (vec![], Strip::Track(0)));
    // ERASE and a pad take nothing out.
    pads.pressed(Button::Erase, true);
    hit(&mut b, &mut pads, 0, Some(10));
    pads.pressed(Button::Erase, false);
    assert_eq!(notes(&b, 0), [(0, 5, 60)]);
    // The display is the recorder's, and no pad is lit.
    assert_eq!(lines(&b)[2], "Tobias01  Record sent");
    assert_eq!(pad_lamps(&b), ([0; 16], [0; 8]));
    // PLAY stops the recorder and wishes nothing.
    told(&mut b);
    tap(&mut b, Button::Play);
    assert_eq!((told(&mut b), b.engine.take_song_wish()), (vec!["stop"], None));
    // When it has stopped the pads play again, and capture is still on.
    b.speed = 0.0;
    b.run(3000);
    assert!(b.engine.state().pads());
    hit(&mut b, &mut pads, 1, Some(48));
    assert_eq!(notes(&b, 1), [(48, 5, 60)]);

    // PAD MODE is not entered while it records.
    let mut b = Bench::online();
    b.engine.mikro_open(true, b.now);
    records(&mut b);
    tap(&mut b, Button::PadMode);
    assert_eq!(b.engine.state().mikro.mode, MikroMode::Select);
    assert!(message(&b).starts_with("The recorder is recording."), "{}", message(&b));
}

#[test]
fn a_cell_that_cannot_be_shown_is_refused_on_the_display() {
    let (mut b, mut pads) = capturing();
    // Two keys of the kick's lane in one sixteenth: a cell cannot say that.
    let chord = [60, 64].map(|key| Note { start: 48, length: 3, channel: 0, key, velocity: 100 });
    let add = SongCommand::Notes { remove: vec![], add: chord.to_vec() };
    b.engine.command(Command::Song(add), b.now).unwrap();
    assert_eq!(cell(&b, 0, 8, 0), Cell::Complex);
    let before = song(&b).clone();
    hit(&mut b, &mut pads, 0, Some(48));
    assert_eq!(message(&b), "Complex cell. Edit its individual notes in Arrange.");
    assert_eq!(*song(&b), before);
    assert_eq!(lines(&b), ["Complex cell. Edit", "its individual notes", "in Arrange."]);
    // The next strike takes the sentence away, and goes in.
    hit(&mut b, &mut pads, 0, Some(72));
    assert_eq!((message(&b), cell(&b, 0, 12, 0)), ("", Cell::Hit(brushed(0))));
    // The same once more changes nothing, and that is not worth a sentence.
    let revision = b.engine.state().session.revision;
    hit(&mut b, &mut pads, 0, Some(72));
    assert_eq!((b.engine.state().session.revision, message(&b)), (revision, ""));
    // ERASE takes the plain cells of the bar, leaves the chord and says so.
    pads.pressed(Button::Erase, true);
    hit(&mut b, &mut pads, 0, Some(10));
    pads.pressed(Button::Erase, false);
    assert_eq!(notes(&b, 0), [(48, 3, 60), (48, 3, 64)]);
    assert_eq!(message(&b), "Complex cell. Edit its individual notes in Arrange.");
    // ERASE and a blue pad mean one key. The chord has the first key of the
    // scale and not the second.
    pads.pressed(Button::Erase, true);
    hit(&mut b, &mut pads, 9, Some(10));
    assert_eq!(message(&b), "");
    hit(&mut b, &mut pads, 8, Some(10));
    assert_eq!(message(&b), "Complex cell. Edit its individual notes in Arrange.");
    // A note of the second key that only sounds on into the chord's
    // sixteenth is not in it. It goes, and nothing is said about the chord.
    let through = Note { start: 40, length: 20, channel: 0, key: 62, velocity: 100 };
    let add = SongCommand::Notes { remove: vec![], add: vec![through] };
    b.engine.command(Command::Song(add), b.now).unwrap();
    hit(&mut b, &mut pads, 9, Some(10));
    pads.pressed(Button::Erase, false);
    assert_eq!((notes(&b, 0), message(&b)), (vec![(48, 3, 60), (48, 3, 64)], ""));
    // The output plays a bar that the song does not have any more.
    output(&mut b, Some(390), Some((384, 480)));
    hit(&mut b, &mut pads, 0, Some(400));
    assert_eq!(message(&b), "Outside the song.");
    assert_eq!(notes(&b, 0).len(), 2);
}

#[test]
fn lamps_in_pad_mode() {
    let mut b = Bench::online();
    b.engine.mikro_open(true, b.now);
    let buttons = |b: &Bench| {
        [Button::PadMode, Button::Grid, Button::Rec, Button::Play, Button::Erase].map(|l| lamp(b, l))
    };
    assert_eq!(buttons(&b), [3, 0, 3, 3, 0], "PAD MODE can be chosen. GRID and ERASE do nothing yet");
    tap(&mut b, Button::PadMode);
    // No output is open: no pad would sound.
    assert_eq!(pad_lamps(&b), ([0; 16], [0; 8]));
    assert_eq!(buttons(&b), [31, 31, 3, 3, 0]);
    output(&mut b, None, None);
    // Pads 1 to 8 glow and the sound is bright. Pads 9 to 16 glow blue.
    assert_eq!(pad_lamps(&b), ([31, 3, 3, 3, 3, 3, 3, 3, 0, 0, 0, 0, 0, 0, 0, 0], [3; 8]));
    let mut pads = Pads::new(0);
    hit(&mut b, &mut pads, 5, None);
    lift(&mut b, &mut pads, 5, None);
    // A blue pad is bright while it is down.
    touch(&mut b, Touch::Hit { pad: 10, pressure: 900 });
    assert_eq!(pad_lamps(&b), ([3, 3, 3, 3, 3, 31, 3, 3, 0, 0, 0, 0, 0, 0, 0, 0], [3, 3, 31, 3, 3, 3, 3, 3]));
    touch(&mut b, Touch::Lift(10));
    assert_eq!(pad_lamps(&b).1, [3; 8]);
    // GRID, REC and PLAY show what is on. ERASE works.
    assert_eq!(buttons(&b), [31, 31, 3, 3, 3]);
    tap(&mut b, Button::Grid);
    tap(&mut b, Button::Rec);
    output(&mut b, Some(0), Some(ROUND));
    assert_eq!(buttons(&b), [31, 3, 31, 31, 3]);
    // The other modes lead out of it.
    assert_eq!([Button::Select, Button::Mute, Button::Solo].map(|l| lamp(&b, l)), [3, 3, 3]);
    // Without a recorder all of it is the same.
    b.engine.lost("Gone.");
    assert_eq!(pad_lamps(&b), ([3, 3, 3, 3, 3, 31, 3, 3, 0, 0, 0, 0, 0, 0, 0, 0], [3; 8]));
    assert_eq!(buttons(&b), [31, 3, 31, 31, 3]);

    // While the recorder records no pad is lit, and REC blinks, half a second each.
    let (mut b, _) = capturing();
    records(&mut b);
    assert_eq!(pad_lamps(&b), ([0; 16], [0; 8]));
    let mut seen = [0; 2];
    for _ in 0..1000 {
        b.run(1);
        let rec = lamp(&b, Button::Rec);
        assert!([0, 31].contains(&rec));
        seen[usize::from(rec != 0)] += 1;
    }
    assert_eq!(seen, [500, 500]);
    assert_eq!((lamp(&b, Button::PadMode), lamp(&b, Button::Erase)), (31, 0));
    // In another mode PAD MODE cannot be chosen then.
    tap(&mut b, Button::Select);
    assert_eq!(lamp(&b, Button::PadMode), 0);

    // PLAY is lit for a recorder that plays too: it would stop that one.
    let (mut b, _) = drums();
    assert_eq!(lamp(&b, Button::Play), 3);
    plays(&mut b);
    assert_eq!(lamp(&b, Button::Play), 31);
}

#[test]
fn the_page_names_the_sound_the_bar_and_the_song() {
    fn page<'a>(figure: &'a str, line: &'a str) -> [&'a str; 5] {
        ["[LEVEL]  PAN  FX1", figure, line, "Track 1          PLAY", "100"]
    }
    let (mut b, mut pads) = drums();
    assert_eq!(lines(&b), page("--", "Kick        SONG STOP"));
    // The sound that was struck last, and bar and beat of what is heard.
    hit(&mut b, &mut pads, 5, None);
    output(&mut b, Some(271), Some(ROUND));
    assert_eq!(lines(&b), page("3.4", "Reese       SONG PLAY"));
    assert_eq!(b.engine.state().mikro.local.heard, Some(264), "kept by the beat: no more is shown");
    tap(&mut b, Button::Rec);
    assert_eq!(lines(&b), page("3.4", "Reese        SONG REC"));
    // Capture is on, but the song rests: nothing would go in.
    output(&mut b, None, None);
    assert_eq!(lines(&b), page("--", "Reese       SONG STOP"));
    // It was told to play, and its first frame is not heard yet.
    output(&mut b, None, Some(ROUND));
    assert_eq!(lines(&b), page("--", "Reese        SONG REC"));
    output(&mut b, Some(11 * 96 + 50), Some((0, 16 * 96)));
    assert_eq!(lines(&b), page("12.3", "Reese        SONG REC"));
    // Without an output it says why.
    b.engine.mikro_sound(Local { why: Some("Sound card busy".into()), ..Local::default() });
    assert_eq!(lines(&b), page("--", "Sound card busy"));
    b.engine.mikro_sound(Local::default());
    assert_eq!(lines(&b), page("--", "No output"));
    // The knob and its setting stay the recorder's.
    output(&mut b, None, None);
    tap(&mut b, Button::F2);
    assert_eq!(lines(&b)[0], "LEVEL  [PAN]  FX1");
    // Without a recorder the pads play all the same, and the page says so.
    b.engine.lost("Gone.");
    assert_eq!(
        lines(&b),
        ["LEVEL  [PAN]  FX1", "--", "Reese       SONG STOP", "Track 1            --", "--"]
    );
    // In another mode it is the recorder's page.
    tap(&mut b, Button::Select);
    assert_eq!(lines(&b)[0], "No connection");
}

#[test]
fn a_lost_recorder_takes_nothing_from_the_pads() {
    let (mut b, mut pads) = capturing();
    hit(&mut b, &mut pads, 4, Some(0));
    tap(&mut b, Button::Play);
    b.engine.lost("Gone.");
    let state = b.engine.state();
    assert!(state.pads() && state.mikro.capture);
    assert_eq!(state.mikro.local.span, Some(ROUND));
    assert_eq!(b.engine.take_song_wish(), Some(false), "what was wished is still wished");
    // The note that was held is made as long as it was held, and the take goes on.
    lift(&mut b, &mut pads, 4, Some(30));
    hit(&mut b, &mut pads, 0, Some(48));
    assert_eq!((notes(&b, 4), notes(&b, 0)), (vec![(0, 30, 29)], vec![(48, 5, 60)]));
    // A recorder that is found again changes nothing of it either.
    b.engine.connected(b.now);
    hit(&mut b, &mut pads, 0, Some(72));
    tap(&mut b, Button::Rec);
    undo(&mut b).unwrap();
    assert!(song(&b).events().is_empty(), "it was one take");
}

#[test]
fn a_place_that_no_song_has_does_no_harm() {
    let (mut b, mut pads) = capturing();
    // A tick far behind every song, with GRID and without it.
    for grid in [true, false] {
        assert_eq!(b.engine.state().mikro.grid, grid);
        hit(&mut b, &mut pads, 0, Some(u32::MAX));
        assert_eq!(message(&b), "Outside the song.");
        tap(&mut b, Button::Grid);
    }
    // A tick behind the round is no reason to begin the round again.
    hit(&mut b, &mut pads, 1, Some(500));
    assert_eq!((message(&b), notes(&b, 1)), ("Outside the song.", vec![]));
    // ERASE finds nothing in a bar that is not there, and says nothing.
    put(&mut b, 0, 0, 0, Step::brush(0));
    pads.pressed(Button::Erase, true);
    hit(&mut b, &mut pads, 0, Some(u32::MAX));
    pads.pressed(Button::Erase, false);
    assert_eq!((notes(&b, 0), message(&b)), (vec![(0, 5, 60)], ""));
    // A sound that the pads do not have, while a note of its channel sounds.
    let other = Note { start: 0, length: 90, channel: 9, key: 60, velocity: 100 };
    let add = SongCommand::Notes { remove: vec![], add: vec![other] };
    b.engine.command(Command::Song(add), b.now).unwrap();
    let strike = Strike { pad: 0, lane: 9, key: 60, velocity: LOUD };
    tell(&mut b, vec![Drummed::Struck(strike)], true, Some(48));
    assert_eq!((message(&b), song(&b).notes(9, 0, 384)), ("Outside the song.", vec![other]));
    assert_eq!(b.engine.state().mikro.sound, 1, "the snare from before: this one is none of the eight");
    // A round that no song has, and a note that is held through its end: it
    // is as long as a step can say.
    output(&mut b, Some(0), Some((0, u32::MAX)));
    hit(&mut b, &mut pads, 4, Some(24));
    lift(&mut b, &mut pads, 4, Some(12));
    assert_eq!(notes(&b, 4), [(24, 95, 29)]);
    // A round that ends before it begins.
    output(&mut b, Some(0), Some((300, 100)));
    hit(&mut b, &mut pads, 5, Some(200));
    lift(&mut b, &mut pads, 5, Some(210));
    assert_eq!(notes(&b, 5), [(198, 95, 41)]);
}
