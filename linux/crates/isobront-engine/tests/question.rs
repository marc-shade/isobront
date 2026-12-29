//! The question before a recording, as all windows and the Mikro have it.
mod common;
use common::Bench;
use isobront_engine::{
    Command, Control, Note, Pass, PrintPlan, PrintTarget, Record, Refusal, SongCommand, State,
};
use isobront_proto::{Mmc, Param, Strip};
use std::time::Duration;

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

/// Yes in a window to the open question, and the time for the recorder to
/// say once more which tracks are armed.
fn yes(b: &mut Bench, tracks: u16) -> Result<(), Refusal> {
    let question = number(b);
    let said = b.engine.control(Control::Start { question, tracks }, b.now);
    b.run(100);
    said
}

fn answered(b: &Bench) -> bool {
    b.engine.state().question.as_ref().is_some_and(|q| q.answered)
}

/// The recorder's own button, as it tells it: 1 is Stop, 6 Record, 7 punch out.
fn panel(b: &mut Bench, button: u8) {
    b.engine.receive(&[0xF0, 0x7F, 0x7F, 6, button, 0xF7], b.now);
}

/// What the recorder answers when it is asked for the status of its tracks.
fn status(tracks: u16) -> Vec<u8> {
    let registers: Vec<u8> = (0..16).map(|track| if tracks & 1 << track != 0 { 2 } else { 1 }).collect();
    isobront_proto::dt1(common::DEVICE, Strip::Track(0).address(Param::Status).unwrap(), &registers)
}

/// MMC Record went to the recorder.
fn record_sent(b: &Bench) -> bool {
    b.sent.iter().any(|(_, m)| m.starts_with(&[0xF0, 0x7F, common::DEVICE, 6, 6]))
}

/// When the status of all tracks was read. The mixer's own refresh does that
/// too, once in many seconds.
fn reads(b: &Bench) -> Vec<Duration> {
    let status = |m: &[u8]| m.get(5..9) == Some(&[0x11, 2, 0, 0][..]);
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
    assert_eq!(start(&mut b, target, first), Err(Refusal::NotAsked), "nobody said yes");
    yes(&mut b, 1).unwrap();
    assert!(answered(&b));
    ask(&mut b, false).unwrap();
    assert_eq!(start(&mut b, target, first), Err(Refusal::NotAsked), "it was closed meanwhile");
    ask(&mut b, true).unwrap();
    assert_eq!(start(&mut b, target, first), Err(Refusal::NotAsked), "the yes was to the one before");

    // Someone chooses another V-Track on the recorder, and nobody reads it.
    // The yes makes the recorder say it. The words stay the same.
    b.registers.insert(Strip::Track(0).address(Param::Take).unwrap().bytes(), 1);
    let question = number(&b);
    yes(&mut b, 1).unwrap();
    let other = PrintTarget::read(b.engine.state(), target.plan, false, target.rate).unwrap();
    assert_ne!(other, target);
    assert_eq!(start(&mut b, target, question), Err(Refusal::PrintChanged), "it is not there any more");
    cue(&mut b, other);
    assert_eq!(b.engine.state().question, None, "nobody was asked about that");
    assert_eq!(start(&mut b, other, question), Err(Refusal::NotAsked));
    b.run(100);
    assert!(!record_sent(&b));
    assert_eq!((b.engine.state().record, &b.engine.state().print), (Record::Off, &None));

    // A yes to other tracks than those of the pass is none.
    ask(&mut b, true).unwrap();
    assert_eq!(yes(&mut b, 0b11), Err(Refusal::PrintChanged));
    assert!(!answered(&b));

    let question = number(&b);
    yes(&mut b, 1).unwrap();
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
        yes(&mut b, 1).unwrap();
        b.sent.clear();
        b.engine.record_pass(target, question, b.now).unwrap();
        assert!(b.engine.state().print.is_some());
        panel(&mut b, button);
        b.run(100);
        assert!(!record_sent(&b), "{button}");
        assert_eq!((b.engine.state().record, &b.engine.state().print), (Record::Off, &None), "{button}");

        // A plain Record, which has no pass to end with.
        let mut b = Bench::online();
        b.arm(0b1);
        b.sent.clear();
        b.engine.command(Command::Record { tracks: 1 }, b.now).unwrap();
        panel(&mut b, button);
        b.run(100);
        assert!(!record_sent(&b), "{button}");
        assert_eq!(b.engine.state().record, Record::Off, "{button}");

        // The yes is said, and the recorder has not answered it yet.
        let mut b = Bench::online();
        b.arm(0b1);
        ask(&mut b, true).unwrap();
        b.run(100);
        b.sent.clear();
        let question = number(&b);
        b.engine.control(Control::Start { question, tracks: 1 }, b.now).unwrap();
        panel(&mut b, button);
        b.run(1000);
        assert!(!record_sent(&b), "{button}");
        assert_eq!(b.engine.state().question, None, "{button}");
        assert!(b.engine.state().notice.starts_with("Stop came before"), "{}", b.engine.state().notice);
    }
}

/// Stop in a window, the same poll as the Record that it comes after. The
/// recorder is not told to record for a moment.
#[test]
fn a_stop_takes_back_a_record_that_was_not_sent_yet() {
    for action in [Mmc::Stop, Mmc::PunchOut, Mmc::Rewind, Mmc::Forward, Mmc::LocateZero] {
        let mut b = Bench::online();
        b.arm(0b1);
        b.sent.clear();
        b.engine.command(Command::Record { tracks: 1 }, b.now).unwrap();
        b.engine.command(Command::Transport { action, confirmed: false }, b.now).unwrap();
        b.run(100);
        assert!(!record_sent(&b), "{action:?}");
        assert!(!b.engine.state().record.is_on(), "{action:?}");
    }
}

