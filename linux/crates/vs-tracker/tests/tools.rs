//! The commands of `vs-tracker` for songs as text. Each test runs the program
//! in a folder of its own, where it finds its home, its song library, its kits
//! and an ALSA configuration with the PCM `null` alone.
use std::{
    env,
    fs::{self, File},
    path::PathBuf,
    process::{Command, Stdio},
};
use vs_engine::{Event, Song, key_name};
use vs_link::{KitNote, SongFiles};
use vs_tracker::{Bus, JUNGLE, Kit, LANES, Player, ROOTS, TRIP_HOP, text};

struct Desk {
    dir: PathBuf,
}

impl Desk {
    /// `name` keeps tests apart that run at the same time.
    fn new(name: &str) -> Self {
        let dir = env::temp_dir().join(format!("vs-tracker-tools-{}-{name}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("alsa.conf"), "pcm.null { type null }\n").unwrap();
        Self { dir }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_vs-tracker"));
        command.args(args).current_dir(&self.dir).stdin(Stdio::null());
        for (name, place) in [
            ("HOME", "home"),
            ("VS_STUDIO_DATA_DIR", "data"),
            ("VS_STUDIO_KITS_DIR", "kits"),
            ("XDG_RUNTIME_DIR", "run"),
            ("ALSA_CONFIG_PATH", "alsa.conf"),
        ] {
            command.env(name, self.dir.join(place));
        }
        command
    }

    /// The exit code, the output and the error output.
    fn run(&self, args: &[&str]) -> (i32, String, String) {
        let output = self.command(args).output().unwrap();
        let text = |bytes| String::from_utf8(bytes).unwrap();
        (output.status.code().unwrap(), text(output.stdout), text(output.stderr))
    }

    /// A folder in the kits folder with one sound, that of this lane.
    fn kit(&self, name: &str, lane: usize) -> PathBuf {
        let folder = self.dir.join("kits").join(name);
        fs::create_dir_all(&folder).unwrap();
        let (bits_per_sample, sample_format) = (16, hound::SampleFormat::Int);
        let spec = hound::WavSpec { channels: 1, sample_rate: 48000, bits_per_sample, sample_format };
        let mut sound = hound::WavWriter::create(folder.join(format!("{lane:02}.wav")), spec).unwrap();
        (0..2000).for_each(|n| sound.write_sample(n % 100 * 200 - 10000).unwrap());
        sound.finalize().unwrap();
        folder
    }

    /// Where `save` puts songs. The folder is there after the first one.
    fn library(&self) -> SongFiles {
        SongFiles::at(self.dir.join("data/songs"))
    }

    fn write(&self, name: &str, bytes: impl AsRef<[u8]>) {
        fs::write(self.dir.join(name), bytes).unwrap();
    }

    fn read(&self, name: &str) -> Vec<u8> {
        fs::read(self.dir.join(name)).unwrap()
    }
}

impl Drop for Desk {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.dir).unwrap();
    }
}

/// Four bars at 120 BPM. The kick has these cells in rows 1, 2 and so on; row
/// N is line 3 + N.
fn song(cells: &[&str]) -> String {
    let row = |row: usize| format!("{row:02} {}\n", cells.get(row - 1).unwrap_or(&"."));
    let rows: String = (1..=16).map(row).collect();
    format!("vs-tracker-song 1\ntempo 120\npattern beat lanes Kick\n{rows}order\n1-4 beat\n")
}

/// The shortest song that there is.
fn short() -> String {
    song(&["C4"]).replace("tempo 120", "tempo 250").replace("1-4", "1")
}

fn midi(text: &str) -> Vec<u8> {
    text::read(text.as_bytes()).unwrap().song.to_midi()
}

/// The MIDI file of a song with these events and no others.
fn midi_of(events: &[Event]) -> Vec<u8> {
    let song = serde_json::json!({ "bars": 4, "bpm": 120, "events": events });
    serde_json::from_value::<Song>(song).unwrap().to_midi()
}

/// A line that is told for the pattern `spare`, which is in no bar.
const SPARE: &str = "pattern spare lanes Air\n01 .\n02 .\n03 .\n04 .\n05 .\n06 .\n07 .\n08 .\n09 .\n10 .\n11 .\n12 .\n13 .\n14 .\n15 .\n16 .\norder\n";

