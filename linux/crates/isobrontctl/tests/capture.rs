//! `isobrontctl capture` with ALSA's own file input. The configuration is private to
//! each test, so no sound card of this computer is opened.
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    thread::sleep,
    time::{Duration, Instant},
};

struct Bench(PathBuf);

/// Every sample tells its frame and its channel.
fn sample(frame: usize, channel: usize) -> i32 {
    ((frame as i32) << 5 | channel as i32) << 8 >> 8
}

impl Bench {
    /// An input called `fake` that plays so many frames.
    fn new(name: &str, width: usize, frames: usize) -> Self {
        let dir = std::env::temp_dir().join(format!("isobrontctl-capture-{}-{name}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let sound: Vec<u8> = (0..frames)
            .flat_map(|frame| (1..=width).map(move |channel| sample(frame, channel) << 8))
            .flat_map(i32::to_ne_bytes)
            .collect();
        fs::write(dir.join("sound.raw"), sound).unwrap();
        let file = dir.join("sound.raw");
        let config = format!(
            "pcm.null {{ type null }}\npcm.fake {{ type file slave.pcm \"null\" file \"/dev/null\" infile \"{}\" format \"raw\" }}\n",
            file.display()
        );
        fs::write(dir.join("alsa.conf"), config).unwrap();
        Self(dir)
    }

    fn command(&self, program: &str, first: &[&str], line: &str) -> Command {
        let mut command = Command::new(program);
        command
            .args(first)
            .args(line.split(' '))
            .env("ALSA_CONFIG_PATH", self.0.join("alsa.conf"))
            .env("ISOBRONT_DATA_DIR", self.0.join("data"))
            .env("ISOBRONT_RUNTIME_DIR", self.0.join("runtime"))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    fn isobrontctl(&self, line: &str) -> Command {
        self.command(env!("CARGO_BIN_EXE_isobrontctl"), &[], line)
    }

    fn run(&self, line: &str) -> (i32, String) {
        told(self.isobrontctl(line).output().unwrap())
    }

    fn take(&self, song: &str, number: u32) -> PathBuf {
        self.0.join(format!("data/recordings/{song}/take-{number:03}"))
    }

    /// Waits until the header of a file promises so many frames.
    fn until(&self, path: &Path, frames: usize) {
        let end = Instant::now() + Duration::from_secs(20);
        while claimed(path).is_none_or(|got| got < frames) {
            assert!(Instant::now() < end, "{} has {:?} frames", path.display(), claimed(path));
            sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn told(output: Output) -> (i32, String) {
    let text = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
    (output.status.code().unwrap_or(-1), text)
}

fn claimed(path: &Path) -> Option<usize> {
    let head = fs::read(path).ok()?;
    Some(u32::from_le_bytes(head.get(650..654)?.try_into().unwrap()) as usize / 3)
}

fn samples(path: &Path) -> Vec<i32> {
    hound::WavReader::open(path).unwrap().into_samples::<i32>().map(Result::unwrap).collect()
}

fn right(path: &Path, channel: usize, frames: usize) {
    let wanted: Vec<_> = (0..frames).map(|frame| sample(frame, channel)).collect();
    assert!(samples(path) == wanted, "{}", path.display());
}

fn signal(child: &Child, signal: &str) {
    assert!(Command::new("kill").args([signal, &child.id().to_string()]).status().unwrap().success());
}

#[test]
fn every_sample_comes_through_alsa() {
    for (rate, width) in [(44100, 2), (48000, 2), (44100, 8), (48000, 18)] {
        let bench = Bench::new(&format!("samples-{rate}-{width}"), width, rate * 2);
        let (code, text) = bench.run(&format!(
            "capture take --input fake --rate {rate} --channels {width},1 --names Snare/x --song Jungle --seconds 1.5"
        ));
        assert_eq!(code, 0, "{text}");
        let folder = bench.take("Jungle", 1);
        assert!(text.contains(folder.to_str().unwrap()) && text.contains("0:01.500"), "{text}");
        right(&folder.join(format!("{width:02}-Snare-x.wav")), width, rate * 3 / 2);
        right(&folder.join("01.wav"), 1, rate * 3 / 2);
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 3);
    }
}

#[test]
fn a_killed_program_leaves_a_take_that_opens() {
    let bench = Bench::new("killed", 2, 48000 * 12);
    let mut child =
        bench.isobrontctl("capture take --input fake --rate 48000 --song Jungle").spawn().unwrap();
    let files = [1, 2].map(|n| bench.take("Jungle", 1).join(format!("0{n}.wav")));
    bench.until(&files[1], 96_000);
    // In the middle of a second, so that something is lost.
    sleep(Duration::from_millis(500));
    signal(&child, "-KILL");
    child.wait().unwrap();
    for (channel, file) in [(1, &files[0]), (2, &files[1])] {
        let written = (fs::metadata(file).unwrap().len() as usize - 654) / 3;
        let frames = claimed(file).unwrap();
        assert!(frames >= 96_000 && frames + 48_000 + 480 >= written, "{frames} of {written}");
        right(file, channel, frames);
    }
    let (code, text) = bench.run("capture list");
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("Jungle take 1") && text.contains("cut off"), "{text}");
    // And the next take has a folder of its own.
    assert_eq!(bench.run("capture take --input fake --rate 48000 --song Jungle --seconds 0.2").0, 0);
    let (_, text) = bench.run("capture list Jungle");
    assert!(text.contains("Jungle take 2   2 files   0:00.200"), "{text}");
    assert_eq!(bench.run("capture list Other").1.lines().count(), 1);
}

#[test]
fn an_interrupted_take_is_closed() {
    for name in ["-INT", "-TERM"] {
        let bench = Bench::new(&format!("signal{name}"), 1, 44100 * 12);
        let child = bench.isobrontctl("--json capture take --input fake --channels 1").spawn().unwrap();
        let file = bench.take("Untitled", 1).join("01.wav");
        bench.until(&file, 44_100);
        signal(&child, name);
        let (code, text) = told(child.wait_with_output().unwrap());
        assert_eq!(code, 0, "{text}");
        let take: serde_json::Value = serde_json::from_str(&text).unwrap();
        let frames = take["frames"].as_u64().unwrap() as usize;
        assert_eq!((take["closed"].as_bool(), take["ended"].is_null()), (Some(true), true), "{text}");
        assert_eq!(claimed(&file), Some(frames));
        assert_eq!(fs::metadata(&file).unwrap().len() as usize, 654 + frames * 3 + frames % 2);
        right(&file, 1, frames);
    }
}

#[test]
fn a_file_that_cannot_grow_ends_the_take_with_the_reason() {
    let bench = Bench::new("limit", 2, 44100 * 12);
    // 200 KiB in a file are one and a half seconds.
    let limit = "ulimit -f 200; exec \"$0\" \"$@\"";
    let first = ["-c", limit, env!("CARGO_BIN_EXE_isobrontctl")];
    let (code, text) = told(bench.command("bash", &first, "capture take --input fake").output().unwrap());
    assert_eq!(code, 1, "{text}");
    assert!(text.contains("kept, but check it") && text.contains("File too large"), "{text}");
    let files = [1, 2].map(|n| bench.take("Untitled", 1).join(format!("0{n}.wav")));
    let frames = claimed(&files[0]).unwrap();
    assert!((60_000..68_267).contains(&frames), "{frames}");
    right(&files[0], 1, frames);
    right(&files[1], 2, frames);
}

#[test]
fn silence_is_a_fault() {
    let bench = Bench::new("silence", 2, 44100 * 2);
    fs::write(bench.0.join("sound.raw"), vec![0; 44100 * 2 * 8]).unwrap();
    let (code, text) = bench.run("capture take --input fake --seconds 0.5");
    assert_eq!(code, 1, "{text}");
    assert!(text.contains("peak silent") && text.contains("digital silence"), "{text}");
}

#[test]
fn json_tells_the_folder_and_the_faults_and_hides_no_take() {
    let bench = Bench::new("json", 2, 44100 * 2);
    let line = "--json capture take --input fake --song Jungle --seconds 0.2";
    let output = bench.isobrontctl(line).output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let good: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(good["folder"], bench.take("Jungle", 1).to_str().unwrap());
    assert_eq!((&good["frames"], &good["faults"]), (&8820.into(), &serde_json::json!([])));
    fs::write(bench.0.join("sound.raw"), vec![0; 44100 * 2 * 8]).unwrap();
    let output = bench.isobrontctl(line).output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let silent: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(silent["faults"][0].as_str().unwrap().contains("digital silence"), "{silent}");
    assert_eq!(bench.run(line).0, 1);
    fs::write(bench.take("Jungle", 3).join("take.json"), "{").unwrap();
    let all = bench.isobrontctl("--json capture list Jungle").output().unwrap();
    let all: serde_json::Value = serde_json::from_slice(&all.stdout).unwrap();
    assert_eq!(all.as_array().unwrap().len(), 3, "{all}");
    assert_eq!((&all[0], &all[1]), (&good, &silent));
    assert_eq!(all[2]["folder"], bench.take("Jungle", 3).to_str().unwrap());
    assert!(all[2]["faults"][0].as_str().unwrap().contains("take.json"), "{all}");
    assert!(all[2]["frames"].is_null(), "{all}");
}

#[test]
fn wrong_wishes_make_nothing() {
    let bench = Bench::new("wishes", 2, 441);
    for (line, words) in [
        ("--input nothing", "There is no input nothing"),
        ("--input fake --channels 0,1", "counted from 1"),
        ("--input fake --channels 1,1", "named twice"),
        ("--input fake --channels 300", "no channel 300"),
        ("--input fake --names a,b,c", "3 names for 2 channels"),
        ("--input fake --song ..", "cannot be the name of a song"),
        ("--input fake --seconds=0", "a length"),
        ("--input fake --seconds=-1", "a length"),
    ] {
        let (code, text) = bench.run(&format!("capture take {line}"));
        assert!(code == 1 && text.contains(words), "{line}: {code} {text}");
    }
    assert!(!bench.0.join("data").exists());
    assert_eq!(bench.run("capture list").0, 0);
}
