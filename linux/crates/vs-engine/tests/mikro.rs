//! A Maschine Mikro as the recorder's remote control. How it is plugged in
//! and what its bytes mean is tested in vs-link.
mod common;
use common::{Bench, DEVICE};
use std::time::Duration;
use vs_engine::{
    Button, Command, Control, Link, MikroMode, Motion, Page, Pass, Record, SongCommand, State, Touch, Turns,
    Value, ends,
};
use vs_proto::*;

const FX1: Param = Param::Send(Bus::Fx(Unit::Fx1), SendPart::Level);
const FX2: Param = Param::Send(Bus::Fx(Unit::Fx2), SendPart::Level);
/// A 44.1 kHz song has this many blocks a millisecond.
const PLAYS: f64 = 2.756;

const fn track(number: u8) -> Strip {
    Strip::Track(number - 1)
}

/// A recorder with all levels at 100, pans in the middle and sends at 0.
fn bench() -> Bench {
    let mut b = Bench::online();
    b.engine.mikro_open(true, b.now);
    b.sent.clear();
    b
}

/// The display shows the page of this moment.
fn draw(b: &mut Bench) {
    let page = b.engine.state().page();
    b.engine.mikro_drawn(&page, b.now);
}

/// Time passes, and the display is drawn as often as the real one.
fn wait(b: &mut Bench, ms: u32) {
    for _ in 0..ms / 10 {
        draw(b);
        b.run(10);
    }
}

fn touch(b: &mut Bench, touch: Touch) {
    b.engine.mikro_touched(touch, b.now);
    wait(b, 50);
}

fn tap(b: &mut Bench, button: Button) {
    touch(b, Touch::Press(button));
    touch(b, Touch::Release(button));
}

fn strike(b: &mut Bench, number: u8) {
    touch(b, Touch::Hit { pad: number - 1, pressure: 900 });
    touch(b, Touch::Lift(number - 1));
    wait(b, 100);
}

/// Steps of the knob that come slowly enough to count once.
fn turn(b: &mut Bench, steps: i8) {
    for _ in 0..steps.abs() {
        touch(b, Touch::Turn(steps.signum()));
    }
}

/// What the transport was told since the last time.
fn told(b: &mut Bench) -> Vec<&'static str> {
    let name = |m: &[u8]| match m {
        [0xF0, 0x7F, DEVICE, 6, code, ..] => Some(match code {
            1 => "stop",
            3 => "play",
            4 => "forward",
            5 => "rewind",
            6 => "record",
            7 => "punch out",
            0x44 => "locate",
            _ => "something else",
        }),
        _ => None,
    };
    b.sent.drain(..).filter_map(|(_, m)| name(&m)).collect()
}

fn register(b: &Bench, strip: Strip, param: Param) -> u8 {
    b.registers[&strip.address(param).unwrap().bytes()]
}

/// Someone changed this at the recorder.
fn change(b: &mut Bench, strip: Strip, param: Param, value: u8) {
    b.registers.insert(strip.address(param).unwrap().bytes(), value);
}

fn page(b: &Bench) -> String {
    b.engine.state().page().text()
}