#[test]
fn check_says_valid_or_every_fault_with_file_and_line() {
    let desk = Desk::new("check");
    desk.write("good.txt", song(&["C4"]));
    let valid = "Valid. 4 bars at 120 BPM, 8 of 4096 events.\n";
    assert_eq!(desk.run(&["check", "good.txt"]), (0, valid.into(), String::new()));
    desk.write("one.txt", song(&["C4"]).replace("1-4 beat", "1 beat"));
    let valid = "Valid. 1 bar at 120 BPM, 2 of 4096 events.\n";
    assert_eq!(desk.run(&["check", "one.txt"]), (0, valid.into(), String::new()));

    desk.write("bad.txt", song(&["C4", "H4", "C4", "C4/0"]));
    let faults = "bad.txt:5: Kick \"H4\": \"H4\" is no key. Keys are written like C4 or F#3, from C-1 to G9.\n\
                  bad.txt:7: Kick \"C4/0\": the velocity goes from 1 to 127.\n";
    assert_eq!(desk.run(&["check", "bad.txt"]), (3, faults.into(), String::new()));

    desk.write("spare.txt", song(&["C4"]).replace("order\n", SPARE));
    let valid = "Valid. 4 bars at 120 BPM, 8 of 4096 events.\n\
                 spare.txt:20: note: the pattern \"spare\" plays in no bar.\n";
    assert_eq!(desk.run(&["check", "spare.txt"]), (0, valid.into(), String::new()));

    let (code, out, err) = desk.run(&["check", "gone.txt"]);
    assert_eq!((code, out.as_str()), (1, ""));
    assert!(err.starts_with("vs-tracker: gone.txt: "), "{err}");
    assert_eq!(desk.run(&["check"]).0, 2);
}

#[test]
fn at_most_fifty_faults_are_printed() {
    let desk = Desk::new("fifty");
    let patterns = |cells: usize| {
        let pattern = |name| {
            let row = |row| format!("{row:02} {}\n", if row <= cells { "H4" } else { "C4" });
            format!("pattern p{name} lanes Kick\n{}", (1..=16).map(row).collect::<String>())
        };
        let patterns: String = (1..=5).map(pattern).collect();
        format!("vs-tracker-song 1\ntempo 120\n{patterns}order\n1 p1\n2 p2\n3 p3\n4 p4\n5 p5\n")
    };
    desk.write("fifty.txt", patterns(10));
    let (code, out, _) = desk.run(&["check", "fifty.txt"]);
    assert_eq!((code, out.lines().count()), (3, 50));
    assert!(out.lines().all(|line| line.contains("Kick \"H4\"")), "{out}");
    desk.write("sixty.txt", patterns(12));
    let (code, out, _) = desk.run(&["check", "sixty.txt"]);
    assert_eq!((code, out.lines().count()), (3, 51));
    assert_eq!(out.lines().last(), Some("50 of 60 faults are shown."));
    // The other commands print them on the error output.
    assert_eq!(desk.run(&["build", "sixty.txt", "song.mid"]), (3, String::new(), out));
}

