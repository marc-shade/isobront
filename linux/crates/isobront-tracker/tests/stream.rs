//! A stream that stays open for the pads, on the ALSA PCM `null` in real
//! time. No sound card is opened.
use isobront_engine::{Command, Engine, Song, SongCommand};
use isobront_tracker::{Bus, Device, Kit, Playback, Progress, Render, Stage, Step, edit, tick_frame};
use std::{
    thread::sleep,
    time::{Duration, Instant},
};

const RATE: u32 = 44100;
/// At this tempo and rate a tick is 441 frames.
const BPM: u16 = 250;
const TICK: u64 = 441;
/// One bar.
const ROUND: u64 = 96 * TICK;

fn null() -> Device {
    Device { name: "null".into(), digital: false }
}

fn change(engine: &mut Engine, change: SongCommand) {
    engine.command(Command::Song(change), Duration::ZERO).unwrap();
}

/// A song of four bars at this tempo, with a Kick on each of these steps of
/// its first bar.
fn song(bpm: u16, kicks: &[usize]) -> Song {
    let mut engine = Engine::new(16);
    if engine.state().session.song.bpm() != bpm {
        change(&mut engine, SongCommand::Tempo { bpm });
    }
    for &row in kicks {
        let cell = edit(&engine.state().session.song, 0, row, 0, Some(Step::brush(0))).unwrap();
        change(&mut engine, cell);
    }
    (*engine.state().session.song).clone()
}

/// The first bar of the song, for a stream that stays open.
fn live(song: &Song) -> Render {
    Render::live(song, Kit::default(), RATE, Some(0)).unwrap()
}

/// Looks at the stream until this is so.
fn wait(player: &Playback, what: &str, check: impl Fn(&Progress) -> bool) -> Progress {
    let until = Instant::now() + Duration::from_secs(8);
    loop {
        let progress = player.progress();
        if check(&progress) {
            return progress;
        }
        assert!(Instant::now() < until, "{what}: {progress:?}");
        sleep(Duration::from_millis(1));
    }
}

/// The frames of the song that were played between two looks at a round.
fn played(from: u64, to: u64) -> u64 {
    (to + ROUND - from) % ROUND
}

#[test]
fn a_live_stream_rests_open_and_plays_when_told() {
    assert_eq!(tick_frame(1, BPM, RATE), TICK);
    let player = Playback::live(null(), live(&song(BPM, &[0, 8])), Bus::Mix).unwrap();
    let handle = player.handle().unwrap();
    // It opens and rests, with the small buffer.
    let open = wait(&player, "open", |p| p.stage == Stage::Holding);
    assert_eq!((open.period, open.buffer), (128, 384));
    assert_eq!((open.elapsed, open.peaks, open.underruns), (0, [0.0; 2], 0));
    assert_eq!(handle.span(), None);
    assert_eq!(handle.heard(Instant::now()), None);
    assert_eq!(handle.delay(), Some(Duration::ZERO));

    // A strike sounds while the song rests. The song stays where it is.
    assert!(handle.play(1, 60, 100));
    let struck = wait(&player, "a strike", |p| p.peaks[0] > 0.0);
    assert_eq!((struck.stage, struck.elapsed), (Stage::Holding, 0));
    assert_eq!(handle.heard(Instant::now()), None);
    // A release of a note that it does not hold is taken and does nothing.
    assert!(handle.play(5, 41, 0));

    // The song plays from its first step.
    assert!(handle.song(true));
    wait(&player, "the song", |p| p.stage == Stage::Playing);
    assert_eq!(handle.span(), Some((0, 96)));
    // What is heard lies between two looks at the frame of the song.
    let mut looks = 0;
    while looks < 20 {
        let before = player.progress().elapsed;
        let heard = handle.heard(Instant::now());
        let after = player.progress().elapsed;
        // Not across the end of the round, where the ticks begin again.
        if before <= after && after < ROUND {
            let tick = u64::from(heard.unwrap());
            assert!(before / TICK <= tick && tick <= after / TICK, "{before} {tick} {after}");
            looks += 1;
        }
        sleep(Duration::from_millis(7));
    }
    // It goes round.
    let far = wait(&player, "half of the round", |p| p.elapsed > ROUND / 2).elapsed;
    let again = wait(&player, "the next round", |p| p.elapsed < far);
    assert_eq!(again.stage, Stage::Playing);
    wait(&player, "half of the round again", |p| p.elapsed > ROUND / 2);

    // The song rests: it stays where it was, and nothing of it is heard.
    assert!(handle.song(false));
    let held = wait(&player, "the rest", |p| p.stage == Stage::Holding).elapsed;
    assert!(held > ROUND / 2);
    sleep(Duration::from_millis(30));
    assert_eq!(player.progress().elapsed, held);
    assert_eq!(handle.span(), None);
    assert_eq!(handle.heard(Instant::now()), None);
    assert_eq!(handle.delay(), Some(Duration::ZERO));

    // It begins again at its first step, not where it rested.
    assert!(handle.song(true));
    let begun = wait(&player, "the song again", |p| p.stage == Stage::Playing);
    assert!(begun.elapsed < ROUND / 2, "{}", begun.elapsed);
    assert_eq!(begun.underruns, 0);
    player.stop();
    player.finish().unwrap();
}