fn message(b: &Bench) -> &str {
    b.engine.state().mikro.message.as_deref().unwrap_or_default()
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
fn play_starts_and_stops() {
    let mut b = bench();
    tap(&mut b, Button::Play);
    assert_eq!(told(&mut b), ["play"]);
    plays(&mut b);
    tap(&mut b, Button::Play);
    assert_eq!(told(&mut b), ["stop"]);
    b.speed = 0.0;
    b.run(1500);
    tap(&mut b, Button::Restart);
    assert_eq!(told(&mut b), ["stop", "locate"], "as the window's button");
    // The song alone runs too.
    b.engine.command(Command::Song(SongCommand::Play), b.now).unwrap();
    b.run(50);
    b.sent.clear();
    tap(&mut b, Button::Play);
    assert_eq!(told(&mut b), ["stop"]);
}

#[test]
fn it_winds_only_while_the_arrow_is_held() {
    let mut b = bench();
    for (button, way) in [(Button::Back, "rewind"), (Button::Ahead, "forward")] {
        touch(&mut b, Touch::Press(button));
        wait(&mut b, 500);
        assert_eq!(told(&mut b), [way]);
        touch(&mut b, Touch::Release(button));
        assert_eq!(told(&mut b), ["stop"]);
        touch(&mut b, Touch::Release(button));
        assert_eq!(told(&mut b), [""; 0], "once");
    }
    plays(&mut b);
    touch(&mut b, Touch::Press(Button::Back));
    touch(&mut b, Touch::Press(Button::Ahead));
    assert_eq!(told(&mut b), ["rewind"], "one at a time");
    touch(&mut b, Touch::Release(Button::Ahead));
    assert_eq!(told(&mut b), [""; 0]);
    touch(&mut b, Touch::Release(Button::Back));
    assert_eq!(told(&mut b), ["play"], "it played before");

    // Someone else took over meanwhile.
    touch(&mut b, Touch::Press(Button::Back));
    let stop = Command::Transport { action: Mmc::Stop, confirmed: false };
    b.engine.command(stop, b.now).unwrap();
    b.run(50);
    told(&mut b);
    touch(&mut b, Touch::Release(Button::Back));
    assert_eq!(told(&mut b), [""; 0], "the release changes nothing of that");
}

#[test]
fn pulled_out_while_it_winds_it_lets_the_recorder_go() {
    let mut b = bench();
    touch(&mut b, Touch::Press(Button::Ahead));
    b.engine.mikro_open(false, b.now);
    b.run(50);
    assert_eq!(told(&mut b), ["forward", "stop"]);
    assert!(!b.engine.state().mikro.open);
    b.engine.mikro_touched(Touch::Press(Button::Play), b.now);
    b.run(50);
    assert_eq!(told(&mut b), [""; 0], "what is not there touches nothing");
}

#[test]
fn rec_asks_and_enter_starts_it() {
    let mut b = bench();
    b.arm(0b10100);
    b.sent.clear();
    touch(&mut b, Touch::Press(Button::Rec));
    assert_eq!(b.engine.state().question, None, "it may be held to arm a track");
    touch(&mut b, Touch::Release(Button::Rec));
    wait(&mut b, 500);
    assert_eq!(told(&mut b), [""; 0]);
    let shown = page(&b);
    assert!(shown.starts_with("Record on tracks 3\nand 5?"), "{shown}");
    assert!(shown.ends_with("[ENTER starts it]"), "{shown}");
    tap(&mut b, Button::Enter);
    assert_eq!(told(&mut b), ["record"]);
    assert_eq!(b.engine.state().question, None);
    plays(&mut b);
    tap(&mut b, Button::Rec);
    assert_eq!(told(&mut b), ["punch out"]);
}

#[test]
fn anything_else_is_a_no() {
    let others = Button::ALL.into_iter().filter(|b| *b != Button::Enter).map(Touch::Press);
    for no in others.chain([Touch::Hit { pad: 4, pressure: 500 }]) {
        let mut b = bench();
        b.arm(0b100);
        tap(&mut b, Button::Rec);
        wait(&mut b, 500);
        assert!(b.engine.state().question.is_some());
        b.sent.clear();
        touch(&mut b, no);
        if let Touch::Press(button) = no {
            touch(&mut b, Touch::Release(button));
        }
        assert_eq!(b.engine.state().question, None, "{no:?}");
        tap(&mut b, Button::Enter);
        assert_eq!(told(&mut b), [""; 0], "{no:?}");
        assert_eq!(b.engine.state().selected, track(1), "{no:?} did only that");
        assert_eq!(register(&b, track(5), Param::Status), 1);
    }
    let mut b = bench();
    b.arm(0b100);
    tap(&mut b, Button::Rec);
    wait(&mut b, 29_000);
    assert!(b.engine.state().question.is_some());
    wait(&mut b, 1500);
    assert_eq!(b.engine.state().question, None, "nobody answered");
}

#[test]
fn a_yes_counts_only_for_the_tracks_that_the_display_named() {
    let mut b = bench();
    b.arm(0b100);
    b.run(4000); // What was read is too old by now.
    b.answering = false;
    b.sent.clear();
    tap(&mut b, Button::Rec);
    assert_eq!(page(&b), "Checking the tracks");
    tap(&mut b, Button::Enter);
    assert!(b.engine.state().question.is_some(), "too early to say yes to anything");
    b.answering = true;
    wait(&mut b, 2500); // The unanswered question waits 1.5 s.
    assert!(page(&b).starts_with("Record on track 3?"));
    // Someone arms another one on the recorder.
    change(&mut b, track(5), Param::Status, 2);
    draw(&mut b);
    let old = b.engine.state().page();
    while b.engine.state().armed() != 0b10100 {
        b.run(1);
    }
    let enter = |b: &mut Bench, why: &str| {
        b.engine.mikro_touched(Touch::Press(Button::Enter), b.now);
        assert_eq!(b.engine.state().mikro.message, None, "{why}");
        b.run(50);
        assert_eq!(told(b), [""; 0], "{why}");
        assert!(page(b).starts_with("Record on tracks 3\nand 5?"), "{why}: {}", page(b));
    };
    enter(&mut b, "the display still named track 3 alone");
    // The old page was on its way while the state changed.
    b.engine.mikro_drawn(&old, b.now);
    b.run(400);
    enter(&mut b, "nobody saw track 5 yet");
    draw(&mut b);
    b.run(100);
    enter(&mut b, "nobody reads that fast");
    wait(&mut b, 400);
    tap(&mut b, Button::Enter);
    assert_eq!(told(&mut b), ["record"]);
}

#[test]
fn without_an_armed_track_there_is_nothing_to_say_yes_to() {
    let mut b = bench();
    tap(&mut b, Button::Rec);
    wait(&mut b, 500);
    let shown = page(&b);
    assert!(shown.starts_with("No track is armed\nHold REC and press a\n"), "{shown}");
    assert!(!shown.contains("ENTER"), "{shown}");
    tap(&mut b, Button::Enter);
    assert_eq!(b.engine.state().question, None);
    assert_eq!(told(&mut b), [""; 0]);
}

#[test]
fn a_pad_arms_its_track_while_rec_is_held() {
    let mut b = bench();
    touch(&mut b, Touch::Press(Button::Rec));
    assert!(b.engine.state().mikro.arming);
    strike(&mut b, 3);
    strike(&mut b, 16);
    assert_eq!(b.engine.state().armed(), 0x8004);
    strike(&mut b, 3);
    assert_eq!(b.engine.state().armed(), 0x8000, "and back");
    assert_eq!(b.engine.state().selected, track(1));
    touch(&mut b, Touch::Release(Button::Rec));
    assert!(!b.engine.state().mikro.arming);
    assert_eq!(b.engine.state().question, None, "REC was held for the pads");
    assert_eq!(told(&mut b), [""; 0]);
}

#[test]
fn the_pads_choose_mute_and_solo() {
    let mut b = bench();
    strike(&mut b, 7);
    assert_eq!(b.engine.state().selected, track(7));
    tap(&mut b, Button::Next);
    assert_eq!(b.engine.state().selected, track(8));
    b.engine.control(Control::Select { strip: Strip::Input(4) }, b.now).unwrap();
    tap(&mut b, Button::Previous);
    assert_eq!(b.engine.state().selected, track(1), "from an input back to the tracks");
    tap(&mut b, Button::Previous);
    assert_eq!(b.engine.state().selected, track(1));
    strike(&mut b, 16);
    tap(&mut b, Button::Next);
    assert_eq!(b.engine.state().selected, track(16));

    tap(&mut b, Button::Mute);
    strike(&mut b, 2);
    assert_eq!(b.engine.state().strip(track(2)).muted(track(2)).get(), Some(true));
    strike(&mut b, 2);
    assert_eq!(b.engine.state().strip(track(2)).muted(track(2)).get(), Some(false));
    tap(&mut b, Button::Solo);
    strike(&mut b, 9);
    assert_eq!(register(&b, track(9), Param::Solo), 1);
    strike(&mut b, 9);
    assert_eq!(register(&b, track(9), Param::Solo), 0);
    assert_eq!(b.engine.state().selected, track(16), "those choose nothing");
    tap(&mut b, Button::Select);
    assert_eq!(b.engine.state().mikro.mode, MikroMode::Select);
    assert_eq!(told(&mut b), [""; 0]);
}

#[test]
fn while_it_records_only_what_cannot_spoil_the_take_works() {
    let mut b = bench();
    records(&mut b);
    let before = b.registers.clone();
    for button in [Button::Restart, Button::Back, Button::Ahead] {
        tap(&mut b, button);
        assert_eq!(told(&mut b), [""; 0], "{button:?}");
        assert!(message(&b).starts_with("The recorder is recording."), "{button:?}");
    }
    for mode in [Button::Mute, Button::Solo] {
        tap(&mut b, mode);
        strike(&mut b, 5);
        assert!(message(&b).starts_with("The recorder is recording."));
    }
    b.engine.control(Control::Select { strip: Strip::Input(0) }, b.now).unwrap();
    turn(&mut b, 1);
    assert!(message(&b).starts_with("The recorder is recording."), "an input goes to the take");
    assert_eq!(b.registers, before);

    tap(&mut b, Button::Select);
    strike(&mut b, 5);
    assert_eq!(b.engine.state().selected, track(5));
    turn(&mut b, -3);
    b.run(200);
    assert_eq!(register(&b, track(5), Param::Level), 97, "one hears the others louder or softer");
    told(&mut b);
    tap(&mut b, Button::Play);
    assert_eq!(told(&mut b), ["stop"]);
}

#[test]
fn the_knob_turns_the_chosen_setting() {
    let mut b = bench();
    strike(&mut b, 3);
    turn(&mut b, 2);
    b.run(200);
    assert_eq!(register(&b, track(3), Param::Level), 102);
    turn(&mut b, -5);
    b.run(200);
    assert_eq!(register(&b, track(3), Param::Level), 97);
    for (button, param, before) in [
        (Button::F2, Param::Pan, 64),
        (Button::F3, FX1, 0),
        (Button::F3, FX2, 0),
        (Button::F3, FX1, 3),
        (Button::F1, Param::Level, 97),
    ] {
        tap(&mut b, button);
        assert_eq!(b.engine.state().mikro.turns.param(), param);
        assert_eq!(register(&b, track(3), param), before);
        turn(&mut b, 3);
        b.run(200);
        assert_eq!(register(&b, track(3), param), before + 3, "{param:?}");
    }
    // It ends where the setting ends.
    tap(&mut b, Button::F2);
    change(&mut b, track(3), Param::Pan, 126);
    b.run(1000);
    turn(&mut b, 3);
    b.run(200);
    assert_eq!(register(&b, track(3), Param::Pan), 127);
}

#[test]
fn quick_turns_go_further_and_shift_is_fine() {
    let mut b = bench();
    tap(&mut b, Button::F3);
    let send = |b: &mut Bench, gap: u32| {
        let before = register(b, track(1), FX1);
        for _ in 0..5 {
            b.engine.mikro_touched(Touch::Turn(1), b.now);
            b.run(gap);
        }
        b.run(600);
        register(b, track(1), FX1) - before
    };
    assert_eq!(send(&mut b, 60), 5);
    assert_eq!(send(&mut b, 30), 1 + 4 * 2);
    assert_eq!(send(&mut b, 10), 1 + 4 * 4);
    touch(&mut b, Touch::Press(Button::Shift));
    assert!(b.engine.state().mikro.shift);
    assert_eq!(send(&mut b, 10), 5);
    touch(&mut b, Touch::Release(Button::Shift));
    assert!(!b.engine.state().mikro.shift);
}

#[test]
fn the_knob_goes_on_from_the_value_that_the_recorder_has_now() {
    let mut b = bench();
    b.run(2000);
    change(&mut b, track(1), Param::Level, 40);
    // Not read since. The step waits for the answer.
    b.engine.mikro_touched(Touch::Turn(1), b.now);
    b.run(200);
    assert_eq!(register(&b, track(1), Param::Level), 41, "not 101");

    // Steps that the recorder did not answer in time are forgotten.
    b.run(1000);
    b.answering = false;
    b.engine.mikro_touched(Touch::Turn(1), b.now);
    b.run(1100);
    b.answering = true;
    b.run(1500);
    assert_eq!(register(&b, track(1), Param::Level), 41);
}

#[test]
fn a_linked_pair_has_its_sends_on_the_first_and_its_levels_apart() {
    let mut b = bench();
    for strip in [track(3), track(4)] {
        change(&mut b, strip, Param::Link, 1);
    }
    b.engine.command(Command::ReadMixer, b.now).unwrap();
    b.run(2000);
    strike(&mut b, 4);
    turn(&mut b, 1);
    tap(&mut b, Button::F3);
    turn(&mut b, 1);
    b.run(200);
    assert_eq!((register(&b, track(3), FX1), register(&b, track(4), FX1)), (1, 0));
    assert_eq!((register(&b, track(3), Param::Level), register(&b, track(4), Param::Level)), (100, 101));
    let Page::Desk(desk) = b.engine.state().page() else { panic!() };
    assert_eq!((desk.strip.as_str(), desk.value.as_str(), desk.bar), ("Track 4", "1", Some((0, 1))));
}

/// The strongest promise: whatever is touched, only ENTER on the question
/// with the tracks starts a recording.
#[test]
fn nothing_but_the_yes_records() {
    let mut touches: Vec<_> = Button::ALL.into_iter().map(Touch::Press).collect();
    touches.extend((0..16).map(|pad| Touch::Hit { pad, pressure: 4095 }));
    touches.extend([Touch::Turn(1), Touch::Turn(-1)]);
    for first in &touches {
        let mut b = bench();
        b.arm(0b101);
        b.sent.clear();
        touch(&mut b, *first);
        if let Touch::Press(button) = *first {
            touch(&mut b, Touch::Release(button));
        }
        wait(&mut b, 500);
        // ENTER is a yes only after REC.
        tap(&mut b, Button::Enter);
        let expected = usize::from(*first == Touch::Press(Button::Rec));
        assert_eq!(told(&mut b).iter().filter(|t| **t == "record").count(), expected, "{first:?}");
    }
    let mut b = bench();
    b.arm(0b101);
    b.sent.clear();
    for control in [
        Control::Ask { on: true },
        Control::Ask { on: false },
        Control::Select { strip: track(3) },
        Control::Mikro { on: false },
        Control::Mikro { on: true },
    ] {
        b.engine.control(control, b.now).unwrap();
        b.run(1000);
    }
    assert_eq!(told(&mut b), [""; 0]);
}

#[test]
fn a_tracker_pass_is_started_by_its_window_alone() {
    let mut b = bench();
    b.arm(0b1);
    b.sent.clear();
    b.engine.pass(&Pass::Held("Cue the intended transfer first.".into()));
    tap(&mut b, Button::Rec);
    assert_eq!(b.engine.state().question, None);
    assert_eq!(message(&b), "Cue the intended transfer first.");

    b.engine.pass(&Pass::Cued("Mono mix to T1".into()));
    tap(&mut b, Button::Rec);
    wait(&mut b, 500);
    assert!(page(&b).starts_with("Record on track 1?\nMono mix to T1"), "{}", page(&b));
    tap(&mut b, Button::Enter);
    assert!(b.engine.state().question.as_ref().unwrap().answered);
    assert_eq!(told(&mut b), [""; 0], "the window starts it with its audio");
    wait(&mut b, 1100);
    assert_eq!(b.engine.state().question, None);
    assert!(message(&b).starts_with("The window did not start the Tracker pass."));

    // The window could not start it and says no.
    tap(&mut b, Button::Rec);
    wait(&mut b, 500);
    tap(&mut b, Button::Enter);
    b.engine.control(Control::Ask { on: false }, b.now).unwrap();
    assert!(message(&b).starts_with("The Tracker pass did not start."));

    // Another pass than the one on the display.
    wait(&mut b, 3000);
    tap(&mut b, Button::Rec);
    wait(&mut b, 500);
    b.engine.pass(&Pass::Cued("Stereo mix to T1 + T2".into()));
    tap(&mut b, Button::Enter);
    assert_eq!(b.engine.state().question, None);
    assert!(message(&b).starts_with("The Tracker pass changed."));

    // It is released while the question is open: that was about something else.
    tap(&mut b, Button::Rec);
    wait(&mut b, 500);
    b.engine.pass(&Pass::Free);
    assert_eq!(b.engine.state().question, None);
    assert_eq!(told(&mut b), [""; 0]);
}

#[test]
fn what_is_held_ends_with_the_recorder_and_the_choice_stays() {
    let mut b = bench();
    strike(&mut b, 6);
    tap(&mut b, Button::Mute);
    tap(&mut b, Button::F2);
    touch(&mut b, Touch::Press(Button::Rec));
    b.engine.lost("The MIDI interface was unplugged.");
    let state = b.engine.state();
    assert_eq!(
        (state.selected, state.mikro.mode, state.mikro.turns),
        (track(6), MikroMode::Mute, Turns::Pan)
    );
    assert!(state.mikro.open && !state.mikro.arming);
    touch(&mut b, Touch::Release(Button::Rec));
    assert_eq!(b.engine.state().question, None);
    assert_eq!(page(&b), "No connection\n\nThe MIDI interface\nwas unplugged.");
    tap(&mut b, Button::Play);
    assert_eq!(message(&b), "The recorder is not connected.");
    b.sent.clear();
    b.engine.connected(b.now);
    b.run(2000);
    assert_eq!(b.engine.state().link, Link::Online);
    assert_eq!(told(&mut b), [""; 0], "nothing of that is made up for");
}

#[test]
fn it_is_left_alone_when_it_is_switched_off() {
    let mut b = bench();
    b.arm(0b1);
    tap(&mut b, Button::Rec);
    b.engine.control(Control::Mikro { on: false }, b.now).unwrap();
    let state = b.engine.state();
    assert!(!state.mikro.on && !state.mikro.open);
    assert_eq!(state.question, None, "nobody could answer it there");
    b.engine.control(Control::Mikro { on: true }, b.now).unwrap();
    assert!(b.engine.state().mikro.on);
    assert!(b.engine.control(Control::Select { strip: Strip::Track(16) }, b.now).is_err());

    // A question of the window stays.
    b.engine.mikro_open(true, b.now);
    b.engine.control(Control::Ask { on: true }, b.now).unwrap();
    b.engine.mikro_open(false, b.now);
    assert!(b.engine.state().question.is_some());
}

#[test]
fn the_lamps_show_what_a_press_would_find() {
    let mut b = bench();
    b.arm(0b100);
    let warm = |b: &Bench| b.engine.mikro_lamps().warm;
    let lamp = |b: &Bench, button| {
        b.engine.mikro_lamps().buttons[Button::ALL.iter().position(|b| *b == button).unwrap()]
    };
    strike(&mut b, 2);
    // An armed track blinks, half a second each.
    let mut seen = [0; 2];
    for _ in 0..1000 {
        b.run(1);
        let pads = warm(&b);
        assert_eq!((pads[0], pads[1]), (3, 31));
        assert!([0, 3].contains(&pads[2]));
        seen[usize::from(pads[2] != 0)] += 1;
    }
    assert_eq!(seen, [500, 500]);
    touch(&mut b, Touch::Press(Button::Rec));
    assert_eq!(warm(&b)[..4], [3, 3, 31, 3], "which are armed");
    assert_eq!(lamp(&b, Button::Rec), 31);
    touch(&mut b, Touch::Release(Button::Rec));
    wait(&mut b, 200);
    assert_eq!(lamp(&b, Button::Enter), 31);
    tap(&mut b, Button::Main);
    assert_eq!((lamp(&b, Button::Enter), lamp(&b, Button::Main)), (0, 0));
    assert_eq!(lamp(&b, Button::Pattern), 0, "it does nothing yet");
    assert_eq!((lamp(&b, Button::Select), lamp(&b, Button::Mute), lamp(&b, Button::Solo)), (31, 3, 3));
    tap(&mut b, Button::Mute);
    strike(&mut b, 1);
    assert_eq!(warm(&b)[..2], [3, 31], "a muted track glows");
    tap(&mut b, Button::Solo);
    strike(&mut b, 1);
    assert_eq!(warm(&b)[..2], [31, 3]);
    assert_eq!((lamp(&b, Button::F1), lamp(&b, Button::F2), lamp(&b, Button::F3)), (31, 3, 3));
    assert_eq!(lamp(&b, Button::Play), 3);
    plays(&mut b);
    assert_eq!(lamp(&b, Button::Play), 31);
    records(&mut b);
    assert_eq!((lamp(&b, Button::Rec), lamp(&b, Button::Back), lamp(&b, Button::Restart)), (31, 0, 0));
    b.engine.lost("Gone.");
    assert_eq!(warm(&b), [0; 16]);
    assert_eq!(b.engine.mikro_lamps().blue, [0; 8]);
}

#[test]
fn the_display_shows_the_chosen_track() {
    let mut b = bench();
    strike(&mut b, 5);
    assert_eq!(page(&b), "[LEVEL]  PAN  FX1\n00:00:00.0\nTobias01      Stopped\nTrack 5          PLAY\n100");
    let take = VTrack::new(4, 0).unwrap();
    b.engine.command(Command::Audio(AudioRead::Name { take }), b.now).unwrap();
    b.run(200);
    assert!(page(&b).contains("\nT5 Take "), "{}", page(&b));
    tap(&mut b, Button::F2);
    turn(&mut b, -4);
    b.run(100);
    let Page::Desk(desk) = b.engine.state().page() else { panic!() };
    assert_eq!((desk.bar, desk.meter), (Some((60, 64)), None));
    assert_eq!(desk.tabs, [("LEVEL", false), ("PAN", true), ("FX1", false)]);
    b.engine.control(Control::Select { strip: Strip::Input(1) }, b.now).unwrap();
    assert!(page(&b).contains("\nInput 2"), "{}", page(&b));
    let new = State { link: Link::Online, ..State::default() };
    let lines: Vec<_> = new.page().text().lines().map(|line| line.trim_end().to_owned()).collect();
    assert_eq!(lines, ["[LEVEL]  PAN  FX1", "--:--:--", "--", "Track 1            --", "--"]);
    for text in ["", "one", "a recorder that was not given a very short name at all"] {
        assert_eq!(ends(text, "Playing").chars().count(), 21, "{text}");
    }
    assert_eq!(ends("Something quite long here", "PLAY"), "Something quite~ PLAY");
}

#[test]
fn a_sentence_covers_the_page_for_a_moment() {
    let mut b = bench();
    records(&mut b);
    tap(&mut b, Button::Restart);
    assert_eq!(page(&b), "The recorder is\nrecording. Wait until\nit has stopped.");
    wait(&mut b, 2600);
    assert!(page(&b).starts_with("[LEVEL]"));
    tap(&mut b, Button::Restart);
    tap(&mut b, Button::Main);
    assert!(page(&b).starts_with("[LEVEL]"), "MAIN takes it away");
    // Anything else takes it away and does what it does.
    tap(&mut b, Button::Restart);
    told(&mut b);
    tap(&mut b, Button::Play);
    assert_eq!(told(&mut b), ["stop"]);
    assert!(page(&b).starts_with("[LEVEL]"));
}

/// Every sentence that it can show fits: no line is longer than the display,
/// and no more lines than there are.
#[test]
fn all_that_is_said_fits_on_the_display() {
    let mut b = bench();
    b.arm(0xFFFF);
    tap(&mut b, Button::Rec);
    wait(&mut b, 500);
    let fits = |b: &Bench| {
        let Page::Text { lines, foot } = b.engine.state().page() else { panic!() };
        assert!(lines.iter().chain(&foot).all(|line| line.chars().count() <= 21), "{lines:?}");
        assert!(lines.len() + usize::from(foot.is_some()) <= 7, "{lines:?}");
    };
    fits(&b);
    let mut state = b.engine.state().clone();
    state.question = None;
    state.mikro.message = Some(format!("{} {}", "x".repeat(50), "word ".repeat(60)));
    let Page::Text { lines, .. } = state.page() else { panic!() };
    assert_eq!(lines.len(), 7);
    assert!(lines.iter().all(|line| line.chars().count() <= 21), "{lines:?}");
    assert!(lines[6].ends_with('~'), "what is missing shows");
}

#[test]
fn a_recorder_that_is_looked_for_is_not_asked_to_record() {
    let mut b = Bench::new();
    b.engine.mikro_open(true, Duration::ZERO);
    b.answering = false;
    b.engine.connected(b.now);
    b.run(100);
    assert_eq!(page(&b), "Looking for the\nVS-1680");
    tap(&mut b, Button::Rec);
    assert_eq!(b.engine.state().question, None);
    assert_eq!(message(&b), "The recorder is not connected.");
    assert_eq!(b.engine.state().record, Record::default());
    turn(&mut b, 1);
    assert_eq!(message(&b), "The recorder is not connected.");
    assert_eq!(b.engine.state().strip(track(1))[Param::Level], Value::Unknown);
}