#[test]
fn build_makes_the_file_that_the_tracker_opens_and_replaces_nothing() {
    let desk = Desk::new("build");
    let (first, second) = (song(&["C4"]), song(&["C4", "D4"]));
    desk.write("first.txt", &first);
    desk.write("second.txt", &second);
    desk.write("bad.txt", song(&["H4"]));
    let made = "song.mid: 4 bars at 120 BPM, 8 of 4096 events.\n";
    assert_eq!(desk.run(&["build", "first.txt", "song.mid"]), (0, made.into(), String::new()));
    assert_eq!(desk.read("song.mid"), midi(&first));
    assert!(Song::from_midi(&desk.read("song.mid")).unwrap().own);

    let there = "vs-tracker: song.mid is there already. Add --yes to replace it.\n";
    assert_eq!(desk.run(&["build", "second.txt", "song.mid"]), (1, String::new(), there.into()));
    let (code, out, err) = desk.run(&["build", "bad.txt", "song.mid", "--yes"]);
    assert_eq!((code, out.as_str(), err.lines().count()), (3, "", 1));
    assert!(err.starts_with("bad.txt:4: Kick \"H4\": "), "{err}");
    assert_eq!(desk.read("song.mid"), midi(&first));
    assert_eq!(desk.run(&["build", "second.txt", "song.mid", "--yes"]).0, 0);
    assert_eq!(desk.read("song.mid"), midi(&second));
    // The first song is the shorter file.
    for out in ["song.mid", "new.mid"] {
        assert_eq!(desk.run(&["build", "first.txt", out, "--yes"]).0, 0, "{out}");
        assert_eq!(desk.read(out), midi(&first), "{out}");
    }

    let (code, _, err) = desk.run(&["build", "first.txt", "gone/song.mid"]);
    assert_eq!(code, 1);
    assert!(err.starts_with("vs-tracker: gone/song.mid: "), "{err}");
    // What is likely a mistake is told beside the file that was made.
    desk.write("spare.txt", first.replace("order\n", SPARE));
    let (code, out, err) = desk.run(&["build", "spare.txt", "spare.mid"]);
    assert_eq!((code, out.starts_with("spare.mid: 4 bars")), (0, true));
    assert_eq!(err, "spare.txt:20: note: the pattern \"spare\" plays in no bar.\n");
}

#[test]
fn text_takes_every_form_of_a_song() {
    let desk = Desk::new("text");
    for (name, bytes) in [("jungle", JUNGLE), ("triphop", TRIP_HOP)] {
        let (code, out, err) = desk.run(&["text", name]);
        assert_eq!((code, err.as_str()), (0, ""));
        assert_eq!(midi(&out), bytes, "{name}");
        desk.write("song.mid", bytes);
        assert_eq!(desk.run(&["text", "song.mid"]), (0, out, err));
    }
    // What a MIDI file of another program loses is told.
    let mut other = midi(&song(&["C4"]));
    let tempo = other.windows(6).position(|bytes| bytes == [0xFF, 0x51, 3, 0x07, 0xA1, 0x20]).unwrap();
    other[tempo + 5] = 0x40;
    desk.write("other.mid", other);
    let (code, out, err) = desk.run(&["text", "other.mid"]);
    assert_eq!((code, midi(&out)), (0, midi(&song(&["C4"]))));
    assert_eq!(err, "MIDI import: The tempo is 120 BPM instead of 119.99.\n");

    let named = song(&["C4"]).replace("tempo", "kit Dark\ntitle Night\ntempo");
    desk.write("named.txt", &named);
    let (code, out, err) = desk.run(&["text", "named.txt"]);
    assert_eq!((code, err.as_str()), (0, ""));
    assert!(out.starts_with("vs-tracker-song 1\ntitle Night\ntempo 120\nkit Dark\n\n"), "{out}");
    assert_eq!(midi(&out), midi(&named));

    // What the text cannot hold: moves of the mixer are told, a chord stops it.
    let on = |a| Event { tick: 0, status: 0x90, a, b: 100 };
    let off = |a| Event { tick: 5, status: 0x80, a, b: 0 };
    let turn = |tick| Event { tick, status: 0xB0, a: 7, b: 100 };
    desk.write("one.mid", midi_of(&[turn(0), on(60), off(60)]));
    let (code, out, err) = desk.run(&["text", "one.mid"]);
    assert_eq!((code, midi(&out)), (0, midi_of(&[on(60), off(60)])));
    assert_eq!(err, "1 event that is no note is left out of the text.\n");
    desk.write("two.mid", midi_of(&[turn(0), on(60), off(60), turn(6)]));
    assert_eq!(desk.run(&["text", "two.mid"]).2, "2 events that are no notes are left out of the text.\n");
    desk.write("chord.mid", midi_of(&[on(60), on(64), off(60), off(64)]));
    let (code, out, err) = desk.run(&["text", "chord.mid"]);
    assert_eq!((code, out.as_str()), (1, ""));
    assert!(err.starts_with("vs-tracker: Cells that the Tracker shows as MULTI"), "{err}");
}