/// Stop in a window while a yes waits: for the recorder's answer, or for the
/// window that starts the pass. The yes is taken back with it.
#[test]
fn a_stop_takes_back_a_yes_that_waits() {
    for action in [Mmc::Stop, Mmc::PunchOut, Mmc::Rewind, Mmc::Forward, Mmc::LocateZero] {
        let mut b = Bench::online();
        b.arm(0b1);
        ask(&mut b, true).unwrap();
        b.run(100);
        while b.engine.busy() {
            b.run(1);
        }
        b.sent.clear();
        b.delay = Duration::from_millis(300);
        let question = number(&b);
        b.engine.control(Control::Start { question, tracks: 1 }, b.now).unwrap();
        b.run(50);
        assert!(b.engine.state().question.as_ref().unwrap().checking, "{action:?}");
        b.engine.command(Command::Transport { action, confirmed: false }, b.now).unwrap();
        assert_eq!(b.engine.state().question, None, "{action:?}");
        b.run(1000);
        assert!(!record_sent(&b), "{action:?}");
        assert_eq!(b.engine.state().record, Record::Off, "{action:?}");
    }

    let mut b = Bench::online();
    let target = ready(&mut b);
    b.engine.pass(&Pass::Cued("Mono mix to T1".into(), target));
    ask(&mut b, true).unwrap();
    let question = number(&b);
    yes(&mut b, 1).unwrap();
    assert!(answered(&b));
    b.engine.command(Command::Transport { action: Mmc::Stop, confirmed: false }, b.now).unwrap();
    assert_eq!(b.engine.state().question, None);
    // The pass is not ready either: the recorder has not said yet that it stands.
    assert_eq!(b.engine.record_pass(target, question, b.now), Err(Refusal::PrintChanged));
    b.run(100);
    assert!(!record_sent(&b));
}

/// The recorder says that another track is armed, between the yes that was
/// taken and the next message to it.
#[test]
fn a_record_is_not_sent_for_other_tracks_than_it_was_agreed_to() {
    let mut b = Bench::online();
    b.arm(0b1);
    b.sent.clear();
    b.engine.command(Command::Record { tracks: 1 }, b.now).unwrap();
    // Track 2's status as the recorder's own panel sends it.
    let (channel, cc) = Strip::Track(1).cc(Param::Status).unwrap();
    b.engine.receive(&[0xB0 | channel, cc, isobront_proto::TrackStatus::Arm.to_cc()], b.now);
    b.run(100);
    assert!(!record_sent(&b));
    assert_eq!(b.engine.state().record, Record::Off);
    assert!(b.engine.state().notice.starts_with("Other tracks are armed"), "{}", b.engine.state().notice);
}

/// A yes counts for the tracks that the recorder names after it. An answer
/// that was asked for before the yes says nothing, however late it comes.
#[test]
fn a_late_answer_from_before_the_yes_starts_nothing() {
    let mut b = Bench::online();
    b.arm(0b1);
    ask(&mut b, true).unwrap();
    b.run(100);
    while b.engine.busy() {
        b.run(1);
    }
    // The tracks are read, and this time the answer takes long.
    b.sent.clear();
    b.engine.command(Command::ReadTracks, b.now).unwrap();
    let takes = Strip::Track(0).address(Param::Take).unwrap().bytes();
    let asked_takes = |b: &Bench| b.sent.iter().any(|(_, m)| m.get(5) == Some(&0x11) && m[6..9] == takes);
    while reads(&b).is_empty() {
        if asked_takes(&b) {
            b.delay = Duration::from_millis(800);
        }
        b.run(1);
    }
    b.delay = Duration::from_millis(10);
    // Someone arms track 2 on the recorder. Then the yes to track 1.
    b.registers.insert([2, 0, 1], 2);
    b.run(100);
    let question = number(&b);
    b.engine.control(Control::Start { question, tracks: 1 }, b.now).unwrap();
    b.run(600);
    assert!(b.engine.state().question.as_ref().unwrap().checking, "the old answer is on its way");
    b.run(300);
    assert!(reads(&b).len() >= 2, "the yes waits for an answer of its own");
    assert!(!record_sent(&b));
    assert_eq!(b.engine.state().armed(), 0b11);
    assert!(b.engine.state().notice.starts_with("Other tracks are armed now"), "{}", b.engine.state().notice);
}

/// The recorder's answer comes a moment after the time for it is over.
#[test]
fn an_answer_after_the_time_for_it_starts_nothing() {
    for (after, starts) in [(1499, true), (1500, false)] {
        let mut b = Bench::online();
        b.arm(0b1);
        ask(&mut b, true).unwrap();
        b.run(100);
        while b.engine.busy() {
            b.run(1);
        }
        b.sent.clear();
        let question = number(&b);
        let at = b.now;
        b.engine.control(Control::Start { question, tracks: 1 }, at).unwrap();
        assert!(b.engine.state().question.as_ref().unwrap().checking);
        // The question goes out, and nothing else happens here for a while.
        let out = b.engine.poll(at + Duration::from_millis(1));
        assert!(out.iter().any(|m| m[0] == 0xF0 && m[5..9] == [0x11, 2, 0, 0]), "{out:?}");
        b.engine.receive(&status(0b1), at + Duration::from_millis(after));
        b.now = at + Duration::from_millis(after);
        b.run(100);
        assert_eq!(record_sent(&b), starts, "{after}");
        if !starts {
            assert!(!b.engine.state().question.as_ref().unwrap().checking);
            assert!(b.engine.state().notice.starts_with("The recorder did not say in time"));
        }
    }
}

