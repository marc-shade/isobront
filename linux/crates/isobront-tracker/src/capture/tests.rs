use super::{
    testing::{Act, Folder, Script, Trouble, sample},
    *,
};
use std::sync::atomic::AtomicBool;

const RATE: u32 = 44100;

fn setup(folder: &Path, channels: &[u16]) -> Setup {
    Setup {
        input: "script".into(),
        rate: RATE,
        channels: channels.iter().map(|n| (*n, format!("Track {n}"))).collect(),
        folder: folder.to_owned(),
        song: "Jungle".into(),
        length: None,
    }
}

const LIMITS: Limits = Limits { queue: 10_000, longest: wave::LONGEST };

fn samples(path: &Path) -> Vec<i32> {
    hound::WavReader::open(path).unwrap().into_samples::<i32>().map(std::result::Result::unwrap).collect()
}

/// Starts at once, plays the script to its end and gives the take.
fn play(setup: Setup, mut script: Script, disk: Trouble, limits: Limits) -> Result<Recorded> {
    let open = Arc::new(AtomicBool::new(false));
    script.acts.push_front(Act::Gate(open.clone()));
    script.zero = Instant::now();
    let zero = script.zero;
    let capture = Capture::run(setup, Box::new(script), Box::new(disk), limits)?;
    capture.begin(Begin { at: zero, before: Duration::ZERO, place: None });
    open.store(true, Ordering::Release);
    capture.finish()
}

fn wanted(frames: impl Iterator<Item = u64>, channel: u16) -> Vec<i32> {
    frames.map(|frame| sample(frame, channel)).collect()
}

#[test]
fn every_sample_of_every_chosen_channel_arrives() {
    let folder = Folder::new("samples");
    for width in [2, 8, 18] {
        let channels = if width == 2 { vec![1, 2] } else { vec![width, 3, 1] };
        let script = Script::new(width, RATE, [Act::Sound(70_001), Act::Fail("unplugged.")]);
        let (path, take) = play(setup(&folder, &channels), script, Trouble::none(), LIMITS).unwrap().unwrap();
        assert_eq!((take.frames, take.gaps.len(), take.closed), (70_001, 0, true));
        assert_eq!(take.ended.as_deref(), Some("unplugged."));
        for (channel, file) in channels.iter().zip(&take.channels) {
            assert_eq!(file.file, format!("{channel:02}-Track {channel}.wav"));
            assert!(samples(&path.join(&file.file)) == wanted(0..70_001, *channel), "{width} {channel}");
        }
    }
    let numbers: Vec<_> = takes(&folder).unwrap().into_iter().map(|t| t.take.unwrap().number).collect();
    assert_eq!(numbers, [1, 2, 3]);
}

#[test]
fn lost_sound_is_told_and_what_follows_stays_in_its_place() {
    let folder = Folder::new("overrun");
    let acts = [Act::Sound(44_100), Act::Lose(4410), Act::Sound(44_100), Act::Lose(7), Act::Sound(441)];
    let (path, take) =
        play(setup(&folder, &[2]), Script::new(2, RATE, acts), Trouble::none(), LIMITS).unwrap().unwrap();
    let gap = |frame, frames| Gap { frame, frames, cause: Cause::Input };
    assert_eq!(take.gaps, [gap(44_100, 4410), gap(92_610, 7)]);
    let mut all = wanted(0..93_058, 2);
    all[44_100..48_510].fill(0);
    all[92_610..92_617].fill(0);
    assert!(samples(&path.join("02-Track 2.wav")) == all);
    assert_eq!(take.faults().len(), 3, "{:?}", take.faults());
}