#[test]
fn export_and_play_take_a_song_text() {
    let desk = Desk::new("export");
    desk.write("good.txt", short());
    desk.write("bad.txt", song(&["H4"]));
    let (code, _, err) = desk.run(&["export", "good.txt", "good"]);
    assert_eq!((code, err.as_str()), (0, ""));
    assert_eq!(desk.read("good/SONG1.MID"), midi(&short()));
    assert_eq!(desk.run(&["play", "good.txt", "--device", "null"]), (0, String::new(), String::new()));

    // What is likely a mistake is told, and the song is exported.
    desk.write("spare.txt", short().replace("order\n", SPARE));
    let (code, _, err) = desk.run(&["export", "spare.txt", "spare"]);
    assert_eq!((code, &*err), (0, "spare.txt:20: note: the pattern \"spare\" plays in no bar.\n"));

    for args in [&["export", "bad.txt", "bad"][..], &["play", "bad.txt", "--device", "gone"]] {
        let (code, out, err) = desk.run(args);
        assert_eq!((code, out.as_str()), (3, ""), "{args:?}");
        assert!(err.starts_with("bad.txt:4: Kick \"H4\": "), "{err}");
    }
    assert!(!desk.dir.join("bad").exists());
}

#[test]
fn a_file_that_is_no_song_is_read_no_further_than_a_song_can_be() {
    let desk = Desk::new("long");
    let good = song(&["C4"]);
    let longest = good.clone() + "#" + &" ".repeat((4 << 20) - good.len() - 1);
    desk.write("longest.txt", &longest);
    assert_eq!(desk.run(&["check", "longest.txt"]).0, 0);
    desk.write("longer.txt", longest + " ");
    let long = |name| (1, String::new(), format!("vs-tracker: {name} is longer than 4 MiB.\n"));
    assert_eq!(desk.run(&["check", "longer.txt"]), long("longer.txt"));
    // It says of itself that it is empty, and it has no end.
    assert_eq!(File::open("/dev/zero").unwrap().metadata().unwrap().len(), 0);
    assert_eq!(desk.run(&["text", "/dev/zero"]), long("/dev/zero"));
}

#[test]
fn a_reader_that_has_seen_enough_is_no_error() {
    let desk = Desk::new("enough");
    // The song is longer than a pipe holds, so the program meets the closed end.
    assert!(desk.run(&["text", "triphop"]).1.len() > 65536);
    let mut command = desk.command(&["text", "triphop"]);
    let mut program = command.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    drop(program.stdout.take());
    let output = program.wait_with_output().unwrap();
    assert_eq!((output.status.code(), String::from_utf8(output.stderr).unwrap()), (Some(0), String::new()));
}

#[test]
fn an_output_that_takes_nothing_is_an_error() {
    let desk = Desk::new("full");
    let full = File::options().write(true).open("/dev/full").unwrap();
    let output = desk.command(&["text", "jungle"]).stdout(full).output().unwrap();
    let err = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(err.starts_with("vs-tracker: the output: "), "{err}");
}

#[test]
fn export_takes_the_kit_of_the_text_unless_another_is_asked_for() {
    let desk = Desk::new("kits");
    desk.kit("Bright", 1);
    let soft = desk.kit("Soft", 2);
    desk.write("bright.txt", short().replace("tempo", "kit Bright\ntempo"));
    desk.write("plain.txt", short());
    // The sounds of the lanes Kick and Snare in what was exported.
    let voices = |song: &str, kit: Option<&str>| {
        let folder = format!("{song}-{}", kit.unwrap_or("none").replace('/', "-"));
        let mut args = vec!["export", song, &folder];
        args.extend(kit.iter().flat_map(|kit| ["--kit", kit]));
        let (code, _, err) = desk.run(&args);
        assert_eq!((code, err.as_str()), (0, ""), "{args:?}");
        let session = desk.read(&format!("{folder}/session.json"));
        let session: serde_json::Value = serde_json::from_slice(&session).unwrap();
        [0, 1].map(|lane| session["voices"][lane].as_str().unwrap().to_owned())
    };
    let built_in = ["Studio Kick", "Studio Snare"];
    assert_eq!(voices("bright.txt", None), ["01.wav", "Studio Snare"]);
    for kit in ["Soft", "kits/Soft", soft.to_str().unwrap()] {
        assert_eq!(voices("bright.txt", Some(kit)), ["Studio Kick", "02.wav"], "{kit}");
    }
    assert_eq!(voices("bright.txt", Some("Factory kit")), built_in);
    assert_eq!(voices("plain.txt", None), built_in);
    assert_eq!(voices("plain.txt", Some("Bright")), ["01.wav", "Studio Snare"]);
}