/// A yes to a Tracker pass waits for the V-Tracks too: they can have been
/// changed on the recorder. And it has less time, because the window must
/// start the pass within a second of the yes.
#[test]
fn a_yes_to_a_pass_waits_for_the_v_tracks_and_not_as_long() {
    for (after, counts) in [(999, true), (1000, false)] {
        let mut b = Bench::online();
        let target = ready(&mut b);
        b.engine.pass(&Pass::Cued("Mono mix to T1".into(), target));
        ask(&mut b, true).unwrap();
        b.run(100);
        while b.engine.busy() {
            b.run(1);
        }
        let question = number(&b);
        let at = b.now;
        let later = |ms: u64| at + Duration::from_millis(ms);
        b.engine.control(Control::Start { question, tracks: 1 }, at).unwrap();
        let out = b.engine.poll(later(1));
        assert!(out.iter().any(|m| m[0] == 0xF0 && m[5..9] == [0x11, 2, 0, 0]), "{out:02X?}");
        b.engine.receive(&status(0b1), later(2));
        assert!(!answered(&b), "the V-Tracks are not read yet");
        assert!(b.engine.state().question.as_ref().unwrap().checking);
        let takes = Strip::Track(0).address(Param::Take).unwrap();
        let out = b.engine.poll(later(3));
        assert!(out.iter().any(|m| m[0] == 0xF0 && m[5] == 0x11 && m[6..9] == takes.bytes()), "{out:02X?}");
        let chosen: Vec<u8> = (0..16)
            .map(|track| Strip::Track(track).address(Param::Take).unwrap().bytes())
            .map(|at| b.registers.get(&at).copied().unwrap_or(0))
            .collect();
        b.engine.receive(&isobront_proto::dt1(common::DEVICE, takes, &chosen), later(after));
        assert_eq!(answered(&b), counts, "{after}");
        assert!(!b.engine.state().question.as_ref().unwrap().checking, "{after}");
        if counts {
            b.engine.record_pass(target, question, later(after)).unwrap();
            assert_eq!(b.engine.state().print.as_ref().map(|run| run.target), Some(target));
        } else {
            let notice = &b.engine.state().notice;
            assert!(notice.starts_with("The recorder did not say in time"), "{notice}");
        }
    }
}

/// The V-Tracks were asked for before the yes, and the answer comes after it.
/// It says nothing of a V-Track that was chosen on the recorder since then.
#[test]
fn a_late_answer_about_the_v_tracks_starts_no_pass() {
    let mut b = Bench::online();
    let target = ready(&mut b);
    b.engine.pass(&Pass::Cued("Mono mix to T1".into(), target));
    ask(&mut b, true).unwrap();
    b.run(100);
    while b.engine.busy() {
        b.run(1);
    }
    b.sent.clear();
    // The tracks are read, and this time the first answer takes long.
    b.delay = Duration::from_millis(800);
    b.engine.command(Command::ReadTracks, b.now).unwrap();
    let takes = Strip::Track(0).address(Param::Take).unwrap().bytes();
    let asked_takes = |b: &Bench| b.sent.iter().any(|(_, m)| m.get(5) == Some(&0x11) && m[6..9] == takes);
    while !asked_takes(&b) {
        b.run(1);
    }
    b.delay = Duration::from_millis(10);
    // Someone chooses another V-Track on the recorder. Then the yes.
    b.registers.insert(takes, 1);
    b.run(100);
    let question = number(&b);
    b.engine.control(Control::Start { question, tracks: 1 }, b.now).unwrap();
    for _ in 0..900 {
        if answered(&b) {
            break;
        }
        b.run(1);
    }
    assert!(answered(&b), "the V-Tracks were read once more in time");
    let start = b.engine.record_pass(target, question, b.now);
    assert_eq!(start, Err(Refusal::PrintChanged), "the pass is on another V-Track now");
    b.run(100);
    assert!(!record_sent(&b));
    assert_eq!((b.engine.state().record, &b.engine.state().print), (Record::Off, &None));
}

/// The recorder does not answer a question about the tracks from before the
/// yes. Its late answer could pass for the one to the yes's own question, so
/// the yes ends when the time for that answer is over.
#[test]
fn a_yes_ends_with_a_question_from_before_it_that_stays_unanswered() {
    let mut b = Bench::online();
    b.arm(0b1);
    ask(&mut b, true).unwrap();
    b.run(100);
    while b.engine.busy() {
        b.run(1);
    }
    b.sent.clear();
    b.engine.command(Command::ReadTracks, b.now).unwrap();
    let takes = Strip::Track(0).address(Param::Take).unwrap().bytes();
    let asked_takes = |b: &Bench| b.sent.iter().any(|(_, m)| m.get(5) == Some(&0x11) && m[6..9] == takes);
    while reads(&b).is_empty() {
        // The V-Tracks are answered, and nothing after them.
        b.answering = !asked_takes(&b);
        b.run(1);
    }
    let over = reads(&b)[0] + Duration::from_millis(1500);
    b.run(1000);
    let question = number(&b);
    b.engine.control(Control::Start { question, tracks: 1 }, b.now).unwrap();
    while b.now + Duration::from_millis(2) < over {
        b.run(1);
    }
    assert!(b.engine.state().question.as_ref().unwrap().checking, "the answer can still come");
    b.run(4);
    assert!(!b.engine.state().question.as_ref().unwrap().checking);
    let notice = b.engine.state().notice.clone();
    assert!(notice.starts_with("The recorder did not say in time"), "{notice}");
    b.answering = true;
    b.run(2000);
    assert!(!record_sent(&b));
}

