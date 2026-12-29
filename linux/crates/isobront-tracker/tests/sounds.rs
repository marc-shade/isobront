//! What is told about a sound, against sounds whose numbers are known before.
//! No sound device is opened.
use isobront_engine::key_name;
use isobront_tracker::{Kit, sounds};
use std::{
    f64::consts::TAU,
    fs,
    sync::atomic::{AtomicU32, Ordering},
};

const RATE: u32 = 44100;

/// A kit with these sounds in 32-bit float: the lane, the rate and the samples.
/// The other lanes are built in.
fn kit_at(sounds: &[(usize, u32, Vec<f32>)]) -> Kit {
    static MADE: AtomicU32 = AtomicU32::new(0);
    let number = MADE.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("isobront-tracker-sounds-{}-{number}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    for (lane, rate, samples) in sounds {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: *rate,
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

/// What is told about these samples in this lane.
fn told(lane: usize, samples: Vec<f32>) -> sounds::Sound {
    sounds::sound(&kit_at(&[(lane, RATE, samples)]), lane).unwrap()
}

/// `sample` for each time from 0 on, in seconds.
fn made(rate: u32, seconds: f64, sample: impl Fn(f64) -> f64) -> Vec<f32> {
    let frames = (seconds * f64::from(rate)).round() as usize;
    (0..frames).map(|i| sample(i as f64 / f64::from(rate)) as f32).collect()
}

fn sine(hz: f64, amplitude: f64, seconds: f64) -> Vec<f32> {
    pluck(hz, amplitude, 0.0, seconds)
}

/// A sine that fades: amplitude * e^(-fade * t).
fn pluck(hz: f64, amplitude: f64, fade: f64, seconds: f64) -> Vec<f32> {
    made(RATE, seconds, |t| amplitude * (-fade * t).exp() * (TAU * hz * t).sin())
}

/// The frequency of a key, also between two keys.
fn hz(key: f64) -> f64 {
    440.0 * 2f64.powf((key - 69.0) / 12.0)
}

/// 1.5 seconds of sines, each with its frequency and its strength. The sum stays below 0.9.
fn tones(sines: &[(f64, f64)]) -> Vec<f32> {
    let most: f64 = sines.iter().map(|(_, strength)| strength).sum();
    made(RATE, 1.5, |t| sines.iter().map(|(hz, strength)| 0.9 * strength / most * (TAU * hz * t).sin()).sum())
}

/// A saw on this key: each harmonic with its own number as the divisor.
fn saw(key: f64) -> impl Iterator<Item = (f64, f64)> {
    (1..=30).map(move |h| (f64::from(h) * hz(key), 1.0 / f64::from(h)))
}

/// Numbers between -1 and 1 that follow no pattern: even noise.
fn noise(frames: usize) -> Vec<f64> {
    let mut state = 1_u32;
    let mut next = || {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        f64::from(state) / f64::from(1_u32 << 31) - 1.0
    };
    (0..frames).map(|_| next()).collect()
}

/// A sine of 1.5 seconds in even noise, both with their amplitudes.
fn in_noise(hz: f64, tone: f64, hiss: f64) -> Vec<f32> {
    let hisses = noise(3 * RATE as usize / 2);
    sine(hz, tone, 1.5).iter().zip(hisses).map(|(x, n)| x + (hiss * n) as f32).collect()
}

/// Decibels, within 0.1.
fn near(db: Option<f64>, expected: f64) {
    let db = db.expect("a level");
    assert!((db - expected).abs() < 0.1001, "{db} dB, not {expected}");
}

#[test]
fn a_sound_has_the_level_that_the_sampler_gives_it() {
    // The lane Kick has the gain 0.84.
    let sound = told(0, sine(100.0, 0.5, 1.0));
    near(sound.peak_db, -7.5); // 0.42
    near(sound.loud_db, -10.5); // 0.42 / sqrt(2)
    assert_eq!((sound.seconds, sound.rings_seconds, sound.kind), (1.0, 1.0, "held"));
    assert_eq!((sound.lane, sound.sound.as_str()), ("Kick", "01.wav"));
    assert_eq!(sound.bands_percent, Some([0, 100, 0, 0, 0]));
    // What is below zero is as loud as what is above. 300 frames at the end are no whole
    // block of 10 ms, and count too.
    let below = told(0, vec![-0.5; 44100 + 300]);
    near(below.peak_db, -7.5);
    near(below.loud_db, -7.5);
    assert_eq!((below.seconds, below.rings_seconds), (1.01, 1.01)); // 1.0068 seconds
}

#[test]
fn the_level_of_a_sound_is_that_of_its_loudest_50_ms() {
    // Quiet, 50 ms loud, quiet again. Sub has the gain 0.74.
    let loud = |t: f64| if (0.4..0.45).contains(&t) { 0.8 } else { 0.1 };
    let sound = told(4, made(RATE, 1.0, |t| loud(t) * (TAU * 200.0 * t).sin()));
    near(sound.loud_db, -7.6); // 0.592 / sqrt(2)
    // 10 ms alone, a fifth of the 50 ms. The sampler fades them in over 11 frames and out over 48,
    // which leaves a third of the energy there: 0.672^2 / 2 * (441 - 59 * 2 / 3) / 2205.
    let sound = told(0, sine(1000.0, 0.8, 0.01));
    near(sound.peak_db, -3.5);
    near(sound.loud_db, -13.9);
}

#[test]
fn a_sound_that_fades_is_a_hit() {
    // 20 dB down after ln(10) / fade seconds: 0.10 and 0.55. Both files are 2 seconds long.
    let hit = told(6, pluck(440.0, 0.5, 23.03, 2.0));
    assert!([0.1, 0.11].contains(&hit.rings_seconds), "{}", hit.rings_seconds);
    assert_eq!((hit.kind, hit.seconds), ("hit", 2.0));
    let held = told(6, pluck(440.0, 0.5, 4.2, 2.0));
    assert!([0.55, 0.56].contains(&held.rings_seconds), "{}", held.rings_seconds);
    assert_eq!(held.kind, "held");
    // Half a second and more is held.
    assert_eq!(told(6, sine(440.0, 0.5, 0.5)).kind, "held");
    assert_eq!(told(6, sine(440.0, 0.5, 0.49)).kind, "hit");
}

#[test]
fn a_long_sound_and_one_of_another_rate_keep_their_length() {
    let long = told(7, sine(440.0, 0.5, 10.0));
    assert_eq!(long.seconds, 10.0);
    // The longest gate at the slowest tempo is 95 ticks of 1/12 second.
    assert!((7.9..=7.92).contains(&long.rings_seconds), "{}", long.rings_seconds);
    let samples = made(22050, 1.0, |t| 0.5 * (TAU * 100.0 * t).sin());
    let half = sounds::sound(&kit_at(&[(0, 22050, samples)]), 0).unwrap();
    assert_eq!((half.seconds, half.rings_seconds, half.kind), (1.0, 1.0, "held"));
    near(half.peak_db, -7.5);
    near(half.loud_db, -10.5);
    // No gate is long enough for what comes after 8 seconds of silence.
    let late = told(7, made(RATE, 8.5, |t| if t < 8.0 { 0.0 } else { 0.5 }));
    assert_eq!((late.seconds, late.rings_seconds), (8.5, 0.0));
    assert_eq!((late.peak_db, late.loud_db, late.bands_percent), (None, None, None));
}

#[test]
fn the_break_is_measured_whole() {
    // 1.6 seconds: a low tone in the first 8 slices and a high one in the others.
    let sound = told(3, made(RATE, 1.6, |t| 0.5 * (TAU * if t < 0.8 { 100.0 } else { 2000.0 } * t).sin()));
    assert_eq!((sound.lane, sound.sound.as_str(), sound.kind), ("Break", "04.wav", "break"));
    assert_eq!((sound.seconds, sound.rings_seconds), (1.6, 1.6));
    near(sound.peak_db, -8.6); // The lane Break has the gain 0.74.
    let [lowest, low, middle, high, highest] = sound.bands_percent.unwrap();
    assert!(low.abs_diff(50) <= 1 && high.abs_diff(50) <= 1, "{low} and {high}");
    assert!(lowest <= 1 && middle <= 1 && highest <= 1, "{lowest}, {middle}, {highest}");
}

#[test]
fn the_built_in_sounds_have_their_names_and_lengths() {
    // The lengths that `design` in kit.rs gives them.
    let kit = Kit::default();
    for (lane, name, seconds) in [(0, "Kick", 0.68), (2, "Hats", 0.27), (3, "Break", 1.5), (4, "Sub", 5.0)] {
        let sound = sounds::sound(&kit, lane).unwrap();
        assert_eq!((sound.lane, sound.sound), (name, format!("Studio {name}")));
        assert_eq!(sound.seconds, seconds);
    }
    assert!(sounds::sound(&kit, 8).is_err());
}

/// The verdict on the notes of a sound in the lane Keys, as one line: "sure" or
/// the reason why not, then each key with its cents where they are more than 2:
/// the overtones of other notes move the mean that far. Behind "over" stand the
/// overtones that are told.
fn verdict(samples: Vec<f32>) -> String {
    let notes = told(6, samples).notes.expect("notes");
    assert_eq!(notes.sure, notes.why.is_none(), "{notes:?}");
    let mut line = notes.why.unwrap_or("sure").to_string();
    for (before, tones) in [("", notes.keys), (" over", notes.overtones)] {
        line += if tones.is_empty() { "" } else { before };
        for tone in tones {
            line += &format!(" {}", tone.key);
            if tone.cents.abs() > 2 {
                line += &format!("{:+}", tone.cents);
            }
        }
    }
    line
}

#[test]
fn the_notes_of_a_sound_are_told_with_how_sure_they_are() {
    let chord = |keys: &[f64]| tones(&keys.iter().map(|key| (hz(*key), 1.0)).collect::<Vec<_>>());
    let saws = |keys: &[f64]| tones(&keys.iter().flat_map(|key| saw(*key)).collect::<Vec<_>>());
    let (c4, f3, f4, a4) = (60.0, 53.0, 65.0, 69.0);
    // Sure.
    assert_eq!(verdict(chord(&[a4])), "sure A4");
    assert_eq!(verdict(chord(&[c4, 64.0])), "sure C4 E4");
    assert_eq!(verdict(chord(&[f3, 57.0, c4, 64.0])), "sure F3 A3 C4 E4");
    assert_eq!(verdict(saws(&[41.0])), "sure F2");
    assert_eq!(verdict(saws(&[48.0, 51.0, 55.0, 58.0])), "sure C3 D#3 G3 A#3");
    // The lowest key of a group of octaves that has an eighth of its energy.
    assert_eq!(verdict(tones(&[(hz(29.0), 0.45), (hz(41.0), 1.0), (hz(46.0), 0.6)])), "sure F1 A#2");
    assert_eq!(verdict(chord(&[f4 + 0.3])), "sure F4+30");
    assert_eq!(verdict(pluck(440.0, 0.9, 40.0 / 8.686 / 0.15, 1.5)), "sure A4");
    assert_eq!(verdict(chord(&[24.0])), "sure C1");
    // Not sure.
    assert_eq!(verdict(chord(&[f4 + 0.45])), "between two keys F4+45");
    assert_eq!(verdict(chord(&[f4, 66.0])), "two neighbouring keys F4 F#4");
    assert_eq!(verdict(in_noise(440.0, 0.3, 0.27)), "much of it is noise A4");
    let low = verdict(sine(43.65, 0.9, 0.3));
    assert!(low.starts_with("two neighbouring keys ") && low.contains(" F1"), "{low}");
    // No clear note.
    let hiss = noise(3 * RATE as usize / 2);
    let short = |(i, x): (usize, &f64)| (0.9 * x * (-46.0 * i as f64 / f64::from(RATE)).exp()) as f32;
    for samples in [
        hiss.iter().map(|x| 0.5 * *x as f32).collect(),
        hiss.iter().enumerate().map(short).collect(),
        // One click 20 ms after the start: the lane fades in, and the first frame is not heard.
        (0..3 * RATE / 2).map(|i| if i == RATE / 50 { 0.9 } else { 0.0 }).collect(),
        chord(&[f3, 55.0, 57.0, c4, 62.0, 64.0]),
    ] {
        assert_eq!(verdict(samples), "no clear note");
    }
    // A short bass whose attack is stronger than its note. The guide says so.
    let bass = sine(43.65, 0.25, 0.2).into_iter().zip(&hiss).enumerate();
    let struck = bass.map(|(i, (x, y))| if i < RATE as usize / 20 { 0.9 * *y as f32 } else { x });
    assert_eq!(verdict(struck.collect()), "no clear note");
    let guide = include_str!("../src/guide.md");
    assert!(guide.contains("`no clear note`: a drum, noise, a short bass with a hard attack, "));
}

#[test]
fn each_limit_of_the_notes_is_where_it_is_said() {
    let (a4, c5) = (hz(69.0), hz(72.0));
    // A second note counts from a fifth of the energy of the strongest one.
    assert_eq!(verdict(tones(&[(a4, 1.0), (c5, 0.23_f64.sqrt())])), "sure A4 C5");
    assert_eq!(verdict(tones(&[(a4, 1.0), (c5, 0.17_f64.sqrt())])), "sure A4");
    // An octave below is the key from an eighth of the energy of both.
    assert_eq!(verdict(tones(&[(a4, 0.86_f64.sqrt()), (a4 / 2.0, 0.14_f64.sqrt())])), "sure A3");
    assert_eq!(verdict(tones(&[(a4, 0.89_f64.sqrt()), (a4 / 2.0, 0.11_f64.sqrt())])), "sure A4");
    // A sine has the energy a^2 / 2 and even noise n^2 / 3. A hundredth of the noise is near A.
    let share = |of_all: f64| in_noise(a4, 0.3, 0.3 * (1.5 * (1.0 - of_all) / of_all).sqrt());
    assert_eq!(verdict(share(0.72)), "sure A4");
    assert_eq!(verdict(share(0.67)), "much of it is noise A4");
    assert_eq!(verdict(share(0.42)), "much of it is noise A4");
    assert_eq!(verdict(share(0.37)), "no clear note");
    // Up to 35 cents from its key.
    assert_eq!(verdict(tones(&[(hz(69.33), 1.0)])), "sure A4+33");
    assert_eq!(verdict(tones(&[(hz(69.37), 1.0)])), "between two keys A4+37");
    assert_eq!(verdict(tones(&[(hz(68.67), 1.0)])), "sure A4-33");
    assert_eq!(verdict(tones(&[(hz(68.63), 1.0)])), "between two keys A4-37");
    // It is the strongest one that has to be near its key.
    assert_eq!(verdict(tones(&[(a4, 1.0), (hz(72.45), 0.6)])), "sure A4 C5+45");
    // The notes have 40 percent of the first 1.49 seconds, also when they have more of the whole.
    let mut later = share(0.35);
    later.extend(sine(a4, 0.3, 1.5));
    assert_eq!(verdict(later), "no clear note");
    // Five notes are heard as notes, six are not. Below 25 Hz and above 5000 Hz nothing is.
    let five: Vec<_> = [60.0, 62.0, 64.0, 67.0, 69.0].map(|key| (hz(key), 1.0)).into();
    assert_eq!(verdict(tones(&five)), "sure C4 D4 E4 G4 A4");
    assert_eq!(verdict(tones(&[(hz(110.0), 1.0)])), "sure D8");
    assert_eq!(verdict(tones(&[(hz(113.0), 1.0)])), "no clear note");
    assert_eq!(verdict(tones(&[(hz(21.0), 1.0)])), "sure A0");
    assert_eq!(verdict(tones(&[(20.0, 1.0)])), "no clear note");
}

#[test]
fn a_strong_overtone_is_no_note() {
    // One key of an instrument with a hollow sound: its partials 3, 5, 6 and 7 are strong too.
    let with = |partials: &[u32]| {
        verdict(tones(&partials.iter().map(|n| (f64::from(*n) * hz(65.0), 1.0)).collect::<Vec<_>>()))
    };
    assert_eq!(with(&[1, 3]), "sure F4 over C6");
    assert_eq!(with(&[1, 5]), "sure F4 over A6-14");
    assert_eq!(with(&[1, 6]), "sure F4 over C7");
    assert_eq!(with(&[1, 7]), "sure F4 over D#7-31");
    assert_eq!(with(&[1, 3, 5, 7]), "sure F4 over C6 A6-14 D#7-31");
    // The third of the third is one too.
    assert_eq!(with(&[1, 3, 9]), "sure F4 over C6 G7+4");
    // At every other distance it is another note. A real note at one of the four is taken for one.
    for step in (13..=47).filter(|step| step % 12 != 0) {
        let over = if [19, 28, 31, 34].contains(&step) { " over" } else { "" };
        let told = verdict(tones(&[(hz(53.0), 1.0), (hz(f64::from(53 + step)), 1.0)]));
        assert_eq!(told, format!("sure F3{over} {}", key_name(53 + step)));
    }
    // Only what is above a note is its overtone, and the notes of a chord stay notes.
    let chord = [53.0, 57.0, 60.0].map(|key| [(hz(key), 1.0), (3.0 * hz(key), 1.0)]).concat();
    assert_eq!(verdict(tones(&chord)), "sure F3 A3 C4 over E5 G5");
}

#[test]
fn notes_are_told_only_when_the_whole_sound_has_them() {
    // The window over the first 1.49 seconds leaves out the loud start of a drum and all that
    // comes later. A snare with a faint ring 40 dB below it, a phrase and two chords have no note.
    let hiss = noise(4 * RATE as usize);
    let at = |t: f64| hiss[(t * f64::from(RATE)) as usize];
    let ring = |t: f64| 0.9 * at(t) * (-30.0 * t).exp() + 0.009 * (TAU * 220.0 * t).sin();
    let phrase = |t: f64| {
        let key = [57.0, 60.0, 64.0, 68.0][(t / 0.75) as usize];
        0.9 * (TAU * hz(key) * t).sin() * (-3.0 * (t % 0.75)).exp()
    };
    let sounds = [made(RATE, 1.5, ring), made(RATE, 3.0, phrase)];
    assert_eq!(sounds.map(verdict), ["no clear note"; 2]);
    // A chord that moves by 3 or 5 keys keeps one of them, and each other one has half its energy.
    for (up, seconds) in [1.0, 2.0, 3.0, 5.0].iter().flat_map(|up| [1.0, 2.0, 3.0].map(|long| (up, long))) {
        let chords = |t: f64| {
            let up = if t < seconds { 0.0 } else { *up };
            [60.0, 64.0, 67.0].iter().map(|key| 0.3 * (TAU * hz(key + up) * t).sin()).sum()
        };
        assert_eq!(verdict(made(RATE, 2.0 * seconds, chords)), "no clear note", "{up} up after {seconds} s");
    }
    // A bass that begins with a fall from 180 Hz, and a short stab, are what their later part is.
    let bass = |t: f64| {
        let turns = 43.65 * t + 136.0 * 0.025 * (1.0 - (-t / 0.025).exp());
        0.9 * (TAU * turns).sin() * (-2.5 * t).exp()
    };
    assert_eq!(verdict(made(RATE, 2.0, bass)), "sure F1");
    let stab = |t: f64| {
        let chord = [53.0, 56.0, 60.0].iter().flat_map(|key| saw(*key).take(10));
        chord.map(|(hz, part)| 0.2 * part * (TAU * hz * t).sin()).sum::<f64>() * (-10.0 * t).exp()
    };
    assert_eq!(verdict(made(RATE, 1.5, stab)), "sure F3 G#3 C4");
    // The notes have 40 percent of the whole sound: here a burst of noise comes before the tone.
    let share = |of_all: f64| {
        // 50 ms of even noise with 0.9 have the energy 0.9^2 / 3 * 0.05, 1.45 seconds of a sine a^2 / 2 * 1.45.
        let tone = (0.81 / 3.0 * 0.05 * of_all / (1.0 - of_all) * 2.0 / 1.45).sqrt();
        made(RATE, 1.5, |t| if t < 0.05 { 0.9 * at(t) } else { tone * (TAU * 440.0 * t).sin() })
    };
    assert_eq!(verdict(share(0.45)), "sure A4");
    assert_eq!(verdict(share(0.35)), "no clear note");
    // No other key has more than 45 percent of the energy of the strongest one: here a second note
    // comes later.
    let second = |of_first: f64| {
        made(RATE, 3.0, |t| {
            let (key, strength) = if t < 1.5 { (69.0, 0.9) } else { (72.0, 0.9 * of_first.sqrt()) };
            strength * (TAU * hz(key) * t).sin()
        })
    };
    assert_eq!(verdict(second(0.43)), "sure A4");
    assert_eq!(verdict(second(0.47)), "no clear note");
    // The window has 1.49 seconds also when the sound is longer: here a note in each half of it.
    let in_turn = |t: f64| {
        let hz = if t % 1.486 < 0.743 { 440.0 } else { hz(72.0) };
        0.9 * (TAU * hz * t).sin()
    };
    assert_eq!(verdict(made(RATE, 4.0 * 0.743, in_turn)), "sure A4 C5");
    // The window ends where the sound stays 40 dB below its loudest 10 ms. Here two notes of 0.3
    // seconds have a faint tail. A window over the tail too nearly leaves out the first note.
    let tail = |db: f64| {
        made(RATE, 1.6, |t| {
            let (hz, strength) = match t {
                0.0..0.3 => (440.0, 0.9),
                0.3..0.6 => (hz(72.0), 0.9),
                _ => (1000.0, 0.9 * 10f64.powf(db / 20.0)),
            };
            strength * (TAU * hz * t).sin()
        })
    };
    assert_eq!(verdict(tail(-42.0)), "sure A4 C5");
    assert_eq!(verdict(tail(-38.0)), "no clear note");
    // What is 40 dB below the sound before it begins is not measured.
    let late = |t: f64| if t < 1.6 { 0.004 * (TAU * 100.0 * t).sin() } else { 0.9 * (TAU * 440.0 * t).sin() };
    assert_eq!(verdict(made(RATE, 3.0, late)), "sure A4");
}

#[test]
fn the_share_of_a_note_is_that_of_the_whole_sound() {
    let notes = told(6, tones(&[(hz(69.0), 1.0), (hz(72.0), 0.5)])).notes.unwrap();
    let told: Vec<_> = notes.keys.iter().map(|tone| (tone.key.as_str(), tone.share_percent)).collect();
    assert_eq!(told, [("A4", 80), ("C5", 20)]);
    // Half of the energy is noise.
    let notes = self::told(6, in_noise(440.0, 0.3, 0.3 * 1.5_f64.sqrt())).notes.unwrap();
    assert!((50..=52).contains(&notes.keys[0].share_percent), "{notes:?}");
}

#[test]
fn the_built_in_sounds_have_the_notes_that_their_author_used() {
    // tracker/scores.py, SOUNDS: Sub and Reese the key alone, Keys 0, 3, 7 and 10 above it, Air 0 and 7.
    let kit = Kit::default();
    let keys = |lane| {
        let notes = sounds::sound(&kit, lane).unwrap().notes.unwrap();
        let keys: Vec<_> = notes.keys.iter().map(|tone| tone.key.as_str()).collect();
        (notes.sure, keys.join(" "))
    };
    assert_eq!(keys(4), (true, "F1".into()));
    assert_eq!(keys(5), (true, "F2".into()));
    assert_eq!(keys(6), (true, "F3 G#3 C4 D#4".into()));
    assert_eq!(keys(7), (true, "F4 C5".into()));
    // Hats are noise by their making. A break has a drum in each slice.
    assert_eq!(keys(2), (false, String::new()));
    assert_eq!(sounds::sound(&kit, 3).unwrap().notes, None);
}

/// A tone of 900 Hz that fades fast, at each of these times.
fn clicks(times: &[f64], seconds: f64) -> Vec<f32> {
    let click = |t: f64| 0.6 * (-60.0 * t).exp() * (TAU * 900.0 * t).sin();
    made(RATE, seconds, |t| times.iter().filter(|&&at| t >= at).map(|at| click(t - at)).sum())
}

/// The tempo of a break: its BPM, whether it is sure, its hits, and those on slices.
fn tempo(samples: Vec<f32>) -> (f64, bool, usize, usize) {
    let tempo = told(3, samples).tempo.unwrap();
    (tempo.bpm, tempo.sure, tempo.hits, tempo.on_slices)
}

#[test]
fn a_break_is_sure_only_when_its_hits_are_on_slices() {
    let grid = |step: f64, n: u32, from: f64| (0..n).map(|k| from + f64::from(k) * step).collect::<Vec<_>>();
    let slice = 1.5 / 16.0;
    assert_eq!(tempo(clicks(&grid(slice, 16, 0.0), 1.5)), (160.0, true, 16, 16));
    assert_eq!(tempo(clicks(&grid(2.0 * slice, 8, 0.0), 1.5)), (160.0, true, 8, 8));
    // Two bars in one file: each slice begins with a hit and holds a second one.
    assert_eq!(tempo(clicks(&grid(slice, 32, 0.0), 3.0)), (80.0, true, 32, 16));
    // Not cut to the bar: silence behind it, and silence before it.
    let (bpm, sure, hits, _) = tempo(clicks(&grid(slice, 16, 0.0), 1.8));
    assert_eq!((bpm, sure, hits), (133.3, false, 16));
    let (bpm, sure, hits, _) = tempo(clicks(&grid(slice, 16, 0.04), 1.54));
    assert_eq!((bpm, sure, hits), (155.8, false, 16));
    // Every second hit comes late. A player who drags by 15 ms cuts no hit off, 30 ms are too many.
    let late = |by: f64| {
        let at = |k: u32| f64::from(k) * slice + f64::from(k % 2) * by;
        tempo(clicks(&(0..16).map(at).collect::<Vec<_>>(), 1.5))
    };
    assert_eq!(late(0.015), (160.0, true, 16, 16));
    assert_eq!(late(0.03), (160.0, false, 16, 8));
    // One click on the first frame, which the sampler begins with at zero: nothing is heard.
    let silent = (0..3 * RATE / 2).map(|i| if i == 0 { 0.9 } else { 0.0 }).collect();
    assert_eq!(tempo(silent), (160.0, false, 0, 0));
    // A held tone has one hit. Three hits are too few to say it.
    assert_eq!(tempo(sine(200.0, 0.5, 1.5)), (160.0, false, 1, 1));
    assert_eq!(tempo(clicks(&grid(4.0 * slice, 3, 0.0), 1.5)), (160.0, false, 3, 3));
    // The built-in break has one of its 16 parts of 1.5 seconds in each slice.
    let built_in = sounds::sound(&Kit::default(), 3).unwrap();
    let tempo = built_in.tempo.as_ref().unwrap();
    assert_eq!((tempo.bpm, tempo.sure), (160.0, true));
    // The other lanes have no tempo. In JSON its name is "break".
    let kick = sounds::sound(&Kit::default(), 0).unwrap();
    assert_eq!(kick.tempo, None);
    assert_eq!(serde_json::to_value(&built_in).unwrap()["break"]["bpm"], 160.0);
}

/// Bursts of 2000 Hz: from when to when, and how strong. Each block of 5 ms has 10 waves.
fn bursts(parts: &[(f64, f64, f64)], seconds: f64) -> Vec<f32> {
    made(RATE, seconds, |t| {
        let strong = parts.iter().filter(|(from, to, _)| (*from..*to).contains(&t)).map(|part| part.2);
        strong.sum::<f64>() * (TAU * 2000.0 * t).sin()
    })
}

#[test]
fn the_waves_of_a_low_drum_are_no_hits() {
    // In 5 ms the energy of a tone of 30 to 50 Hz goes up and down by more than four times.
    for hz in [30.0, 42.0, 50.0] {
        assert_eq!(tempo(sine(hz, 0.9, 1.5)), (160.0, false, 1, 1), "{hz} Hz");
    }
    // Four strokes that fall from 170 Hz to 45 and ring until the next one, each on a slice.
    let kick = |t: f64| 0.8 * (TAU * (45.0 * t + 2.75 * (1.0 - (-t / 0.022).exp()))).sin() * (-5.0 * t).exp();
    assert_eq!(tempo(made(RATE, 1.5, |t| kick(t % 0.375))), (160.0, true, 4, 4));
}

#[test]
fn each_limit_of_the_hits_is_where_it_is_said() {
    let hits = |parts: &[(f64, f64, f64)]| tempo(bursts(parts, 1.6)).2;
    let floor = 0.2;
    let level = |times: f64| floor * f64::sqrt(times);
    // From a hit on, 10 ms have four times the mean energy of the 20 ms before it.
    let step = |times: f64| hits(&[(0.0, 0.53, floor), (0.53, 1.6, level(times))]);
    assert_eq!([step(3.6), step(4.4)], [1, 2]);
    let short = |times: f64| hits(&[(0.0, 0.53, floor), (0.53, 0.535, level(times)), (0.535, 1.6, floor)]);
    assert_eq!([short(6.6), short(7.4)], [1, 2]);
    // What is louder 20 to 25 ms before the step is not asked, what is louder after that is.
    let before = |at: f64| {
        let louder = (at, at + 0.005, level(3.0));
        hits(&[(0.0, at, floor), louder, (at + 0.005, 0.53, floor), (0.53, 1.6, level(4.4))])
    };
    assert_eq!([before(0.505), before(0.51)], [2, 1]);
    // At most 30 dB below the loudest 10 ms. So silence at the beginning is no hit.
    let quiet = |db: f64| hits(&[(0.13, 0.15, 0.8), (0.23, 0.25, 0.8 * 10f64.powf(db / 20.0))]);
    assert_eq!([quiet(-29.0), quiet(-31.0)], [2, 1]);
    // A stroke of 4 ms is one hit, although the 10 ms that begin a block before it are as loud.
    assert_eq!(hits(&[(0.1305, 0.1345, 0.8)]), 1);
    // It counts when no stronger one is within 30 ms.
    let burst = |at: f64, strength: f64| (at, at + 0.01, strength);
    assert_eq!(hits(&[burst(0.13, 0.8), burst(0.16, 0.7)]), 1);
    assert_eq!(hits(&[burst(0.13, 0.8), burst(0.165, 0.7)]), 2);
    assert_eq!(hits(&[burst(0.13, 0.7), burst(0.165, 0.8)]), 2);
    assert_eq!(hits(&[burst(0.12, 0.8), burst(0.15, 0.7), burst(0.18, 0.8)]), 2);
    assert_eq!(hits(&[burst(0.12, 0.7), burst(0.15, 0.8), burst(0.18, 0.7)]), 1);
    // From 10 ms before the start of a slice to 25 ms behind it, here every 100 ms. The end is no start.
    let off = |by: &[f64]| {
        let at = |k: usize| 0.1 * (k + 1) as f64 + by[k];
        let parts: Vec<_> = (0..by.len()).map(|k| burst(at(k), 0.8)).collect();
        let (_, sure, hits, on_slices) = tempo(bursts(&parts, 1.6));
        (sure, hits, on_slices)
    };
    assert_eq!(off(&[0.023, -0.008, 0.027, -0.012]), (false, 4, 2));
    assert_eq!(tempo(bursts(&[burst(1.59, 0.8)], 1.6)), (150.0, false, 1, 0));
    // A hit is in the middle of its 5 ms, here 92.5 ms. The slice begins after 101 ms.
    assert_eq!(tempo(bursts(&[burst(0.091, 0.8)], 1.616)).3, 1);
    // Four hits on slices, and three quarters of all.
    assert_eq!(off(&[0.0, 0.0, 0.0, 0.0]), (true, 4, 4));
    assert_eq!(off(&[0.0, 0.0, 0.0, 0.05]), (false, 4, 3));
    assert_eq!(off(&[0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.05, 0.05]), (true, 8, 6));
    assert_eq!(off(&[0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.05, 0.05, 0.05]), (false, 10, 7));
    // Or hits on twelve of the slices, whatever is between them.
    let soft = |on: usize, between: usize| {
        let at = |by: f64| move |k: usize| (0.1 * k as f64 + by, 0.1 * k as f64 + by + 0.01, 0.8);
        let parts: Vec<_> = (0..on).map(at(0.0)).chain((0..between).map(at(0.05))).collect();
        let (_, sure, hits, on_slices) = tempo(bursts(&parts, 1.6));
        (sure, hits, on_slices)
    };
    assert_eq!([soft(12, 5), soft(11, 5)], [(true, 17, 12), (false, 16, 11)]);
}