#[test]
fn sound_lost_at_the_very_end_counts() {
    let folder = Folder::new("lost-end");
    let acts = [Act::Sound(44_100), Act::Lose(4410), Act::Fail("unplugged.")];
    let (path, take) =
        play(setup(&folder, &[1]), Script::new(1, RATE, acts), Trouble::none(), LIMITS).unwrap().unwrap();
    assert_eq!(take.gaps, [Gap { frame: 44_100, frames: 4410, cause: Cause::Input }]);
    assert_eq!(samples(&path.join("01-Track 1.wav")).len(), 48_510);
}

#[test]
fn a_late_word_of_a_new_start_shifts_nothing() {
    let folder = Folder::new("late");
    // The first sound tells its place, and only without it the start counts.
    let first = [Act::Sound(44_100), Act::Late(Duration::from_millis(20)), Act::Lose(4410)];
    let then = [Act::Sound(44_100), Act::Lose(441), Act::Blind, Act::Sound(4410), Act::Fail("over.")];
    let script = Script::new(1, RATE, first.into_iter().chain(then));
    let (path, take) = play(setup(&folder, &[1]), script, Trouble::none(), LIMITS).unwrap().unwrap();
    let gap = |frame, frames| Gap { frame, frames, cause: Cause::Input };
    assert_eq!(take.gaps, [gap(44_100, 4410), gap(92_610, 441)]);
    let sound = samples(&path.join("01-Track 1.wav"));
    assert!(sound[48_510..92_610] == wanted(48_510..92_610, 1));
    assert!(sound[93_051..] == wanted(93_051..97_461, 1));
}

#[test]
fn lost_sound_is_told_when_nobody_knows_how_much() {
    // The input was lost before it told where it is, and the start is known.
    let folder = Folder::new("blind");
    let acts = [Act::Blind, Act::Sound(441), Act::Lose(4410), Act::Sound(4410), Act::Fail("over.")];
    let (_, take) =
        play(setup(&folder, &[1]), Script::new(1, RATE, acts), Trouble::none(), LIMITS).unwrap().unwrap();
    assert_eq!(take.gaps, [Gap { frame: 441, frames: 4410, cause: Cause::Input }]);
    // By the clock, no time has passed.
    let acts = [Act::Sound(4410), Act::Lose(0), Act::Sound(4410), Act::Fail("over.")];
    let (path, take) =
        play(setup(&folder, &[1]), Script::new(1, RATE, acts), Trouble::none(), LIMITS).unwrap().unwrap();
    assert_eq!(take.gaps, [Gap { frame: 4410, frames: 0, cause: Cause::Input }]);
    assert!(samples(&path.join("01-Track 1.wav")) == wanted(0..8820, 1));
}

#[test]
fn what_was_lost_before_a_take_is_not_its_matter() {
    let folder = Folder::new("before");
    let open = Arc::new(AtomicBool::new(false));
    let acts = [
        Act::Sound(4410),
        Act::Lose(441),
        Act::Sound(4410),
        Act::Gate(open.clone()),
        Act::Sound(4410),
        Act::Fail("over."),
    ];
    let script = Script::new(1, RATE, acts);
    let at = script.moment(4851);
    let capture =
        Capture::run(setup(&folder, &[1]), Box::new(script), Box::new(Trouble::none()), LIMITS).unwrap();
    capture.begin(Begin { at, before: Duration::ZERO, place: None });
    open.store(true, Ordering::Release);
    let (path, take) = capture.finish().unwrap().unwrap();
    assert_eq!(take.gaps, []);
    assert!(samples(&path.join("01-Track 1.wav")) == wanted(4851..13_671, 1));
}

#[test]
fn an_input_that_only_starts_again_is_given_up() {
    let folder = Folder::new("restarts");
    let acts = std::iter::once(Act::Sound(44_100)).chain((0..1000).map(|_| Act::Lose(4410)));
    let (_, take) =
        play(setup(&folder, &[1]), Script::new(1, RATE, acts), Trouble::none(), LIMITS).unwrap().unwrap();
    assert!(take.ended.as_ref().unwrap().contains("gives no sound"), "{take:?}");
    // One that gives sound in between goes on.
    let acts = (0..50).flat_map(|_| [Act::Lose(441), Act::Sound(441)]).chain([Act::Fail("over.")]);
    let (_, take) =
        play(setup(&folder, &[1]), Script::new(1, RATE, acts), Trouble::none(), LIMITS).unwrap().unwrap();
    assert_eq!((take.gaps.len(), take.ended.as_deref()), (49, Some("over.")));
}