/// A second yes while the first one waits is the same yes. It counts from
/// the time of the first one.
#[test]
fn a_second_yes_does_not_begin_again() {
    let mut b = Bench::online();
    b.arm(0b1);
    ask(&mut b, true).unwrap();
    b.run(100);
    while b.engine.busy() {
        b.run(1);
    }
    b.sent.clear();
    b.delay = Duration::from_millis(800);
    let question = number(&b);
    b.engine.control(Control::Start { question, tracks: 1 }, b.now).unwrap();
    b.run(500);
    assert_eq!(b.engine.control(Control::Start { question, tracks: 1 }, b.now), Ok(()));
    assert!(!record_sent(&b));
    b.run(400);
    assert!(record_sent(&b), "the answer to the question of the first yes counts");
}

/// A yes that came in time keeps its own time. The question that was asked
/// on the Mikro does not end under it, and not under a pass that waits for
/// its window either.
#[test]
fn a_question_does_not_end_under_a_yes_that_came_in_time() {
    let rec = |b: &mut Bench| {
        b.engine.mikro_open(true, b.now);
        b.engine.mikro_touched(isobront_engine::Touch::Press(isobront_engine::Button::Rec), b.now);
        b.engine.mikro_touched(isobront_engine::Touch::Release(isobront_engine::Button::Rec), b.now);
        b.now
    };
    let mut b = Bench::online();
    b.arm(0b1);
    let asked = rec(&mut b);
    let question = number(&b);
    b.run(29_700);
    b.sent.clear();
    b.delay = Duration::from_millis(400);
    b.engine.control(Control::Start { question, tracks: 1 }, b.now).unwrap();
    while b.now < asked + Duration::from_millis(30_050) {
        b.run(1);
    }
    assert!(b.engine.state().question.as_ref().is_some_and(|q| q.checking), "the yes still waits");
    assert!(!record_sent(&b));
    b.run(1000);
    assert!(record_sent(&b));

    let mut b = Bench::online();
    let target = ready(&mut b);
    b.engine.pass(&Pass::Cued("Mono mix to T1".into(), target));
    let asked = rec(&mut b);
    let question = number(&b);
    b.run(29_700);
    b.engine.control(Control::Start { question, tracks: 1 }, b.now).unwrap();
    while b.now < asked + Duration::from_millis(30_200) {
        b.run(1);
    }
    assert!(answered(&b), "its window has a second from the yes");
    b.engine.record_pass(target, question, b.now).unwrap();
    assert_eq!(b.engine.state().print.as_ref().map(|run| run.target), Some(target));
}

/// A question that was asked on the Mikro ends after a while. A yes in a
/// window after that is none, also when nothing looked at the time between.
#[test]
fn a_yes_after_the_end_of_the_question_is_none() {
    let mut b = Bench::online();
    b.arm(0b1);
    b.engine.mikro_open(true, b.now);
    b.engine.mikro_touched(isobront_engine::Touch::Press(isobront_engine::Button::Rec), b.now);
    b.engine.mikro_touched(isobront_engine::Touch::Release(isobront_engine::Button::Rec), b.now);
    let question = number(&b);
    b.run(29_000);
    let late = b.now + Duration::from_millis(1001);
    assert_eq!(b.engine.control(Control::Start { question, tracks: 1 }, late), Err(Refusal::NotAsked));
    assert_eq!(b.engine.state().question, None);
}

/// Another song is opened on the recorder, and its name arrives between the
/// yes and the next message to the recorder. Nothing is recorded into it.
#[test]
fn a_record_is_not_sent_into_another_song() {
    let mut b = Bench::online();
    b.arm(0b1);
    while b.engine.busy() {
        b.run(1);
    }
    b.sent.clear();
    b.registers.insert([1, 0, 0], b'X');
    let name: Vec<u8> = (0..13).map(|i| b.registers[&[1, 0, i]]).collect();
    b.engine.command(Command::ReadSong, b.now).unwrap();
    b.now += Duration::from_millis(1);
    let asked = b.engine.poll(b.now);
    assert!(asked.iter().any(|m| m.get(5..9) == Some(&[0x11, 1, 0, 0][..])), "{asked:02X?}");
    b.engine.command(Command::Record { tracks: 1 }, b.now).unwrap();
    b.engine.receive(&isobront_proto::dt1(common::DEVICE, isobront_proto::Addr::new(1, 0, 0), &name), b.now);
    b.run(200);
    assert!(!record_sent(&b));
    assert_eq!(b.engine.state().record, Record::Off);
    assert_eq!(b.engine.state().song.as_ref().map(|name| &name[..1]), Some("X"));
    // Nobody is told that other tracks are armed: it is another song.
    let notice = &b.engine.state().notice;
    assert!(!notice.starts_with("Other tracks are armed"), "{notice}");
}

