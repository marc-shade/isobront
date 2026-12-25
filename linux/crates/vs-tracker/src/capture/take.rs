//! What is known about a recording, kept beside its sound as `take.json`.
use crate::Result;
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsStr,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub(super) const NOTE: &str = "take.json";
/// A song name on the recorder has 12 characters, a name typed here can have more.
const LONGEST_NAME: usize = 40;

/// Who lost the sound.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Cause {
    /// This computer did not fetch it from the input in time.
    Input,
    /// The disk did not take it in time.
    Disk,
}

/// Lost sound, replaced by silence of the same length.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gap {
    /// Counted from the beginning of the take.
    pub frame: u64,
    pub frames: u64,
    pub cause: Cause,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Channel {
    /// Its number on the input, from 1.
    pub input: u16,
    pub name: String,
    pub file: String,
    /// The loudest sample, where 1 is the most there can be.
    pub peak: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Take {
    pub song: String,
    pub number: u32,
    /// In UTC, as in `2026-12-23T14:40:00Z`.
    pub started: String,
    pub input: String,
    pub rate: u32,
    pub frames: u64,
    /// Where in the song the first frame belongs, in frames. Nothing when the
    /// take did not start with the recorder.
    pub place: Option<i64>,
    /// The input's rate by this computer's clock.
    pub measured_rate: Option<f64>,
    pub gaps: Vec<Gap>,
    pub channels: Vec<Channel>,
    /// False while it is recorded, and for ever after a crash.
    pub closed: bool,
    /// Why it ended, when nobody asked for it.
    pub ended: Option<String>,
}

/// `3:41.250`
pub fn time(frames: u64, rate: u32) -> String {
    let ms = frames.saturating_mul(1000) / u64::from(rate.max(1));
    format!("{}:{:02}.{:03}", ms / 60_000, ms / 1000 % 60, ms % 1000)
}

impl Take {
    /// Everything that makes this take less than it seems. Empty for a good one.
    pub fn faults(&self) -> Vec<String> {
        let mut faults = Vec::new();
        if !self.closed {
            faults.push("The recording was cut off. The files end up to a second before that.".into());
        }
        if let Some(why) = &self.ended {
            faults.push(format!("It ended by itself: {why}"));
        }
        for gap in &self.gaps {
            let who = match gap.cause {
                Cause::Input => "this computer was too busy",
                Cause::Disk => "the disk was too slow",
            };
            let at = time(gap.frame, self.rate);
            if gap.frames == 0 {
                faults.push(format!("Lost sound at {at}, because {who}. How much is not known."));
                continue;
            }
            let ms = gap.frames as f64 * 1000.0 / f64::from(self.rate);
            faults.push(format!("Lost {ms:.1} ms at {at}, because {who}. There is silence in its place."));
        }
        if let Some(rate) = self.measured_rate
            && (rate / f64::from(self.rate) - 1.0).abs() > 0.001
        {
            let set = self.rate;
            // The measurement is not exact, and these are the rates there are.
            let usual = [32000.0, 44100.0, 48000.0, 88200.0, 96000.0];
            let real = usual.into_iter().find(|usual| (rate / usual - 1.0).abs() < 0.002).unwrap_or(rate);
            faults.push(format!(
                "The input runs at {real:.0} Hz and not at {set} Hz. Record again with its rate."
            ));
        }
        if self.frames > 0 && self.channels.iter().all(|channel| channel.peak == 0.0) {
            faults.push(
                "Nothing but digital silence. Is the cable in the right plug, and does the input follow its signal?"
                    .into(),
            );
        }
        faults
    }

    /// The place as the files give it. The format knows nothing before zero,
    /// so song zero is one second.
    pub(super) fn reference(&self) -> u64 {
        self.place.map_or(0, |place| place.saturating_add(i64::from(self.rate)).max(0) as u64)
    }

    /// Readers find the old note or the new one, never a half.
    pub(super) fn save(&self, folder: &Path) -> io::Result<()> {
        let new = folder.join(".take.json.new");
        let mut file = File::create(&new)?;
        file.write_all(&serde_json::to_vec_pretty(self)?)?;
        file.sync_data()?;
        fs::rename(&new, folder.join(NOTE))?;
        // The name has to survive a power cut too.
        File::open(folder)?.sync_all()
    }
}

/// A name that stays in its folder and works on other systems too.
pub(super) fn safe(name: &str) -> String {
    let bad = |c: char| c.is_control() || r#"/\:*?"<>|"#.contains(c);
    let plain: String = name.chars().map(|c| if bad(c) { '-' } else { c }).collect();
    let plain = plain.trim().trim_start_matches('.').trim_start();
    plain.chars().take(LONGEST_NAME).collect::<String>().trim_end().trim_end_matches('.').to_owned()
}

fn number_of(folder: &OsStr) -> Option<u32> {
    folder.to_str()?.strip_prefix("take-")?.parse().ok()
}

/// Makes the folder of the next take. One that is there is never used again,
/// whatever it holds.
pub(super) fn next_folder(song: &Path) -> io::Result<(u32, PathBuf)> {
    fs::create_dir_all(song)?;
    let mut number = 1;
    for entry in fs::read_dir(song)? {
        number = number.max(number_of(&entry?.file_name()).unwrap_or(1));
    }
    loop {
        let folder = song.join(format!("take-{number:03}"));
        match fs::create_dir(&folder) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && number < u32::MAX => number += 1,
            other => return other.map(|()| (number, folder)),
        }
    }
}