#[test]
fn the_silence_of_a_long_gap_leaves_the_reserve_alone() {
    let folder = Folder::new("long-gap");
    for (free, frames) in [(RESERVE + 2_645_999, 50_000), (RESERVE + 2_646_000, 491_441)] {
        let disk = Trouble::none();
        disk.free.store(u64::MAX / 2, Ordering::Release);
        let first = Arc::new(AtomicBool::new(false));
        let acts = [
            Act::Sound(50_000),
            Act::Gate(first.clone()),
            Act::Lose(441_000),
            Act::Sound(441),
            Act::Fail("over."),
        ];
        let script = Script::new(2, RATE, acts);
        let zero = script.zero;
        let capture =
            Capture::run(setup(&folder, &[1, 2]), Box::new(script), Box::new(disk.clone()), LIMITS).unwrap();
        capture.begin(Begin { at: zero, before: Duration::ZERO, place: None });
        while capture.progress().heard < 50_000 {
            thread::sleep(Duration::from_millis(1));
        }
        disk.free.store(free, Ordering::Release);
        first.store(true, Ordering::Release);
        let (_, take) = capture.finish().unwrap().unwrap();
        assert_eq!(take.frames, frames, "{take:?}");
        assert_eq!(take.ended.unwrap().contains("less than 1 GB"), frames == 50_000);
    }
}

#[test]
fn files_that_do_not_close_are_told_beside_the_first_trouble() {
    let folder = Folder::new("not-closed");
    let last = Arc::new(AtomicBool::new(false));
    let acts = [Act::Sound(60_000), Act::Gate(last.clone()), Act::Fail("unplugged.")];
    let (script, disk) = (Script::new(1, RATE, acts), Trouble::none());
    let zero = script.zero;
    let capture =
        Capture::run(setup(&folder, &[1]), Box::new(script), Box::new(disk.clone()), LIMITS).unwrap();
    capture.begin(Begin { at: zero, before: Duration::ZERO, place: None });
    while capture.progress().heard < 60_000 {
        thread::sleep(Duration::from_millis(1));
    }
    disk.broken.store(true, Ordering::Release);
    last.store(true, Ordering::Release);
    let (_, take) = capture.finish().unwrap().unwrap();
    let why = take.ended.as_deref().unwrap();
    assert!(why.contains("unplugged.") && why.contains("01-Track 1.wav could not be closed"), "{why}");
    assert!(!take.closed);
}

/// Two seconds in real time, and a disk that sleeps in the middle of them.
fn slow(queue: usize, sleep: Duration) -> (Vec<i32>, Take) {
    let folder = Folder::new("slow");
    let mut script = Script::new(1, RATE, [Act::Sound(88_200), Act::Fail("over.")]);
    script.real_time = true;
    let disk = Trouble { sleep: Some((60_000, sleep)), ..Trouble::none() };
    let limits = Limits { queue, ..LIMITS };
    let (path, take) = play(setup(&folder, &[1]), script, disk, limits).unwrap().unwrap();
    (samples(&path.join("01-Track 1.wav")), take)
}

#[test]
fn a_disk_that_waits_shorter_than_the_queue_loses_nothing() {
    let (samples, take) = slow(100, Duration::from_millis(600));
    assert_eq!(take.gaps, []);
    assert!(samples == wanted(0..88_200, 1));
}