/// The window with the Tracker's audio cannot start now. All windows and the
/// Mikro show why, and nobody can say yes.
#[test]
fn a_question_that_is_held_takes_no_yes() {
    let mut b = Bench::online();
    b.arm(0b1);
    b.engine.pass(&Pass::Held("Stop local audio first.".into()));
    ask(&mut b, true).unwrap();
    let open = b.engine.state().question.clone().unwrap();
    assert_eq!((open.pass.as_deref(), open.held.as_deref()), (None, Some("Stop local audio first.")));
    b.sent.clear();
    assert_eq!(yes(&mut b, 1), Err(Refusal::PassWaits));
    assert_eq!(b.engine.state().question.as_ref().map(|q| q.checking), Some(false), "it stays, and waits");
    // Why it waits can change, and it can end.
    b.engine.pass(&Pass::Held("Wait for the VS to report Stop.".into()));
    assert_eq!(
        b.engine.state().question.as_ref().unwrap().held.as_deref(),
        Some("Wait for the VS to report Stop.")
    );
    b.engine.pass(&cued(0));
    let open = b.engine.state().question.clone().unwrap();
    assert_eq!((open.pass.as_deref(), open.held), (Some("Mono mix to T1"), None));
    assert!(!record_sent(&b));

    // A pass to track 1 while track 2 is armed too: nobody was asked about that.
    let mut b = Bench::online();
    b.arm(0b11);
    b.engine.pass(&cued(0));
    ask(&mut b, true).unwrap();
    b.run(10);
    let held = b.engine.state().question.as_ref().unwrap().held.clone();
    assert_eq!(held.as_deref(), Some("The armed tracks are not those of the Tracker pass."));
    assert_eq!(yes(&mut b, 0b1), Err(Refusal::TracksUnchecked), "other tracks are armed than these");
    assert_eq!(yes(&mut b, 0b11), Err(Refusal::PrintChanged), "the pass is to track 1 alone");
    // Track 2 is taken out again on the recorder.
    b.registers.insert([2, 0, 1], 1);
    b.run(1100);
    assert_eq!(b.engine.state().question.as_ref().unwrap().held, None);
}

/// A window of an older version that is still open says nothing of these.
#[test]
fn a_state_without_the_new_parts_can_be_read() {
    let mut text = serde_json::to_value(State::default()).unwrap();
    for part in ["question", "selected", "chosen", "mikro"] {
        assert!(text.as_object_mut().unwrap().remove(part).is_some(), "{part}");
    }
    let state: State = serde_json::from_value(text).unwrap();
    assert_eq!((state.question, state.selected, state.chosen), (None, Strip::Track(0), 0));
    assert!(state.mikro.on);
    // And a question as it was before it could be held or checked.
    let question = serde_json::json!({ "number": 3, "pass": null, "answered": false });
    let question: isobront_engine::Question = serde_json::from_value(question).unwrap();
    assert_eq!((question.held, question.checking), (None, false));
}

/// Time passes until the status of the tracks was read this often.
fn until_read(b: &mut Bench, times: usize) {
    for _ in 0..5000 {
        if reads(b).len() >= times {
            return;
        }
        b.run(1);
    }
    panic!("the tracks were read {} times and not {times}", reads(b).len());
}

/// The recorder was asked for the V-Tracks.
fn takes_asked(b: &Bench) -> bool {
    let takes = Strip::Track(0).address(Param::Take).unwrap().bytes();
    b.sent.iter().any(|(_, m)| m.get(5) == Some(&0x11) && m[6..9] == takes)
}

/// Forward or Rewind on the recorder itself: it winds from now on. A yes
/// that waits and a Record that was not sent yet were for one that stood.
#[test]
fn a_wind_at_the_recorder_takes_back_a_yes_and_a_record() {
    for button in [4, 5] {
        // The yes is said, and the recorder has not answered it yet.
        let mut b = Bench::online();
        b.arm(0b1);
        ask(&mut b, true).unwrap();
        b.run(100);
        while b.engine.busy() {
            b.run(1);
        }
        b.sent.clear();
        b.delay = Duration::from_millis(300);
        let question = number(&b);
        b.engine.control(Control::Start { question, tracks: 1 }, b.now).unwrap();
        b.run(50);
        assert!(b.engine.state().question.as_ref().unwrap().checking, "{button}");
        panel(&mut b, button);
        assert_eq!(b.engine.state().question, None, "{button}");
        let notice = b.engine.state().notice.clone();
        assert!(notice.starts_with("The recorder was wound before the recording began."), "{notice}");
        b.run(1000);
        assert!(!record_sent(&b), "{button}");

        // A Record that waits to be sent.
        let mut b = Bench::online();
        b.arm(0b1);
        b.sent.clear();
        b.engine.command(Command::Record { tracks: 1 }, b.now).unwrap();
        panel(&mut b, button);
        b.run(100);
        assert!(!record_sent(&b), "{button}");
        assert_eq!(b.engine.state().record, Record::Off, "{button}");
    }
}

