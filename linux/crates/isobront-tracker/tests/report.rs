//! What is told about a song, against songs and sounds whose numbers are known before.
//! No sound device is opened.
use isobront_engine::{Command, Engine, Note, Song, SongCommand, key_name};
use isobront_tracker::{Kit, export, report};
use std::{
    f64::consts::TAU,
    fs,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};

const RATE: u32 = 44100;

/// A kit with these sounds in 32-bit float: the lane and the samples. The other lanes are built in.
fn kit(sounds: &[(usize, Vec<f32>)]) -> Kit {
    static MADE: AtomicU32 = AtomicU32::new(0);
    let number = MADE.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("isobront-tracker-report-{}-{number}", std::process::id()));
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
const BREAK: u8 = 3;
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

fn song_at(bpm: u16, bars: u16, notes: Vec<Note>) -> Arc<Song> {
    let mut engine = Engine::new(16);
    for change in [
        SongCommand::Tempo { bpm },
        SongCommand::Bars { bars },
        SongCommand::Notes { remove: vec![], add: notes },
    ] {
        engine.command(Command::Song(change), Duration::ZERO).unwrap();
    }
    engine.state().session.song.clone()
}

/// The loudness of the whole song, and of each part.
fn loudness(told: &report::Report) -> (Option<f64>, Vec<Option<f64>>) {
    (told.whole.mix.loudness_lufs, told.sections.iter().map(|part| part.mix.loudness_lufs).collect())
}

/// A song at 120 BPM: a bar has two seconds, 88,200 frames.
fn song(bars: u16, notes: Vec<Note>) -> Arc<Song> {
    song_at(120, bars, notes)
}

fn measure(song: &Song, kit: &Kit) -> report::Report {
    report::report(song, kit, "Night").unwrap()
}

/// Decibels, within 0.1.
fn near(db: Option<f64>, expected: f64) {
    let db = db.expect("a level");
    assert!((db - expected).abs() < 0.1001, "{db} dB, not {expected}");
}

#[test]
fn the_loudness_is_that_of_the_mix() {
    // 95 of 96 ticks sound. In the middle of the mix 0.05 becomes 0.05 * 0.74 * 0.74 * 0.89, a sine
    // of -32.3 dB on both sides: that is its loudness. Bars 9 to 16 have a tenth of it, and do not
    // count in the whole song.
    let soft = |note: Note| Note { velocity: 13, ..note };
    let kit = kit(&[(4, sine(997.0, 0.05))]);
    let notes = (1..=16).map(|bar| note(SUB, bar, 1, "F1", 95));
    let notes = notes.map(|note| if note.start < 8 * 96 { note } else { soft(note) });
    let (whole, parts) = loudness(&measure(&song(16, notes.collect()), &kit));
    near(whole, -32.3);
    near(parts[0], -32.3);
    near(parts[1], -52.1); // 13 of 127
    // Silence has none, and takes nothing from the rest: 117 whole blocks of 400 ms, and 6 that
    // are half full in the mean, are 120 of 123.
    let notes = (3..=8).map(|bar| note(SUB, bar, 1, "F1", 95));
    let (whole, parts) = loudness(&measure(&song(16, notes.collect()), &kit));
    near(whole, -32.4);
    assert_eq!((whole, None), (parts[0], parts[1]));
}