#[test]
fn a_disk_that_waits_longer_makes_a_gap_of_the_right_length() {
    let (samples, take) = slow(20, Duration::from_millis(600));
    let [gap] = take.gaps[..] else { panic!("{:?}", take.gaps) };
    assert_eq!(gap.cause, Cause::Disk);
    // 600 ms, but for the 200 ms that the queue holds.
    assert!((13_000..23_000).contains(&gap.frames), "{gap:?}");
    let mut all = wanted(0..88_200, 1);
    all[gap.frame as usize..(gap.frame + gap.frames) as usize].fill(0);
    assert!(samples == all);
}

#[test]
fn a_full_disk_closes_the_take_with_equal_files() {
    let folder = Folder::new("full");
    let disk = Trouble { full: 300_001, ..Trouble::none() };
    let script = Script::new(2, RATE, [Act::Sound(88_200)]);
    let (path, take) = play(setup(&folder, &[1, 2]), script, disk, LIMITS).unwrap().unwrap();
    assert!(take.ended.as_ref().unwrap().contains("No space left"), "{take:?}");
    assert!(take.closed && take.frames > 44_100, "{take:?}");
    for channel in [1, 2] {
        let path = path.join(format!("0{channel}-Track {channel}.wav"));
        assert!(samples(&path) == wanted(0..take.frames, channel));
    }
}

#[test]
fn a_take_ends_before_the_disk_is_full() {
    let folder = Folder::new("reserve");
    let disk = Trouble::none();
    let (first, second) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let acts = [Act::Sound(50_000), Act::Gate(second.clone()), Act::Sound(500_000)];
    let mut script = Script::new(1, RATE, acts);
    script.acts.push_front(Act::Gate(first.clone()));
    let zero = script.zero;
    let capture =
        Capture::run(setup(&folder, &[1]), Box::new(script), Box::new(disk.clone()), LIMITS).unwrap();
    capture.begin(Begin { at: zero, before: Duration::ZERO, place: None });
    first.store(true, Ordering::Release);
    while capture.progress().frames < 44_100 {
        thread::sleep(Duration::from_millis(1));
    }
    disk.free.store(RESERVE - 1, Ordering::Release);
    second.store(true, Ordering::Release);
    let (_, take) = capture.finish().unwrap().unwrap();
    assert_eq!(take.ended.as_deref(), Some("the disk has less than 1 GB left."));
    assert!((88_000..90_000).contains(&take.frames), "{}", take.frames);
}

#[test]
fn too_little_room_is_refused_before_anything_is_made() {
    let folder = Folder::new("room");
    let needed = RESERVE + 600 * 44_100 * 3 * 2;
    for (free, good) in [(needed - 1, false), (needed, true)] {
        let disk = Trouble::none();
        disk.free.store(free, Ordering::Release);
        let script = Script::new(2, RATE, [Act::Sound(441)]);
        let result = play(setup(&folder, &[1, 2]), script, disk, LIMITS);
        assert_eq!(result.is_ok(), good, "{result:?}");
        if !good {
            assert!(result.unwrap_err().contains("not enough room"));
            assert_eq!(fs::read_dir(&*folder).unwrap().count(), 0);
        }
    }
}

/// The recorder starts at `frame`, and the word of it arrives after `known` more.
fn started(frame: u64, known: u64, before: u64) -> (Vec<i32>, Take) {
    let folder = Folder::new("begin");
    let open = Arc::new(AtomicBool::new(false));
    let acts =
        [Act::Sound(frame + known), Act::Gate(open.clone()), Act::Sound(44_100), Act::Fail("unplugged.")];
    let script = Script::new(1, RATE, acts);
    let at = script.moment(frame);
    let capture =
        Capture::run(setup(&folder, &[1]), Box::new(script), Box::new(Trouble::none()), LIMITS).unwrap();
    while capture.progress().heard < frame + known {
        thread::sleep(Duration::from_millis(1));
    }
    let before = Duration::from_millis(before);
    capture.begin(Begin { at, before, place: Some(1000) });
    open.store(true, Ordering::Release);
    let (path, take) = capture.finish().unwrap().unwrap();
    (samples(&path.join("01-Track 1.wav")), take)
}

