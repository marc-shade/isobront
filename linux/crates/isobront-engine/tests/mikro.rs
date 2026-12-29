//! A Maschine Mikro as the recorder's remote control. How it is plugged in
//! and what its bytes mean is tested in isobront-link.
mod common;
use common::{Bench, DEVICE};
use isobront_engine::{
    Button, Command, Control, Link, MikroMode, Motion, Note, Page, Pass, PrintPlan, PrintTarget, Record,
    Refusal, SongCommand, State, Touch, Turns, Value, ends,
};
use isobront_proto::*;
use std::{cell::RefCell, time::Duration};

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
    WANTED.set(None);
    b
}

thread_local! {
    /// The page that the display was told to show last, and the question it is about.
    static WANTED: RefCell<Option<(Page, Option<u64>)>> = const { RefCell::new(None) };
}

/// The display shows the page of this moment, as the real one does: it is
/// told a page only when that is another one than before, or when the engine
/// did not take the last one, or asks for the same page once more.
fn draw(b: &mut Bench) {
    if b.engine.mikro_page_again() {
        WANTED.set(None);
    }
    let state = b.engine.state();
    let wanted = Some((state.page(), state.question.as_ref().map(|q| q.number)));
    if WANTED.with_borrow(|shown| *shown == wanted) {
        return;
    }
    b.engine.mikro_draws(b.now);
    let taken = b.engine.mikro_drawn(&wanted.as_ref().unwrap().0, b.now, b.now);
    WANTED.set(wanted.filter(|_| taken));
}

/// The display is told its page once more, as after one that came too late.
fn redraw(b: &mut Bench) {
    WANTED.set(None);
    draw(b);
}

/// Time passes, and the display is drawn as often as the real one.
fn wait(b: &mut Bench, ms: u32) {
    for _ in 0..ms / 10 {
        draw(b);
        b.run(10);
    }
}

/// Time passes until this is so, and not for ever. The display is not drawn.
fn until(b: &mut Bench, so: impl Fn(&Bench) -> bool) {
    for _ in 0..30_000 {
        if so(b) {
            return;
        }
        b.run(1);
    }
    panic!("it did not come to that");
}

/// How often the recorder was asked for the status of its tracks.
fn status_reads(b: &Bench) -> usize {
    b.sent.iter().filter(|(_, m)| m.get(5..9) == Some(&[0x11, 2, 0, 0][..])).count()
}

/// The recorder was asked for the V-Tracks.
fn takes_read(b: &Bench) -> bool {
    let takes = track(1).address(Param::Take).unwrap().bytes();
    b.sent.iter().any(|(_, m)| m.get(5) == Some(&0x11) && m[6..9] == takes)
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

/// The pass that the Tracker's window has ready: to track 1, on this V-Track.
fn target(take: u8) -> PrintTarget {
    let plan = PrintPlan::Mono { track: 0 };
    PrintTarget {
        plan,
        destinations: 1,
        digital: false,
        rate: 44100,
        takes: [take, 0],
        epoch: 1,
        revision: 0,
    }
}

fn cued(words: &str, take: u8) -> Pass {
    Pass::Cued(words.into(), target(take))
}

/// The number of the question that is open.
fn question(b: &Bench) -> u64 {
    b.engine.state().question.as_ref().expect("a question is open").number
}

fn lamp(b: &Bench, button: Button) -> u8 {
    b.engine.mikro_lamps().buttons[Button::ALL.iter().position(|b| *b == button).unwrap()]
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
    _ = b.engine.mikro_drawn(&old, b.now, b.now);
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
    assert_eq!(lamp(&b, Button::Enter), 0, "it would start nothing");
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
    // The pads go on to choose a track, and the knob to turn what it turned.
    for button in [Button::Mute, Button::Solo, Button::F2, Button::F3] {
        tap(&mut b, button);
        assert!(message(&b).starts_with("The recorder is recording."), "{button:?}");
        let mikro = &b.engine.state().mikro;
        assert_eq!((mikro.mode, mikro.turns), (MikroMode::Select, Turns::Level), "{button:?}");
    }
    b.engine.control(Control::Select { strip: Strip::Input(0) }, b.now).unwrap();
    turn(&mut b, 1);
    assert!(message(&b).starts_with("The recorder is recording."), "an input goes to the take");
    assert_eq!(b.registers, before);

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
        Control::Ask,
        Control::Close { question: 1 },
        Control::Select { strip: track(3) },
        Control::Mikro { on: false },
        Control::Mikro { on: true },
        Control::KeyboardChannel { channel: Some(8) },
        Control::KeyboardChannel { channel: None },
    ] {
        b.engine.control(control, b.now).unwrap();
        b.run(1000);
    }
    // A yes from a window is one to the question that is open, and none is.
    let start = Control::Start { question: 1, tracks: 0b101 };
    assert_eq!(b.engine.control(start, b.now), Err(Refusal::NotAsked));
    b.run(1000);
    assert_eq!(told(&mut b), [""; 0]);
}

/// The recorder says nothing when a track is armed at its panel. So a yes
/// counts only after it was asked once more which tracks are armed.
#[test]
fn a_yes_asks_the_recorder_once_more_which_tracks_are_armed() {
    let mut b = bench();
    b.arm(0b1);
    tap(&mut b, Button::Rec);
    wait(&mut b, 500);
    assert!(page(&b).starts_with("Record on track 1?"), "{}", page(&b));
    // Track 2 is armed there now, and nothing was read since.
    change(&mut b, track(2), Param::Status, 2);
    b.sent.clear();
    b.engine.mikro_touched(Touch::Press(Button::Enter), b.now);
    assert_eq!(lamp(&b, Button::Enter), 0, "it was taken, and a second one does nothing");
    wait(&mut b, 100);
    assert_eq!(told(&mut b), [""; 0], "the display named track 1 alone");
    assert!(page(&b).starts_with("Record on tracks 1\nand 2?"), "{}", page(&b));
    wait(&mut b, 400);
    tap(&mut b, Button::Enter);
    assert_eq!(told(&mut b), ["record"]);

    // A recorder that does not say it in time.
    let mut b = bench();
    b.arm(0b1);
    tap(&mut b, Button::Rec);
    wait(&mut b, 500);
    b.answering = false;
    b.sent.clear();
    b.engine.mikro_touched(Touch::Press(Button::Enter), b.now);
    wait(&mut b, 1400);
    assert_eq!(message(&b), "");
    wait(&mut b, 200);
    assert!(message(&b).starts_with("The recorder did not say in time"), "{}", message(&b));
    assert_eq!(told(&mut b), [""; 0]);
}

/// A page that was on its way while the tracks changed, and changed back,
/// says nothing about what is on the display now.
#[test]
fn a_page_that_comes_late_takes_the_yes_away() {
    let mut b = bench();
    b.arm(0b11);
    tap(&mut b, Button::Rec);
    wait(&mut b, 500);
    assert_eq!(lamp(&b, Button::Enter), 31);
    // Track 2 is disarmed, and the display starts to draw that.
    change(&mut b, track(2), Param::Status, 1);
    while b.engine.state().armed() != 0b1 {
        b.run(1);
    }
    let late = b.engine.state().page();
    // It is armed again before the display is done.
    change(&mut b, track(2), Param::Status, 2);
    while b.engine.state().armed() != 0b11 {
        b.run(1);
    }
    assert!(!b.engine.mikro_drawn(&late, b.now, b.now), "the display has to be told its page again");
    assert_eq!(lamp(&b, Button::Enter), 0, "track 1 alone is on the display");
    b.sent.clear();
    b.engine.mikro_touched(Touch::Press(Button::Enter), b.now);
    b.run(100);
    assert_eq!(told(&mut b), [""; 0]);
    assert!(b.engine.state().question.is_some());
    // The page that it was told before is the right one again, and it is
    // not on the display. So it goes there once more.
    redraw(&mut b);
    b.run(250);
    assert_eq!(lamp(&b, Button::Enter), 0, "it is read from the moment it is there");
    wait(&mut b, 150);
    tap(&mut b, Button::Enter);
    assert_eq!(told(&mut b), ["record"]);
}

/// Makes the recorder ready for a mono pass to track 1, and reads that pass
/// as the Tracker's window does.
fn ready(b: &mut Bench) -> PrintTarget {
    let note = Note { start: 0, length: 12, channel: 0, key: 60, velocity: 100 };
    let add = SongCommand::Notes { remove: vec![], add: vec![note] };
    for song in [add, SongCommand::Moves { on: false }, SongCommand::Capture { on: false }] {
        b.engine.command(Command::Song(song), b.now).unwrap();
    }
    b.engine.command(Command::ReadSetup, b.now).unwrap();
    let route = Command::Set { strip: Strip::Input(0), param: Param::Route(0), value: 1 };
    b.engine.command(route, b.now).unwrap();
    b.run(1000);
    b.arm(0b1);
    let state = b.engine.state();
    let rate = state.position.expect("the position is read").sample_rate;
    PrintTarget::read(state, PrintPlan::Mono { track: 0 }, false, rate).unwrap()
}