/// The song is told just behind its first step that it goes round no more. What
/// was heard before that is the end of the round before.
#[test]
fn the_round_before_is_still_heard_when_the_song_goes_round_no_more() {
    let player = Playback::live(null(), live(&song(BPM, &[0])), Bus::Mix).unwrap();
    let handle = player.handle().unwrap();
    wait(&player, "open", |p| p.stage == Stage::Holding);
    assert!(handle.song(true));
    let far = wait(&player, "half of the round", |p| p.elapsed > ROUND / 2).elapsed;
    wait(&player, "the next round", |p| p.elapsed < far);
    player.set_looping(false).unwrap();
    wait(&player, "the last round", |_| handle.once());
    // Half a round ago lies in the round before, as long as less of this one
    // was played.
    let now = Instant::now();
    let heard = handle.heard(now - Duration::from_millis(480));
    assert!(player.progress().elapsed < ROUND / 3, "This computer was too busy for the test.");
    assert!(heard.is_some_and(|tick| (48..96).contains(&tick)), "{heard:?}");
    // The end of this round is the end, also in its tail.
    wait(&player, "the end", |p| p.stage == Stage::Holding || p.elapsed > ROUND + 1000);
    assert_eq!(handle.heard(Instant::now()), None);
    player.stop();
    player.finish().unwrap();
}

#[test]
fn a_song_that_ends_leaves_the_stream_open() {
    let player = Playback::live(null(), live(&song(BPM, &[0])), Bus::Mix).unwrap();
    let handle = player.handle().unwrap();
    wait(&player, "open", |p| p.stage == Stage::Holding);
    assert!(handle.song(true));
    wait(&player, "the song", |p| p.stage == Stage::Playing);
    // Arrange puts it near its end and lets it end there.
    player.arrange(Some(ROUND - 2000), false).unwrap();
    let ended = wait(&player, "the end", |p| p.stage == Stage::Holding);
    // It played to the end of its tail and no further.
    assert!(ended.elapsed > ROUND && ended.error.is_none());
    sleep(Duration::from_millis(30));
    let rests = player.progress();
    assert_eq!((rests.stage, rests.elapsed), (Stage::Holding, ended.elapsed));
    assert_eq!(handle.span(), None);
    assert_eq!(handle.heard(Instant::now()), None);
    // The stream is still there for a strike and for the song.
    wait(&player, "silence", |p| p.peaks[0] < 0.0001);
    assert!(handle.play(0, 60, 100));
    wait(&player, "a strike", |p| p.peaks[0] > 0.01);
    assert!(handle.song(true));
    let begun = wait(&player, "the song again", |p| p.stage == Stage::Playing);
    assert!(begun.elapsed < ROUND / 2);
    player.stop();
    player.finish().unwrap();
}