#[test]
fn a_kit_that_is_not_there_stops_what_needs_its_sounds() {
    let desk = Desk::new("gone");
    desk.kit("Bright", 1);
    fs::create_dir(desk.dir.join("kits/Empty")).unwrap();
    let kits = desk.dir.join("kits").display().to_string();
    let named = |kit: &str| short().replace("order\n", &format!("kit {kit}\n{SPARE}"));
    desk.write("gone.txt", named("Gone"));
    let gone = format!("The kit \"Gone\" is not in {kits}.");
    let listen = &["listen", "no port", "--kit", "Gone"];
    for args in [&["export", "gone.txt", "out"][..], &["play", "gone.txt", "--device", "null"], listen] {
        let (code, out, err) = desk.run(args);
        assert_eq!((code, out.as_str(), err.lines().last()), (1, "", Some(&*format!("vs-tracker: {gone}"))));
    }
    assert!(!desk.dir.join("out").exists());

    // What needs no sound notes it, in the order of the lines.
    let valid = "Valid. 1 bar at 250 BPM, 2 of 4096 events.\n";
    let spare = "gone.txt:21: note: the pattern \"spare\" plays in no bar.\n";
    let notes = format!("gone.txt:20: note: {gone}\n{spare}");
    assert_eq!(desk.run(&["check", "gone.txt"]), (0, format!("{valid}{notes}"), String::new()));
    let (code, _, err) = desk.run(&["build", "gone.txt", "song.mid"]);
    assert_eq!((code, err), (0, notes));
    assert_eq!(desk.read("song.mid"), midi(&short()));
    // One that was asked for is in no line of the text.
    let (code, out, _) = desk.run(&["check", "gone.txt", "--kit", "Lost"]);
    assert_eq!((code, out), (0, format!("{valid}note: The kit \"Lost\" is not in {kits}.\n{spare}")));
    assert_eq!(desk.run(&["check", "gone.txt", "--kit", "Bright"]).1, format!("{valid}{spare}"));
    desk.write("plain.txt", short());
    let (code, out, _) = desk.run(&["check", "plain.txt", "--kit", "Lost"]);
    assert_eq!((code, out), (0, format!("{valid}note: The kit \"Lost\" is not in {kits}.\n")));

    // A folder beside the text has a name of the list only when it is asked for.
    desk.kit("../Beside", 1);
    desk.write("beside.txt", short().replace("tempo", "kit Beside\ntempo"));
    let why = format!("vs-tracker: The kit \"Beside\" is not in {kits}.\n");
    assert_eq!(desk.run(&["export", "beside.txt", "out"]), (1, String::new(), why));
    assert_eq!(desk.run(&["export", "beside.txt", "out", "--kit", "Beside"]).0, 0);
    fs::remove_dir_all(desk.dir.join("out")).unwrap();

    let empty = desk.dir.join("kits/Empty").display().to_string();
    desk.write("empty.txt", named(&empty));
    let (code, _, err) = desk.run(&["export", "empty.txt", "out"]);
    let why = "No samples found. Name your WAV files 01.wav through 08.wav.";
    assert_eq!(code, 1);
    assert!(err.ends_with(&format!("vs-tracker: The kit \"{empty}\" was not loaded. {why}\n")), "{err}");
}

/// A song text with this name and this kit.
fn named(title: &str, kit: &str) -> String {
    song(&["C4"]).replace("tempo", &format!("title {title}\nkit {kit}\ntempo"))
}