/// ENTER said yes to a pass. Its window starts it, once and soon.
#[test]
fn the_window_starts_what_enter_said_yes_to_and_nothing_else() {
    let mut b = bench();
    let target = ready(&mut b);
    b.engine.pass(&Pass::Cued("Mono mix to T1".into(), target));
    let yes = |b: &mut Bench| {
        wait(b, 3000);
        tap(b, Button::Rec);
        wait(b, 500);
        b.sent.clear();
        b.engine.mikro_touched(Touch::Press(Button::Enter), b.now);
        b.run(50);
        assert!(b.engine.state().question.as_ref().is_some_and(|q| q.answered));
        question(b)
    };
    // The window has no frame for more than a second.
    let number = yes(&mut b);
    let late = b.now + Duration::from_millis(1000);
    assert_eq!(b.engine.record_pass(target, number, late), Err(Refusal::NotAsked));
    // A no on the Mikro after the yes.
    let number = yes(&mut b);
    tap(&mut b, Button::Main);
    assert_eq!(b.engine.record_pass(target, number, b.now), Err(Refusal::NotAsked));
    // A yes to the question before.
    let before = yes(&mut b);
    tap(&mut b, Button::Main);
    let number = yes(&mut b);
    assert_eq!(b.engine.record_pass(target, before, b.now), Err(Refusal::NotAsked));
    assert_eq!(told(&mut b), [""; 0]);
    b.engine.record_pass(target, number, b.now).unwrap();
    b.run(50);
    assert_eq!(told(&mut b), ["record"]);
    assert_eq!(b.engine.record_pass(target, number, b.now), Err(Refusal::PrintChanged), "once");
}

/// The recorder takes its time to say the tracks. The second that the window
/// has to start the pass runs from the press all the same.
#[test]
fn the_time_to_start_a_pass_runs_from_the_press() {
    for (after, starts) in [(999, true), (1000, false)] {
        let mut b = bench();
        let target = ready(&mut b);
        b.engine.pass(&Pass::Cued("Mono mix to T1".into(), target));
        tap(&mut b, Button::Rec);
        wait(&mut b, 500);
        until(&mut b, |b| !b.engine.busy());
        b.delay = Duration::from_millis(300);
        let pressed = b.now;
        b.engine.mikro_touched(Touch::Press(Button::Enter), pressed);
        b.run(700);
        b.delay = Duration::from_millis(10);
        assert!(b.engine.state().question.as_ref().is_some_and(|q| q.answered), "{after}");
        let number = question(&b);
        let started = b.engine.record_pass(target, number, pressed + Duration::from_millis(after));
        assert_eq!(started.is_ok(), starts, "{after}: {started:?}");
    }
}

/// Steps that wait for the recorder's answer are for the strip and the
/// setting that were chosen when the knob was turned.
#[test]
fn steps_that_wait_move_nothing_else() {
    let mut b = bench();
    b.run(2000); // What was read is too old by now.
    b.engine.mikro_touched(Touch::Turn(3), b.now);
    b.engine.control(Control::Select { strip: Strip::Input(0) }, b.now).unwrap();
    b.run(500);
    let level = |b: &Bench, strip| register(b, strip, Param::Level);
    assert_eq!((level(&b, track(1)), level(&b, Strip::Input(0))), (100, 100));
    // A step for the strip that is chosen now, before the answer came, is
    // not lost with them and not added to them.
    let mut b = bench();
    b.run(2000);
    b.delay = Duration::from_millis(100);
    b.engine.mikro_touched(Touch::Turn(3), b.now);
    b.engine.control(Control::Select { strip: Strip::Input(0) }, b.now).unwrap();
    b.run(50);
    b.engine.mikro_touched(Touch::Turn(1), b.now);
    b.run(600);
    assert_eq!((level(&b, track(1)), level(&b, Strip::Input(0))), (100, 101));

    // The knob's other setting. The step after it asks for its own value.
    let mut b = bench();
    b.run(2000);
    b.engine.mikro_touched(Touch::Turn(3), b.now);
    b.engine.mikro_touched(Touch::Press(Button::F2), b.now);
    b.run(100);
    b.engine.mikro_touched(Touch::Turn(1), b.now);
    b.run(500);
    assert_eq!((level(&b, track(1)), register(&b, track(1), Param::Pan)), (100, 65));

    // And back to the first setting before its answer came: the steps for it
    // ended when the knob was given another setting.
    let mut b = bench();
    b.run(2000);
    b.delay = Duration::from_millis(100);
    b.engine.mikro_touched(Touch::Turn(3), b.now);
    b.engine.mikro_touched(Touch::Press(Button::F2), b.now);
    b.engine.mikro_touched(Touch::Press(Button::F1), b.now);
    b.run(500);
    assert_eq!((level(&b, track(1)), register(&b, track(1), Param::Pan)), (100, 64));

    // How quickly it was turned says nothing about the next strip.
    let mut b = bench();
    b.engine.mikro_touched(Touch::Turn(1), b.now);
    b.run(5);
    b.engine.control(Control::Select { strip: track(2) }, b.now).unwrap();
    b.run(5);
    b.engine.mikro_touched(Touch::Turn(1), b.now);
    b.run(500);
    assert_eq!(level(&b, track(2)), 101, "one step, counted once");
}

/// What the knob set itself it knows only for as long as it turns on. After
/// a pause the recorder is asked again: someone can have moved it there.
#[test]
fn after_a_pause_the_knob_asks_again_for_the_value() {
    let mut b = bench();
    turn(&mut b, 1);
    b.run(100);
    assert_eq!(register(&b, track(1), Param::Level), 101);
    turn(&mut b, 1);
    b.run(100);
    assert_eq!(register(&b, track(1), Param::Level), 102, "it goes on while it turns");
    change(&mut b, track(1), Param::Level, 40);
    b.run(300);
    b.engine.mikro_touched(Touch::Turn(1), b.now);
    b.run(200);
    assert_eq!(register(&b, track(1), Param::Level), 41, "not 103");
}

/// A quarter of a second after its last step the knob does not go on from
/// its own value any more, also when nothing has read the value since.
#[test]
fn the_knob_trusts_its_own_value_for_a_quarter_of_a_second() {
    let mut b = bench();
    turn(&mut b, 1);
    b.run(100);
    turn(&mut b, 1);
    assert_eq!(register(&b, track(1), Param::Level), 102);
    change(&mut b, track(1), Param::Level, 40);
    b.run(220);
    let shown = b.engine.state().strip(track(1))[Param::Level].get();
    assert_eq!(shown, Some(102), "nobody has read it since");
    b.engine.mikro_touched(Touch::Turn(1), b.now);
    b.run(200);
    assert_eq!(register(&b, track(1), Param::Level), 41, "not 103");
}

/// The value that they waited for is asked for no more while it records.
#[test]
fn steps_that_wait_are_dropped_when_the_recording_begins() {
    let mut b = bench();
    b.arm(0b100);
    b.run(2000);
    change(&mut b, track(1), Param::Level, 40);
    b.answering = false;
    b.engine.mikro_touched(Touch::Turn(5), b.now);
    b.run(20);
    b.engine.command(Command::Record { tracks: 0b100 }, b.now).unwrap();
    // PLAY at the recorder: anything that it says lets the knob go on.
    b.engine.receive(&[0xF0, 0x7F, 0x7F, 6, 3, 0xF7], b.now);
    b.answering = true;
    b.speed = PLAYS;
    b.run(1500);
    assert!(b.engine.state().record.is_on());
    assert_eq!(register(&b, track(1), Param::Level), 40, "nobody read the value that they were for");

    // The answer that they waited for comes, a moment after it began.
    let mut b = bench();
    b.arm(0b100);
    b.run(2000);
    change(&mut b, track(1), Param::Level, 40);
    b.delay = Duration::from_millis(100);
    b.engine.mikro_touched(Touch::Turn(5), b.now);
    b.run(20);
    b.delay = Duration::from_millis(10);
    b.engine.command(Command::Record { tracks: 0b100 }, b.now).unwrap();
    b.engine.receive(&[0xF0, 0x7F, 0x7F, 6, 3, 0xF7], b.now);
    b.speed = PLAYS;
    b.run(1500);
    assert!(b.engine.state().record.is_on());
    assert_eq!(b.engine.state().strip(track(1))[Param::Level].get(), Some(40), "the answer came");
    assert_eq!(register(&b, track(1), Param::Level), 40, "and the steps from before the take moved nothing");
    // The knob goes on from there.
    turn(&mut b, 2);
    b.run(200);
    assert_eq!(register(&b, track(1), Param::Level), 42);
}