#[test]
fn it_does_not_run_ahead_of_the_clock() {
    // The PCM `null` takes frames at any speed. The stream keeps the time
    // itself. It is opened for a song without a note.
    let player = Playback::live(null(), live(&song(BPM, &[])), Bus::Mix).unwrap();
    let handle = player.handle().unwrap();
    wait(&player, "open", |p| p.stage == Stage::Holding);
    assert!(handle.song(true));
    wait(&player, "the song", |p| p.stage == Stage::Playing);
    let mut best = 0.0_f64;
    for _ in 0..3 {
        let (from, start) = (player.progress().elapsed, Instant::now());
        sleep(Duration::from_millis(300));
        // The later look comes first, so the time is never too short.
        let (to, time) = (player.progress().elapsed, start.elapsed());
        let due = time.as_secs_f64() * f64::from(RATE);
        let frames = played(from, to) as f64;
        assert!(frames <= due + 3.0 * 128.0, "{frames} frames in {time:?}");
        best = best.max(frames / due);
    }
    // And it does not fall far behind, at least once in three times.
    assert!(best >= 0.8, "{best}");
    assert_eq!(player.progress().underruns, 0);
}

#[test]
fn one_that_ended_takes_nothing() {
    // It was stopped.
    let player = Playback::live(null(), live(&song(BPM, &[0])), Bus::Mix).unwrap();
    let handle = player.handle().unwrap();
    wait(&player, "open", |p| p.stage == Stage::Holding);
    assert!(handle.song(true));
    wait(&player, "the song", |p| p.stage == Stage::Playing);
    assert!(handle.span().is_some() && handle.delay().is_some());
    player.stop();
    assert!(!handle.play(0, 60, 100));
    assert!(!handle.song(true));
    wait(&player, "the end", |p| p.stage == Stage::Finished);
    assert!(!handle.play(0, 60, 100));
    assert!(!handle.play(0, 60, 0));
    assert!(!handle.song(true));
    assert!(!handle.song(false));
    assert_eq!((handle.span(), handle.heard(Instant::now()), handle.delay()), (None, None, None));
    player.finish().unwrap();

    // A preview ended by itself.
    let once = Render::new(&song(BPM, &[0]), Kit::default(), RATE, Some(0), false).unwrap();
    let player = Playback::start(null(), once, Bus::Mix, false).unwrap();
    let handle = player.handle().unwrap();
    wait(&player, "the end", |p| p.stage == Stage::Finished);
    assert!(!handle.play(0, 60, 100));
    assert!(!handle.song(true));
    assert_eq!((handle.span(), handle.heard(Instant::now()), handle.delay()), (None, None, None));
    player.finish().unwrap();

    // It could not be opened.
    let nothing = Device { name: String::new(), digital: false };
    let player = Playback::live(nothing, live(&song(BPM, &[0])), Bus::Mix).unwrap();
    let handle = player.handle().unwrap();
    let failed = wait(&player, "the failure", |p| p.stage == Stage::Failed);
    assert_eq!(failed.error.as_deref(), Some("Choose an ALSA PCM."));
    assert!(!handle.play(0, 60, 100));
    assert!(!handle.song(true));
    assert_eq!((handle.span(), handle.heard(Instant::now()), handle.delay()), (None, None, None));
    assert_eq!(player.finish(), Err("Choose an ALSA PCM.".into()));
}

#[test]
fn a_cued_pass_gives_no_handle_and_takes_no_song() {
    let once = Render::new(&song(BPM, &[0]), Kit::default(), RATE, Some(0), false).unwrap();
    let player = Playback::start(null(), once, Bus::Pair(0), true).unwrap();
    assert!(player.handle().is_none());
    // It has the buffer of a pass, not the small one.
    let ready = wait(&player, "ready", |p| p.stage == Stage::Ready);
    assert_eq!((ready.period, ready.buffer), (256, 1280));
    let same = Render::new(&song(BPM, &[0, 4]), Kit::default(), RATE, Some(0), false).unwrap();
    assert_eq!(player.take_over(same), Err("A recording pass keeps its song.".into()));
    assert_eq!(
        player.load(live(&song(BPM, &[0])), true),
        Err("Only an output that stays open takes another song.".into())
    );
    assert_eq!(player.progress().stage, Stage::Ready);
}