#[test]
fn save_puts_the_song_into_the_library_with_its_kit() {
    let desk = Desk::new("save");
    let (library, bright) = (desk.library(), desk.kit("Bright", 1));
    let night = named("Night", "Bright").replace("order\n", SPARE);
    desk.write("night.txt", &night);
    let path = library.folder().join("Night.mid").display().to_string();
    let note = "night.txt:22: note: the pattern \"spare\" plays in no bar.\n";
    let saved = format!("Saved {path} with the kit Bright.\n");
    assert_eq!(desk.run(&["save", "night.txt"]), (0, saved, note.into()));
    let (opened, moves) = library.load("Night").unwrap();
    assert_eq!((opened.song.to_midi(), opened.own, moves), (midi(&night), true, false));
    assert_eq!(library.kit("Night"), Ok(Some(KitNote::Folder(bright.clone()))));

    // Another name, and no kit in the text.
    desk.write("other.txt", song(&["D4"]).replace("tempo", "title Night\ntempo"));
    let (code, out, _) = desk.run(&["save", "other.txt", "--name", "Other"]);
    assert_eq!((code, out.ends_with("Other.mid with the kit Factory kit.\n")), (0, true), "{out}");
    assert_eq!(library.kit("Other"), Ok(Some(KitNote::BuiltIn)));
    assert_eq!(library.load("Other").unwrap().0.song.to_midi(), midi(&song(&["D4"])));
    assert_eq!(library.load("Night").unwrap().0.song.to_midi(), midi(&night));

    // The window starts elsewhere, so a folder is noted from the root on.
    let mut command = desk.command(&["save", "../other.txt", "--name", "Third", "--kit", "Bright"]);
    let output = command.current_dir(desk.dir.join("kits")).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(library.kit("Third"), Ok(Some(KitNote::Folder(bright))));
}

#[test]
fn save_replaces_nothing_without_a_yes() {
    let desk = Desk::new("again");
    let (library, bright) = (desk.library(), desk.kit("Bright", 1));
    desk.write("first.txt", named("Night", "Bright"));
    desk.write("second.txt", named("Night", "Factory kit").replace("1-4", "1-2"));
    assert_eq!(desk.run(&["save", "first.txt"]).0, 0);
    let there = "vs-tracker: Another song is saved as Night. Add --yes to replace it.\n";
    for file in ["first.txt", "second.txt"] {
        assert_eq!(desk.run(&["save", file]), (1, String::new(), there.into()));
    }
    assert_eq!(library.load("Night").unwrap().0.song.bars(), 4);
    assert_eq!(library.kit("Night"), Ok(Some(KitNote::Folder(bright))));

    assert_eq!(desk.run(&["save", "second.txt", "--yes"]).0, 0);
    assert_eq!(library.load("Night").unwrap().0.song.bars(), 2);
    assert_eq!(library.kit("Night"), Ok(Some(KitNote::BuiltIn)));
    assert_eq!(fs::read(library.folder().join("Night.bak")).unwrap(), midi(&named("Night", "Bright")));
}

#[test]
fn save_writes_nothing_when_something_is_wrong() {
    let desk = Desk::new("wrong");
    desk.kit("Two\nlines", 1);
    desk.write("bad.txt", named("Night", "Factory kit").replace("C4", "H4"));
    desk.write("nameless.txt", song(&["C4"]));
    desk.write("gone.txt", named("Night", "Gone"));
    for (args, code, why) in [
        (&["bad.txt"][..], 3, "bad.txt:6: Kick \"H4\": "),
        (&["nameless.txt"], 1, "The song has no name. Add a line \"title NAME\" or use --name NAME.\n"),
        (&["nameless.txt", "--name", "a/b"], 1, "\"a/b\" cannot be the name of a file.\n"),
        (&["gone.txt"], 1, "The kit \"Gone\" is not in "),
        (
            &["nameless.txt", "--name", "Night", "--kit", "kits/Two\nlines"],
            1,
            "The folder of the kit is not one line of text, so the library cannot note it.\n",
        ),
    ] {
        let (got, out, err) = desk.run(&[&["save"], args].concat());
        assert_eq!((got, out.as_str()), (code, ""), "{args:?}: {err}");
        assert!(err.trim_start_matches("vs-tracker: ").starts_with(why), "{args:?}: {err}");
    }
    assert!(!desk.dir.join("data").exists());
}

#[test]
fn a_kit_that_cannot_be_noted_is_told_after_the_song_is_saved() {
    let desk = Desk::new("noted");
    desk.write("night.txt", named("Night", "Factory kit"));
    fs::create_dir_all(desk.library().folder().join("Night.kit/in the way")).unwrap();
    let (code, out, err) = desk.run(&["save", "night.txt"]);
    assert_eq!((code, out.as_str()), (1, ""));
    let path = desk.library().folder().join("Night.mid").display().to_string();
    let told = format!("vs-tracker: Saved {path}. The kit of \"Night\" is not noted: ");
    assert!(err.starts_with(&told), "{err}");
    assert_eq!(desk.library().load("Night").unwrap().0.song.bars(), 4);
}