#[test]
fn a_mode_from_before_the_take_changes_nothing_during_it() {
    let mut b = bench();
    tap(&mut b, Button::Mute);
    tap(&mut b, Button::F2);
    records(&mut b);
    let before = b.registers.clone();
    strike(&mut b, 5);
    assert!(message(&b).starts_with("The recorder is recording."));
    assert_eq!(b.registers, before);
    // What is on still shows. The others do nothing now and are dark.
    let lamps = |b: &Bench, buttons: [Button; 3]| buttons.map(|button| lamp(b, button));
    assert_eq!(lamps(&b, [Button::Mute, Button::Solo, Button::Select]), [31, 0, 3]);
    assert_eq!(lamps(&b, [Button::F1, Button::F2, Button::F3]), [0, 31, 0]);
    tap(&mut b, Button::Select);
    strike(&mut b, 5);
    assert_eq!(b.engine.state().selected, track(5));
    assert_eq!(lamps(&b, [Button::Mute, Button::Solo, Button::Select]), [0, 0, 31]);
}

/// Storing a locator moves nothing, so the recorder still winds for the
/// button that is held.
#[test]
fn a_locator_that_is_stored_meanwhile_does_not_keep_it_winding() {
    let mut b = bench();
    touch(&mut b, Touch::Press(Button::Ahead));
    b.engine.command(Command::Transport { action: Mmc::Store(2), confirmed: true }, b.now).unwrap();
    b.run(50);
    told(&mut b);
    touch(&mut b, Touch::Release(Button::Ahead));
    assert_eq!(told(&mut b), ["stop"]);
}

/// Nobody remembers after these that a wind button is held, so letting go
/// of it would stop nothing.
#[test]
fn it_is_told_to_stop_winding_before_what_is_held_is_forgotten() {
    let mut b = bench();
    touch(&mut b, Touch::Press(Button::Ahead));
    told(&mut b);
    b.answering = false;
    until(&mut b, |b| b.engine.state().link == Link::Silent);
    // Whoever looks for the recorder on another port next does not wait for it.
    let last = b.sent.last().map(|(at, message)| (*at, &message[..]));
    assert_eq!(last, Some((b.now, &[0xF0, 0x7F, DEVICE, 6, 1, 0xF7][..])), "at once");
    assert_eq!(told(&mut b), ["stop"], "it may still hear");
    touch(&mut b, Touch::Release(Button::Ahead));
    assert_eq!(told(&mut b), [""; 0], "once");

    // Asked twice who it is, before anything was sent.
    for times in [1, 2] {
        let mut b = bench();
        touch(&mut b, Touch::Press(Button::Back));
        told(&mut b);
        for _ in 0..times {
            b.engine.command(Command::Identify, b.now).unwrap();
        }
        b.run(50);
        assert_eq!(told(&mut b), ["stop"], "{times}");
        b.run(2000);
        touch(&mut b, Touch::Release(Button::Back));
        assert_eq!(told(&mut b), [""; 0], "once");
    }

    // Another song is opened on the recorder.
    let mut b = bench();
    touch(&mut b, Touch::Press(Button::Ahead));
    told(&mut b);
    b.registers.insert([1, 0, 0], b'X');
    b.engine.command(Command::ReadSong, b.now).unwrap();
    until(&mut b, |b| b.engine.state().song.as_ref().is_some_and(|name| name.starts_with('X')));
    b.run(50);
    assert_eq!(told(&mut b), ["stop"]);
    touch(&mut b, Touch::Release(Button::Ahead));
    assert_eq!(told(&mut b), [""; 0], "once");
}

/// A wind that someone else ended is not the Mikro's to end any more.
#[test]
fn a_wind_that_was_ended_elsewhere_is_not_ended_again() {
    // Stop at the recorder itself while the arrow is held. It played before.
    let mut b = bench();
    plays(&mut b);
    touch(&mut b, Touch::Press(Button::Ahead));
    assert_eq!(told(&mut b), ["forward"]);
    wait(&mut b, 1000);
    b.engine.receive(&[0xF0, 0x7F, 0x7F, 6, 1, 0xF7], b.now);
    b.speed = 0.0;
    wait(&mut b, 100);
    touch(&mut b, Touch::Release(Button::Ahead));
    assert_eq!(told(&mut b), [""; 0], "the recorder was stopped by hand, and stays so");

    // Stop from a window, and then a recording, while the arrow is still held.
    let mut b = bench();
    b.arm(0b1);
    touch(&mut b, Touch::Press(Button::Ahead));
    let stop = Command::Transport { action: Mmc::Stop, confirmed: false };
    b.engine.command(stop, b.now).unwrap();
    b.run(1500);
    b.engine.command(Command::ReadTracks, b.now).unwrap();
    b.run(100);
    b.engine.command(Command::Record { tracks: 1 }, b.now).unwrap();
    plays(&mut b);
    assert!(b.engine.state().record.is_on());
    // The window looks for the recorder again. No Stop is owed to it.
    b.engine.command(Command::Identify, b.now).unwrap();
    b.run(100);
    assert_eq!(told(&mut b), [""; 0], "the take goes on");
}

/// What the recorder says of its transport right after the Mikro's own
/// command is that command coming back. The wind is still the Mikro's, and
/// letting go ends it.
#[test]
fn the_recorders_word_on_the_mikros_own_wind_does_not_end_it() {
    let mut b = bench();
    plays(&mut b);
    touch(&mut b, Touch::Press(Button::Ahead));
    assert_eq!(told(&mut b), ["forward"]);
    // Its clock stops for the wind: MIDI Stop, a moment after the command.
    b.engine.receive(&[0xFC], b.now);
    wait(&mut b, 1000);
    touch(&mut b, Touch::Release(Button::Ahead));
    assert_eq!(told(&mut b), ["play"], "it played before, and goes on");
}

/// Touches can wait in a queue. They come all at once then, and were slow.
#[test]
fn how_quickly_the_knob_turned_is_told_from_when_it_was_touched() {
    let mut b = bench();
    tap(&mut b, Button::F3);
    b.run(300);
    for step in 0..5 {
        let at = b.now - Duration::from_millis(300 - 60 * step);
        b.engine.mikro_touched_at(Touch::Turn(1), at, b.now);
    }
    b.run(600);
    assert_eq!(register(&b, track(1), FX1), 5);
}

/// The release of a button can be among reports that were lost. Then the
/// button would be held for ever.
#[test]
fn after_lost_reports_nothing_counts_as_held() {
    let mut b = bench();
    plays(&mut b);
    touch(&mut b, Touch::Press(Button::Ahead));
    assert_eq!(told(&mut b), ["forward"]);
    b.engine.mikro_let_go(b.now);
    b.run(50);
    assert_eq!(told(&mut b), ["play"], "it goes on as before it wound");
    touch(&mut b, Touch::Release(Button::Ahead));
    assert_eq!(told(&mut b), [""; 0], "once");

    // REC was held to arm tracks, and SHIFT for small steps.
    let mut b = bench();
    b.arm(0b100);
    touch(&mut b, Touch::Press(Button::Rec));
    touch(&mut b, Touch::Press(Button::Shift));
    let mikro = &b.engine.state().mikro;
    assert!(mikro.arming && mikro.shift);
    b.engine.mikro_let_go(b.now);
    let mikro = &b.engine.state().mikro;
    assert!(!mikro.arming && !mikro.shift);
    strike(&mut b, 5);
    assert_eq!(register(&b, track(5), Param::Status), 1, "the pad arms nothing any more");
    assert_eq!(b.engine.state().selected, track(5), "it chooses, as without REC");
    touch(&mut b, Touch::Release(Button::Rec));
    wait(&mut b, 500);
    assert_eq!(b.engine.state().question, None, "and that release asks nothing");
    assert!(b.engine.state().mikro.open, "it is still there");
}