#[test]
fn a_preview_takes_strikes_and_a_changed_song() {
    // A pair that goes round.
    let round = |song: &Song| Render::new(song, Kit::default(), RATE, Some(0), true).unwrap();
    let player = Playback::start(null(), round(&song(BPM, &[0])), Bus::Pair(0), false).unwrap();
    let handle = player.handle().unwrap();
    let plays = wait(&player, "the preview", |p| p.stage == Stage::Playing && p.elapsed > 0);
    assert_eq!((plays.period, plays.buffer), (256, 1280));
    assert!(handle.play(1, 60, 100));
    assert_eq!(handle.span(), Some((0, 96)));
    // It is no stream that stays open: the song is not started or stopped on it.
    assert!(!handle.song(true));
    assert!(!handle.song(false));
    assert_eq!(
        player.load(live(&song(BPM, &[0])), true),
        Err("Only an output that stays open takes another song.".into())
    );
    // The same round with other notes is taken over. Another tempo or
    // another bar is not.
    player.take_over(round(&song(BPM, &[0, 4]))).unwrap();
    let other = Err("The song has another tempo or length now.".to_owned());
    assert_eq!(player.take_over(round(&song(BPM - 1, &[0]))), other);
    let second = Render::live(&song(BPM, &[0]), Kit::default(), RATE, Some(1)).unwrap();
    assert_eq!(player.take_over(second), other);
    sleep(Duration::from_millis(20));
    let still = player.progress();
    assert_eq!((still.stage, still.error), (Stage::Playing, None));
    player.stop();
    player.finish().unwrap();
}

#[test]
fn a_stream_that_stays_open_takes_another_song() {
    let player = Playback::live(null(), live(&song(BPM, &[0])), Bus::Mix).unwrap();
    let handle = player.handle().unwrap();
    wait(&player, "open", |p| p.stage == Stage::Holding);
    // Another tempo, and the whole song: it plays at once.
    let whole = Render::live(&song(125, &[0]), Kit::default(), RATE, None).unwrap();
    player.load(whole, true).unwrap();
    wait(&player, "the other song", |p| p.stage == Stage::Playing);
    assert_eq!(handle.span(), Some((0, 4 * 96)));
    // From now on that round counts for what is taken over.
    let other = Err("The song has another tempo or length now.".to_owned());
    assert_eq!(player.take_over(live(&song(BPM, &[0, 4]))), other);
    // Its last bar ends where the song ends, but it is another round.
    let last = Render::live(&song(125, &[0]), Kit::default(), RATE, Some(3)).unwrap();
    assert_eq!(player.take_over(last), other);
    let same = Render::live(&song(125, &[0, 4]), Kit::default(), RATE, None).unwrap();
    player.take_over(same).unwrap();
    // Notes that come into the round that plays are heard.
    player.load(live(&song(BPM, &[])), true).unwrap();
    wait(&player, "the empty song", |p| p.stage == Stage::Playing && p.elapsed < ROUND);
    wait(&player, "silence", |p| p.peaks[0] < 0.0001);
    sleep(Duration::from_millis(50));
    assert!(player.progress().peaks[0] < 0.0001);
    player.take_over(live(&song(BPM, &[0, 2, 4, 6, 8, 10, 12, 14]))).unwrap();
    wait(&player, "the new notes", |p| p.peaks[0] > 0.01);
    // One that rests when it is loaded: the song is at its start.
    wait(&player, "some of the song", |p| p.elapsed > 2000);
    player.load(live(&song(BPM, &[0])), false).unwrap();
    let rests = wait(&player, "the rest", |p| p.stage == Stage::Holding);
    assert_eq!((rests.elapsed, handle.span()), (0, None));
    // Another rate needs another stream.
    let slow = Render::live(&song(BPM, &[0]), Kit::default(), 48000, Some(0)).unwrap();
    assert_eq!(player.load(slow, true), Err("The output is open at another rate.".into()));
    assert_eq!(player.progress().stage, Stage::Holding);
    player.stop();
    player.finish().unwrap();
}

