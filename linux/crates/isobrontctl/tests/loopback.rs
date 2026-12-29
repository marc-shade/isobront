//! `isobrontctl capture` in real time on the kernel's loopback sound card, where one
//! side plays what the other records. By hand, because it needs the module:
//!
//!     sudo modprobe snd-aloop pcm_substreams=1
//!     cargo test -p isobrontctl --test loopback -- --ignored --test-threads 1
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    thread::sleep,
    time::Duration,
};

const RATE: usize = 48000;

fn sample(frame: usize, channel: usize) -> i32 {
    ((frame as i32) << 2 | channel as i32) << 8 >> 8
}

/// The frame that a sample of the first channel tells.
fn frame(sample: i32) -> usize {
    ((sample & 0xff_ffff) >> 2) as usize
}

struct Bench {
    dir: PathBuf,
    player: Child,
}

impl Bench {
    /// Plays a counted signal of so many seconds, from now on.
    fn new(name: &str, seconds: usize) -> Self {
        let dir = std::env::temp_dir().join(format!("isobrontctl-loopback-{}-{name}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let sound: Vec<u8> = (0..RATE * seconds)
            .flat_map(|frame| [1, 2].map(|channel| sample(frame, channel) << 8))
            .flat_map(i32::to_ne_bytes)
            .collect();
        fs::write(dir.join("sound.raw"), sound).unwrap();
        let player = Command::new("aplay")
            .args([
                "-q",
                "-D",
                "hw:CARD=Loopback,DEV=0",
                "-t",
                "raw",
                "-f",
                "S32_LE",
                "-c",
                "2",
                "-r",
                "48000",
            ])
            .arg(dir.join("sound.raw"))
            .spawn()
            .unwrap();
        sleep(Duration::from_millis(300));
        Self { dir, player }
    }

    fn capture(&self, seconds: &str) -> Child {
        Command::new(env!("CARGO_BIN_EXE_isobrontctl"))
            .args(["--json", "capture", "take", "--input", "hw:CARD=Loopback,DEV=1", "--rate", "48000"])
            .args(["--seconds", seconds])
            .env("ISOBRONT_DATA_DIR", &self.dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    }

    fn samples(&self, channel: usize) -> Vec<i32> {
        let path = self.dir.join(format!("recordings/Untitled/take-001/0{channel}.wav"));
        samples(&path)
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        self.player.kill().unwrap();
        self.player.wait().unwrap();
        fs::remove_dir_all(&self.dir).unwrap();
    }
}

fn samples(path: &Path) -> Vec<i32> {
    hound::WavReader::open(path).unwrap().into_samples::<i32>().map(Result::unwrap).collect()
}

fn told(output: Output) -> (i32, serde_json::Value, String) {
    let errors = String::from_utf8(output.stderr).unwrap();
    let take = serde_json::from_slice(&output.stdout).unwrap_or_default();
    (output.status.code().unwrap_or(-1), take, errors)
}

/// The channels hold this many frames from the first one on, without a hole.
fn counted(left: &[i32], right: &[i32], first: usize) {
    for (i, (l, r)) in left.iter().zip(right).enumerate() {
        assert_eq!((*l, *r), (sample(first + i, 1), sample(first + i, 2)), "frame {i}");
    }
}

#[test]
#[ignore = "needs the module snd-aloop"]
fn a_take_in_real_time_has_every_sample() {
    let bench = Bench::new("whole", 20);
    let first = bench.capture("12");
    sleep(Duration::from_secs(1));
    let (code, _, why) = told(bench.capture("1").wait_with_output().unwrap());
    assert!(code == 1 && why.contains("is in use"), "{why}");
    let (code, take, why) = told(first.wait_with_output().unwrap());
    assert_eq!((code, take["frames"].as_u64()), (0, Some(12 * RATE as u64)), "{why}");
    let measured = take["measured_rate"].as_f64().unwrap();
    assert!((measured - 48000.0).abs() < 5.0, "{measured}");
    println!("measured {measured} Hz");
    let (left, right) = (bench.samples(1), bench.samples(2));
    counted(&left, &right, frame(left[0]));
}

#[test]
#[ignore = "needs the module snd-aloop"]
fn a_program_that_was_stopped_tells_how_much_it_lost() {
    let bench = Bench::new("stopped", 14);
    let child = bench.capture("8");
    let signal = |name: &str| {
        assert!(Command::new("kill").args([name, &child.id().to_string()]).status().unwrap().success());
    };
    sleep(Duration::from_secs(3));
    signal("-STOP");
    // The device keeps half a second.
    sleep(Duration::from_millis(1500));
    signal("-CONT");
    let (code, take, why) = told(child.wait_with_output().unwrap());
    assert!(code == 1 && why.contains("this computer was too busy"), "{why}");
    let gaps = take["gaps"].as_array().unwrap();
    assert_eq!(gaps.len(), 1, "{take}");
    let number = |name: &str| gaps[0][name].as_u64().unwrap() as usize;
    let (at, length) = (number("frame"), number("frames"));
    let (left, right) = (bench.samples(1), bench.samples(2));
    assert_eq!(left.len(), 8 * RATE);
    assert!(left[at..at + length].iter().all(|x| *x == 0));
    let first = frame(left[0]);
    counted(&left[..at], &right[..at], first);
    // How far what follows is from its place.
    let after = at + length;
    let off = frame(left[after]) as i64 - (first + after) as i64;
    println!("lost {length} frames, and the sound after them is {off} frames from its place");
    assert!(off.abs() < 96, "{off}");
    counted(&left[after..], &right[after..], frame(left[after]));
}

#[test]
#[ignore = "needs the module snd-aloop"]
fn a_wrong_rate_is_found() {
    // The input runs half a percent fast, like one that follows another clock.
    let shift = |value: &str| {
        let control = "iface=PCM,name='PCM Rate Shift 100000',device=1,subdevice=0";
        let set = Command::new("amixer").args(["-q", "-c", "Loopback", "cset", control, value]).status();
        assert!(set.unwrap().success());
    };
    shift("100500");
    let bench = Bench::new("rate", 20);
    let (code, take, why) = told(bench.capture("13").wait_with_output().unwrap());
    shift("100000");
    println!("measured {}", take["measured_rate"]);
    assert!(code == 1 && why.contains("and not at 48000 Hz"), "{why}");
    let off = take["measured_rate"].as_f64().unwrap() / 48000.0 - 1.0;
    assert!((off.abs() - 0.005).abs() < 0.0005, "{off}");
}