/// One folder of a take. A note that cannot be read is told and hides no other take.
pub struct Found {
    pub folder: PathBuf,
    pub take: Result<Take>,
}

/// All takes below the folder of recordings, by song and number.
pub fn takes(recordings: &Path) -> Result<Vec<Found>> {
    let told = |path: &Path, e: io::Error| format!("{}: {e}", path.display());
    let folders = |path: &Path| -> Result<Vec<PathBuf>> {
        let entries = match fs::read_dir(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            other => other.map_err(|e| told(path, e))?,
        };
        let mut all = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|e| told(path, e))?.path();
            if entry.is_dir() {
                all.push(entry);
            }
        }
        Ok(all)
    };
    let mut found = Vec::new();
    for song in folders(recordings)? {
        for folder in folders(&song)? {
            let note = folder.join(NOTE);
            let take = fs::read(&note).map_err(|e| told(&note, e)).and_then(|bytes| {
                let take: Take =
                    serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", note.display()))?;
                if take.rate > 0 { Ok(take) } else { Err(format!("{}: its rate is 0.", note.display())) }
            });
            found.push(Found { folder, take });
        }
    }
    let key = |found: &Found| {
        // A damaged note does not tell its number, and its folder does.
        let number = found.folder.file_name().and_then(number_of);
        (found.folder.parent().map(Path::to_owned), number, found.folder.clone())
    };
    found.sort_by_cached_key(key);
    Ok(found)
}

