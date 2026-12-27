//! What is told about a song, against songs and sounds whose numbers are known before.
//! No sound device is opened.
use std::{
    f64::consts::TAU,
    fs,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};
use vs_engine::{Command, Engine, Note, Song, SongCommand, key_name};
use vs_tracker::{Kit, export, report};

const RATE: u32 = 44100;

/// A kit with these sounds in 32-bit float: the lane and the samples. The other lanes are built in.
fn kit(sounds: &[(usize, Vec<f32>)]) -> Kit {
    static MADE: AtomicU32 = AtomicU32::new(0);
    let number = MADE.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("vs-tracker-report-{}-{number}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    for (lane, samples) in sounds {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: RATE,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let mut file = hound::WavWriter::create(dir.join(format!("{:02}.wav", lane + 1)), spec).unwrap();
        samples.iter().for_each(|&x| file.write_sample(x).unwrap());
        file.finalize().unwrap();
    }
    let kit = Kit::load(&dir).unwrap();
    fs::remove_dir_all(dir).unwrap();
    kit
}

/// 3 seconds that stand at one value: its level in the song is known exactly.
fn flat(value: f32) -> Vec<f32> {
    vec![value; 3 * RATE as usize]
}

/// 3 seconds of a sine.
fn sine(hz: f64, amplitude: f64) -> Vec<f32> {
    let sample = |i: u32| amplitude * (TAU * hz * f64::from(i) / f64::from(RATE)).sin();
    (0..3 * RATE).map(|i| sample(i) as f32).collect()
}

const KICK: u8 = 0;
const HATS: u8 = 2;
const SUB: u8 = 4;
const REESE: u8 = 5;
const KEYS: u8 = 6;
const AIR: u8 = 7;

/// A note at the full velocity. A bar has 16 rows of 6 ticks. Both count from 1.
fn note(lane: u8, bar: u32, row: u32, key: &str, ticks: u32) -> Note {
    let start = 96 * (bar - 1) + 6 * (row - 1);
    let key = (0..128).find(|&number| key_name(number) == key).unwrap();
    Note { start, length: ticks, channel: lane, key, velocity: 127 }
}

/// A song at 120 BPM: a bar has two seconds, 88,200 frames.
fn song(bars: u16, notes: Vec<Note>) -> Arc<Song> {
    let mut engine = Engine::new(16);
    for change in [SongCommand::Bars { bars }, SongCommand::Notes { remove: vec![], add: notes }] {
        engine.command(Command::Song(change), Duration::ZERO).unwrap();
    }
    engine.state().session.song.clone()
}

fn told(song: &Song, kit: &Kit) -> report::Report {
    report::report(song, kit, "Night").unwrap()
}

/// Decibels, within 0.1.
fn near(db: Option<f64>, expected: f64) {
    let db = db.expect("a level");
    assert!((db - expected).abs() < 0.1001, "{db} dB, not {expected}");
}