#[test]
fn a_take_begins_before_the_moment_it_was_told() {
    // A block ends every 10 ms, and a take can begin anywhere in one.
    for (ms, before) in [(100, 4410), (97, 4278), (3, 132)] {
        let (samples, take) = started(220_500, 4410, ms);
        assert!(samples == wanted(220_500 - before..220_500 + 4410 + 44_100, 1), "{ms} ms");
        assert_eq!(take.place, Some(1000 - before as i64));
        assert_eq!(take.gaps, []);
    }
}

#[test]
fn a_take_that_was_told_too_late_knows_its_place() {
    // Two seconds are kept, and this word comes after three.
    let (samples, take) = started(220_500, 3 * 44_100, 100);
    let first = 220_500 + (take.place.unwrap() - 1000) as u64;
    assert!((264_000..265_100).contains(&first), "{first}");
    assert!(samples == wanted(first..220_500 + 4 * 44_100, 1));
}

#[test]
fn stopped_before_its_beginning_it_leaves_nothing() {
    let folder = Folder::new("nothing");
    let script = Script::new(1, RATE, [Act::Sound(4410), Act::Gate(Arc::new(AtomicBool::new(true)))]);
    let zero = script.zero;
    let capture =
        Capture::run(setup(&folder, &[1]), Box::new(script), Box::new(Trouble::none()), LIMITS).unwrap();
    // The recorder starts in an hour.
    capture.begin(Begin { at: zero + Duration::from_secs(3600), before: Duration::ZERO, place: None });
    assert_eq!(capture.finish().unwrap_err(), "The script is over.");
    assert_eq!(fs::read_dir(&*folder).unwrap().count(), 0);

    let mut script = Script::new(1, RATE, [Act::Sound(441_000)]);
    script.real_time = true;
    let capture =
        Capture::run(setup(&folder, &[1]), Box::new(script), Box::new(Trouble::none()), LIMITS).unwrap();
    capture.stop();
    assert_eq!(capture.finish(), Ok(None));
    assert_eq!(fs::read_dir(&*folder).unwrap().count(), 0);
}

#[test]
fn files_that_cannot_be_made_leave_no_empty_take() {
    let folder = Folder::new("no-files");
    let script = Script::new(2, RATE, [Act::Sound(44_100)]);
    let disk = Trouble { full: 1000, ..Trouble::none() };
    let why = play(setup(&folder, &[1, 2]), script, disk, LIMITS).unwrap_err();
    assert!(why.contains("02-Track 2.wav") && why.contains("No space left"), "{why}");
    assert_eq!(fs::read_dir(folder.join("Jungle")).unwrap().count(), 0);
}

#[test]
fn a_length_is_kept_to_the_frame() {
    let folder = Folder::new("length");
    let length = |frames: u64| Some(Duration::from_secs_f64(frames as f64 / 44_100.0));
    let script = Script::new(1, RATE, [Act::Sound(441_000)]);
    let wish = Setup { length: length(60_000), ..setup(&folder, &[1]) };
    let (path, take) = play(wish, script, Trouble::none(), LIMITS).unwrap().unwrap();
    assert_eq!((take.frames, &take.ended), (60_000, &None));
    assert!(samples(&path.join("01-Track 1.wav")) == wanted(0..60_000, 1));
    // The size of a WAV file is a limit that nobody asked for.
    let script = Script::new(1, RATE, [Act::Sound(441_000)]);
    let limits = Limits { longest: 50_000, ..LIMITS };
    let wish = Setup { length: length(60_000), ..setup(&folder, &[1]) };
    let (_, take) = play(wish, script, Trouble::none(), limits).unwrap().unwrap();
    assert_eq!((take.frames, take.ended.as_deref()), (50_000, Some("a WAV file cannot be longer.")));
}