/// `2026-12-23T14:40:00Z`. The calendar repeats every 400 years of 146097 days.
pub(super) fn utc(now: SystemTime) -> String {
    let seconds = now.duration_since(UNIX_EPOCH).map_or(0, |t| t.as_secs());
    let (days, rest) = (seconds / 86400 + 719_468, seconds % 86400);
    let (era, day) = (days / 146_097, days % 146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    // Months from March on, so that the leap day is the last of a year.
    let month = (5 * day + 2) / 153;
    let date = day - (153 * month + 2) / 5 + 1;
    let (month, next) = if month < 10 { (month + 3, 0) } else { (month - 9, 1) };
    let year = era * 400 + year + next;
    format!("{year:04}-{month:02}-{date:02}T{:02}:{:02}:{:02}Z", rest / 3600, rest / 60 % 60, rest % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::testing::Folder;
    use std::time::Duration;

    fn take() -> Take {
        Take {
            song: "Jungle".into(),
            number: 4,
            started: "2026-12-23T14:40:00Z".into(),
            input: "hw:CARD=PCH,DEV=2".into(),
            rate: 44100,
            frames: 441_000,
            place: Some(-4410),
            measured_rate: Some(44_100.9),
            gaps: Vec::new(),
            channels: vec![Channel { input: 1, name: "Kick".into(), file: "01-Kick.wav".into(), peak: 0.5 }],
            closed: true,
            ended: None,
        }
    }

    #[test]
    fn numbers_go_up_and_leave_every_folder_alone() {
        let folder = Folder::new("numbers");
        let song = folder.join("Jungle");
        assert_eq!(next_folder(&song).unwrap(), (1, song.join("take-001")));
        fs::create_dir(song.join("take-007")).unwrap();
        fs::write(song.join("take-007/mine.wav"), "mine").unwrap();
        fs::create_dir(song.join("take-old")).unwrap();
        // Even a file with the name of the next take is not touched.
        fs::write(song.join("take-008"), "mine too").unwrap();
        assert_eq!(next_folder(&song).unwrap(), (9, song.join("take-009")));
        assert_eq!(next_folder(&song).unwrap(), (10, song.join("take-010")));
        assert_eq!(fs::read(song.join("take-007/mine.wav")).unwrap(), b"mine");
        assert_eq!(fs::read(song.join("take-008")).unwrap(), b"mine too");
    }

    #[test]
    fn a_name_cannot_leave_its_folder() {
        for (name, safe_name) in [
            ("Kick", "Kick"),
            ("../../etc", "-..-etc"),
            ("..", ""),
            (" . ", ""),
            (".hidden", "hidden"),
            ("a/b\\c:d", "a-b-c-d"),
            ("tab\there", "tab-here"),
            ("Träne ", "Träne"),
            ("ends.", "ends"),
        ] {
            assert_eq!(safe(name), safe_name, "{name:?}");
        }
        assert_eq!(safe(&"ä".repeat(99)).chars().count(), LONGEST_NAME);
    }

    #[test]
    fn a_damaged_note_hides_no_other_take() {
        let folder = Folder::new("damaged");
        assert!(takes(&folder.join("nothing here")).unwrap().is_empty());
        let all = [
            ("B", 3, false),
            ("B", 2, true),
            ("B", 1, false),
            ("A", 1000, true),
            ("A", 10, true),
            ("A", 9, true),
        ];
        for (song, number, note) in all {
            let path = folder.join(format!("{song}/take-{number:03}"));
            fs::create_dir_all(&path).unwrap();
            if note {
                Take { song: song.into(), number, ..take() }.save(&path).unwrap();
                assert_eq!(fs::read_dir(&path).unwrap().count(), 1, "no half note is left");
            } else {
                fs::write(path.join(NOTE), "{\"song\": ").unwrap();
            }
        }
        let found = takes(&folder).unwrap();
        let names: Vec<_> =
            found.iter().map(|f| f.folder.strip_prefix(&*folder).unwrap().to_str().unwrap()).collect();
        let wanted = ["A/take-009", "A/take-010", "A/take-1000", "B/take-001", "B/take-002", "B/take-003"];
        assert_eq!(names, wanted);
        assert_eq!(found[1].take, Ok(Take { song: "A".into(), number: 10, ..take() }));
        for (at, note) in [(3, "B/take-001/take.json"), (5, "B/take-003/take.json")] {
            assert!(found[at].take.as_ref().unwrap_err().contains(note));
        }
        // It can be read, and nobody can work with it.
        Take { rate: 0, ..take() }.save(&found[2].folder).unwrap();
        assert!(takes(&folder).unwrap()[2].take.as_ref().unwrap_err().contains("its rate is 0"));
        assert_eq!(time(u64::MAX, 0), "307445734561825:51.615");
    }

    #[test]
    fn faults_are_told_and_a_good_take_has_none() {
        assert_eq!(take().faults(), [""; 0]);
        let gap = |cause| Gap { frame: 44100 * 61, frames: 441, cause };
        let told = |take: Take, words: &str| {
            let faults = take.faults();
            assert_eq!(faults.len(), 1, "{faults:?}");
            assert!(faults[0].contains(words), "{faults:?}");
        };
        told(
            Take { gaps: vec![gap(Cause::Input)], ..take() },
            "Lost 10.0 ms at 1:01.000, because this computer",
        );
        told(Take { gaps: vec![gap(Cause::Disk)], ..take() }, "the disk was too slow");
        told(Take { gaps: vec![Gap { frames: 0, ..gap(Cause::Input) }], ..take() }, "How much is not known");
        told(Take { closed: false, ..take() }, "cut off");
        told(Take { ended: Some("unplugged".into()), ..take() }, "unplugged");
        told(Take { measured_rate: Some(48000.0), ..take() }, "runs at 48000 Hz and not at 44100 Hz");
        assert!(Take { measured_rate: Some(44_140.0), ..take() }.faults().is_empty());
        let mut silent = take();
        silent.channels[0].peak = 0.0;
        told(silent, "digital silence");
    }

    #[test]
    fn song_zero_is_one_second() {
        assert_eq!(take().reference(), 44100 - 4410);
        assert_eq!(Take { place: Some(0), ..take() }.reference(), 44100);
        assert_eq!(Take { place: None, ..take() }.reference(), 0);
        assert_eq!(Take { place: Some(-99999), ..take() }.reference(), 0);
    }

    #[test]
    fn dates_are_right_across_leap_years() {
        for (seconds, date) in [
            (0, "1970-01-01T00:00:00Z"),
            (951_782_399, "2000-02-28T23:59:59Z"),
            (951_782_400, "2000-02-29T00:00:00Z"),
            (951_868_800, "2000-03-01T00:00:00Z"),
            (1_798_036_809, "2026-12-23T14:40:09Z"),
            (1_835_395_199, "2028-02-28T23:59:59Z"),
            (4_107_542_400, "2100-03-01T00:00:00Z"),
        ] {
            assert_eq!(utc(UNIX_EPOCH + Duration::from_secs(seconds)), date);
        }
    }
}