#[test]
fn the_levels_are_those_of_the_kit() {
    // Bars 1 to 8 have both lanes, bars 9 and 10 Kick alone. The 6 ticks between two notes are
    // longer than the fade of a lane, so no two notes add up.
    let kit = kit(&[(0, flat(0.5)), (4, flat(0.5))]);
    let kicks = (1..=10).map(|bar| note(KICK, bar, 1, "C4", 90));
    let subs = (1..=8).map(|bar| note(SUB, bar, 1, "F1", 90));
    let told = measure(&song(10, kicks.chain(subs).collect()), &kit);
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
    let hats = measure(&song(1, vec![note(HATS, 1, 1, "C4", 90)]), &kit(&[(2, flat(0.5))]));
    near(hats.whole.mix.peak_db, -13.2); // tanh(0.2517) * 0.89
    near(hats.whole.mix.level_db, -15.1); // the mean of 0.2194^2 and 0.1306^2, for 0.939 of the time
    // Air is louder on the right: 0.325 * 0.74 * (0.65 and 1.35).
    let air = measure(&song(1, vec![note(AIR, 1, 1, "F4", 90)]), &kit(&[(7, flat(0.5))]));
    near(air.whole.mix.peak_db, -11.1); // tanh(0.3247) * 0.89
    // 100 Hz on the left lane, 2000 Hz on the right one: 0.54^2 * (1.26^2 + 0.74^2) is 0.623, and
    // 0.65^2 * (0.65^2 + 1.35^2) is 0.948. The long fade of Air gives it 3.5 percent more.
    let both = vec![note(HATS, 1, 1, "C4", 90), note(AIR, 1, 1, "F4", 90)];
    let told = measure(&song(1, both), &kit(&[(2, sine(100.0, 0.2)), (7, sine(2000.0, 0.2))]));
    let [_, low, _, high, _] = told.whole.mix.bands_percent.unwrap();
    assert!(low.abs_diff(39) <= 1 && high.abs_diff(61) <= 1, "{low} and {high} percent");
}

