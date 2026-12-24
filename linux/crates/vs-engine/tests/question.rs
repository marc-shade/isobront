//! The question before a recording, as all windows and the Mikro have it.
mod common;
use common::Bench;
use std::time::Duration;
use vs_engine::{Command, Control, Note, Pass, PrintPlan, PrintTarget, Record, Refusal, SongCommand, State};
use vs_proto::{Mmc, Param, Strip};

/// Asks, or closes the question that is open.
fn ask(b: &mut Bench, on: bool) -> Result<(), Refusal> {
    let open = b.engine.state().question.as_ref().map(|q| q.number);
    match (on, open) {
        (true, _) => b.engine.control(Control::Ask, b.now),
        (false, Some(question)) => b.engine.control(Control::Close { question }, b.now),
        (false, None) => Ok(()),
    }
}

/// A pass of the Tracker to track 1, on this V-Track, as its window checks it.
fn cued(take: u8) -> Pass {
    let plan = PrintPlan::Mono { track: 0 };
    let target = PrintTarget {
        plan,
        destinations: 1,
        digital: false,
        rate: 44100,
        takes: [take, 0],
        epoch: 1,
        revision: 0,
    };
    Pass::Cued("Mono mix to T1".into(), target)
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

/// The number of the question that is open.
fn number(b: &Bench) -> u64 {
    b.engine.state().question.as_ref().expect("a question is open").number
}

/// MMC Record went to the recorder.
fn record_sent(b: &Bench) -> bool {
    b.sent.iter().any(|(_, m)| m.starts_with(&[0xF0, 0x7F, common::DEVICE, 6, 6]))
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
    b.engine.pass(&cued(0));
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
    b.engine.pass(&cued(0));
    assert_eq!(b.engine.state().question.as_ref().unwrap().pass.as_deref(), Some("Mono mix to T1"));
    // The recorder went away and is back: the window still has its pass.
    b.engine.lost("Gone.");
    b.start();
    ask(&mut b, true).unwrap();
    assert!(b.engine.state().question.as_ref().unwrap().pass.is_some());
}

/// The window that is told no and the Mikro that asks again can cross.
#[test]
fn a_no_closes_only_the_question_that_it_was_about() {
    let mut b = Bench::online();
    b.arm(0b1);
    ask(&mut b, true).unwrap();
    let first = b.engine.state().question.as_ref().unwrap().number;
    ask(&mut b, false).unwrap();
    ask(&mut b, true).unwrap();
    let second = b.engine.state().question.clone().unwrap();
    b.engine.control(Control::Close { question: first }, b.now).unwrap();
    assert_eq!(b.engine.state().question.as_ref(), Some(&second), "the late no was to the first one");
    b.engine.control(Control::Close { question: second.number }, b.now).unwrap();
    assert_eq!(b.engine.state().question, None);
}

/// Its audio is not ready, or waits for its own start. A plain recording
/// from another window or the command line would be one of silence.
#[test]
fn nothing_is_recorded_past_the_window_that_has_a_pass() {
    for pass in [Pass::Held("Wait for the VS to report Stop.".into()), cued(0)] {
        let mut b = Bench::online();
        b.arm(0b1);
        b.run(100);
        b.engine.pass(&pass);
        b.sent.clear();
        assert_eq!(b.engine.command(Command::Record { tracks: 1 }, b.now), Err(Refusal::PassWaits));
        b.run(100);
        assert!(!b.sent.iter().any(|(_, m)| m[..5] == [0xF0, 0x7F, common::DEVICE, 6, 6]), "{pass:?}");
        b.engine.pass(&Pass::Free);
        b.engine.command(Command::Record { tracks: 1 }, b.now).unwrap();
    }
}

/// The recorder's own REC and PLAY began a take. Nothing is left to ask.
#[test]
fn it_closes_when_the_recorder_starts_to_record_by_itself() {
    let mut b = Bench::online();
    b.arm(0b1);
    ask(&mut b, true).unwrap();
    b.run(100);
    let press = |b: &mut Bench, button| b.engine.receive(&[0xF0, 0x7F, 0x7F, 6, button, 0xF7], b.now);
    press(&mut b, 6);
    b.run(100);
    assert!(b.engine.state().question.is_some(), "REC alone waits for PLAY");
    press(&mut b, 3);
    b.speed = 2.756;
    b.run(1000);
    assert!(b.engine.state().record.is_on());
    assert_eq!(b.engine.state().question, None);
}

/// A no at the Mikro and a click in the window can cross too.
#[test]
fn a_window_says_yes_only_to_the_question_that_is_open() {
    let mut b = Bench::online();
    b.arm(0b1);
    let start = |b: &mut Bench, question| b.engine.control(Control::Start { question, tracks: 1 }, b.now);
    assert_eq!(start(&mut b, 1), Err(Refusal::NotAsked), "nobody asked");
    ask(&mut b, true).unwrap();
    let first = number(&b);
    ask(&mut b, false).unwrap();
    b.sent.clear();
    assert_eq!(start(&mut b, first), Err(Refusal::NotAsked), "it was closed meanwhile");
    ask(&mut b, true).unwrap();
    assert_eq!(start(&mut b, first), Err(Refusal::NotAsked), "the yes was to the one before");
    b.run(100);
    assert!(!record_sent(&b));
    assert_eq!(b.engine.state().record, Record::Off);
    let second = number(&b);
    start(&mut b, second).unwrap();
    b.run(100);
    assert!(record_sent(&b));
    assert_eq!(b.engine.state().question, None);
}

#[test]
fn a_pass_starts_only_for_its_question_and_as_it_was_asked() {
    let mut b = Bench::online();
    let target = ready(&mut b);
    let cue = |b: &mut Bench, target| b.engine.pass(&Pass::Cued("Mono mix to T1".into(), target));
    let start = |b: &mut Bench, target, question| b.engine.record_pass(target, question, b.now);
    cue(&mut b, target);
    b.sent.clear();
    assert_eq!(start(&mut b, target, 1), Err(Refusal::NotAsked), "nobody asked");
    ask(&mut b, true).unwrap();
    let first = number(&b);
    ask(&mut b, false).unwrap();
    assert_eq!(start(&mut b, target, first), Err(Refusal::NotAsked), "it was closed meanwhile");
    ask(&mut b, true).unwrap();
    assert_eq!(start(&mut b, target, first), Err(Refusal::NotAsked), "the yes was to the one before");

    // Someone chooses another V-Track on the recorder. The words stay the same.
    b.registers.insert(Strip::Track(0).address(Param::Take).unwrap().bytes(), 1);
    b.engine.command(Command::ReadTracks, b.now).unwrap();
    b.run(100);
    let other = PrintTarget::read(b.engine.state(), target.plan, false, target.rate).unwrap();
    assert_ne!(other, target);
    let question = number(&b);
    assert_eq!(start(&mut b, target, question), Err(Refusal::PrintChanged), "it is not there any more");
    cue(&mut b, other);
    assert_eq!(start(&mut b, other, question), Err(Refusal::PrintChanged), "nobody was asked about that");
    assert_eq!(b.engine.state().question, None);
    b.run(100);
    assert!(!record_sent(&b));
    assert_eq!((b.engine.state().record, &b.engine.state().print), (Record::Off, &None));

    ask(&mut b, true).unwrap();
    let question = number(&b);
    start(&mut b, other, question).unwrap();
    assert_eq!(b.engine.state().print.as_ref().map(|run| run.target), Some(other));
    assert_eq!(b.engine.state().question, None);
    b.run(100);
    assert!(record_sent(&b));
    assert_eq!(start(&mut b, other, question), Err(Refusal::PrintChanged), "once");
}

/// Stop or punch out at the recorder end the pass. Its Record must not go
/// out after that: nothing would end that recording.
#[test]
fn a_stop_at_the_recorder_takes_back_a_record_that_was_not_sent_yet() {
    for button in [1, 7] {
        let mut b = Bench::online();
        let target = ready(&mut b);
        b.engine.pass(&Pass::Cued("Mono mix to T1".into(), target));
        ask(&mut b, true).unwrap();
        let question = number(&b);
        b.sent.clear();
        b.engine.record_pass(target, question, b.now).unwrap();
        assert!(b.engine.state().print.is_some());
        b.engine.receive(&[0xF0, 0x7F, 0x7F, 6, button, 0xF7], b.now);
        b.run(100);
        assert!(!record_sent(&b), "{button}");
        assert_eq!((b.engine.state().record, &b.engine.state().print), (Record::Off, &None), "{button}");
    }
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
