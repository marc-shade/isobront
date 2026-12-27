//! What is told about a sound, against sounds whose numbers are known before.
//! No sound device is opened.
use std::{
    f64::consts::TAU,
    fs,
    sync::atomic::{AtomicU32, Ordering},
};
use vs_tracker::{Kit, sounds};

const RATE: u32 = 44100;

/// A kit with these sounds in 32-bit float: the lane, the rate and the samples.
/// The other lanes are built in.
fn kit_at(sounds: &[(usize, u32, Vec<f32>)]) -> Kit {
    static MADE: AtomicU32 = AtomicU32::new(0);
    let number = MADE.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("vs-tracker-sounds-{}-{number}", std::process::id()));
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