#[test]
fn a_saved_song_keeps_its_kit_in_every_command() {
    let desk = Desk::new("beside");
    let (library, bright) = (desk.library(), desk.kit("My Set/Bright", 1));
    // A kit that is not in the list, and has the name of one that is.
    desk.kit("Soft", 2);
    let elsewhere = desk.kit("../Soft", 1).canonicalize().unwrap();
    desk.write("night.txt", named("Night", "My Set / Bright"));
    assert_eq!(desk.run(&["save", "night.txt"]).0, 0);
    let song = library.folder().join("Night.mid").display().to_string();
    let kit_of = |song: &str| {
        let (code, text, err) = desk.run(&["text", song]);
        assert_eq!((code, err.as_str()), (0, ""), "{song}");
        assert_eq!(midi(&text), midi(&named("Night", "My Set / Bright")));
        text::read(text.as_bytes()).unwrap().kit.map(|(_, kit)| kit)
    };
    assert_eq!(kit_of(&song).as_deref(), Some("My Set / Bright"));
    // Its sounds are taken, unless others are asked for.
    let kick = |folder: &str, kit: &[&str]| {
        let (code, _, err) = desk.run(&[&["export", &song, folder], kit].concat());
        assert_eq!((code, err.as_str()), (0, ""));
        let session: serde_json::Value =
            serde_json::from_slice(&desk.read(&format!("{folder}/session.json"))).unwrap();
        session["voices"][0].as_str().unwrap().to_owned()
    };
    assert_eq!(kick("noted", &[]), "01.wav");
    assert_eq!(kick("asked", &["--kit", "Factory kit"]), "Studio Kick");

    let note = |kit: Option<KitNote>| library.note_kit("Night", kit.as_ref()).unwrap();
    note(Some(KitNote::BuiltIn));
    assert_eq!(kit_of(&song).as_deref(), Some("Factory kit"));
    note(Some(KitNote::Folder(elsewhere.clone())));
    assert_eq!(kit_of(&song).as_deref(), elsewhere.to_str());
    // A kit that is gone is still named, and what needs its sounds stops.
    let gone = bright.with_file_name("Gone");
    note(Some(KitNote::Folder(gone.clone())));
    assert_eq!(kit_of(&song).as_deref(), gone.to_str());
    let why = format!("vs-tracker: The kit \"{}\" is not there.\n", gone.display());
    assert_eq!(desk.run(&["export", &song, "out"]), (1, String::new(), why));
    note(None);
    assert_eq!(kit_of(&song), None);
    // A file that is no note is not taken for "no kit".
    fs::write(library.folder().join("Night.kit"), "Bright\n").unwrap();
    let (code, out, err) = desk.run(&["text", &song]);
    assert_eq!((code, out.as_str()), (1, ""));
    assert!(err.ends_with("Night.kit: This file does not say which kit the song has.\n"), "{err}");

    // A MIDI file with a name that no saved song can have is no saved song.
    let long = "n".repeat(100) + ".mid";
    desk.write(&long, midi(&named("Night", "My Set / Bright")));
    assert_eq!(kit_of(&long), None);
    // Nor is a built-in song or a text, whatever lies in this folder.
    for (song, beside) in [("jungle", "jungle.kit"), ("triphop", "triphop.kit"), ("night.txt", "night.kit")] {
        desk.write(beside, "Bright\n");
        assert_eq!(desk.run(&["text", song]).0, 0, "{song}");
    }
}

/// How long a lane sounds on when its gate is over, in milliseconds.
fn fade(lane: usize) -> u32 {
    let mut player = Player::new(Kit::default(), 48000).unwrap();
    player.midi(0x90 | lane as u8, ROOTS[lane], 127);
    (0..480).for_each(|_| _ = player.parts());
    player.midi(0x80 | lane as u8, ROOTS[lane], 0);
    let frames = (0..48000).filter(|_| player.parts()[lane] != 0.0).count();
    (frames as f64 / 48.0).round() as u32
}