/// REC and PLAY on the recorder, and then its answer to the yes, all before
/// anything else happens here. It records already, so there is nothing left
/// to say yes to.
#[test]
fn a_yes_starts_nothing_on_a_recorder_that_records_by_itself() {
    let mut b = Bench::online();
    b.arm(0b1);
    ask(&mut b, true).unwrap();
    b.run(100);
    while b.engine.busy() {
        b.run(1);
    }
    b.sent.clear();
    let question = number(&b);
    let at = b.now;
    let later = |ms: u64| at + Duration::from_millis(ms);
    b.engine.control(Control::Start { question, tracks: 1 }, at).unwrap();
    let out = b.engine.poll(later(1));
    assert!(out.iter().any(|m| m[0] == 0xF0 && m[5..9] == [0x11, 2, 0, 0]), "{out:02X?}");
    for button in [6, 3] {
        b.engine.receive(&[0xF0, 0x7F, 0x7F, 6, button, 0xF7], later(2));
    }
    b.engine.receive(&status(0b1), later(3));
    b.now = later(3);
    b.run(100);
    assert!(!record_sent(&b));
    assert_eq!(b.engine.state().question, None);
    assert!(b.engine.state().record.is_on(), "by its own buttons");
}

/// The answer to a read that was given up comes late, and the one to its
/// repeat later still. Each says what the tracks were when it was asked
/// for, whichever read is open when it comes. So neither says anything to a
/// yes from after both.
#[test]
fn two_late_answers_from_before_the_yes_start_nothing() {
    let mut b = Bench::online();
    b.arm(0b1);
    ask(&mut b, true).unwrap();
    b.run(100);
    while b.engine.busy() {
        b.run(1);
    }
    b.sent.clear();
    b.engine.command(Command::ReadTracks, b.now).unwrap();
    while !takes_asked(&b) {
        b.run(1);
    }
    // The first answer takes longer than anyone waits, and the one to the
    // repeat takes a while too.
    b.delay = Duration::from_millis(1550);
    until_read(&mut b, 1);
    b.delay = Duration::from_millis(200);
    until_read(&mut b, 2);
    // Both say track 1 alone. Now someone arms track 2 on the recorder, and
    // then the yes to track 1.
    b.registers.insert([2, 0, 1], 2);
    b.delay = Duration::from_millis(300);
    b.run(1);
    let question = number(&b);
    b.engine.control(Control::Start { question, tracks: 1 }, b.now).unwrap();
    // The first late answer ends the repeat, and the second one ends the
    // read that the yes asked for. The yes waits for one more.
    until_read(&mut b, 4);
    b.delay = Duration::from_millis(10);
    assert!(!record_sent(&b), "both answers were asked for before the yes");
    assert!(b.engine.state().question.as_ref().unwrap().checking, "it waits for an answer of its own");
    b.run(400);
    assert!(!record_sent(&b));
    assert_eq!(b.engine.state().armed(), 0b11);
    assert!(b.engine.state().notice.starts_with("Other tracks are armed now"), "{}", b.engine.state().notice);
}

/// The same, and the late answer to the repeat comes in two pieces. No
/// piece says which read it answers, so it is as old as the oldest read of
/// the tracks that still waits.
#[test]
fn a_late_answer_in_two_pieces_from_before_the_yes_starts_nothing() {
    let mut b = Bench::online();
    b.arm(0b1);
    ask(&mut b, true).unwrap();
    b.run(100);
    while b.engine.busy() {
        b.run(1);
    }
    b.sent.clear();
    b.engine.command(Command::ReadTracks, b.now).unwrap();
    while !takes_asked(&b) {
        b.run(1);
    }
    // The first answer takes longer than anyone waits. The one to the repeat
    // is on its way for longer still.
    b.delay = Duration::from_millis(1550);
    until_read(&mut b, 1);
    b.answering = false;
    until_read(&mut b, 2);
    b.answering = true;
    // Now someone arms track 2 on the recorder, and then the yes to track 1.
    b.registers.insert([2, 0, 1], 2);
    b.delay = Duration::from_millis(300);
    b.run(1);
    let question = number(&b);
    b.engine.control(Control::Start { question, tracks: 1 }, b.now).unwrap();
    // The first late answer ends the repeat. The read that the yes asked
    // for is open when the two pieces come: track 1 alone, as it was.
    until_read(&mut b, 3);
    let tracks = Strip::Track(0).address(Param::Status).unwrap();
    b.engine.receive(&isobront_proto::dt1(common::DEVICE, tracks, &[2, 1, 1, 1, 1, 1, 1, 1]), b.now);
    b.engine.receive(&isobront_proto::dt1(common::DEVICE, tracks.offset(8), &[1; 8]), b.now);
    until_read(&mut b, 4);
    b.delay = Duration::from_millis(10);
    assert!(!record_sent(&b), "both answers were asked for before the yes");
    assert!(b.engine.state().question.as_ref().unwrap().checking, "it waits for an answer of its own");
    b.run(400);
    assert!(!record_sent(&b));
    assert_eq!(b.engine.state().armed(), 0b11);
    assert!(b.engine.state().notice.starts_with("Other tracks are armed now"), "{}", b.engine.state().notice);
}