#[test]
fn the_limiter_is_told_when_it_takes_a_decibel() {
    let limited = |lanes: &[(u8, &str)], value: f32| {
        let kit = kit(&lanes.iter().map(|(lane, _)| (usize::from(*lane), flat(value))).collect::<Vec<_>>());
        let notes = lanes.iter().map(|(lane, key)| note(*lane, 1, 1, key, 90)).collect();
        let mix = measure(&song(1, notes), &kit).whole.mix;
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
    // What is below zero is limited like what is above.
    assert_eq!(limited(&both, -0.6), (1.3, 94));
    // Bar 1 has both lanes and bar 9 has Kick alone. The whole song has the most of the two, and
    // the frames of both: 90 ticks in 8 bars and in 9.
    let kit = kit(&both.map(|(lane, _)| (lane.into(), flat(-0.6))));
    let notes = [(KICK, 1, "C4"), (SUB, 1, "F1"), (KICK, 9, "C4")];
    let notes = notes.map(|(lane, bar, key)| note(lane, bar, 1, key, 90)).to_vec();
    let told = measure(&song_at(240, 9, notes), &kit);
    let mixes = [&told.sections[0], &told.sections[1], &told.whole].map(|part| &part.mix);
    let mixes = mixes.map(|mix| (mix.limited_most_db, mix.limited_percent));
    assert_eq!(mixes, [(1.3, 12), (0.4, 0), (1.3, 10)]);
    near(told.whole.lanes[0].peak_db, -6.0); // 0.6 * 0.84
}

#[test]
fn the_bands_are_those_of_the_mix() {
    let kit = kit(&[(0, sine(100.0, 0.2)), (4, sine(2000.0, 0.2))]);
    let kicks = (1..=8).map(|bar| note(KICK, bar, 1, "C4", 90));
    let subs = (1..=10).map(|bar| note(SUB, bar, 1, "F1", 90));
    let told = measure(&song(10, kicks.chain(subs).collect()), &kit);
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
    let song = song_at(240, 17, vec![note(KICK, 1, 1, "C4", 5), note(KICK, 17, 1, "C4", 5)]);
    let told = measure(&song, &Kit::default());
    let mix = &told.sections[1].mix;
    assert_eq!((told.sections[1].from, told.sections[1].to), (9, 16));
    assert_eq!((mix.peak_db, mix.level_db, mix.bands_percent), (None, None, None));
    assert_eq!((mix.limited_most_db, mix.limited_percent), (0.0, 0));
    assert_eq!((told.sections[2].from, told.sections[2].to), (17, 17));
    assert_eq!(told.sections[2].lanes[0].notes, 1);
}

#[test]
fn equal_bars_are_counted() {
    let kick = |bar, velocity| Note { velocity, ..note(KICK, bar, 1, "C4", 5) };
    // Bars 7 and 8 are empty. Bar 3 has another velocity.
    let bars = [1, 2, 3, 4, 5, 6].map(|bar| kick(bar, if bar == 3 { 100 } else { 127 }));
    let told = measure(&song_at(240, 8, bars.to_vec()), &Kit::default());
    assert_eq!((told.different_bars, told.longest_run), (3, report::Run { bars: 3, from: 4 }));
    assert_eq!(told.map.len(), 8);
    assert_eq!((told.map[0].as_str(), told.map[1].as_str()), ("xxxxxx..", "........"));
    // Of two runs of the same length the first one is told.
    let bars = [1, 2, 4, 5].map(|bar| kick(bar, 127));
    let told = measure(&song_at(240, 5, bars.to_vec()), &Kit::default());
    assert_eq!((told.different_bars, told.longest_run), (2, report::Run { bars: 2, from: 1 }));
    // Another lane, row, key or length makes a bar different too.
    let bars =
        [(KICK, 1, "C4", 5), (SUB, 1, "C4", 5), (KICK, 2, "C4", 5), (KICK, 1, "D4", 5), (KICK, 1, "C4", 6)];
    let bars = (1..).zip(bars).map(|(bar, (lane, row, key, ticks))| note(lane, bar, row, key, ticks));
    let told = measure(&song_at(240, 5, bars.collect()), &Kit::default());
    assert_eq!((told.different_bars, told.longest_run), (5, report::Run { bars: 1, from: 1 }));
    assert_eq!((told.map[0].as_str(), told.map[4].as_str()), ("x.xxx", ".x..."));
}

/// The bars and rows of the notes of a lane that the next one cuts, in the whole song.
fn cut(lane: u8, kit: &Kit, notes: &[Note]) -> Vec<(u16, u8)> {
    let bars = notes.iter().map(|note| note.start / 96 + 1).max().unwrap();
    let told = measure(&song(bars as u16, notes.to_vec()), kit);
    told.whole.lanes[usize::from(lane)].cut.iter().map(|place| (place.bar, place.row)).collect()
}

#[test]
fn a_note_that_the_next_one_cuts_is_told() {
    // Row 5 begins 24 ticks after row 1.
    let kit = Kit::default();
    let subs = |ticks, second| cut(SUB, &kit, &[note(SUB, 1, 1, "F1", ticks), note(SUB, 1, 5, second, 5)]);
    assert_eq!(subs(30, "G1"), [(1, 1)]);
    assert_eq!(subs(24, "G1"), []);
    // The same key struck again ends the note, as the song itself has it.
    assert_eq!(subs(30, "F1"), []);
    // Two keys of a lane at the same time: only one of them sounds.
    assert_eq!(cut(SUB, &kit, &[note(SUB, 2, 3, "F1", 5), note(SUB, 2, 3, "G1", 5)]), [(2, 3)]);
    // It is told where the note is that is cut: here in bar 8, the last one of its section.
    let notes = vec![note(SUB, 8, 16, "F1", 7), note(SUB, 9, 1, "G1", 5)];
    let told = measure(&song_at(240, 9, notes), &kit);
    let places = [&told.sections[0], &told.sections[1], &told.whole].map(|part| part.lanes[4].cut.clone());
    let place = report::Place { bar: 8, row: 16 };
    assert_eq!(places, [vec![place.clone()], vec![], vec![place]]);
}

#[test]
fn a_sound_that_is_over_is_not_cut() {
    // 0.05 seconds of a tone, alone and with 1 second behind it that is 60 dB lower.
    let tone = sine(1000.0, 0.8);
    let short = tone[..2205].to_vec();
    let quiet = tone.iter().take(44100).map(|x| x * 0.001);
    let long = short.iter().copied().chain(quiet).collect();
    for sound in [short, long] {
        let kit = self::kit(&[(0, sound)]);
        let kicks = |key, row| cut(KICK, &kit, &[note(KICK, 1, 1, key, 30), note(KICK, 1, row, "D4", 5)]);
        assert_eq!(kicks("C4", 2), []);
        // Two octaves lower it lasts 0.2 seconds, and row 2 begins after 0.125.
        assert_eq!(kicks("C2", 2), [(1, 1)]);
        assert_eq!(kicks("C2", 5), []);
    }
    // The second kick too has its own length, and the same key on another lane has another one.
    let two = kit(&[(0, tone[..2205].to_vec()), (1, tone.clone())]);
    let kicks = [note(KICK, 1, 1, "C4", 6), note(KICK, 1, 2, "C2", 30), note(KICK, 1, 3, "D4", 5)];
    assert_eq!(cut(KICK, &two, &kicks), [(1, 2)]);
    let both = [KICK, 1].map(|lane| [note(lane, 1, 1, "C4", 30), note(lane, 1, 2, "D4", 5)]).concat();
    assert_eq!((cut(KICK, &two, &both), cut(1, &two, &both)), (vec![], vec![(1, 1)]));
    // It is over when it stays 40 dB below its loudest 10 ms.
    let ends = |db: f64| {
        let quiet = tone.iter().take(44100).map(|x| x * 10f32.powf(db as f32 / 20.0));
        let kit = kit(&[(0, tone[..2205].iter().copied().chain(quiet).collect())]);
        cut(KICK, &kit, &[note(KICK, 1, 1, "C4", 30), note(KICK, 1, 2, "D4", 5)])
    };
    assert_eq!((ends(-38.0), ends(-42.0)), (vec![(1, 1)], vec![]));
    // A slice of a break ends by itself. At 120 BPM a row has 0.125 seconds, two have 0.25.
    let slices = |seconds: f64, rows: u32| {
        let kit = kit(&[(3, tone[..(seconds * 44100.0) as usize].to_vec())]);
        cut(BREAK, &kit, &[note(BREAK, 1, 1, "C4", 90), note(BREAK, 1, 1 + rows, "C#4", 90)])
    };
    assert_eq!(slices(2.0, 1), []);
    assert_eq!(slices(2.1, 1), []); // 0.3 ticks too long
    assert_eq!(slices(2.2, 1), [(1, 1)]); // 0.6 ticks too long: more than half a one
    assert_eq!(slices(2.5, 1), [(1, 1)]);
    assert_eq!(slices(2.5, 2), []);
    // Each slice has 0.1 seconds with a tone in its first 0.02. From E5 on it is played backwards:
    // the tone comes last. The next note comes after 3 ticks, 0.06 seconds.
    let begins = (0..16 * 4410).map(|i| if i % 4410 < 882 { tone[i] } else { 0.0 });
    let kit = kit(&[(3, begins.collect())]);
    let next = Note { start: 3, ..note(BREAK, 1, 1, "D4", 5) };
    let slice = |key| cut(BREAK, &kit, &[note(BREAK, 1, 1, key, 90), next]);
    assert_eq!((slice("C4"), slice("E5")), (vec![], vec![(1, 1)]));
}

#[test]
fn kicks_that_sound_with_a_bass_are_counted() {
    let kicks = [1, 2].into_iter().flat_map(|bar| [1, 5, 9, 13].map(|row| note(KICK, bar, row, "C4", 5)));
    let with = |basses: &[Note]| {
        let song = song_at(240, 2, kicks.clone().chain(basses.iter().copied()).collect());
        measure(&song, &kit(&[(0, flat(0.5))]))
    };
    let kick = |sub: &[u16], times, reese: &[u16]| report::Kick {
        notes: 8,
        with: vec![
            report::With { lane: "Sub", times, bars: sub.to_vec() },
            report::With { lane: "Reese", times: reese.len(), bars: reese.to_vec() },
        ],
    };
    // Sub sounds until the second kick begins. Reese begins when no kick sounds.
    let told = with(&[note(SUB, 1, 1, "F1", 24), note(REESE, 2, 6, "F2", 5)]);
    assert_eq!(told.whole.kick, kick(&[1], 1, &[]));
    // One tick more, and it meets the second one. Reese in both bars.
    let reeses = [note(REESE, 1, 9, "F2", 5), note(REESE, 2, 13, "F2", 5)];
    let told = with(&[&[note(SUB, 1, 1, "F1", 25)], &reeses[..]].concat());
    assert_eq!(told.whole.kick, kick(&[1], 2, &[1, 2]));
    // From tick 5 on there is no kick. A bass from the bar before counts.
    let late = Note { start: 5, ..note(SUB, 1, 1, "F1", 19) };
    assert_eq!(with(&[late]).whole.kick, kick(&[], 0, &[]));
    assert_eq!(with(&[Note { start: 4, ..late }]).whole.kick, kick(&[1], 1, &[]));
    assert_eq!(with(&[note(SUB, 1, 15, "F1", 13)]).whole.kick, kick(&[2], 1, &[]));
    // A bass that the next one cuts sounds no longer than that: here 12 ticks, not 48.
    let cut = with(&[note(SUB, 1, 1, "F1", 48), note(SUB, 1, 3, "G1", 5)]);
    assert_eq!(cut.whole.kick, kick(&[1], 1, &[]));
    // A click of 200 frames is shorter than half a tick, and sounds for one.
    let notes = vec![note(KICK, 1, 1, "C4", 5), note(SUB, 1, 1, "F1", 5)];
    let click = measure(&song_at(240, 1, notes), &kit(&[(0, vec![0.5; 200])]));
    assert_eq!(click.whole.kick.with[0].bars, [1]);
    // Each section has its own kicks. The bass of bar 8 sounds until the first one of bar 9.
    let notes = vec![note(KICK, 8, 9, "C4", 5), note(SUB, 8, 15, "F1", 13), note(KICK, 9, 1, "C4", 5)];
    let told = measure(&song_at(240, 9, notes), &Kit::default());
    let kicks =
        [&told.sections[0], &told.sections[1]].map(|part| (part.kick.notes, part.kick.with[0].bars.clone()));
    assert_eq!(kicks, [(1, vec![]), (1, vec![9])]);
}

/// The frequency of a key.
fn hz(key: &str) -> f64 {
    let key = (0..128).find(|&number| key_name(number) == key).unwrap();
    440.0 * 2f64.powf((f64::from(key) - 69.0) / 12.0)
}

/// A clash of Keys with Air by a semitone: their written keys, the keys that sound so, how often,
/// for how many ticks, and in which bars.
fn clash(keys: [&str; 2], between: &[[&str; 2]], times: usize, ticks: u32, bars: &[u16]) -> report::Clash {
    let two = |keys: [&str; 2]| keys.map(String::from);
    report::Clash {
        lanes: ["Keys", "Air"],
        keys: two(keys),
        between: between.iter().map(|keys| two(*keys)).collect(),
        interval: "semitone",
        times,
        ticks,
        bars: bars.to_vec(),
    }
}

/// The same with a major seventh.
fn seventh(keys: [&str; 2], ticks: u32, bar: u16) -> report::Clash {
    report::Clash { interval: "major seventh", ..clash(keys, &[keys], 1, ticks, &[bar]) }
}

/// Keys and Air are clear notes at the pitch of their lanes.
fn clear() -> Kit {
    kit(&[(6, sine(hz("F3"), 0.5)), (7, sine(hz("F4"), 0.5))])
}

/// Ten bars at 240 BPM: F3 of Keys in row 1 of each, 48 ticks long, and these notes of Air.
fn keys_and_air(airs: &[Note]) -> Arc<Song> {
    let keys = (1..=10).map(|bar| note(KEYS, bar, 1, "F3", 48));
    song_at(240, 10, keys.chain(airs.iter().copied()).collect())
}

#[test]
fn a_clash_is_told_and_the_same_song_without_it_has_none() {
    let clashes = |airs: [Note; 2]| {
        let told = measure(&keys_and_air(&airs), &clear());
        assert!(told.not_judged.is_empty());
        [&told.whole, &told.sections[0], &told.sections[1]].map(|part| part.clashes.clone())
    };
    // Air begins in row 5, 24 ticks before Keys ends.
    let of = |times, ticks, bars: &[u16]| vec![clash(["F3", "F#4"], &[["F3", "F#4"]], times, ticks, bars)];
    let told = clashes([3, 9].map(|bar| note(AIR, bar, 5, "F#4", 24)));
    assert_eq!(told, [of(2, 48, &[3, 9]), of(1, 24, &[3]), of(1, 24, &[9])]);
    // Not with the same note, and not when Keys has just ended.
    let told = clashes([note(AIR, 3, 5, "F4", 24), note(AIR, 9, 9, "F#4", 24)]);
    assert_eq!(told, [vec![], vec![], vec![]]);
}

#[test]
fn a_semitone_clashes_in_every_octave_and_no_other_distance_does() {
    // The first four are a semitone, or an octave and a semitone. The others are major sevenths.
    let pairs =
        [("B3", "C5"), ("E4", "F4"), ("F#4", "F4"), ("C#5", "C4"), ("C4", "B4"), ("F3", "E5"), ("F4", "F#3")];
    let others = [("C4", "C5"), ("C4", "D4"), ("C4", "D#4"), ("C4", "E4"), ("C4", "F4"), ("C4", "F#4")];
    let others = others.into_iter().chain([("C4", "G4"), ("C4", "G#4"), ("C4", "A4"), ("C4", "A#4")]);
    let two = |(bar, (keys, air))| [note(KEYS, bar, 1, keys, 48), note(AIR, bar, 5, air, 24)];
    let notes = (1..).zip(pairs.into_iter().chain(others)).flat_map(two).collect();
    let told = measure(&song_at(240, 17, notes), &clear()).whole.clashes;
    // Of the same length they stand in the order of their keys, the sevenths behind all others.
    let right = [
        clash(["B3", "C5"], &[["B3", "C5"]], 1, 24, &[1]),
        clash(["E4", "F4"], &[["E4", "F4"]], 1, 24, &[2]),
        clash(["F#4", "F4"], &[["F#4", "F4"]], 1, 24, &[3]),
        clash(["C#5", "C4"], &[["C#5", "C4"]], 1, 24, &[4]),
        seventh(["F3", "E5"], 24, 6),
        seventh(["C4", "B4"], 24, 5),
        seventh(["F4", "F#3"], 24, 7),
    ];
    assert_eq!(told, right);
}

#[test]
fn each_two_of_the_four_lanes_are_judged() {
    let lanes = [(SUB, "Sub", "F1"), (REESE, "Reese", "F2"), (KEYS, "Keys", "F3"), (AIR, "Air", "F4")];
    let kit = kit(&lanes.map(|(lane, _, root)| (lane.into(), sine(hz(root), 0.5))));
    let pairs = [(0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3)].map(|(one, two)| [lanes[one], lanes[two]]);
    // In each bar one of these pairs: C4 on the first lane and C#4 on the second one.
    let two = |(bar, [one, two]): (u32, [(u8, _, _); 2])| {
        [note(one.0, bar, 1, "C4", 12), note(two.0, bar, 1, "C#4", 12)]
    };
    let told = measure(&song_at(240, 6, (1..).zip(pairs).flat_map(two).collect()), &kit);
    let right = (1..).zip(pairs).map(|(bar, [one, two])| report::Clash {
        lanes: [one.1, two.1],
        ..clash(["C4", "C#4"], &[["C4", "C#4"]], 1, 12, &[bar])
    });
    assert_eq!(told.whole.clashes, right.collect::<Vec<_>>());
}

#[test]
fn the_longest_clash_comes_first_and_is_told_where_it_begins() {
    let keys = |bar, row, key, ticks| note(KEYS, bar, row, key, ticks);
    let air = |bar, row, key, ticks| note(AIR, bar, row, key, ticks);
    // F3 with F#4 two times 6 ticks, E3 with F4 once for 13, and the same for A3 with A#4.
    let notes = vec![
        keys(1, 1, "F3", 30),
        air(1, 1, "F#4", 6),
        air(1, 3, "F#4", 6),
        // Air begins in bar 1 and Keys in bar 2.
        air(1, 16, "A#4", 30),
        keys(2, 1, "A3", 13),
        // Keys begins in bar 3 and Air in bar 4. Keys sounds until row 4 and one tick.
        keys(3, 9, "E3", 61),
        air(4, 1, "F4", 90),
        // A major seventh is told last, although it is the longest.
        keys(5, 1, "F3", 90),
        air(5, 1, "E4", 90),
    ];
    let told = measure(&song_at(240, 5, notes), &clear()).whole.clashes;
    let right = [
        clash(["E3", "F4"], &[["E3", "F4"]], 1, 13, &[4]),
        clash(["A3", "A#4"], &[["A3", "A#4"]], 1, 13, &[2]),
        clash(["F3", "F#4"], &[["F3", "F#4"]], 2, 12, &[1]),
        seventh(["F3", "E4"], 90, 5),
    ];
    assert_eq!(told, right);
}

#[test]
fn two_sounds_with_a_semitone_and_a_seventh_clash_by_the_semitone() {
    // Keys holds F#3 and E4. With F4 of Air the first is a major seventh and the second a semitone.
    let both = |low: &str, high: &str| {
        let [low, high] = [low, high].map(|key| sine(hz(key), 0.4));
        low.iter().zip(high).map(|(low, high)| low + high).collect::<Vec<f32>>()
    };
    let kit = kit(&[(6, both("F#3", "E4")), (7, sine(hz("F4"), 0.5))]);
    let notes = vec![note(KEYS, 1, 1, "F3", 24), note(AIR, 1, 1, "F4", 24)];
    let told = measure(&song_at(240, 1, notes), &kit).whole.clashes;
    assert_eq!(told, [clash(["F3", "F4"], &[["F#3", "F4"], ["E4", "F4"]], 1, 24, &[1])]);
}

#[test]
fn an_overtone_takes_no_part_in_a_clash() {
    // Air is an F4 whose partials 3 and 5 are strong, C6 and A6. Written as C5 its fifth partial
    // is E7, a semitone below the F of Sub. A chord with F4 and a real A4 is another matter.
    let sum = |sines: &[f64]| {
        let sines: Vec<_> = sines.iter().map(|hz| sine(*hz, 0.25)).collect();
        (0..sines[0].len()).map(|i| sines.iter().map(|sine| sine[i]).sum()).collect::<Vec<f32>>()
    };
    let told = |air: &[f64]| {
        let kit = kit(&[(4, sine(hz("F1"), 0.5)), (7, sum(air))]);
        let notes = vec![note(SUB, 1, 1, "F1", 24), note(AIR, 1, 1, "C5", 24)];
        let told = measure(&song_at(240, 1, notes), &kit);
        assert!(told.not_judged.is_empty());
        (told.sounding[1].sounds.join(" "), told.whole.clashes.len())
    };
    assert_eq!(told(&[hz("F4"), 3.0 * hz("F4"), 5.0 * hz("F4")]), ("C5".into(), 0));
    assert_eq!(told(&[hz("F4"), hz("A4")]), ("C5 E5".into(), 1));
}

#[test]
fn what_sounds_is_the_chord_in_the_sample() {
    // The sample of Keys holds F3, A3 and E4. Written as G3 it sounds two semitones higher.
    // E4 and F3 are 11 semitones apart, but a sound does not clash with itself.
    let [low, middle, high] = ["F3", "A3", "E4"].map(|key| sine(hz(key), 0.3));
    let chord = (0..low.len()).map(|i| low[i] + middle[i] + high[i]).collect();
    let kit = kit(&[(6, chord), (7, sine(hz("F4"), 0.5))]);
    let notes = vec![note(KEYS, 1, 1, "G3", 24), note(KEYS, 2, 1, "G3", 24), note(AIR, 1, 1, "C4", 24)];
    let told = measure(&song_at(240, 2, notes), &kit);
    let sounding = |lane, key: &str, notes, sounds: &[&str]| report::Sounding {
        lane,
        key: key.into(),
        notes,
        sounds: sounds.iter().map(|key| (*key).into()).collect(),
    };
    assert_eq!(
        told.sounding,
        [sounding("Keys", "G3", 2, &["G3", "B3", "F#4"]), sounding("Air", "C4", 1, &["C4"])]
    );
    // The written keys G3 and C4 are far apart. B3 and C4 are not.
    assert_eq!(told.whole.clashes, [clash(["G3", "C4"], &[["B3", "C4"]], 1, 24, &[1])]);
}

#[test]
fn a_lane_without_a_sure_note_is_named_and_not_judged() {
    let mut state = 1_u32;
    let mut noise = || {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        (f64::from(state) / f64::from(1_u32 << 31) - 1.0) as f32 * 0.5
    };
    let hiss: Vec<f32> = (0..3 * RATE).map(|_| noise()).collect();
    // Reese is noise too, but it has no note in the song.
    let kit = kit(&[(5, hiss.clone()), (6, sine(hz("F3"), 0.5)), (7, hiss)]);
    let airs = [3, 9].map(|bar| note(AIR, bar, 5, "F#4", 24));
    let told = measure(&keys_and_air(&airs), &kit);
    assert_eq!(told.not_judged, ["Air"]);
    assert!(told.whole.clashes.is_empty());
    let sounding = told.sounding.iter().map(|one| (one.lane, one.key.as_str(), one.notes));
    assert_eq!(sounding.collect::<Vec<_>>(), [("Keys", "F3", 10)]);
}

#[test]
fn a_note_whose_sound_ends_before_its_gate_is_told() {
    // 3 seconds at 120 BPM are 144 ticks. 12 keys higher the sound has half of them, 24 keys
    // higher a quarter: 36.
    let kit = kit(&[(0, flat(0.5)), (5, sine(hz("F2"), 0.5)), (7, sine(hz("F4"), 0.5))]);
    let short = |notes: Vec<Note>| measure(&song(4, notes), &kit).short;
    let told = |lane, key: &str, ticks, notes, bars: &[u16]| report::Short {
        lane,
        key: key.into(),
        ticks,
        notes,
        bars: bars.into(),
    };
    // A row or more before the gate, and in a sound that is long enough never.
    let one = |key, gate| short(vec![note(REESE, 1, 1, key, gate)]);
    assert_eq!(one("F2", 95), []);
    assert_eq!(one("F3", 77), []);
    assert_eq!(one("F3", 78), [told("Reese", "F3", 72, 1, &[1])]);
    assert_eq!(one("F4", 41), []);
    assert_eq!(one("F4", 42), [told("Reese", "F4", 36, 1, &[1])]);
    // The next note of the lane ends it too. It leaves a gap only when it comes later.
    let two = |row| short(vec![note(REESE, 1, 1, "F4", 90), note(REESE, 1, row, "F2", 5)]);
    assert_eq!(two(7), []);
    assert_eq!(two(8), [told("Reese", "F4", 36, 1, &[1])]);
    // By lane and by key, each bar once. A drum may ring shorter than its gate.
    let many = vec![
        note(AIR, 1, 1, "F6", 60),
        note(REESE, 3, 1, "F4", 60),
        note(REESE, 1, 1, "F4", 48),
        note(REESE, 1, 9, "F4", 42),
        note(REESE, 2, 1, "F4", 30),
        note(REESE, 3, 11, "F5", 30),
        note(REESE, 4, 1, "F4", 60),
        note(KICK, 1, 1, "C7", 60),
    ];
    let right = [
        told("Reese", "F4", 36, 4, &[1, 3, 4]),
        told("Reese", "F5", 18, 1, &[3]),
        told("Air", "F6", 36, 1, &[1]),
    ];
    assert_eq!(short(many), right);
}

#[test]
fn a_song_that_cannot_be_printed_has_no_report() {
    let folder = std::env::temp_dir().join(format!("isobront-tracker-report-{}-none", std::process::id()));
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