#[test]
fn a_song_that_rests_lets_its_notes_go() {
    // The Air is held for the whole bar.
    let mut engine = Engine::new(16);
    change(&mut engine, SongCommand::Tempo { bpm: 60 });
    let held = Step { gate: 95, ..Step::brush(7) };
    let cell = edit(&engine.state().session.song, 0, 0, 7, Some(held)).unwrap();
    change(&mut engine, cell);
    let player = Playback::live(null(), live(&engine.state().session.song), Bus::Mix).unwrap();
    let handle = player.handle().unwrap();
    wait(&player, "open", |p| p.stage == Stage::Holding);
    assert!(handle.song(true));
    wait(&player, "the Air", |p| p.peaks[0] > 0.01);
    sleep(Duration::from_millis(300));
    assert!(handle.song(false));
    let rested = Instant::now();
    wait(&player, "silence", |p| p.stage == Stage::Holding && p.peaks[0] < 0.001);
    // Its release is half a second, and silence shows after 0.6 s. Held, it
    // would ring for five seconds.
    assert!(rested.elapsed() < Duration::from_millis(3500), "{:?}", rested.elapsed());
}

#[test]
fn a_stream_plays_from_the_moment_it_is_told_to() {
    let player = Playback::live(null(), live(&song(BPM, &[0])), Bus::Mix).unwrap();
    let handle = player.handle().unwrap();
    // It is not open yet, or it rests.
    assert!(!player.plays());
    wait(&player, "open", |p| p.stage == Stage::Holding);
    assert!(handle.open() && !player.plays());
    // Its thread has not seen the song yet, and it counts already.
    player.load(live(&song(BPM, &[0, 4])), true).unwrap();
    assert!(player.plays());
    wait(&player, "the song", |p| p.stage == Stage::Playing);
    assert!(player.plays());
    // It was told to rest, and does.
    assert!(handle.song(false));
    wait(&player, "the rest", |p| p.stage == Stage::Holding);
    assert!(!player.plays());
    // A song that is loaded to rest does not play.
    player.load(live(&song(BPM, &[0])), false).unwrap();
    assert!(!player.plays());
    // One that ended while nobody looked does not play for ever.
    let mut end = Render::new(&song(BPM, &[0]), Kit::default(), RATE, Some(0), false).unwrap();
    end.locate(ROUND - 2000).unwrap();
    player.load(end, true).unwrap();
    assert!(player.plays());
    sleep(Duration::from_millis(1500));
    assert!(!player.plays());
    // Its handle starts the song too.
    assert!(handle.song(true));
    wait(&player, "the song again", |p| p.stage == Stage::Playing);
    assert!(player.plays() && handle.open());
    // It was asked to stop, and it ended.
    player.stop();
    assert!(!handle.open());
    wait(&player, "the end", |p| p.stage == Stage::Finished);
    assert!(!player.plays());
    player.finish().unwrap();
}

#[test]
fn a_preview_is_ended_from_its_handle() {
    let round = Render::new(&song(BPM, &[0]), Kit::default(), RATE, Some(0), true).unwrap();
    let player = Playback::start(null(), round, Bus::Pair(0), false).unwrap();
    let handle = player.handle().unwrap();
    wait(&player, "the preview", |p| p.stage == Stage::Playing);
    assert!(handle.end());
    // It is told once. After that nothing is up.
    assert!(!handle.end());
    wait(&player, "the end", |p| p.stage == Stage::Finished);
    assert!(player.stop_requested() && !handle.end());
    player.finish().unwrap();
    // A stream that stays open is not ended by its handle.
    let player = Playback::live(null(), live(&song(BPM, &[0])), Bus::Mix).unwrap();
    let handle = player.handle().unwrap();
    wait(&player, "open", |p| p.stage == Stage::Holding);
    assert!(!handle.end() && !player.stop_requested());
    sleep(Duration::from_millis(30));
    assert!(handle.open() && player.progress().stage == Stage::Holding);
    player.stop();
    player.finish().unwrap();
}