/// A window shows the strip that was chosen last, by anyone. It tells a new
/// choice by this number, also when the strip is the one that it saw before.
#[test]
fn every_choice_of_a_strip_counts() {
    let mut b = bench();
    let chosen = |b: &Bench| (b.engine.state().selected, b.engine.state().chosen);
    let before = b.engine.state().chosen;
    b.engine.control(Control::Select { strip: track(4) }, b.now).unwrap();
    assert_eq!(chosen(&b), (track(4), before + 1));
    tap(&mut b, Button::Next);
    assert_eq!(chosen(&b), (track(5), before + 2));
    tap(&mut b, Button::Previous);
    assert_eq!(chosen(&b), (track(4), before + 3), "back where it was is a choice too");
    strike(&mut b, 9);
    assert_eq!(chosen(&b), (track(9), before + 4));
    b.engine.control(Control::Select { strip: track(9) }, b.now).unwrap();
    assert_eq!(chosen(&b), (track(9), before + 5), "and so is the same one again");
    // One that there is not is no choice.
    assert_eq!(
        b.engine.control(Control::Select { strip: Strip::Input(40) }, b.now),
        Err(Refusal::OutOfRange)
    );
    assert_eq!(chosen(&b), (track(9), before + 5));
    // A cable that was pulled out starts the count nowhere new.
    b.engine.lost("The cable is out.");
    assert_eq!(chosen(&b), (track(9), before + 5));
}

/// While the display changes, nobody can say what is on it.
#[test]
fn a_display_that_begins_to_change_names_nothing() {
    let mut b = bench();
    b.arm(0b1);
    tap(&mut b, Button::Rec);
    wait(&mut b, 500);
    assert_eq!(lamp(&b, Button::Enter), 31);
    b.engine.mikro_draws(b.now);
    assert_eq!(lamp(&b, Button::Enter), 0);
    b.sent.clear();
    b.engine.mikro_touched(Touch::Press(Button::Enter), b.now);
    b.run(200);
    assert_eq!(told(&mut b), [""; 0]);
    assert!(b.engine.state().question.is_some());
    // The same page is there again, and is given the time to be read again.
    redraw(&mut b);
    b.run(250);
    assert_eq!(lamp(&b, Button::Enter), 0);
    b.run(100);
    assert_eq!(lamp(&b, Button::Enter), 31);
    tap(&mut b, Button::Enter);
    assert_eq!(told(&mut b), ["record"]);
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

    b.engine.pass(&cued("Mono mix to T1", 0));
    tap(&mut b, Button::Rec);
    wait(&mut b, 500);
    assert!(page(&b).starts_with("Record on track 1?\nMono mix to T1"), "{}", page(&b));
    tap(&mut b, Button::Enter);
    assert!(b.engine.state().question.as_ref().unwrap().answered);
    assert_eq!(told(&mut b), [""; 0], "the window starts it with its audio");
    // A second ENTER gives it no more time.
    wait(&mut b, 500);
    assert_eq!(lamp(&b, Button::Enter), 0);
    tap(&mut b, Button::Enter);
    wait(&mut b, 500);
    assert_eq!(b.engine.state().question, None);
    assert!(message(&b).starts_with("The window did not start the Tracker pass."));

    // The window could not start it and says no.
    tap(&mut b, Button::Rec);
    wait(&mut b, 500);
    tap(&mut b, Button::Enter);
    let number = question(&b);
    b.engine.control(Control::Close { question: number }, b.now).unwrap();
    assert!(message(&b).starts_with("The Tracker pass did not start."));

    // Another pass than the one on the display. The question was about the
    // one before: it says so, and nobody can say yes to it.
    wait(&mut b, 3000);
    tap(&mut b, Button::Rec);
    wait(&mut b, 500);
    assert_eq!(lamp(&b, Button::Enter), 31);
    b.engine.pass(&cued("Stereo mix to T1 + T2", 0));
    let open = b.engine.state().question.clone().expect("its window can still show why");
    assert_eq!(open.held.as_deref(), Some("The Tracker pass changed. Ask again."));
    draw(&mut b);
    wait(&mut b, 500);
    assert_eq!(lamp(&b, Button::Enter), 0);
    tap(&mut b, Button::Enter);
    assert_eq!(b.engine.state().question, None);
    assert!(message(&b).starts_with("The Tracker pass changed."));
    assert_eq!(told(&mut b), [""; 0]);

    // The same words, and another V-Track behind them.
    wait(&mut b, 3000);
    tap(&mut b, Button::Rec);
    wait(&mut b, 500);
    b.engine.pass(&cued("Stereo mix to T1 + T2", 1));
    let open = b.engine.state().question.clone().expect("its window can still show why");
    assert_eq!(open.held.as_deref(), Some("The Tracker pass changed. Ask again."));
    // A window's yes to it is none, and ends it.
    let yes = Control::Start { question: open.number, tracks: 0b1 };
    assert_eq!(b.engine.control(yes, b.now), Err(Refusal::PrintChanged));
    assert_eq!(b.engine.state().question, None);
    assert!(message(&b).starts_with("The Tracker pass changed."));
    assert_eq!(told(&mut b), [""; 0]);

    // The pass that it was asked about is cued again before anybody answers.
    wait(&mut b, 3000);
    tap(&mut b, Button::Rec);
    wait(&mut b, 500);
    b.engine.pass(&cued("Stereo mix to T1 + T2", 0));
    assert!(b.engine.state().question.as_ref().is_some_and(|q| q.held.is_some()));
    b.engine.pass(&cued("Stereo mix to T1 + T2", 1));
    assert_eq!(b.engine.state().question.as_ref().map(|q| q.held.clone()), Some(None));
    tap(&mut b, Button::Main);
    assert_eq!(b.engine.state().question, None);

    // It becomes another one after the yes, before its window started it.
    wait(&mut b, 3000);
    tap(&mut b, Button::Rec);
    wait(&mut b, 500);
    b.engine.mikro_touched(Touch::Press(Button::Enter), b.now);
    b.run(50);
    assert!(b.engine.state().question.as_ref().unwrap().answered);
    b.engine.pass(&cued("Stereo mix to T1 + T2", 0));
    assert_eq!(b.engine.state().question, None, "the yes was to the pass as it was");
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

    // One that is pulled out takes the window's question with it too: its
    // display showed it.
    b.engine.mikro_open(true, b.now);
    b.engine.control(Control::Ask, b.now).unwrap();
    b.engine.mikro_open(false, b.now);
    assert_eq!(b.engine.state().question, None);
    // Without one the question is the window's alone, and one that is
    // plugged in then shows it.
    b.engine.control(Control::Ask, b.now).unwrap();
    b.engine.mikro_open(false, b.now);
    assert!(b.engine.state().question.is_some(), "none was there to go away");
    b.engine.mikro_open(true, b.now);
    assert!(b.engine.state().question.is_some(), "plugging one in takes nothing away");
}