#[test]
fn the_levels_are_those_of_the_kit() {
    // Bars 1 to 8 have both lanes, bars 9 and 10 Kick alone. The 6 ticks between two notes are
    // longer than the fade of a lane, so no two notes add up.
    let kit = kit(&[(0, flat(0.5)), (4, flat(0.5))]);
    let kicks = (1..=10).map(|bar| note(KICK, bar, 1, "C4", 90));
    let subs = (1..=8).map(|bar| note(SUB, bar, 1, "F1", 90));
    let told = told(&song(10, kicks.chain(subs).collect()), &kit);
    assert_eq!((told.kit.as_str(), told.bars, told.bpm), ("Night", 10, 120));
    assert_eq!((told.seconds, told.events), (20.0, 36));
    assert_eq!((told.whole.from, told.whole.to), (1, 10));
    let bars = told.sections.iter().map(|part| (part.from, part.to));
    assert_eq!(bars.collect::<Vec<_>>(), [(1, 8), (9, 10)]);

    let [first, second] = &told.sections[..] else { panic!("two sections") };
    near(first.lanes[0].peak_db, -7.5); // 0.5 * 0.84
    near(first.lanes[4].peak_db, -8.6); // 0.5 * 0.74
    near(first.mix.peak_db, -6.6); // tanh(0.79 * 0.74) * 0.89
    near(second.mix.peak_db, -11.4); // tanh(0.42 * 0.74) * 0.89
    // 90 of 96 ticks, and a fade of 3392 frames that has a fifth of its energy.
    near(first.lanes[0].level_db, -7.8);
    near(second.lanes[0].level_db, -7.8);
    near(second.mix.level_db, -11.7);
    near(first.lanes[4].level_db, -8.9); // its fade has 1225 frames
    // In the whole song 8 of 10 bars have it: 10 * log(0.8) lower.
    near(told.whole.lanes[4].level_db, -9.9);
    near(told.whole.lanes[4].peak_db, -8.6);
    near(told.whole.lanes[0].level_db, -7.8);
    near(told.whole.mix.peak_db, -6.6);

    let notes = |part: &report::Part| part.lanes.iter().map(|lane| lane.notes).collect::<Vec<_>>();
    assert_eq!(notes(first), [8, 0, 0, 0, 8, 0, 0, 0]);
    assert_eq!(notes(second), [2, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(notes(&told.whole), [10, 0, 0, 0, 8, 0, 0, 0]);
    // A lane that is silent has no level. In JSON it is null.
    assert_eq!((first.lanes[1].peak_db, first.lanes[1].level_db), (None, None));
    assert_eq!((second.lanes[4].peak_db, second.lanes[4].level_db), (None, None));
    let json = serde_json::to_value(&told).unwrap();
    assert_eq!(json["sections"][1]["lanes"][4]["level_db"], serde_json::Value::Null);
    assert_eq!(json["sections"][1]["lanes"][4]["lane"], "Sub");
}

#[test]
fn both_sides_of_the_mix_are_measured() {
    // Hats is louder on the left: 0.27 * 0.74 * (1.26 and 0.74).
    let hats = told(&song(1, vec![note(HATS, 1, 1, "C4", 90)]), &kit(&[(2, flat(0.5))]));
    near(hats.whole.mix.peak_db, -13.2); // tanh(0.2517) * 0.89
    near(hats.whole.mix.level_db, -15.1); // the mean of 0.2194^2 and 0.1306^2, for 0.939 of the time
    // Air is louder on the right: 0.325 * 0.74 * (0.65 and 1.35).
    let air = told(&song(1, vec![note(AIR, 1, 1, "F4", 90)]), &kit(&[(7, flat(0.5))]));
    near(air.whole.mix.peak_db, -11.1); // tanh(0.3247) * 0.89
    // 100 Hz on the left lane, 2000 Hz on the right one: 0.54^2 * (1.26^2 + 0.74^2) is 0.623, and
    // 0.65^2 * (0.65^2 + 1.35^2) is 0.948. The long fade of Air gives it 3.5 percent more.
    let both = vec![note(HATS, 1, 1, "C4", 90), note(AIR, 1, 1, "F4", 90)];
    let told = told(&song(1, both), &kit(&[(2, sine(100.0, 0.2)), (7, sine(2000.0, 0.2))]));
    let [_, low, _, high, _] = told.whole.mix.bands_percent.unwrap();
    assert!(low.abs_diff(39) <= 1 && high.abs_diff(61) <= 1, "{low} and {high} percent");
}

#[test]
fn the_limiter_is_told_when_it_takes_a_decibel() {
    let limited = |lanes: &[(u8, &str)], value: f32| {
        let kit = kit(&lanes.iter().map(|(lane, _)| (usize::from(*lane), flat(value))).collect::<Vec<_>>());
        let notes = lanes.iter().map(|(lane, key)| note(*lane, 1, 1, key, 90)).collect();
        let mix = told(&song(1, notes), &kit).whole.mix;
        (mix.limited_most_db, mix.limited_percent)
    };
    // It takes x / tanh(x). Here x is 1.58 * 0.74 times the value, for 90 of 96 ticks.
    let both = [(KICK, "C4"), (SUB, "F1")];
    assert_eq!(limited(&both, 0.5), (0.9, 0));
    assert_eq!(limited(&both, 0.6), (1.3, 94));
    assert_eq!(limited(&both, 0.52), (1.0, 0)); // 0.986 dB
    assert_eq!(limited(&both, 0.53), (1.0, 94)); // 1.022 dB
    assert_eq!(limited(&both[..1], 0.6), (0.4, 0));
    // One side is enough: x is 0.69 on the left and 0.39 on the right, then 0.45 and 0.68.
    let (most, percent) = limited(&[(HATS, "C4"), (KEYS, "F3")], 0.6);
    assert!(most == 1.2 && percent > 90, "left: {most} dB, {percent} percent");
    let (most, percent) = limited(&[(AIR, "F4"), (REESE, "F2")], 0.6);
    assert!(most == 1.2 && percent > 90, "right: {most} dB, {percent} percent");
}

#[test]
fn the_bands_are_those_of_the_mix() {
    let kit = kit(&[(0, sine(100.0, 0.2)), (4, sine(2000.0, 0.2))]);
    let kicks = (1..=8).map(|bar| note(KICK, bar, 1, "C4", 90));
    let subs = (1..=10).map(|bar| note(SUB, bar, 1, "F1", 90));
    let told = told(&song(10, kicks.chain(subs).collect()), &kit);
    let near = |part: &report::Part, low: u32| {
        let bands = part.mix.bands_percent.unwrap();
        let right = [0, low, 0, 100 - low, 0];
        assert!(bands.iter().zip(right).all(|(x, y)| x.abs_diff(y) <= 1), "{bands:?}, not {right:?}");
    };
    near(&told.sections[0], 56); // 0.84^2 against 0.74^2
    assert_eq!(told.sections[1].mix.bands_percent, Some([0, 0, 0, 100, 0]));
    near(&told.whole, 51); // 8 * 0.84^2 against 10 * 0.74^2
}

#[test]
fn a_part_without_a_sound_has_no_levels() {
    // Bars 9 to 16 are empty.
    let song = song(17, vec![note(KICK, 1, 1, "C4", 5), note(KICK, 17, 1, "C4", 5)]);
    let told = told(&song, &Kit::default());
    let mix = &told.sections[1].mix;
    assert_eq!((told.sections[1].from, told.sections[1].to), (9, 16));
    assert_eq!((mix.peak_db, mix.level_db, mix.bands_percent), (None, None, None));
    assert_eq!((mix.limited_most_db, mix.limited_percent), (0.0, 0));
    assert_eq!((told.sections[2].from, told.sections[2].to), (17, 17));
    assert_eq!(told.sections[2].lanes[0].notes, 1);
}

#[test]
fn a_song_that_cannot_be_printed_has_no_report() {
    let folder = std::env::temp_dir().join(format!("vs-tracker-report-{}-none", std::process::id()));
    let kick = note(KICK, 1, 1, "C4", 5);
    for (song, words) in [
        (song(4, vec![]), "No notes"),
        (song(4, vec![kick, Note { channel: 12, ..kick }]), "Move notes from channels"),
        (song(129, vec![kick]), "songs of up to 128 bars"),
    ] {
        let why = report::report(&song, &Kit::default(), "Night").unwrap_err();
        assert!(why.contains(words), "{why}");
        // In the words of the export, which writes nothing then.
        assert_eq!(export(&song, Kit::default(), RATE, &folder), Err(why));
        assert!(!folder.exists());
    }
}