/// The recorder says between the start of the pass and the next message to
/// it that track 1 is on another V-Track now. The pass was agreed to on the
/// one before, so its Record is not sent.
#[test]
fn a_pass_is_not_recorded_on_another_v_track_than_it_was_agreed_to() {
    let mut b = Bench::online();
    let target = ready(&mut b);
    b.engine.pass(&Pass::Cued("Mono mix to T1".into(), target));
    ask(&mut b, true).unwrap();
    let question = number(&b);
    yes(&mut b, 1).unwrap();
    assert!(answered(&b));
    b.sent.clear();
    b.engine.record_pass(target, question, b.now).unwrap();
    assert!(b.engine.state().print.is_some());
    let takes = Strip::Track(0).address(Param::Take).unwrap();
    let mut chosen = [0; 16];
    chosen[0] = 1;
    b.engine.receive(&isobront_proto::dt1(common::DEVICE, takes, &chosen), b.now);
    b.run(100);
    assert!(!record_sent(&b));
    assert_eq!((b.engine.state().record, &b.engine.state().print), (Record::Off, &None));
    assert!(b.engine.state().notice.starts_with("The Tracker pass changed."), "{}", b.engine.state().notice);

    // Nothing changed: the same answer once more does not end the pass.
    let mut b = Bench::online();
    let target = ready(&mut b);
    b.engine.pass(&Pass::Cued("Mono mix to T1".into(), target));
    ask(&mut b, true).unwrap();
    let question = number(&b);
    yes(&mut b, 1).unwrap();
    b.sent.clear();
    b.engine.record_pass(target, question, b.now).unwrap();
    b.engine.receive(&isobront_proto::dt1(common::DEVICE, takes, &[0; 16]), b.now);
    b.run(100);
    assert!(record_sent(&b));
    assert_eq!(b.engine.state().print.as_ref().map(|run| run.target), Some(target));
}

/// The same as for a plain Record with a Tracker pass that its window has
/// started: its Record is not sent into the other song, and the pass is over.
#[test]
fn a_pass_is_not_recorded_into_another_song() {
    let mut b = Bench::online();
    let target = ready(&mut b);
    b.engine.pass(&Pass::Cued("Mono mix to T1".into(), target));
    ask(&mut b, true).unwrap();
    let question = number(&b);
    yes(&mut b, 1).unwrap();
    assert!(answered(&b));
    while b.engine.busy() {
        b.run(1);
    }
    b.sent.clear();
    b.registers.insert([1, 0, 0], b'X');
    let name: Vec<u8> = (0..13).map(|i| b.registers[&[1, 0, i]]).collect();
    b.engine.command(Command::ReadSong, b.now).unwrap();
    b.now += Duration::from_millis(1);
    let asked = b.engine.poll(b.now);
    assert!(asked.iter().any(|m| m.get(5..9) == Some(&[0x11, 1, 0, 0][..])), "{asked:02X?}");
    b.engine.record_pass(target, question, b.now).unwrap();
    assert!(b.engine.state().print.is_some());
    b.engine.receive(&isobront_proto::dt1(common::DEVICE, isobront_proto::Addr::new(1, 0, 0), &name), b.now);
    b.run(200);
    assert!(!record_sent(&b));
    assert_eq!((b.engine.state().record, &b.engine.state().print), (Record::Off, &None));
    assert_eq!(b.engine.state().song.as_ref().map(|name| &name[..1]), Some("X"));
}

/// A Record that is taken back puts back what the recorder did before it.
/// What the recorder said since then is newer than that, and stays.
#[test]
fn a_record_that_is_taken_back_leaves_what_the_recorder_said_since() {
    let mut b = Bench::online();
    b.arm(0b1);
    b.sent.clear();
    b.engine.command(Command::Record { tracks: 1 }, b.now).unwrap();
    // Track 2 is armed on the recorder, and REC and PLAY are pressed there.
    let (channel, cc) = Strip::Track(1).cc(Param::Status).unwrap();
    b.engine.receive(&[0xB0 | channel, cc, isobront_proto::TrackStatus::Arm.to_cc()], b.now);
    panel(&mut b, 6);
    panel(&mut b, 3);
    b.run(1);
    assert!(!record_sent(&b));
    let state = b.engine.state();
    assert_eq!(
        (state.record, state.motion),
        (Record::Pressed, isobront_engine::Motion::Playing),
        "it records"
    );
    assert!(state.notice.starts_with("Other tracks are armed"), "{}", state.notice);
}

/// A Record starts the song if that stood. One that is taken back ends the
/// song that it began, and no song that played before it.
#[test]
fn a_record_that_is_taken_back_ends_only_the_song_that_it_began() {
    for played in [false, true] {
        let mut b = Bench::online();
        b.arm(0b1);
        if played {
            b.engine.command(Command::Song(SongCommand::Play), b.now).unwrap();
            b.run(50);
        }
        let before = b.engine.state().session.playback;
        assert_eq!(before != isobront_engine::Playback::Stopped, played);
        b.engine.command(Command::Record { tracks: 1 }, b.now).unwrap();
        assert_ne!(b.engine.state().session.playback, isobront_engine::Playback::Stopped, "{played}");
        let (channel, cc) = Strip::Track(1).cc(Param::Status).unwrap();
        b.engine.receive(&[0xB0 | channel, cc, isobront_proto::TrackStatus::Arm.to_cc()], b.now);
        b.run(1);
        assert_eq!(b.engine.state().record, Record::Off, "{played}");
        assert_eq!(b.engine.state().session.playback, before, "{played}");
    }
}

/// The whole mixer is being read, and the status of the tracks waits its
/// turn far back. A yes does not wait behind all that: what it needs is
/// asked for next.
#[test]
fn what_a_yes_waits_for_is_asked_before_the_reads_that_wait() {
    let mut b = Bench::online();
    b.arm(0b1);
    while b.engine.busy() {
        b.run(1);
    }
    b.sent.clear();
    b.delay = Duration::from_millis(400);
    b.engine.command(Command::ReadMixer, b.now).unwrap();
    ask(&mut b, true).unwrap();
    b.run(5);
    let question = number(&b);
    b.engine.control(Control::Start { question, tracks: 1 }, b.now).unwrap();
    b.run(1400);
    assert!(record_sent(&b), "the tracks were read second, and not behind the mixer");
}