#[test]
fn the_lamps_show_what_a_press_would_find() {
    let mut b = bench();
    b.arm(0b100);
    let warm = |b: &Bench| b.engine.mikro_lamps().warm;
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
    assert_eq!(lamp(&b, Button::Enter), 0, "nobody has read the tracks yet, and it would not count");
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

/// Touches can wait in a queue. ENTER counts as things were when it was
/// pressed, and the time for the recorder's answer runs from then.
#[test]
fn enter_counts_as_things_were_when_it_was_pressed() {
    let mut b = bench();
    b.arm(0b1);
    tap(&mut b, Button::Rec);
    wait(&mut b, 100);
    let early = b.now;
    wait(&mut b, 400);
    assert_eq!(lamp(&b, Button::Enter), 31);
    b.sent.clear();
    b.engine.mikro_touched_at(Touch::Press(Button::Enter), early, b.now);
    b.run(100);
    assert_eq!(told(&mut b), [""; 0], "nobody had read the tracks when it was pressed");
    assert_eq!(b.engine.state().question.as_ref().map(|q| q.checking), Some(false));

    // Pressed when it counted, and looked at too late for an answer in time.
    let pressed = b.now;
    b.run(1500);
    b.engine.mikro_touched_at(Touch::Press(Button::Enter), pressed, b.now);
    b.run(100);
    assert_eq!(told(&mut b), [""; 0]);
    assert!(message(&b).starts_with("The recorder did not say in time"), "{}", message(&b));

    // Looked at a little late.
    wait(&mut b, 3000);
    let pressed = b.now;
    b.run(200);
    b.engine.mikro_touched_at(Touch::Press(Button::Enter), pressed, b.now);
    b.run(100);
    assert_eq!(told(&mut b), ["record"]);
}

/// The display's thread says when a page went to the display. The page is
/// read from then on, not from when the engine heard of it.
#[test]
fn a_page_counts_from_when_it_stood_on_the_display() {
    let mut b = bench();
    b.arm(0b1);
    b.engine.mikro_touched(Touch::Press(Button::Rec), b.now);
    b.engine.mikro_touched(Touch::Release(Button::Rec), b.now);
    b.run(200);
    b.engine.mikro_draws(b.now);
    let drawn = b.now;
    // The engine hears of the page a quarter of a second after that.
    b.run(250);
    let page = b.engine.state().page();
    assert!(b.engine.mikro_drawn(&page, drawn, b.now));
    b.run(100);
    let pressed = b.now;
    b.run(20);
    b.sent.clear();
    b.engine.mikro_touched_at(Touch::Press(Button::Enter), pressed, b.now);
    b.run(100);
    assert_eq!(told(&mut b), ["record"], "it stood there for 350 ms when ENTER was pressed");
}

/// A read of the tracks that is repeated can be answered by the late answer
/// to its first try. That says nothing to an ENTER from before the repeat.
#[test]
fn the_late_answer_to_a_repeated_read_is_none_to_an_older_enter() {
    let mut b = bench();
    b.arm(0b1);
    tap(&mut b, Button::Rec);
    wait(&mut b, 400);
    until(&mut b, |b| !b.engine.busy());
    // The tracks are read, and the answers take longer than anyone waits.
    b.sent.clear();
    b.engine.command(Command::ReadTracks, b.now).unwrap();
    until(&mut b, takes_read);
    b.delay = Duration::from_millis(1550);
    until(&mut b, |b| status_reads(b) == 1);
    // Someone arms track 2 on the recorder. Then the read is repeated, and
    // the answer to that comes after the late one.
    change(&mut b, track(2), Param::Status, 2);
    b.delay = Duration::from_millis(60);
    until(&mut b, |b| status_reads(b) == 2);
    b.delay = Duration::from_millis(10);
    let repeated = b.now;
    b.run(20);
    // ENTER from a moment before the repeat, looked at only now.
    b.engine.mikro_touched_at(Touch::Press(Button::Enter), repeated - Duration::from_millis(50), b.now);
    assert_eq!(b.engine.state().question.as_ref().map(|q| q.checking), Some(true));
    b.run(300);
    assert_eq!(told(&mut b), [""; 0], "the answer to the first try named track 1 alone");
    assert_eq!(b.engine.state().armed(), 0b11);
    assert!(b.engine.state().notice.starts_with("Other tracks are armed now"), "{}", b.engine.state().notice);
}

/// A press that took the yes back can be among reports that were lost.
#[test]
fn after_lost_reports_a_yes_from_the_mikro_does_not_count() {
    let mut b = bench();
    b.arm(0b1);
    tap(&mut b, Button::Rec);
    wait(&mut b, 500);
    b.delay = Duration::from_millis(200);
    b.sent.clear();
    b.engine.mikro_touched(Touch::Press(Button::Enter), b.now);
    b.run(50);
    b.engine.mikro_let_go(b.now);
    b.run(500);
    assert_eq!(told(&mut b), [""; 0]);
    assert!(message(&b).starts_with("The Mikro's reports were lost."), "{}", message(&b));
    assert_eq!(b.engine.state().question.as_ref().map(|q| q.checking), Some(false), "it can be asked again");

    // A yes in a window is none of the Mikro's.
    b.delay = Duration::from_millis(10);
    wait(&mut b, 3000);
    b.delay = Duration::from_millis(200);
    let start = Control::Start { question: question(&b), tracks: 1 };
    b.engine.control(start, b.now).unwrap();
    b.run(50);
    b.engine.mikro_let_go(b.now);
    b.run(500);
    assert_eq!(told(&mut b), ["record"]);

    // A pass that ENTER said yes to, and that its window has not started yet.
    let mut b = bench();
    b.arm(0b1);
    b.engine.pass(&cued("Mono mix to T1", 0));
    tap(&mut b, Button::Rec);
    wait(&mut b, 500);
    b.engine.mikro_touched(Touch::Press(Button::Enter), b.now);
    b.run(100);
    assert!(b.engine.state().question.as_ref().unwrap().answered);
    b.engine.mikro_let_go(b.now);
    assert_eq!(b.engine.state().question, None);
    assert!(message(&b).starts_with("The Mikro's reports were lost."), "{}", message(&b));
}

/// After lost reports a button that is still down is told as pressed once
/// more. So ENTER says yes only to what stood there for a moment since then.
#[test]
fn after_lost_reports_enter_counts_only_after_a_moment() {
    let mut b = bench();
    b.arm(0b1);
    tap(&mut b, Button::Rec);
    wait(&mut b, 500);
    b.engine.mikro_let_go(b.now);
    wait(&mut b, 250);
    b.sent.clear();
    touch(&mut b, Touch::Press(Button::Enter));
    wait(&mut b, 500);
    assert_eq!(told(&mut b), [""; 0]);
    assert_eq!(b.engine.state().question.as_ref().map(|q| q.checking), Some(false), "it still asks");

    // The page is the same, so the display was not told anything again.
    touch(&mut b, Touch::Release(Button::Enter));
    touch(&mut b, Touch::Press(Button::Enter));
    wait(&mut b, 500);
    assert_eq!(told(&mut b), ["record"]);
}

/// ENTER is lit only where it would start something, and the display says
/// what is in the way.
#[test]
fn enter_is_lit_only_where_it_would_start_something() {
    // The window with the Tracker's audio cannot start now. Another window asked.
    let mut b = bench();
    b.arm(0b1);
    b.engine.pass(&Pass::Held("Stop local audio first.".into()));
    b.engine.control(Control::Ask, b.now).unwrap();
    wait(&mut b, 500);
    let shown = page(&b);
    assert!(shown.starts_with("Record on track 1?\nStop local audio\nfirst."), "{shown}");
    assert!(!shown.contains("ENTER"), "{shown}");
    assert_eq!(lamp(&b, Button::Enter), 0);
    b.sent.clear();
    b.engine.mikro_touched(Touch::Press(Button::Enter), b.now);
    assert_eq!(message(&b), "Stop local audio first.");
    assert!(b.engine.state().question.is_some(), "it waits");

    // The pass is ready now. Nobody has read on the display what it is.
    wait(&mut b, 3000);
    let number = question(&b);
    b.engine.pass(&cued("Mono mix to T1", 0));
    assert_eq!(question(&b), number, "the same question");
    assert_eq!(lamp(&b, Button::Enter), 0);
    b.engine.mikro_touched(Touch::Press(Button::Enter), b.now);
    b.run(100);
    let open = b.engine.state().question.clone().unwrap();
    assert!(!open.answered && !open.checking, "a yes to a pass that was not on the display");
    wait(&mut b, 200);
    assert!(page(&b).starts_with("Record on track 1?\nMono mix to T1"), "{}", page(&b));
    assert_eq!(lamp(&b, Button::Enter), 0, "nobody reads that fast");
    wait(&mut b, 200);
    assert_eq!(lamp(&b, Button::Enter), 31);
    b.engine.mikro_touched(Touch::Press(Button::Enter), b.now);
    b.run(100);
    assert!(b.engine.state().question.as_ref().unwrap().answered);
    assert_eq!(told(&mut b), [""; 0], "its window starts it");

    // A pass to track 1, and track 2 is armed too.
    let mut b = bench();
    b.arm(0b11);
    b.engine.pass(&cued("Mono mix to T1", 0));
    tap(&mut b, Button::Rec);
    wait(&mut b, 500);
    let shown = page(&b);
    assert!(shown.contains("The armed tracks are\nnot those of the\nTracker pass."), "{shown}");
    assert!(!shown.contains("ENTER"), "{shown}");
    assert_eq!(lamp(&b, Button::Enter), 0);
    b.sent.clear();
    b.engine.mikro_touched(Touch::Press(Button::Enter), b.now);
    b.run(100);
    assert_eq!(message(&b), "The armed tracks are not those of the Tracker pass.");
    let open = b.engine.state().question.clone().unwrap();
    assert!(!open.answered && !open.checking);
    assert_eq!(told(&mut b), [""; 0]);
}

/// The recorder began to record by itself, and nothing has looked at the
/// question since. PLAY and REC on the Mikro end that take all the same.
#[test]
fn a_take_that_began_at_the_recorder_is_ended_past_the_question() {
    for (button, does) in [(Button::Play, "stop"), (Button::Rec, "punch out")] {
        let mut b = bench();
        b.arm(0b1);
        tap(&mut b, Button::Rec);
        wait(&mut b, 500);
        assert!(b.engine.state().question.is_some());
        b.sent.clear();
        // REC and PLAY at the recorder, and the press here, before anything else.
        for code in [6, 3] {
            b.engine.receive(&[0xF0, 0x7F, 0x7F, 6, code, 0xF7], b.now);
        }
        b.engine.mikro_touched(Touch::Press(button), b.now);
        b.run(50);
        assert_eq!(told(&mut b), [does], "{button:?}");
        assert_eq!(b.engine.state().question, None, "{button:?}");
    }
}

/// The answer that the steps waited for is the first thing that the
/// recorder says after the recording began. They move nothing.
#[test]
fn steps_that_wait_move_nothing_when_their_answer_is_the_first_word_of_the_take() {
    let mut b = bench();
    b.arm(0b100);
    b.run(2000);
    change(&mut b, track(1), Param::Level, 40);
    until(&mut b, |b| !b.engine.busy());
    b.delay = Duration::from_millis(100);
    b.engine.mikro_touched(Touch::Turn(5), b.now);
    b.run(20);
    b.delay = Duration::from_millis(10);
    b.sent.clear();
    b.engine.command(Command::Record { tracks: 0b100 }, b.now).unwrap();
    until(&mut b, |b| b.engine.state().strip(track(1))[Param::Level].get() == Some(40));
    // Nothing else was asked since the Record, so nothing else was said.
    let asked = b.sent.iter().filter(|(_, m)| m.starts_with(&[0xF0, 0x41])).count();
    assert_eq!(asked, 0, "{:02X?}", b.sent);
    b.speed = PLAYS;
    b.run(1500);
    assert!(b.engine.state().record.is_on());
    assert_eq!(register(&b, track(1), Param::Level), 40, "the steps from before the take moved nothing");
}

/// The page of a question went to the display, and the engine hears of that
/// late. Meanwhile the question was closed and asked again for the same
/// tracks. The page is the same, and nobody read it for a question that was
/// not asked yet.
#[test]
fn a_page_counts_for_a_question_from_when_that_was_asked() {
    let mut b = bench();
    b.arm(0b1);
    b.engine.mikro_touched(Touch::Press(Button::Rec), b.now);
    b.engine.mikro_touched(Touch::Release(Button::Rec), b.now);
    b.run(200);
    b.engine.mikro_draws(b.now);
    let (drawn, shown) = (b.now, b.engine.state().page());
    b.run(330);
    // A window closes the question and asks again. ENTER is pressed then.
    let close = Control::Close { question: question(&b) };
    b.engine.control(close, b.now).unwrap();
    b.engine.control(Control::Ask, b.now).unwrap();
    let pressed = b.now;
    b.run(70);
    assert_eq!(b.engine.state().page(), shown, "the same page");
    assert!(b.engine.mikro_drawn(&shown, drawn, b.now));
    b.sent.clear();
    b.engine.mikro_touched_at(Touch::Press(Button::Enter), pressed, b.now);
    b.run(200);
    assert_eq!(told(&mut b), [""; 0], "however long its page stood there for the one before");
    assert_eq!(b.engine.state().question.as_ref().map(|q| q.checking), Some(false));
    // From when it was asked, it is read as any other.
    b.run(100);
    b.engine.mikro_touched(Touch::Press(Button::Enter), b.now);
    b.run(200);
    assert_eq!(told(&mut b), ["record"]);
}

/// ENTER was down before there was a question, and reports were lost while
/// it stayed down. Whatever else the hands do then tells it as pressed once
/// more, as old as the loss. That is no yes, however long the question
/// stands there by now: it has to be let go and pressed. Its lamp is dark
/// for as long as nobody knows whether it is up.
#[test]
fn an_enter_that_is_found_down_after_lost_reports_is_no_yes() {
    let mut b = bench();
    b.arm(0b1);
    touch(&mut b, Touch::Press(Button::Enter));
    let lost = b.now;
    b.engine.mikro_let_go(b.now);
    b.engine.control(Control::Ask, b.now).unwrap();
    wait(&mut b, 600);
    assert_eq!(lamp(&b, Button::Enter), 31, "a new press would count");
    b.engine.mikro_knows_enter(false);
    assert_eq!(lamp(&b, Button::Enter), 0, "it is not lit for a press that cannot count");
    b.sent.clear();
    b.engine.mikro_touched_at(Touch::Press(Button::Enter), lost, b.now);
    wait(&mut b, 300);
    assert_eq!(told(&mut b), [""; 0]);
    assert_eq!(b.engine.state().question.as_ref().map(|q| q.checking), Some(false), "it still asks");
    assert_eq!(message(&b), "", "nobody pressed anything");
    b.engine.mikro_knows_enter(true);
    assert_eq!(lamp(&b, Button::Enter), 31);
    touch(&mut b, Touch::Release(Button::Enter));
    touch(&mut b, Touch::Press(Button::Enter));
    wait(&mut b, 300);
    assert_eq!(told(&mut b), ["record"]);
}

/// Reports were lost while ENTER was up. Its next press is a new one. It
/// counts once the question stood there for a moment since the loss, and
/// nothing has to be let go first.
#[test]
fn after_lost_reports_a_new_press_of_enter_counts() {
    let mut b = bench();
    b.arm(0b1);
    tap(&mut b, Button::Rec);
    wait(&mut b, 500);
    b.engine.mikro_let_go(b.now);
    wait(&mut b, 400);
    assert_eq!(lamp(&b, Button::Enter), 31);
    b.sent.clear();
    touch(&mut b, Touch::Press(Button::Enter));
    wait(&mut b, 300);
    assert_eq!(told(&mut b), ["record"]);
}

/// ENTER was pressed, and before anyone looked at that, Stop came from a
/// window. The press is from before the Stop, so it starts nothing.
#[test]
fn an_enter_from_before_a_stop_is_no_yes_after_it() {
    let mut b = bench();
    b.arm(0b1);
    tap(&mut b, Button::Rec);
    wait(&mut b, 500);
    let pressed = b.now;
    b.run(5);
    b.sent.clear();
    let stop = Command::Transport { action: Mmc::Stop, confirmed: false };
    b.engine.command(stop, b.now).unwrap();
    b.run(5);
    b.engine.mikro_touched_at(Touch::Press(Button::Enter), pressed, b.now);
    b.run(300);
    assert_eq!(told(&mut b), ["stop"]);
    assert!(message(&b).starts_with("Stop came after ENTER."), "{}", message(&b));
    assert!(b.engine.state().question.is_some(), "it can be answered again");
    // A press after the Stop is a yes as any other.
    b.engine.mikro_touched(Touch::Press(Button::Enter), b.now);
    b.run(300);
    assert_eq!(told(&mut b), ["record"]);
}

/// ENTER was pressed a moment before the question's time was over, and is
/// looked at a moment after it. That was an answer in time. One that was
/// pressed when the time was over is none.
#[test]
fn an_enter_from_before_the_end_of_the_question_is_an_answer() {
    for (late, counts) in [(0, true), (10, false)] {
        let mut b = bench();
        b.arm(0b1);
        b.engine.mikro_touched(Touch::Press(Button::Rec), b.now);
        b.engine.mikro_touched(Touch::Release(Button::Rec), b.now);
        wait(&mut b, 29_990);
        assert!(b.engine.state().question.is_some(), "{late}");
        let pressed = b.now + Duration::from_millis(late);
        b.now += Duration::from_millis(20);
        b.sent.clear();
        b.engine.mikro_touched_at(Touch::Press(Button::Enter), pressed, b.now);
        b.run(100);
        assert_eq!(told(&mut b), if counts { vec!["record"] } else { vec![] }, "{late}");
    }
}

/// A Record that was taken back was never sent, so the recorder still winds
/// for the arrow that is held. Letting go ends that.
#[test]
fn a_record_that_was_taken_back_leaves_the_wind_to_the_arrow() {
    let mut b = bench();
    b.arm(0b1);
    touch(&mut b, Touch::Press(Button::Ahead));
    assert_eq!(told(&mut b), ["forward"]);
    b.engine.command(Command::Record { tracks: 1 }, b.now).unwrap();
    // Track 2 is armed on the recorder before the Record goes out.
    let (channel, cc) = track(2).cc(Param::Status).unwrap();
    b.engine.receive(&[0xB0 | channel, cc, TrackStatus::Arm.to_cc()], b.now);
    wait(&mut b, 100);
    assert_eq!(told(&mut b), [""; 0], "the Record was not sent");
    touch(&mut b, Touch::Release(Button::Ahead));
    assert_eq!(told(&mut b), ["stop"]);
}

/// The arrow was let go, and what ends the wind waits to be sent when a
/// window looks for the recorder again. What waits is forgotten with that.
/// The recorder would wind on, so it is told to stop. A punch out that
/// waits is owed to it too.
#[test]
fn what_ends_a_wind_or_a_take_is_still_sent_when_the_recorder_is_looked_for() {
    let mut b = bench();
    plays(&mut b);
    touch(&mut b, Touch::Press(Button::Ahead));
    assert_eq!(told(&mut b), ["forward"]);
    b.engine.mikro_touched(Touch::Release(Button::Ahead), b.now);
    b.engine.command(Command::Identify, b.now).unwrap();
    b.run(50);
    assert_eq!(told(&mut b), ["stop"], "Play would have ended the wind, and is forgotten");

    let mut b = bench();
    records(&mut b);
    b.engine.mikro_touched(Touch::Press(Button::Rec), b.now);
    b.engine.command(Command::Identify, b.now).unwrap();
    b.run(50);
    assert_eq!(told(&mut b), ["punch out"]);
}

/// The recorder's clock stopped for the wind, and that is heard late: the
/// bytes waited here. They arrived right after the command, so they are its
/// own word coming back.
#[test]
fn what_the_recorder_said_counts_from_when_it_arrived() {
    let mut b = bench();
    plays(&mut b);
    touch(&mut b, Touch::Press(Button::Ahead));
    assert_eq!(told(&mut b), ["forward"]);
    let arrived = b.now;
    wait(&mut b, 1000);
    b.engine.receive_at(&[0xFC], arrived, b.now);
    touch(&mut b, Touch::Release(Button::Ahead));
    assert_eq!(told(&mut b), ["play"], "it played before, and goes on");
}

/// A locator that is stored brings nothing back from the recorder. Stop on
/// the recorder's panel a moment after that is a Stop by hand.
#[test]
fn a_stop_at_the_recorder_after_a_locator_was_stored_is_nobodys_echo() {
    let mut b = bench();
    plays(&mut b);
    touch(&mut b, Touch::Press(Button::Ahead));
    wait(&mut b, 1000);
    b.engine.command(Command::Transport { action: Mmc::Store(2), confirmed: true }, b.now).unwrap();
    b.run(100);
    b.engine.receive(&[0xF0, 0x7F, 0x7F, 6, 1, 0xF7], b.now);
    b.speed = 0.0;
    wait(&mut b, 100);
    told(&mut b);
    touch(&mut b, Touch::Release(Button::Ahead));
    assert_eq!(told(&mut b), [""; 0], "the recorder was stopped by hand, and stays so");
}

/// Stop, REC and PLAY on the recorder itself, right after the Mikro told it
/// to wind. The Stop can be the wind's own word coming back. REC and PLAY
/// cannot: the recorder records now, and letting go of the arrow must not
/// end that.
#[test]
fn a_take_that_began_at_the_recorder_is_not_ended_by_letting_go_of_the_arrow() {
    let mut b = bench();
    b.arm(0b1);
    touch(&mut b, Touch::Press(Button::Ahead));
    assert_eq!(told(&mut b), ["forward"]);
    for button in [1, 6, 3] {
        b.engine.receive(&[0xF0, 0x7F, 0x7F, 6, button, 0xF7], b.now);
    }
    b.speed = PLAYS;
    wait(&mut b, 200);
    assert!(b.engine.state().record.is_on());
    touch(&mut b, Touch::Release(Button::Ahead));
    assert_eq!(told(&mut b), [""; 0]);
}

/// The recorder's clock stops for the wind a moment after a locator was
/// stored, or after a Record was agreed to and taken back before it went
/// out. Neither told the transport anything, so the stop is still the
/// wind's own word coming back.
#[test]
fn the_winds_own_word_counts_after_what_told_the_transport_nothing() {
    let mut b = bench();
    plays(&mut b);
    b.engine.mikro_touched(Touch::Press(Button::Ahead), b.now);
    b.engine.command(Command::Transport { action: Mmc::Store(2), confirmed: true }, b.now).unwrap();
    b.run(50);
    b.engine.receive(&[0xFC], b.now);
    wait(&mut b, 1000);
    told(&mut b);
    touch(&mut b, Touch::Release(Button::Ahead));
    assert_eq!(told(&mut b), ["play"], "it played before, and goes on");

    // A Record for track 1, said twice, and track 2 is armed on the recorder
    // before either goes out.
    let mut b = bench();
    b.arm(0b1);
    plays(&mut b);
    b.engine.mikro_touched(Touch::Press(Button::Ahead), b.now);
    b.engine.command(Command::Record { tracks: 1 }, b.now).unwrap();
    b.engine.command(Command::Record { tracks: 1 }, b.now).unwrap();
    let (channel, cc) = track(2).cc(Param::Status).unwrap();
    b.engine.receive(&[0xB0 | channel, cc, TrackStatus::Arm.to_cc()], b.now);
    b.run(50);
    assert_eq!(told(&mut b), ["forward"], "the Record was not sent");
    b.engine.receive(&[0xFC], b.now);
    wait(&mut b, 1000);
    touch(&mut b, Touch::Release(Button::Ahead));
    assert_eq!(told(&mut b), ["play"], "it played before, and goes on");

    // The Record still waits when the clock stops. That takes it back.
    let mut b = bench();
    b.arm(0b1);
    plays(&mut b);
    b.engine.mikro_touched(Touch::Press(Button::Ahead), b.now);
    b.engine.command(Command::Record { tracks: 1 }, b.now).unwrap();
    b.now += Duration::from_millis(1);
    b.engine.receive(&[0xFC], b.now);
    wait(&mut b, 1000);
    assert_eq!(told(&mut b), ["forward"], "the Record was not sent");
    touch(&mut b, Touch::Release(Button::Ahead));
    assert_eq!(told(&mut b), ["play"], "it played before, and goes on");
}

/// A locator is recalled while a Record waits, and then the Record is taken
/// back. The recall is still the last word to the transport: the clock
/// that stops for it is its own, long after the wind was told.
#[test]
fn a_record_that_is_taken_back_leaves_a_newer_word_to_the_transport() {
    // The clock stops after the Record was taken back for other armed
    // tracks, or while the Record still waits: then the stop takes it back.
    for waits in [false, true] {
        let mut b = bench();
        b.arm(0b1);
        plays(&mut b);
        touch(&mut b, Touch::Press(Button::Ahead));
        wait(&mut b, 1000);
        b.engine.command(Command::Record { tracks: 1 }, b.now).unwrap();
        b.engine.command(Command::Transport { action: Mmc::Recall(2), confirmed: true }, b.now).unwrap();
        if !waits {
            let (channel, cc) = track(2).cc(Param::Status).unwrap();
            b.engine.receive(&[0xB0 | channel, cc, TrackStatus::Arm.to_cc()], b.now);
            b.run(50);
        }
        b.now += Duration::from_millis(1);
        b.engine.receive(&[0xFC], b.now);
        wait(&mut b, 100);
        assert!(!told(&mut b).contains(&"record"), "the Record was not sent, {waits}");
        touch(&mut b, Touch::Release(Button::Ahead));
        assert_eq!(told(&mut b), ["play"], "it played before, and goes on, {waits}");
    }
}

/// A recorder that says the Mikro's own command back does not take the wind
/// from the arrow by that.
#[test]
fn the_same_button_coming_back_from_the_recorder_does_not_end_the_wind() {
    let mut b = bench();
    touch(&mut b, Touch::Press(Button::Ahead));
    assert_eq!(told(&mut b), ["forward"]);
    b.engine.receive(&[0xF0, 0x7F, 0x7F, 6, 4, 0xF7], b.now);
    wait(&mut b, 1000);
    touch(&mut b, Touch::Release(Button::Ahead));
    assert_eq!(told(&mut b), ["stop"]);
}

/// A window recalls a locator while the arrow is held. The recorder's clock
/// stops where it goes there, and that does not take the wind from the arrow.
#[test]
fn the_clock_that_stops_for_a_locator_does_not_end_the_wind() {
    let mut b = bench();
    plays(&mut b);
    touch(&mut b, Touch::Press(Button::Ahead));
    wait(&mut b, 1000);
    b.engine.command(Command::Transport { action: Mmc::Recall(2), confirmed: true }, b.now).unwrap();
    b.run(50);
    b.engine.receive(&[0xFC], b.now);
    wait(&mut b, 100);
    told(&mut b);
    touch(&mut b, Touch::Release(Button::Ahead));
    assert_eq!(told(&mut b), ["play"], "it played before, and goes on");
}

/// PLAY on the recorder from just before the wind was told is heard after
/// it, because its bytes waited here. It says nothing about the wind.
#[test]
fn what_the_recorder_said_before_the_wind_was_told_does_not_end_it() {
    let mut b = bench();
    plays(&mut b);
    let before = b.now;
    b.run(10);
    b.engine.mikro_touched(Touch::Press(Button::Ahead), b.now);
    b.engine.receive_at(&[0xFB], before, b.now);
    wait(&mut b, 1000);
    assert_eq!(told(&mut b), ["forward"]);
    touch(&mut b, Touch::Release(Button::Ahead));
    assert_eq!(told(&mut b), ["play"], "it played before, and goes on");
}

/// The window with the pass said for a moment that it waits, and then cued
/// the same pass again. The page is the same as before, so the display
/// would not say again that it is there. It is told the page once more.
#[test]
fn a_page_that_counts_no_more_is_shown_again_though_it_is_the_same() {
    let mut b = bench();
    b.arm(0b1);
    b.engine.pass(&cued("Mono mix to T1", 0));
    tap(&mut b, Button::Rec);
    wait(&mut b, 500);
    assert_eq!(lamp(&b, Button::Enter), 31);
    assert!(!b.engine.mikro_page_again(), "it was shown, and counts");
    let shown = (b.engine.state().page(), question(&b));
    // Between two looks at the display.
    b.engine.pass(&Pass::Held("Stop local audio first.".into()));
    b.engine.pass(&cued("Mono mix to T1", 0));
    assert_eq!((b.engine.state().page(), question(&b)), shown, "the same page for the same question");
    assert_eq!(lamp(&b, Button::Enter), 0, "what it named counts no more");
    wait(&mut b, 500);
    assert_eq!(lamp(&b, Button::Enter), 31, "it said once more that the page is there");
    assert!(!b.engine.mikro_page_again(), "once");
    b.engine.mikro_touched(Touch::Press(Button::Enter), b.now);
    b.run(100);
    assert!(b.engine.state().question.as_ref().unwrap().answered);
}

/// PLAY or REC was pressed while reports were lost, or while nobody
/// listened. It is not known what else was missed, so it does one thing
/// only: it ends a recording that ran already when it was pressed.
#[test]
fn a_press_that_is_told_late_ends_a_take_and_starts_nothing() {
    for (button, does) in [(Button::Play, "stop"), (Button::Rec, "punch out")] {
        let mut b = bench();
        records(&mut b);
        let pressed = b.now;
        b.run(600);
        b.sent.clear();
        b.engine.mikro_pressed_late(button, pressed, b.now);
        b.run(50);
        assert_eq!(told(&mut b), [does], "{button:?}");

        // It was pressed before the take began, and meant something else.
        let mut b = bench();
        let pressed = b.now;
        records(&mut b);
        b.engine.mikro_pressed_late(button, pressed, b.now);
        b.run(50);
        assert_eq!(told(&mut b), [""; 0], "{button:?}");
        assert!(b.engine.state().record.is_on(), "{button:?}");

        // The take ended on the recorder itself a moment before this is
        // told. Nothing is left to end.
        let mut b = bench();
        records(&mut b);
        let pressed = b.now;
        b.run(600);
        b.sent.clear();
        b.engine.receive(&[0xF0, 0x7F, 0x7F, 6, 7, 0xF7], b.now);
        b.engine.mikro_pressed_late(button, pressed, b.now);
        b.run(50);
        assert_eq!(told(&mut b), [""; 0], "{button:?}");

        // Nothing records, and it starts nothing.
        let mut b = bench();
        b.arm(0b1);
        let pressed = b.now;
        b.run(600);
        b.sent.clear();
        b.engine.mikro_pressed_late(button, pressed, b.now);
        b.run(50);
        assert_eq!(told(&mut b), [""; 0], "{button:?}");
        assert_eq!(b.engine.state().question, None, "{button:?}");
        assert!(!b.engine.state().mikro.arming, "{button:?}");
    }
}

/// A button went down while reports were lost, and it is still down when
/// all that was kept is read. Then it is held: with REC a pad arms its
/// track, and PLAY starts the recorder once.
#[test]
fn a_button_that_is_found_down_after_lost_reports_is_held() {
    let mut b = bench();
    b.engine.mikro_let_go(b.now);
    b.run(100);
    touch(&mut b, Touch::Found(Button::Rec));
    assert!(b.engine.state().mikro.arming);
    strike(&mut b, 3);
    assert_eq!(b.engine.state().armed(), 0b100, "the pad arms its track");
    touch(&mut b, Touch::Release(Button::Rec));
    assert_eq!(b.engine.state().question, None, "REC was held for the pads");

    let mut b = bench();
    b.engine.mikro_let_go(b.now);
    b.run(100);
    touch(&mut b, Touch::Found(Button::Play));
    assert_eq!(told(&mut b), ["play"]);
}

/// PLAY or REC was pressed into a running take while reports were lost. It
/// was told late, and that ended the take. When it is found still down
/// after that, it is the same press, and it does nothing more.
#[test]
fn a_late_press_that_ended_a_take_does_nothing_more_when_it_is_found_down() {
    for (button, does) in [(Button::Play, "stop"), (Button::Rec, "punch out")] {
        let mut b = bench();
        records(&mut b);
        let pressed = b.now;
        b.run(600);
        b.sent.clear();
        b.engine.mikro_let_go(b.now);
        b.engine.mikro_pressed_late(button, pressed, b.now);
        b.run(50);
        assert_eq!(told(&mut b), [does], "{button:?}");
        touch(&mut b, Touch::Found(button));
        assert_eq!(told(&mut b), [""; 0], "{button:?}");
        assert!(!b.engine.state().mikro.arming, "{button:?}");

        // It was let go before anyone asked. Reports are lost once more
        // later, and it is found down then: that is another press.
        let mut b = bench();
        records(&mut b);
        let pressed = b.now;
        b.run(600);
        b.engine.mikro_let_go(b.now);
        b.engine.mikro_pressed_late(button, pressed, b.now);
        b.run(2000);
        b.sent.clear();
        b.engine.mikro_let_go(b.now);
        b.run(100);
        touch(&mut b, Touch::Found(button));
        let did = !told(&mut b).is_empty() || b.engine.state().mikro.arming;
        assert!(did, "{button:?}");
    }

    // Both were pressed into the take. Each one is the same press when it
    // is found.
    let mut b = bench();
    records(&mut b);
    let pressed = b.now;
    b.run(600);
    b.sent.clear();
    b.engine.mikro_let_go(b.now);
    b.engine.mikro_pressed_late(Button::Play, pressed, b.now);
    b.engine.mikro_pressed_late(Button::Rec, pressed, b.now);
    b.run(50);
    assert_eq!(told(&mut b), ["stop", "punch out"]);
    touch(&mut b, Touch::Found(Button::Rec));
    touch(&mut b, Touch::Found(Button::Play));
    assert_eq!(told(&mut b), [""; 0]);
    assert!(!b.engine.state().mikro.arming);
}

/// ENTER that is found down after lost reports can be down since the loss.
/// That is no yes, however long the question stood there since. Its next
/// press is one.
#[test]
fn an_enter_that_is_found_down_when_it_is_asked_is_no_yes() {
    let mut b = bench();
    b.arm(0b1);
    b.engine.control(Control::Ask, b.now).unwrap();
    wait(&mut b, 600);
    b.engine.mikro_let_go(b.now);
    wait(&mut b, 600);
    assert_eq!(lamp(&b, Button::Enter), 31, "a new press would count");
    b.sent.clear();
    touch(&mut b, Touch::Found(Button::Enter));
    wait(&mut b, 300);
    assert_eq!(told(&mut b), [""; 0]);
    assert_eq!(b.engine.state().question.as_ref().map(|q| q.checking), Some(false), "it still asks");
    touch(&mut b, Touch::Release(Button::Enter));
    touch(&mut b, Touch::Press(Button::Enter));
    wait(&mut b, 300);
    assert_eq!(told(&mut b), ["record"]);
}

/// REC was pressed into a running take while reports were lost, and the
/// recorder did not answer then: the take could not be ended. The recorder
/// is back when REC is found still down. That press has not done its work,
/// and it ends the take now.
#[test]
fn a_late_press_that_could_not_end_the_take_ends_it_when_it_is_found_down() {
    let mut b = bench();
    records(&mut b);
    b.answering = false;
    b.run(7000);
    assert_ne!(b.engine.state().link, Link::Online);
    assert!(b.engine.state().record.is_on());
    b.run(600);
    let pressed = b.now;
    b.run(600);
    b.sent.clear();
    b.engine.mikro_let_go(b.now);
    b.engine.mikro_pressed_late(Button::Rec, pressed, b.now);
    b.run(50);
    assert_eq!(told(&mut b), [""; 0], "nobody is there to be told");
    b.answering = true;
    b.run(3500);
    assert_eq!(b.engine.state().link, Link::Online);
    assert!(b.engine.state().record.is_on());
    b.sent.clear();
    touch(&mut b, Touch::Found(Button::Rec));
    assert_eq!(told(&mut b), ["punch out"]);
}