#[test]
fn an_unfinished_take_is_good_up_to_its_last_second() {
    let folder = Folder::new("unfinished");
    let open = Arc::new(AtomicBool::new(false));
    let last = Arc::new(AtomicBool::new(false));
    let acts = [Act::Gate(open.clone()), Act::Sound(100_000), Act::Gate(last.clone())];
    let script = Script::new(1, RATE, acts);
    let zero = script.zero;
    let capture =
        Capture::run(setup(&folder, &[1]), Box::new(script), Box::new(Trouble::none()), LIMITS).unwrap();
    capture.begin(Begin { at: zero, before: Duration::ZERO, place: None });
    open.store(true, Ordering::Release);
    while capture.progress().frames < 88_200 {
        thread::sleep(Duration::from_millis(1));
    }
    let found = takes(&folder).unwrap().remove(0);
    let take = found.take.unwrap();
    assert!(!take.closed && take.faults()[0].contains("cut off"));
    assert_eq!(take.frames, 88_200);
    assert!(samples(&found.folder.join("01-Track 1.wav")) == wanted(0..88_200, 1));
    last.store(true, Ordering::Release);
    assert_eq!(capture.finish().unwrap().unwrap().1.frames, 100_000);
}

#[test]
fn silence_and_a_wrong_rate_are_faults() {
    let folder = Folder::new("faults");
    let script = Script::new(1, RATE, [Act::Silence(88_200), Act::Fail("over.")]);
    let (_, take) = play(setup(&folder, &[1]), script, Trouble::none(), LIMITS).unwrap().unwrap();
    assert!(take.faults().iter().any(|f| f.contains("digital silence")), "{:?}", take.faults());

    // The recorder sends 44100 frames a second, and the program was told 48000.
    for seconds in [4, 14] {
        let script = Script::new(1, RATE, [Act::Sound(44_100 * seconds), Act::Fail("over.")]);
        let wish = Setup { rate: 48_000, ..setup(&folder, &[1]) };
        let (_, take) = play(wish, script, Trouble::none(), LIMITS).unwrap().unwrap();
        assert!((take.measured_rate.unwrap() - 44_100.0).abs() < 1.0, "{take:?}");
        assert!(
            take.faults().iter().any(|f| f.contains("at 44100 Hz and not at 48000 Hz")),
            "{:?}",
            take.faults()
        );
    }
}

#[test]
fn meters_show_the_chosen_channels() {
    let folder = Folder::new("meters");
    let open = Arc::new(AtomicBool::new(false));
    let script = Script::new(2, RATE, [Act::Sound(441), Act::Gate(open.clone())]);
    let capture =
        Capture::run(setup(&folder, &[2]), Box::new(script), Box::new(Trouble::none()), LIMITS).unwrap();
    let mut peaks = capture.progress().peaks;
    while peaks == [0.0] {
        thread::sleep(Duration::from_millis(1));
        peaks = capture.progress().peaks;
    }
    assert_eq!(peaks, [sample(440, 2) as f32 / FULL]);
    assert_eq!(capture.progress().stage, Stage::Ready);
    open.store(true, Ordering::Release);
    assert!(capture.finish().is_err());
}

#[test]
fn wrong_wishes_are_refused() {
    let folder = Folder::new("wishes");
    let refused = |setup: Setup, words: &str| {
        let why = check(&setup).unwrap_err();
        assert!(why.contains(words), "{why}");
    };
    refused(setup(&folder, &[]), "at least one");
    refused(setup(&folder, &[1, 0]), "from 1");
    refused(setup(&folder, &[3, 1, 3]), "Channel 3 is named twice");
    refused(Setup { song: " ..".into(), ..setup(&folder, &[1]) }, "name of a song");
    refused(Setup { length: Some(Duration::ZERO), ..setup(&folder, &[1]) }, "a length");
    assert_eq!(check(&setup(&folder, &[2, 7, 1])), Ok(7));
}