/// A change settles while a yes waits, and its read-back comes due. That
/// goes in front of the other reads, and what the yes waits for goes in
/// front of it: also in the one look in which the read-back comes due and
/// the recorder has just answered what was asked before.
#[test]
fn what_a_yes_waits_for_is_asked_before_a_read_back_that_comes_due() {
    let mut b = Bench::online();
    b.arm(0b1);
    while b.engine.busy() {
        b.run(1);
    }
    b.sent.clear();
    // A level is changed. Whether it arrived is read 300 ms later.
    let level = Command::Set { strip: Strip::Track(1), param: Param::Level, value: 90 };
    b.engine.command(level, b.now).unwrap();
    while b.engine.busy() || b.sent.is_empty() {
        b.run(1);
    }
    let changed = b.sent.iter().find(|(_, m)| m.len() == 3 && m[2] == 90).expect("the level went out").0;
    let due = changed + Duration::from_millis(300);
    // The song's name is read, and the yes is said while it is on its way.
    b.now += Duration::from_millis(1);
    b.engine.command(Command::ReadSong, b.now).unwrap();
    let out = b.engine.poll(b.now);
    assert!(out.iter().any(|m| m.get(5..9) == Some(&[0x11, 1, 0, 0][..])), "{out:02X?}");
    ask(&mut b, true).unwrap();
    let question = number(&b);
    b.engine.control(Control::Start { question, tracks: 1 }, b.now).unwrap();
    assert!(b.now < due);
    // Nobody looks until the name is there, and then the read-back is due.
    let name = isobront_proto::dt1(common::DEVICE, isobront_proto::Addr::new(1, 0, 0), b"Tobias01    \x00");
    b.engine.receive(&name, due);
    let out = b.engine.poll(due);
    let reads: Vec<_> = out.iter().filter(|m| m.get(5) == Some(&0x11)).map(|m| m[6..9].to_vec()).collect();
    assert_eq!(reads, [[2, 0, 0]], "the tracks first, and not the level");
}

/// The V-Tracks say nothing to an ordinary recording. That the recorder
/// does not answer a question about them ends no yes to one.
#[test]
fn a_question_about_the_v_tracks_without_an_answer_ends_no_plain_yes() {
    let mut b = Bench::online();
    while b.engine.busy() {
        b.run(1);
    }
    b.arm(0b1);
    b.sent.clear();
    // This time the recorder does not say the V-Tracks.
    let takes = Strip::Track(0).address(Param::Take).unwrap().bytes();
    let kept = b.registers.remove(&takes).unwrap();
    ask(&mut b, true).unwrap();
    while !takes_asked(&b) {
        b.run(1);
    }
    b.registers.insert(takes, kept);
    b.run(1400);
    let question = number(&b);
    b.engine.control(Control::Start { question, tracks: 1 }, b.now).unwrap();
    b.run(300);
    assert!(record_sent(&b), "the tracks were said in time, and a plain yes asks for no more");
}

/// Yes to a pass, and the recorder says that another track is armed too
/// before it has said the V-Tracks. The yes ends there, and the question
/// stays for whoever looks again.
#[test]
fn other_tracks_end_a_yes_to_a_pass_before_the_v_tracks_are_said() {
    let mut b = Bench::online();
    let target = ready(&mut b);
    b.engine.pass(&Pass::Cued("Mono mix to T1".into(), target));
    ask(&mut b, true).unwrap();
    b.run(100);
    while b.engine.busy() {
        b.run(1);
    }
    let question = number(&b);
    let at = b.now;
    let later = |ms: u64| at + Duration::from_millis(ms);
    b.engine.control(Control::Start { question, tracks: 1 }, at).unwrap();
    let out = b.engine.poll(later(1));
    assert!(out.iter().any(|m| m[0] == 0xF0 && m[5..9] == [0x11, 2, 0, 0]), "{out:02X?}");
    b.engine.receive(&status(0b11), later(2));
    let open = b.engine.state().question.clone().expect("it stays open");
    assert!(!open.checking && !open.answered);
    assert!(b.engine.state().notice.starts_with("Other tracks are armed now"), "{}", b.engine.state().notice);
    // The window sees the other track too, and says that it waits.
    b.engine.pass(&Pass::Held("Arm track 1 alone.".into()));
    let open = b.engine.state().question.clone().expect("nobody's yes is in the way");
    assert_eq!(open.held.as_deref(), Some("Arm track 1 alone."));
}

/// A window from an earlier state of this program said with `on` whether it
/// asks or closes. Read as the request is now, its no would ask. So the
/// request has another name, and the old one is no request.
#[test]
fn the_old_form_of_ask_is_no_request() {
    let old = [r#"{"control":"ask","on":false}"#, r#"{"control":"ask","on":true}"#, r#"{"control":"ask"}"#];
    for line in old {
        assert!(serde_json::from_str::<Control>(line).is_err(), "{line}");
    }
    let line = serde_json::to_string(&Control::Ask).unwrap();
    assert_eq!(line, r#"{"control":"ask_to_record"}"#);
    assert_eq!(serde_json::from_str::<Control>(&line).unwrap(), Control::Ask);
}
