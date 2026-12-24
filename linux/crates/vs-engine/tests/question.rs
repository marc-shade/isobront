//! The question before a recording, as all windows and the Mikro have it.
mod common;
use common::Bench;
use std::time::Duration;
use vs_engine::{Command, Control, Pass, Refusal, State};
use vs_proto::{Mmc, Strip};

fn ask(b: &mut Bench, on: bool) -> Result<(), Refusal> {
    b.engine.control(Control::Ask { on }, b.now)
}

/// When the status of all tracks was read. The mixer's own refresh does that
/// too, once in many seconds.
fn reads(b: &Bench) -> Vec<Duration> {
    let status = |m: &[u8]| m[0] == 0xF0 && m[5..9] == [0x11, 2, 0, 0];
    b.sent.iter().filter(|(_, m)| status(m)).map(|(at, _)| *at).collect()
}

#[test]
fn while_it_is_open_the_tracks_are_read_every_second() {
    let mut b = Bench::online();
    b.run(5000);
    b.sent.clear();
    ask(&mut b, true).unwrap();
    assert!(!b.engine.state().tracks_checked);
    assert_eq!(b.engine.state().question_text(), "Checking the tracks");
    b.run(5500);
    let times = reads(&b);
    assert!((6..=7).contains(&times.len()), "{times:?}");
    assert!(times.windows(2).all(|t| t[1] - t[0] < Duration::from_millis(1100)), "{times:?}");
    assert!(b.engine.state().tracks_checked);
    assert_eq!(b.engine.state().question_text(), "No track is armed");
    for (track, text) in [(2, "Record on track 3?"), (4, "Record on tracks 3 and 5?")] {
        b.registers.insert([2, 0, track], 2);
        b.run(1100);
        assert_eq!(b.engine.state().question_text(), text);
    }
    b.registers.insert([2, 0, 15], 2);
    b.run(1100);
    assert_eq!(b.engine.state().question_text(), "Record on tracks 3, 5 and 16?");
    ask(&mut b, false).unwrap();
    b.sent.clear();
    b.run(3000);
    assert!(reads(&b).len() <= 1);
}

#[test]
fn one_answer_closes_it_for_all() {
    let mut b = Bench::online();
    b.arm(0b100);
    ask(&mut b, true).unwrap();
    let first = b.engine.state().question.clone().unwrap();
    ask(&mut b, true).unwrap();
    assert_eq!(b.engine.state().question.as_ref(), Some(&first), "the same one");
    b.run(100);
    b.engine.command(Command::Record { tracks: 0b100 }, b.now).unwrap();
    assert_eq!(b.engine.state().question, None);

    let mut b = Bench::online();
    b.arm(0b100);
    ask(&mut b, true).unwrap();
    b.run(100);
    assert!(b.engine.command(Command::Record { tracks: 0b110 }, b.now).is_err());
    assert!(b.engine.state().question.is_some(), "a yes that was refused was none");
    ask(&mut b, false).unwrap();
    ask(&mut b, true).unwrap();
    assert!(b.engine.state().question.clone().unwrap().number > 1, "another question");
}

#[test]
fn it_is_asked_only_where_a_recording_could_start() {
    let mut b = Bench::new();
    assert_eq!(ask(&mut b, true), Err(Refusal::NotConnected));
    b.start();
    b.arm(0b1);
    b.engine.command(Command::Record { tracks: 1 }, b.now).unwrap();
    b.speed = 2.756;
    b.run(1500);
    assert_eq!(ask(&mut b, true), Err(Refusal::Recording));
    assert_eq!(b.engine.state().question, None);
    b.engine.command(Command::Transport { action: Mmc::Stop, confirmed: false }, b.now).unwrap();
    b.speed = 0.0;
    b.run(3000);
    ask(&mut b, true).unwrap();
    b.engine.lost("Gone.");
    assert_eq!(b.engine.state().question, None);
    let last = 1;
    b.start();
    ask(&mut b, true).unwrap();
    assert!(b.engine.state().question.as_ref().unwrap().number > last, "never the same number again");
    // The recorder is switched off.
    b.answering = false;
    b.run(20_000);
    assert_eq!(b.engine.state().question, None);
}

#[test]
fn a_question_of_the_window_waits_as_long_as_it_takes() {
    let mut b = Bench::online();
    ask(&mut b, true).unwrap();
    b.run(60_000);
    assert!(b.engine.state().question.is_some());
}

#[test]
fn a_cued_pass_is_named_in_the_question() {
    let mut b = Bench::online();
    b.engine.pass(&Pass::Cued("Mono mix to T1".into()));
    ask(&mut b, true).unwrap();
    assert_eq!(b.engine.state().question.as_ref().unwrap().pass.as_deref(), Some("Mono mix to T1"));
    // It cannot be started for a moment, and then again.
    b.engine.pass(&Pass::Held("Wait for the VS to report Stop.".into()));
    assert!(b.engine.state().question.is_some());
    b.engine.pass(&Pass::Free);
    assert_eq!(b.engine.state().question, None);
    // Asked before the pass was ready.
    b.engine.pass(&Pass::Held("Wait for the VS to report Stop.".into()));
    ask(&mut b, true).unwrap();
    assert_eq!(b.engine.state().question.as_ref().unwrap().pass, None);
    b.engine.pass(&Pass::Cued("Mono mix to T1".into()));
    assert_eq!(b.engine.state().question.as_ref().unwrap().pass.as_deref(), Some("Mono mix to T1"));
    // The recorder went away and is back: the window still has its pass.
    b.engine.lost("Gone.");
    b.start();
    ask(&mut b, true).unwrap();
    assert!(b.engine.state().question.as_ref().unwrap().pass.is_some());
}

/// A window of an older version that is still open says nothing of these.
#[test]
fn a_state_without_the_new_parts_can_be_read() {
    let mut text = serde_json::to_value(State::default()).unwrap();
    for part in ["question", "selected", "mikro"] {
        assert!(text.as_object_mut().unwrap().remove(part).is_some(), "{part}");
    }
    let state: State = serde_json::from_value(text).unwrap();
    assert_eq!((state.question, state.selected), (None, Strip::Track(0)));
    assert!(state.mikro.on);
}