/// Where the mix has a lane.
fn place(lane: usize) -> &'static str {
    let mut parts = [0.0; 8];
    parts[lane] = 0.1;
    let [left, right] = Bus::Mix.stereo(parts);
    match right / left {
        0.9..1.1 => "middle",
        more if more > 1.0 => "right",
        _ => "left",
    }
}

#[test]
fn the_guide_is_true_and_short() {
    let desk = Desk::new("guide");
    let (code, guide, err) = desk.run(&["guide"]);
    assert_eq!((code, err.as_str()), (0, ""));
    assert!(guide.len() <= 16_000 && !guide.contains('\u{2014}'), "{} bytes", guide.len());

    // Its only block is a song that shows all that a text can say.
    let [_, example, _] = guide.split("```\n").collect::<Vec<_>>()[..] else { panic!("not one block") };
    let read = text::read(example.as_bytes()).unwrap();
    assert!(read.song.bars() >= 8 && read.notes.is_empty() && read.title.is_some());
    let (patterns, order) = example.split_once("\norder\n").unwrap();
    let rows = patterns.lines().filter(|line| line.starts_with(['0', '1']));
    let cells: Vec<_> = rows.flat_map(|line| line.split_whitespace().skip(1)).collect();
    for sign in ["/", "~", "+", "*", "S", "R"] {
        assert!(cells.iter().any(|cell| cell.contains(sign)), "{sign}");
    }
    assert!(patterns.contains(" lanes ") && patterns.contains("\n#"));
    assert!(order.contains('+') && order.lines().any(|line| line.ends_with(" .")));

    // Every command but those that need a sound device or a MIDI port.
    let help = desk.run(&["--help"]).1;
    let below = help.lines().skip_while(|line| *line != "Commands:").skip(1);
    let commands: Vec<_> = below.map_while(|line| line.strip_prefix("  ")?.split(' ').next()).collect();
    assert!(commands.contains(&"check"), "{help}");
    for command in commands {
        let told = guide.contains(&format!("`vs-tracker {command}"));
        assert_eq!(told, !["ports", "play", "listen", "help"].contains(&command), "{command}");
    }
    for (lane, name) in LANES.iter().enumerate() {
        let key = if lane == 3 { "S01".to_owned() } else { key_name(ROOTS[lane]) };
        let row = format!("\n| {name} | {key} | {} ms | {} |\n", fade(lane), place(lane));
        assert!(guide.contains(&row), "{row}");
    }
    for fact in ["30 to 250", "128 bars", "4096 events", "1 to 127", "1 to 95", "0 to 5", "1 to 3"] {
        assert!(guide.contains(fact), "{fact}");
    }
    // The longest gates in the last bar.
    let longest = |row: usize| {
        let cells = |gate| [vec![".".to_owned(); row - 1], vec![format!("C4~{gate}")]].concat();
        let song = |gate| song(&cells(gate).iter().map(String::as_str).collect::<Vec<_>>());
        (1..=95).take_while(|gate| text::read(song(*gate).as_bytes()).is_ok()).last().unwrap()
    };
    let gates = format!("{} in row 1, {} in row 2 and so on", longest(1), longest(2));
    assert!(guide.contains(&gates) && guide.contains(&format!("{} in row 16", longest(16))), "{gates}");
    // The key that begins again behind a note with a delay.
    for (cell, good) in [("C4+2", false), ("C4+2~4", true)] {
        assert!(guide.contains(&format!("`{cell}`")), "{cell}");
        assert_eq!(text::read(song(&[cell, "C4"]).as_bytes()).is_ok(), good, "{cell}");
    }
    // The size of the built-in songs, to the next 10,000 bytes.
    let size = |song| (desk.run(&["text", song]).1.len() + 5000) / 10_000 * 10;
    let sizes = format!("about {},000 and {},000 bytes", size("jungle"), size("triphop"));
    assert!(guide.replace('\n', " ").contains(&sizes), "{sizes}");
    // The fault that it shows is one that the program tells.
    desk.write("song.txt", song(&[".", ".", ".", "H4"]));
    let fault = desk.run(&["check", "song.txt"]).1;
    assert!(guide.contains(&format!("\n    {fault}")), "{fault}");
}
