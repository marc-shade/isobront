//! Which MIDI ports belong to the keyboard, the mixer and the synthesizers,
//! how the Mikro is used, where the Tracker's sound goes, whether its song
//! goes round, and what its tracks play on.

use crate::{
    LinkError, Part, SETTINGS_LOCK, Track,
    files::{place, replace, told},
    runtime_dir,
    worker::{claim, lock},
};
use isobront_engine::{MikroMode, State};
use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};
use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        mpsc::{self, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// Whether the Mikro is used, and what its pads did last.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct MikroChoice {
    pub on: bool,
    pub mode: MikroMode,
}

impl Default for MikroChoice {
    fn default() -> Self {
        Self { on: true, mode: MikroMode::default() }
    }
}

impl MikroChoice {
    pub fn of(state: &State) -> Self {
        Self { on: state.mikro.on, mode: state.mikro.mode }
    }
}

/// The way that the Tracker's sound leaves this computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputRoute {
    #[serde(rename = "spdif")]
    Optical,
    Line,
    Hdmi,
}

/// A display, by its name and by what plays on it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputDisplay {
    pub label: String,
    pub pcm: String,
}

/// The sound output of the Tracker as the user chose it. What he did not
/// choose is None: there the program looks for one by itself.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OutputChoice {
    #[serde(deserialize_with = "or_none")]
    pub route: Option<OutputRoute>,
    /// The PCM for S/PDIF, and the one for the line output.
    #[serde(deserialize_with = "or_none")]
    pub spdif: Option<String>,
    #[serde(deserialize_with = "or_none")]
    pub line: Option<String>,
    /// Of those two, in Hz.
    #[serde(deserialize_with = "or_none")]
    pub rate: Option<u32>,
    #[serde(deserialize_with = "or_none")]
    pub display: Option<OutputDisplay>,
    #[serde(deserialize_with = "or_none")]
    pub hdmi_rate: Option<u32>,
}

/// What the user chose with one click, or with one name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputPart {
    /// The way out, and what plays there: its PCM or its display.
    Route,
    /// The sample rate of S/PDIF and of the line output.
    Rate,
    HdmiRate,
}

/// What the notes of a track sound on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaysOn {
    #[default]
    Samples,
    Instrument,
    Both,
}

/// What a track of the Tracker plays on, as the user chose it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TrackChoice {
    #[serde(deserialize_with = "or_none")]
    pub on: PlaysOn,
    /// The MIDI port of the instrument.
    #[serde(deserialize_with = "or_none")]
    pub port: Option<String>,
    /// From 0.
    #[serde(deserialize_with = "below::<16, _>")]
    pub channel: Option<u8>,
    /// The key that every note of the track strikes. Without one each note
    /// strikes its own.
    #[serde(deserialize_with = "below::<128, _>")]
    pub key: Option<u8>,
}

impl TrackChoice {
    /// Where the notes of this track go. Its samples go on as long as no
    /// port is chosen.
    pub fn track(&self) -> Track {
        let part = self.port.as_ref().filter(|_| self.on != PlaysOn::Samples).map(|port| Part {
            port: port.clone(),
            channel: self.channel.unwrap_or(0),
            key: self.key,
        });
        Track { samples: part.is_none() || self.on == PlaysOn::Both, part }
    }
}

/// For the tracks 1 to 8. Nobody chose for one that has none.
pub type TrackChoices = [Option<TrackChoice>; 8];

/// What the user chose, kept between runs. An older program leaves out what
/// it does not know, and so does this one.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Settings {
    pub keyboard: Option<String>,
    /// From 0, as in [`Ports`](isobront_engine::Ports::keyboard_channel).
    #[serde(deserialize_with = "below::<16, _>")]
    pub keyboard_channel: Option<u8>,
    pub surface: Option<String>,
    /// For MIDI channels 1 to 16.
    pub synths: [Option<String>; 16],
    pub mikro: MikroChoice,
    #[serde(deserialize_with = "or_none")]
    pub output: OutputChoice,
    /// The Tracker's song begins again at its end. So it does too as long as
    /// nobody chose.
    #[serde(deserialize_with = "or_none")]
    pub tracker_loop: Option<bool>,
    /// The folder of the Tracker's kit. Without any text it is the built-in
    /// kit, and that one plays too as long as nobody chose.
    #[serde(deserialize_with = "or_none")]
    pub tracker_kit: Option<String>,
    /// What the tracks of the Tracker play on, for every song.
    #[serde(deserialize_with = "tracks")]
    pub tracker_tracks: TrackChoices,
}

/// What is no channel, or no key, is none, so that all else in the file still
/// counts.
fn below<'de, const END: u64, D: Deserializer<'de>>(deserializer: D) -> Result<Option<u8>, D::Error> {
    let number = serde_json::Value::deserialize(deserializer)?.as_u64();
    Ok(number.filter(|number| *number < END).and_then(|number| number.try_into().ok()))
}

/// So it is with a track, and with those that are missing.
fn tracks<'de, D: Deserializer<'de>>(deserializer: D) -> Result<TrackChoices, D::Error> {
    let there = serde_json::Value::deserialize(deserializer)?;
    let one = |track: usize| {
        there
            .get(track)
            .filter(|choice| choice.is_object())
            .and_then(|choice| TrackChoice::deserialize(choice).ok())
    };
    Ok(std::array::from_fn(one))
}

/// So it is with what cannot be meant here, or what is not known here.
fn or_none<'de, T: DeserializeOwned + Default, D: Deserializer<'de>>(deserializer: D) -> Result<T, D::Error> {
    Ok(T::deserialize(serde_json::Value::deserialize(deserializer)?).unwrap_or_default())
}

/// In `ISOBRONT_CONFIG_DIR`, or where the desktop keeps settings.
pub fn settings_file() -> Option<PathBuf> {
    place("CONFIG_DIR", "XDG_CONFIG_HOME", ".config").map(|p| p.join("settings.json"))
}

impl Settings {
    pub fn names(&self) -> impl Iterator<Item = &String> {
        self.synths.iter().chain([&self.keyboard]).flatten()
    }

    /// What changed between these two is changed here too.
    fn change(&mut self, before: &Self, now: &Self) {
        fn one<T: Clone + PartialEq>(kept: &mut T, before: &T, now: &T) {
            if before != now {
                kept.clone_from(now);
            }
        }
        let Self {
            keyboard,
            keyboard_channel,
            surface,
            synths,
            mikro: MikroChoice { on, mode },
            output,
            tracker_loop,
            tracker_kit,
            tracker_tracks,
        } = self;
        one(keyboard, &before.keyboard, &now.keyboard);
        one(keyboard_channel, &before.keyboard_channel, &now.keyboard_channel);
        one(surface, &before.surface, &now.surface);
        for (channel, synth) in synths.iter_mut().enumerate() {
            one(synth, &before.synths[channel], &now.synths[channel]);
        }
        one(on, &before.mikro.on, &now.mikro.on);
        one(mode, &before.mikro.mode, &now.mikro.mode);
        one(tracker_loop, &before.tracker_loop, &now.tracker_loop);
        one(tracker_kit, &before.tracker_kit, &now.tracker_kit);
        for (track, choice) in tracker_tracks.iter_mut().enumerate() {
            one(choice, &before.tracker_tracks[track], &now.tracker_tracks[track]);
        }
        // A file without any output is from an older program, or nobody chose
        // one yet. Then all that this window has goes in.
        let none = OutputChoice::default();
        let (before, now) = (&before.output, &now.output);
        let before = if before != now && *output == none { &none } else { before };
        let OutputChoice { route, spdif, line, rate, display, hdmi_rate } = output;
        one(route, &before.route, &now.route);
        one(spdif, &before.spdif, &now.spdif);
        one(line, &before.line, &now.line);
        one(rate, &before.rate, &now.rate);
        one(display, &before.display, &now.display);
        one(hdmi_rate, &before.hdmi_rate, &now.hdmi_rate);
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        match fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|e| format!("The settings in {} cannot be read: {e}.", path.display())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(told(path, &e)),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        replace(path, text.as_bytes())
    }
}

/// What a window says in [`Ports::troubles`](isobront_engine::Ports) begins with
/// this, when its choice could not be kept.
pub const NOT_KEPT: &str = "The choice is not kept";

/// Where a window keeps what is chosen in it and not in its link: the sound
/// output, whether the Tracker's song goes round, the Tracker's kit, what its
/// tracks play on, and without a link also whether it uses the Mikro.
#[derive(Clone, Debug)]
pub struct Kept {
    /// As from [`settings_file`].
    pub settings: PathBuf,
    /// `None` uses [`runtime_dir`](crate::runtime_dir).
    pub runtime_dir: Option<PathBuf>,
}

/// The file with the settings. More than one window can write it.
pub(crate) struct Place {
    pub file: PathBuf,
    /// The folder with the lock that a window has while it writes.
    pub runtime_dir: PathBuf,
    /// A file that cannot be read is written anew. Else it stays as it is.
    pub renews: bool,
}

/// How long a window waits for its turn.
const WAIT: Duration = Duration::from_secs(2);

impl Place {
    /// Puts into the file what this window changed: from this to that, one
    /// after the other. What else is there can be from another window since,
    /// and stays. A change can lead back to what was before, and it is a
    /// choice as each other one.
    fn keep(&self, choices: &Mutex<Choices>) -> Result<(), String> {
        let _turn = self.turn()?;
        // Not before its turn: the next window can have written them
        // meanwhile, and newer ones behind them.
        let (made, now) = {
            let mut choices = lock(choices);
            if let Some(older) = choices.older.take() {
                // Nobody else writes these just now, and there come no more.
                let older = std::mem::take(&mut lock(&older).made);
                choices.made.splice(0..0, older);
            }
            (choices.made.clone(), choices.now.clone())
        };
        if made.is_empty() {
            return Ok(());
        }
        let there = self.file.exists();
        let mut kept = match Settings::load(&self.file) {
            Err(why) if !self.renews => return Err(why),
            Ok(kept) if there => kept,
            // Nothing in it can be kept, so all goes in.
            _ => now,
        };
        for (before, now) in &made {
            kept.change(before, now);
        }
        kept.save(&self.file)?;
        lock(choices).made.drain(..made.len());
        Ok(())
    }

    /// Nobody else reads and writes the file until the end of this.
    fn turn(&self) -> Result<File, String> {
        let began = Instant::now();
        loop {
            match claim(&self.runtime_dir, SETTINGS_LOCK) {
                Err(LinkError::InUse) if began.elapsed() < WAIT => thread::sleep(WAIT / 200),
                Err(LinkError::InUse) => {
                    return Err("Another VS Studio window has the settings and does not let them go.".into());
                }
                turn => return turn.map_err(|why| why.to_string()),
            }
        }
    }
}

/// What a window has, and what of that is not in the file yet.
pub(crate) struct Choices {
    now: Settings,
    /// Each change that waits, or that could not be written, the oldest first:
    /// from this to that.
    pub made: Vec<(Settings, Settings)>,
    /// Those of the window that had the Mikro before. What still waits there
    /// is older than all of these.
    older: Option<Arc<Mutex<Self>>>,
    /// Another window goes on with the Mikro since its pads did this. What is
    /// chosen from then on is for that one to write.
    pub given: Option<MikroMode>,
}

impl Choices {
    /// There is something to write.
    fn wait(&self) -> bool {
        !self.made.is_empty() || self.older.as_ref().is_some_and(|older| lock(older).wait())
    }
}

/// What a window that takes the Mikro over gets from the one that had it: how
/// that one had it after its last choice, and its choices, if they are kept.
pub(crate) type Had = (MikroChoice, Option<Arc<Mutex<Choices>>>);

/// Writes settings on a thread of its own, because waiting for the disk would
/// hold up the notes.
pub(crate) struct Keeper {
    pub choices: Arc<Mutex<Choices>>,
    /// There is one more to write.
    more: Option<Sender<()>>,
    writer: Option<JoinHandle<()>>,
}

impl Keeper {
    /// `before` is what this window read there. `told` hears after every
    /// attempt why it failed, if it did.
    pub fn start(
        place: Place,
        before: Settings,
        told: impl Fn(Option<String>) + Send + 'static,
    ) -> io::Result<Self> {
        let choices = Choices { now: before, made: Vec::new(), older: None, given: None };
        let choices = Arc::new(Mutex::new(choices));
        let (more, waits) = mpsc::channel();
        let shared = choices.clone();
        let writer = thread::Builder::new().name("settings".into()).spawn(move || {
            while let Ok(()) = waits.recv() {
                // All that came meanwhile goes in at once.
                while waits.try_recv().is_ok() {}
                // It can have gone in with the one before.
                if lock(&shared).wait() {
                    told(place.keep(&shared).err());
                }
            }
        })?;
        Ok(Self { choices, more: Some(more), writer: Some(writer) })
    }

    /// The user chose this.
    pub fn keep(&self, now: &Settings) {
        self.keep_from(now, |_| ());
    }

    /// The same. What `had` takes out of what the window had before is written
    /// also when it did not change here.
    fn keep_from(&self, now: &Settings, had: impl FnOnce(&mut Settings)) {
        let mut choices = lock(&self.choices);
        if choices.given.is_some() {
            return;
        }
        let mut before = std::mem::replace(&mut choices.now, now.clone());
        had(&mut before);
        choices.made.push((before, now.clone()));
        self.wake();
    }

    /// The window has this from now on, and nobody chose it: it is not written.
    /// But what still waits in the window before is, and before all that is
    /// chosen here.
    pub fn goes_on(&self, now: &Settings, older: Option<Arc<Mutex<Choices>>>) {
        let mut choices = lock(&self.choices);
        choices.now.clone_from(now);
        choices.older = older;
        self.wake();
    }

    /// Another window goes on with the Mikro, whose pads do this.
    pub fn give(choices: &Arc<Mutex<Choices>>, mode: MikroMode) -> Had {
        let mut given = lock(choices);
        given.given = Some(mode);
        (given.now.mikro, Some(choices.clone()))
    }

    /// The writer looks what there is to write.
    fn wake(&self) {
        if let Some(more) = &self.more {
            // The writer ends only after us.
            let _ = more.send(());
        }
    }
}

impl Drop for Keeper {
    fn drop(&mut self) {
        self.more = None;
        if let Some(writer) = self.writer.take() {
            // A panic there was already printed by the panic handler.
            let _ = writer.join();
        }
    }
}

/// Keeps the sound output that the user chose with the other settings, and
/// whether the Tracker's song goes round, the Tracker's kit, and what its
/// tracks play on.
pub struct OutputKeeper {
    keeper: Option<Keeper>,
    /// What was read, with what was chosen here since.
    chosen: Settings,
    trouble: Arc<Mutex<Option<String>>>,
}

impl OutputKeeper {
    /// Begins with what was chosen the last time. `changed` is called on
    /// another thread, after each attempt to write.
    pub fn start(kept: Kept, changed: impl Fn() + Send + 'static) -> Self {
        let trouble = Arc::<Mutex<Option<String>>>::default();
        let chosen = Settings::load(&kept.settings).unwrap_or_else(|why| {
            *lock(&trouble) = Some(why);
            Settings::default()
        });
        let told = {
            let trouble = trouble.clone();
            move |why| {
                *lock(&trouble) = why;
                changed();
            }
        };
        let keeper = kept.runtime_dir.map_or_else(runtime_dir, Ok).and_then(|runtime_dir| {
            let file = kept.settings;
            let place = Place { file: file.clone(), runtime_dir, renews: false };
            Keeper::start(place, chosen.clone(), told).map_err(|e| LinkError::Io(file, e))
        });
        if let Err(why) = &keeper {
            *lock(&trouble) = Some(why.to_string());
        }
        Self { keeper: keeper.ok(), chosen, trouble }
    }

    pub fn chosen(&self) -> &OutputChoice {
        &self.chosen.output
    }

    /// The user chose this part just now, and has all of these. The part is
    /// written also when it was the same here before, because another window
    /// or an older program can have written something else meanwhile. A file
    /// that cannot be read stays as it is.
    pub fn keep(&mut self, output: OutputChoice, part: OutputPart) {
        self.chosen.output = output;
        let Some(keeper) = &self.keeper else { return };
        let now = &self.chosen.output;
        keeper.keep_from(&self.chosen, |had| {
            let had = &mut had.output;
            match (part, now.route) {
                (OutputPart::Rate, _) => had.rate = None,
                (OutputPart::HdmiRate, _) => had.hdmi_rate = None,
                (OutputPart::Route, route) => {
                    had.route = None;
                    // Without a name or a display that of the file stays,
                    // unless it was taken away here.
                    match route {
                        Some(OutputRoute::Optical) if now.spdif.is_some() => had.spdif = None,
                        Some(OutputRoute::Line) if now.line.is_some() => had.line = None,
                        Some(OutputRoute::Hdmi) if now.display.is_some() => had.display = None,
                        _ => {}
                    }
                }
            }
        });
    }

    /// The Tracker's song begins again at its end.
    pub fn looping(&self) -> bool {
        self.chosen.tracker_loop.unwrap_or(true)
    }

    /// The user chose this just now. It is written also when it was the same
    /// here before, as with [`keep`](Self::keep).
    pub fn keep_looping(&mut self, on: bool) {
        self.chosen.tracker_loop = Some(on);
        if let Some(keeper) = &self.keeper {
            keeper.keep_from(&self.chosen, |had| had.tracker_loop = None);
        }
    }

    /// The folder of the kit that the user chose for the Tracker: none when
    /// nobody chose, and no text for the built-in kit.
    pub fn kit(&self) -> Option<&str> {
        self.chosen.tracker_kit.as_deref()
    }

    /// The user chose this kit just now. It is written also when it was the
    /// same here before, as with [`keep`](Self::keep).
    pub fn keep_kit(&mut self, folder: &str) {
        self.chosen.tracker_kit = Some(folder.to_owned());
        if let Some(keeper) = &self.keeper {
            keeper.keep_from(&self.chosen, |had| had.tracker_kit = None);
        }
    }

    /// What the tracks of the Tracker play on.
    pub fn tracks(&self) -> &TrackChoices {
        &self.chosen.tracker_tracks
    }

    /// The user chose this for a track just now. It is written also when it
    /// was the same here before, as with [`keep`](Self::keep).
    pub fn keep_track(&mut self, track: usize, choice: TrackChoice) {
        self.chosen.tracker_tracks[track] = Some(choice);
        if let Some(keeper) = &self.keeper {
            keeper.keep_from(&self.chosen, |had| had.tracker_tracks[track] = None);
        }
    }

    /// Why the choice could not be read or written.
    pub fn trouble(&self) -> Option<String> {
        lock(&self.trouble).clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::Receiver;

    /// A folder for the settings and for the lock.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("isobront-settings-{name}-{}", std::process::id()));
            fs::create_dir_all(dir.join("config")).unwrap();
            Self(dir)
        }

        fn file(&self) -> PathBuf {
            self.0.join("config/settings.json")
        }

        /// As the window with the recorder has it, or the one without.
        fn place(&self, renews: bool) -> Place {
            Place { file: self.file(), runtime_dir: self.0.join("runtime"), renews }
        }

        fn has(&self) -> Settings {
            Settings::load(&self.file()).unwrap()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let gone = fs::remove_dir_all(&self.0);
            // After a test that failed somebody can still write there, and a
            // second panic would end all tests without a name.
            if !thread::panicking() {
                gone.unwrap();
            }
        }
    }

    /// What waits in a window that has these settings now, and had those before.
    fn changed(before: &Settings, now: &Settings) -> Mutex<Choices> {
        let made = vec![(before.clone(), now.clone())];
        Mutex::new(Choices { now: now.clone(), made, older: None, given: None })
    }

    /// No test waits longer than this. A window waits for its turn no longer
    /// than [`WAIT`].
    const LIMIT: Duration = Duration::from_secs(5);

    /// Does this on a thread of its own, so that one that never ends stops no
    /// test.
    fn begins<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Receiver<T> {
        let (done, comes) = mpsc::channel();
        // The test can have failed meanwhile.
        thread::spawn(move || _ = done.send(work()));
        comes
    }

    /// One change after the other, of each thing that can be chosen: once to
    /// something, once to something else, and back.
    fn changes() -> Vec<Settings> {
        let mut now = Settings::default();
        let mut all = Vec::new();
        for round in 0..3 {
            let port = |name: &str| (round < 2).then(|| format!("{name} {round}"));
            let mut change = |change: &dyn Fn(&mut Settings)| {
                change(&mut now);
                all.push(now.clone());
            };
            change(&|s| s.keyboard = port("Keys"));
            change(&|s| s.surface = port("Mixer"));
            for channel in 0..16 {
                change(&|s| s.synths[channel] = port(&format!("Synth {channel}")));
            }
            change(&|s| s.mikro.on = !s.mikro.on);
            change(&|s| s.mikro.mode = if round == 1 { MikroMode::Pads } else { MikroMode::Mute });
            change(&|s| s.keyboard_channel = [Some(8), Some(0), None][round]);
            let ways = [Some(OutputRoute::Line), Some(OutputRoute::Hdmi), None];
            change(&|s| s.output.route = ways[round]);
            change(&|s| s.output.spdif = port("iec958:CARD=Card"));
            change(&|s| s.output.line = port("line"));
            change(&|s| s.output.rate = [Some(48000), Some(44100), None][round]);
            let screen = |label| OutputDisplay { label, pcm: "hdmi:CARD=Card,DEV=0".into() };
            change(&|s| s.output.display = port("Screen").map(screen));
            change(&|s| s.output.hdmi_rate = [Some(44100), Some(32000), None][round]);
            for track in 0..8 {
                let choice = |port| TrackChoice { on: PlaysOn::Both, port: Some(port), ..Default::default() };
                change(&|s| s.tracker_tracks[track] = port(&format!("Synth {track}")).map(choice));
            }
        }
        all
    }

    /// Whatever one window changes: what another one changed stays.
    #[test]
    fn two_windows_lose_nothing_of_each_other() {
        let all = changes();
        for (index, theirs) in all.iter().enumerate() {
            let folder = Folder::new("two");
            let first = Settings::default();
            first.save(&folder.file()).unwrap();
            // Each of them still has what it read before the other one wrote.
            let mine = &all[(index + 7) % all.len()];
            folder.place(true).keep(&changed(&first, mine)).unwrap();
            assert_eq!(&folder.has(), mine);
            let (before, now) = (&all[index.max(1) - 1], theirs);
            folder.place(false).keep(&changed(before, now)).unwrap();
            let mut both = serde_json::to_value(mine).unwrap();
            let (before, now) = (serde_json::to_value(before).unwrap(), serde_json::to_value(now).unwrap());
            let fields: Vec<String> =
                ["/keyboard", "/keyboard_channel", "/surface", "/mikro/on", "/mikro/mode"]
                    .map(str::to_owned)
                    .into_iter()
                    .chain((0..16).map(|channel| format!("/synths/{channel}")))
                    .chain((0..8).map(|track| format!("/tracker_tracks/{track}")))
                    .chain(
                        ["route", "spdif", "line", "rate", "display", "hdmi_rate"]
                            .map(|name| format!("/output/{name}")),
                    )
                    .collect();
            // Without any output in the file all of it is new there.
            let first = mine.output == OutputChoice::default() && before["output"] != now["output"];
            for field in fields {
                if before.pointer(&field) != now.pointer(&field) || first && field.starts_with("/output/") {
                    *both.pointer_mut(&field).unwrap() = now.pointer(&field).unwrap().clone();
                }
            }
            assert_eq!(serde_json::to_value(folder.has()).unwrap(), both, "{index}");
        }
    }

    /// Somebody can have written anything there, and a file from before this
    /// choice does not have it. All else in it still counts.
    #[test]
    fn a_channel_that_is_none_leaves_the_rest_as_it_is() {
        let folder = Folder::new("channel");
        let read = |channel: &str| {
            let text = format!(r#"{{"keyboard": "Keys"{channel}, "surface": "Mixer"}}"#);
            fs::write(folder.file(), text).unwrap();
            let has = folder.has();
            assert_eq!((has.keyboard.as_deref(), has.surface.as_deref()), (Some("Keys"), Some("Mixer")));
            has.keyboard_channel
        };
        assert_eq!(read(""), None, "from before");
        for channel in 0..16 {
            assert_eq!(read(&format!(r#", "keyboard_channel": {channel}"#)), Some(channel));
        }
        let none = ["null", "16", "255", "256", "264", "-1", "8.5", "1e99", r#""9""#, "true", "[8]", "{}"];
        for text in none {
            assert_eq!(read(&format!(r#", "keyboard_channel": {text}"#)), None, "{text}");
        }
    }

    /// So it is with the sound output, and with each part of it.
    #[test]
    fn an_output_that_makes_no_sense_leaves_the_rest_as_it_is() {
        let folder = Folder::new("output");
        let read = |output: &str| {
            let text = format!(r#"{{"keyboard": "Keys"{output}, "mikro": {{"mode": "pads"}}}}"#);
            fs::write(folder.file(), text).unwrap();
            let has = folder.has();
            assert_eq!((has.keyboard.as_deref(), has.mikro.mode), (Some("Keys"), MikroMode::Pads));
            has.output
        };
        let none = OutputChoice::default();
        assert_eq!(read(""), none, "from before");
        for text in ["null", "5", r#""line""#, "[]", "true"] {
            assert_eq!(read(&format!(r#", "output": {text}"#)), none, "{text}");
        }
        let screen = OutputDisplay { label: "Screen".into(), pcm: "hdmi".into() };
        let all = OutputChoice {
            route: Some(OutputRoute::Optical),
            spdif: Some("iec958".into()),
            line: Some("default".into()),
            rate: Some(48000),
            display: Some(screen),
            hdmi_rate: Some(32000),
        };
        let good = serde_json::to_value(&all).unwrap();
        assert_eq!(good["route"], "spdif", "as the window names it");
        assert_eq!(read(&format!(r#", "output": {good}"#)), all);
        // One part of it is damaged, or is from a program that knows more.
        for (part, bad) in [
            ("route", r#""usb""#),
            ("route", "1"),
            ("spdif", "7"),
            ("line", "{}"),
            ("rate", r#""fast""#),
            ("rate", "-1"),
            ("display", r#""Screen""#),
            ("display", r#"{"label": "Screen"}"#),
            ("hdmi_rate", "[48000]"),
        ] {
            let (mut text, mut has) = (good.clone(), good.clone());
            text[part] = serde_json::from_str(bad).unwrap();
            has[part] = serde_json::Value::Null;
            let read = serde_json::to_value(read(&format!(r#", "output": {text}"#))).unwrap();
            assert_eq!(read, has, "{part} {bad}");
        }
    }

    /// So it is with what a track plays on, and with each part of it.
    #[test]
    fn a_track_that_makes_no_sense_leaves_the_rest_as_it_is() {
        let folder = Folder::new("tracks");
        let read = |tracks: &str| {
            fs::write(folder.file(), format!(r#"{{"keyboard": "Keys"{tracks}, "surface": "Mixer"}}"#))
                .unwrap();
            let has = folder.has();
            assert_eq!((has.keyboard.as_deref(), has.surface.as_deref()), (Some("Keys"), Some("Mixer")));
            has.tracker_tracks
        };
        let none = TrackChoices::default();
        assert_eq!(read(""), none, "from before");
        for text in ["null", "5", r#""both""#, "[]", "{}", "[null, 5, []]"] {
            assert_eq!(read(&format!(r#", "tracker_tracks": {text}"#)), none, "{text}");
        }
        let kick =
            TrackChoice { on: PlaysOn::Both, port: Some("Synth".into()), channel: Some(9), key: Some(36) };
        let good = serde_json::to_value(&kick).unwrap();
        assert_eq!(good, serde_json::json!({ "on": "both", "port": "Synth", "channel": 9, "key": 36 }));
        // The second track is damaged, or is from a program that knows more.
        for (part, bad) in [
            ("on", r#""loud""#),
            ("on", "1"),
            ("port", "7"),
            ("channel", "16"),
            ("channel", "-1"),
            ("key", "128"),
            ("key", "300"),
            ("key", r#""C""#),
        ] {
            let mut second = good.clone();
            second[part] = serde_json::from_str(bad).unwrap();
            let has = read(&format!(r#", "tracker_tracks": [{good}, {second}, null, {good}, {good}]"#));
            let mut expected = kick.clone();
            match part {
                "on" => expected.on = PlaysOn::Samples,
                "port" => expected.port = None,
                "channel" => expected.channel = None,
                _ => expected.key = None,
            }
            let fine = || Some(kick.clone());
            assert_eq!(has, [fine(), Some(expected), None, fine(), fine(), None, None, None], "{part} {bad}");
        }
    }

    /// Without a port nothing can play the notes, so the samples go on.
    #[test]
    fn a_track_plays_its_samples_as_long_as_no_port_is_chosen() {
        let track = |on, port: Option<&str>| {
            TrackChoice { on, port: port.map(str::to_owned), channel: Some(9), key: Some(36) }.track()
        };
        for on in [PlaysOn::Samples, PlaysOn::Instrument, PlaysOn::Both] {
            assert_eq!(track(on, None), Track::default());
        }
        let part = Some(Part { port: "Synth".into(), channel: 9, key: Some(36) });
        assert_eq!(track(PlaysOn::Samples, Some("Synth")), Track::default());
        assert_eq!(track(PlaysOn::Instrument, Some("Synth")), Track { samples: false, part: part.clone() });
        assert_eq!(track(PlaysOn::Both, Some("Synth")), Track { samples: true, part });
    }

    /// Nobody chose: no track has anything there. A choice is written also
    /// when this window had the same before, and it changes nothing else.
    #[test]
    fn what_a_track_plays_on_is_kept_beside_the_other_settings() {
        let _alone = crate::alone();
        let folder = Folder::new("track");
        let (told, hears) = mpsc::channel();
        let kept = Kept { settings: folder.file(), runtime_dir: Some(folder.0.join("runtime")) };
        let mut keeper = OutputKeeper::start(kept.clone(), move || _ = told.send(()));
        assert_eq!((keeper.tracks(), folder.file().exists()), (&TrackChoices::default(), false));
        let bass =
            TrackChoice { on: PlaysOn::Instrument, port: Some("Synth".into()), channel: Some(4), key: None };
        keeper.keep_track(4, bass.clone());
        hears.recv_timeout(LIMIT).unwrap();
        // Another window chose otherwise since, for this track and another one.
        let mut theirs = Settings { surface: Some("Mixer".into()), ..Settings::default() };
        theirs.tracker_tracks[4] = Some(TrackChoice::default());
        theirs.tracker_tracks[0] = Some(TrackChoice { on: PlaysOn::Both, ..bass.clone() });
        theirs.save(&folder.file()).unwrap();
        keeper.keep_track(4, bass.clone());
        hears.recv_timeout(LIMIT).unwrap();
        theirs.tracker_tracks[4] = Some(bass.clone());
        assert_eq!(folder.has(), theirs);
        begins(move || drop(keeper)).recv_timeout(LIMIT).unwrap();
        assert_eq!(OutputKeeper::start(kept, || ()).tracks(), &theirs.tracker_tracks, "at the next start");
    }

    /// The window reads what it kept, and writes only what is chosen there.
    /// The link of the same window writes to the same file.
    /// Nobody chose: it goes round. A click is written also when this window
    /// had the same before, and it changes nothing else there.
    #[test]
    fn whether_the_song_goes_round_is_kept_beside_the_other_settings() {
        let _alone = crate::alone();
        let folder = Folder::new("round");
        let start = || {
            let (told, hears) = mpsc::channel();
            let kept = Kept { settings: folder.file(), runtime_dir: Some(folder.0.join("runtime")) };
            (OutputKeeper::start(kept, move || _ = told.send(())), hears)
        };
        let (mut keeper, hears) = start();
        assert!(keeper.looping() && !folder.file().exists());
        keeper.keep_looping(false);
        hears.recv_timeout(LIMIT).unwrap();
        assert_eq!((keeper.looping(), folder.has().tracker_loop), (false, Some(false)));

        // Another window chose otherwise since, and an output too.
        let line = OutputChoice { route: Some(OutputRoute::Line), ..OutputChoice::default() };
        let mut theirs = Settings { output: line, tracker_loop: Some(true), ..Settings::default() };
        theirs.surface = Some("Mixer".into());
        theirs.save(&folder.file()).unwrap();
        keeper.keep_looping(false);
        hears.recv_timeout(LIMIT).unwrap();
        theirs.tracker_loop = Some(false);
        assert_eq!(folder.has(), theirs);
        // An output that is chosen here leaves it as it is there.
        theirs.tracker_loop = Some(true);
        theirs.save(&folder.file()).unwrap();
        keeper.keep(OutputChoice { rate: Some(48000), ..OutputChoice::default() }, OutputPart::Rate);
        hears.recv_timeout(LIMIT).unwrap();
        assert_eq!(folder.has().tracker_loop, Some(true));
        begins(move || drop(keeper)).recv_timeout(LIMIT).unwrap();

        // What makes no sense there counts as no choice, and all else stays.
        for (text, on) in [("false", false), ("true", true), ("null", true), (r#""off""#, true)] {
            fs::write(folder.file(), format!(r#"{{"surface": "Mixer", "tracker_loop": {text}}}"#)).unwrap();
            let (keeper, _hears) = start();
            assert_eq!((keeper.looping(), keeper.trouble()), (on, None), "{text}");
            assert_eq!(folder.has().surface.as_deref(), Some("Mixer"));
            begins(move || drop(keeper)).recv_timeout(LIMIT).unwrap();
        }
    }

    /// Nobody chose: no kit is named. A choice is written also when this
    /// window had the same before, and it changes nothing else there. The
    /// built-in kit is a choice too.
    #[test]
    fn the_kit_of_the_tracker_is_kept_beside_the_other_settings() {
        let _alone = crate::alone();
        let folder = Folder::new("kit");
        let start = || {
            let (told, hears) = mpsc::channel();
            let kept = Kept { settings: folder.file(), runtime_dir: Some(folder.0.join("runtime")) };
            (OutputKeeper::start(kept, move || _ = told.send(())), hears)
        };
        let (bright, soft) = ("/kits/Bright One", "/kits/Soft");
        let (mut keeper, hears) = start();
        assert!(keeper.kit().is_none() && !folder.file().exists());
        keeper.keep_kit(bright);
        hears.recv_timeout(LIMIT).unwrap();
        assert_eq!((keeper.kit(), folder.has().tracker_kit.as_deref()), (Some(bright), Some(bright)));

        // Another window chose another kit since, and an output too.
        let line = OutputChoice { route: Some(OutputRoute::Line), ..OutputChoice::default() };
        let mut theirs = Settings { output: line, tracker_kit: Some(soft.into()), ..Settings::default() };
        theirs.surface = Some("Mixer".into());
        theirs.tracker_loop = Some(false);
        theirs.save(&folder.file()).unwrap();
        keeper.keep_kit(bright);
        hears.recv_timeout(LIMIT).unwrap();
        theirs.tracker_kit = Some(bright.into());
        assert_eq!(folder.has(), theirs);
        // The built-in kit is written as a folder without a name.
        keeper.keep_kit("");
        hears.recv_timeout(LIMIT).unwrap();
        assert_eq!((keeper.kit(), folder.has().tracker_kit.as_deref()), (Some(""), Some("")));
        // What else is chosen here leaves the kit as it is there.
        theirs.tracker_kit = Some(soft.into());
        theirs.save(&folder.file()).unwrap();
        keeper.keep_looping(true);
        hears.recv_timeout(LIMIT).unwrap();
        keeper.keep(OutputChoice { rate: Some(48000), ..OutputChoice::default() }, OutputPart::Rate);
        hears.recv_timeout(LIMIT).unwrap();
        assert_eq!(folder.has().tracker_kit.as_deref(), Some(soft));
        // And a kit leaves what else another window chose, also what was
        // chosen here before.
        theirs.tracker_loop = Some(false);
        theirs.save(&folder.file()).unwrap();
        keeper.keep_kit(bright);
        hears.recv_timeout(LIMIT).unwrap();
        theirs.tracker_kit = Some(bright.into());
        assert_eq!(folder.has(), theirs);
        begins(move || drop(keeper)).recv_timeout(LIMIT).unwrap();

        // The next start reads it. What is no text counts as no choice, and
        // so does a file of an older program. All else stays.
        let names = [(r#", "tracker_kit": "/kits/Soft""#, Some(soft)), (r#", "tracker_kit": """#, Some(""))];
        let none =
            [r#", "tracker_kit": null"#, r#", "tracker_kit": 7"#, r#", "tracker_kit": ["/kits/Soft"]"#, ""];
        for (text, kit) in names.into_iter().chain(none.map(|text| (text, None))) {
            fs::write(folder.file(), format!(r#"{{"surface": "Mixer"{text}}}"#)).unwrap();
            let (keeper, _hears) = start();
            assert_eq!((keeper.kit(), keeper.trouble()), (kit, None), "{text}");
            assert_eq!(folder.has().surface.as_deref(), Some("Mixer"));
            begins(move || drop(keeper)).recv_timeout(LIMIT).unwrap();
        }
    }

    #[test]
    fn the_sound_output_is_kept_beside_the_other_settings() {
        let _alone = crate::alone();
        let folder = Folder::new("sound");
        let kept = || Kept { settings: folder.file(), runtime_dir: Some(folder.0.join("runtime")) };
        let start = || {
            let (told, hears) = mpsc::channel();
            // The keeper ends before the test does.
            (OutputKeeper::start(kept(), move || _ = told.send(())), hears)
        };
        let ends = |keeper: OutputKeeper| begins(move || drop(keeper)).recv_timeout(LIMIT).unwrap();

        // Nothing was kept yet, and nothing is written before a choice.
        let (mut keeper, hears) = start();
        assert_eq!((keeper.chosen(), keeper.trouble()), (&OutputChoice::default(), None));
        let line = OutputChoice {
            route: Some(OutputRoute::Line),
            line: Some("default".into()),
            ..OutputChoice::default()
        };
        assert!(!folder.file().exists());
        keeper.keep(line.clone(), OutputPart::Route);
        hears.recv_timeout(LIMIT).unwrap();
        assert_eq!((keeper.chosen(), folder.has().output), (&line, line.clone()));
        // It had its turn in the folder that it was given.
        assert!(folder.0.join("runtime").join(SETTINGS_LOCK).exists());
        ends(keeper);

        // Another window writes meanwhile. Each keeps what it chose.
        let there = Settings { output: line.clone(), surface: Some("Mixer".into()), ..Settings::default() };
        there.save(&folder.file()).unwrap();
        let (mut keeper, hears) = start();
        assert_eq!(keeper.chosen(), &line);
        let theirs = Settings { keyboard: Some("Keys".into()), ..there.clone() };
        let mut theirs = Settings { mikro: MikroChoice { on: false, mode: MikroMode::Pads }, ..theirs };
        theirs.output.hdmi_rate = Some(32000);
        folder.place(true).keep(&changed(&there, &theirs)).unwrap();
        keeper.keep(OutputChoice { rate: Some(48000), ..line.clone() }, OutputPart::Rate);
        hears.recv_timeout(LIMIT).unwrap();
        theirs.output.rate = Some(48000);
        assert_eq!((folder.has(), keeper.trouble()), (theirs, None));

        // A file that cannot be read stays as it is, and the window says so.
        // What was chosen goes in when it was mended.
        ends(keeper);
        fs::write(folder.file(), "{ not json").unwrap();
        let (mut keeper, hears) = start();
        let why = format!("The settings in {} cannot be read: ", folder.file().display());
        assert!(keeper.trouble().is_some_and(|told| told.starts_with(&why)), "{:?}", keeper.trouble());
        assert_eq!(keeper.chosen(), &OutputChoice::default());
        keeper.keep(line.clone(), OutputPart::Route);
        hears.recv_timeout(LIMIT).unwrap();
        assert!(keeper.trouble().is_some_and(|told| told.starts_with(&why)), "{:?}", keeper.trouble());
        assert_eq!(fs::read_to_string(folder.file()).unwrap(), "{ not json");
        fs::write(folder.file(), r#"{"keyboard": "Keys"}"#).unwrap();
        keeper.keep(OutputChoice { rate: Some(32000), ..line.clone() }, OutputPart::Rate);
        hears.recv_timeout(LIMIT).unwrap();
        assert_eq!(keeper.trouble(), None);
        let output = OutputChoice { rate: Some(32000), ..line };
        let has = Settings { keyboard: Some("Keys".into()), output, ..Settings::default() };
        assert_eq!(folder.has(), has);
        ends(keeper);
    }

    /// What is chosen last is what the file has, also when this window had the
    /// same before. Of all else there it takes nothing away.
    #[test]
    fn a_choice_that_is_made_again_is_written_again() {
        let _alone = crate::alone();
        let folder = Folder::new("again");
        let screen = |label: &str| OutputDisplay { label: label.into(), pcm: "hdmi".into() };
        let mine = OutputChoice {
            route: None,
            spdif: Some("iec958".into()),
            line: Some("default".into()),
            rate: Some(48000),
            display: Some(screen("Mine")),
            hdmi_rate: Some(48000),
        };
        let theirs = OutputChoice {
            route: None,
            spdif: Some("spdif".into()),
            line: Some("line".into()),
            rate: Some(32000),
            display: Some(screen("Theirs")),
            hdmi_rate: Some(32000),
        };
        let ways = [OutputRoute::Optical, OutputRoute::Line, OutputRoute::Hdmi];
        for (part, route) in [OutputPart::Route, OutputPart::Rate, OutputPart::HdmiRate]
            .into_iter()
            .flat_map(|part| ways.map(|route| (part, route)))
        {
            let mine = OutputChoice { route: Some(route), ..mine.clone() };
            let has = |output: &OutputChoice| Settings {
                output: output.clone(),
                surface: Some("Mixer".into()),
                ..Settings::default()
            };
            let start = || {
                has(&mine).save(&folder.file()).unwrap();
                let (told, hears) = mpsc::channel();
                let runtime_dir = Some(folder.0.join("runtime"));
                let kept = Kept { settings: folder.file(), runtime_dir };
                (OutputKeeper::start(kept, move || _ = told.send(())), hears)
            };
            let (mut keeper, hears) = start();
            // Another window chose something else since, and so did this one
            // long before: nothing of that is new here.
            let theirs = OutputChoice { route: ways.into_iter().find(|&way| way != route), ..theirs.clone() };
            has(&theirs).save(&folder.file()).unwrap();
            keeper.keep(mine.clone(), part);
            hears.recv_timeout(LIMIT).unwrap();
            let mut both = theirs.clone();
            match part {
                OutputPart::Rate => both.rate = mine.rate,
                OutputPart::HdmiRate => both.hdmi_rate = mine.hdmi_rate,
                OutputPart::Route => {
                    both.route = Some(route);
                    match route {
                        OutputRoute::Optical => both.spdif = mine.spdif.clone(),
                        OutputRoute::Line => both.line = mine.line.clone(),
                        OutputRoute::Hdmi => both.display = mine.display.clone(),
                    }
                }
            }
            assert_eq!(folder.has(), has(&both), "{part:?} {route:?}");

            // An older program left the output out. All that was chosen here
            // is there again.
            fs::write(folder.file(), r#"{"surface": "Mixer"}"#).unwrap();
            keeper.keep(mine.clone(), part);
            hears.recv_timeout(LIMIT).unwrap();
            assert_eq!(folder.has(), has(&mine), "{part:?} {route:?}, an older program");
            begins(move || drop(keeper)).recv_timeout(LIMIT).unwrap();

            // A name that is taken away here is gone there. Without one a way
            // out takes no name of another window away.
            let bare = OutputChoice { route: Some(route), rate: Some(44100), ..OutputChoice::default() };
            let (mut keeper, hears) = start();
            keeper.keep(bare.clone(), OutputPart::Route);
            hears.recv_timeout(LIMIT).unwrap();
            assert_eq!(folder.has(), has(&bare), "{route:?}, taken away");
            has(&theirs).save(&folder.file()).unwrap();
            keeper.keep(bare.clone(), OutputPart::Route);
            hears.recv_timeout(LIMIT).unwrap();
            let both = OutputChoice { route: Some(route), ..theirs };
            assert_eq!(folder.has(), has(&both), "{route:?} without a name");
            begins(move || drop(keeper)).recv_timeout(LIMIT).unwrap();
        }
    }

    /// With one window the file is what it would be if all of the settings
    /// were written each time, to the byte, and so is the one from before.
    #[test]
    fn with_one_window_the_file_is_as_if_all_was_written() {
        for start in [None, Some("{ not json"), Some(r#"{"keyboard": "Old", "gone": 1}"#)] {
            let (merged, whole) = (Folder::new("merged"), Folder::new("whole"));
            for folder in [&merged, &whole] {
                if let Some(text) = start {
                    fs::write(folder.file(), text).unwrap();
                }
            }
            let mut before = Settings::load(&merged.file()).unwrap_or_default();
            for (index, now) in changes().into_iter().enumerate() {
                merged.place(true).keep(&changed(&before, &now)).unwrap();
                now.save(&whole.file()).unwrap();
                for ending in ["json", "bak"] {
                    let text =
                        |folder: &Folder| fs::read_to_string(folder.file().with_extension(ending)).ok();
                    assert_eq!(text(&merged), text(&whole), "{start:?} {index} {ending}");
                }
                before = now;
            }
            // Somebody took the file away. All of it is there again, not only
            // the change.
            fs::remove_file(merged.file()).unwrap();
            let before = changes().swap_remove(3);
            let now = Settings { keyboard: Some("New".into()), ..before.clone() };
            merged.place(true).keep(&changed(&before, &now)).unwrap();
            assert!(now.surface.is_some() && now.synths[1].is_some());
            assert_eq!(merged.has(), now);

            // So it is when the change was made in the window before.
            fs::remove_file(merged.file()).unwrap();
            let off = MikroChoice { on: false, ..MikroChoice::default() };
            let older = changed(&Settings::default(), &Settings { mikro: off, ..Settings::default() });
            let now = Settings { mikro: off, ..now };
            let older = Some(Arc::new(older));
            let next = Mutex::new(Choices { now: now.clone(), made: Vec::new(), older, given: None });
            merged.place(true).keep(&next).unwrap();
            assert_eq!(merged.has(), now);
        }
    }

    /// Only one window reads and writes at a time. The next one waits for
    /// that, but not without end.
    #[test]
    fn a_window_waits_for_its_turn_and_not_without_end() {
        let _alone = crate::alone();
        let folder = Folder::new("turn");
        let now = Settings { keyboard: Some("Keys".into()), ..Settings::default() };
        let writes = || {
            let (place, waits) = (folder.place(true), changed(&Settings::default(), &now));
            begins(move || (place.keep(&waits), Instant::now()))
        };
        let other = claim(&folder.0.join("runtime"), SETTINGS_LOCK).unwrap();
        let began = Instant::now();
        let why = writes().recv_timeout(LIMIT).unwrap().0.unwrap_err();
        assert_eq!(why, "Another VS Studio window has the settings and does not let them go.");
        let took = began.elapsed();
        assert!((WAIT..WAIT * 2).contains(&took), "{took:?}");
        assert!(!folder.file().exists());

        let writes = writes();
        thread::sleep(WAIT / 10);
        let free = Instant::now();
        drop(other);
        let (kept, wrote) = writes.recv_timeout(LIMIT).unwrap();
        kept.unwrap();
        assert!(wrote > free && wrote - free < WAIT / 2, "{:?}", wrote - free);
        assert_eq!(folder.has(), now);
        assert!(claim(&folder.0.join("runtime"), "settings.lock").is_ok(), "it is free again");
    }

    /// What it reads is still true when it writes. So nobody else has a turn
    /// between the two.
    #[test]
    fn a_turn_lasts_from_the_reading_to_the_writing() {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        /// Opening a pipe to write fails while nobody reads it.
        const O_NONBLOCK: i32 = 0o4000;
        let _alone = crate::alone();
        let folder = Folder::new("lasts");
        // Reading this waits until somebody writes to it.
        let made = std::process::Command::new("mkfifo").arg(folder.file()).status().unwrap();
        assert!(made.success());
        let now = Settings { keyboard: Some("Keys".into()), ..Settings::default() };
        let (place, waits) = (folder.place(true), changed(&Settings::default(), &now));
        let writes = begins(move || place.keep(&waits));
        // There is no reader until it reads.
        let began = Instant::now();
        let mut read = loop {
            match File::options().write(true).custom_flags(O_NONBLOCK).open(folder.file()) {
                Ok(read) => break read,
                Err(why) => assert!(began.elapsed() < WAIT, "nobody reads it: {why}"),
            }
            thread::sleep(Duration::from_millis(1));
        };
        // By its name: this lock is not the one of the Mikro.
        let other = claim(&folder.0.join("runtime"), "settings.lock");
        assert!(matches!(other, Err(LinkError::InUse)));
        io::Write::write_all(&mut read, br#"{"surface": "Mixer"}"#).unwrap();
        drop(read);
        writes.recv_timeout(LIMIT).unwrap().unwrap();
        assert!(fs::metadata(folder.file()).unwrap().is_file(), "it is written anew");
        assert_eq!(folder.has(), Settings { surface: Some("Mixer".into()), ..now.clone() });

        // Without a safe place for the lock there is no turn.
        let runtime = folder.0.join("runtime");
        fs::set_permissions(&runtime, fs::Permissions::from_mode(0o755)).unwrap();
        let why = folder.place(true).keep(&changed(&Settings::default(), &now)).unwrap_err();
        assert_eq!(why, format!("{} must be a folder that only you can open.", runtime.display()));
    }

    /// The last choice is the one that is written. It can be the one from
    /// before the others, when those could not be written or came too fast.
    #[test]
    fn the_last_choice_is_written_whatever_came_before() {
        let _alone = crate::alone();
        let folder = Folder::new("last");
        let (told, hears) = mpsc::channel();
        let said = move |why| told.send(why).unwrap();
        let (on, mut off) = (Settings::default(), Settings::default());
        off.mikro.on = false;
        fs::write(folder.file(), "{ not json").unwrap();
        let keeper = Keeper::start(folder.place(false), on.clone(), said).unwrap();
        keeper.keep(&off);
        assert!(hears.recv_timeout(LIMIT).unwrap().is_some());
        off.save(&folder.file()).unwrap();
        keeper.keep(&on);
        assert_eq!(hears.recv_timeout(LIMIT).unwrap(), None);
        assert_eq!(folder.has(), on);

        // Another window has its turn and switches it off, while the user
        // switches it off and on here.
        let turn = claim(&folder.0.join("runtime"), SETTINGS_LOCK).unwrap();
        let more = |settings: &Settings| Settings { keyboard: Some("Keys".into()), ..settings.clone() };
        let all = |settings: &Settings| Settings { surface: Some("Mixer".into()), ..more(settings) };
        keeper.keep(&more(&on));
        // It waits for its turn with that one, and the others come meanwhile.
        thread::sleep(Duration::from_millis(50));
        for now in [all(&on), all(&off), all(&on)] {
            keeper.keep(&now);
        }
        off.save(&folder.file()).unwrap();
        drop(turn);
        // It ends when all is written.
        begins(move || drop(keeper)).recv_timeout(LIMIT).unwrap();
        // All of them went in at once, and nothing was left to ask a turn for.
        assert_eq!(hears.into_iter().collect::<Vec<_>>(), [None]);
        assert_eq!(folder.has(), all(&on));
    }

    /// What is chosen while the file is written comes behind that.
    #[test]
    fn what_comes_while_the_file_is_written_is_not_forgotten() {
        let _alone = crate::alone();
        let folder = Folder::new("while");
        // Reading this waits until somebody writes to it.
        let made = std::process::Command::new("mkfifo").arg(folder.file()).status().unwrap();
        assert!(made.success());
        let (told, hears) = mpsc::channel();
        let said = move |why| told.send(why).unwrap();
        let keeper = Keeper::start(folder.place(true), Settings::default(), said).unwrap();
        let all = changes();
        keeper.keep(&all[0]);
        // This opens it when the other end reads it.
        let file = folder.file();
        let opens = begins(move || File::options().write(true).open(file).unwrap());
        let mut read = opens.recv_timeout(LIMIT).unwrap();
        keeper.keep(&all[1]);
        io::Write::write_all(&mut read, b"{}").unwrap();
        drop(read);
        // It ends when all is written.
        begins(move || drop(keeper)).recv_timeout(LIMIT).unwrap();
        assert_eq!(hears.into_iter().collect::<Vec<_>>(), [None, None]);
        assert_eq!(folder.has(), all[1]);
    }

    /// Choices that wait together have one attempt together. So a window that
    /// ends does not wait the longer, the more was chosen there.
    #[test]
    fn choices_that_wait_together_have_one_attempt() {
        let _alone = crate::alone();
        let folder = Folder::new("together");
        fs::write(folder.file(), "{ not json").unwrap();
        let turn = claim(&folder.0.join("runtime"), SETTINGS_LOCK).unwrap();
        let (told, hears) = mpsc::channel();
        let said = move |why| told.send(why).unwrap();
        let keeper = Keeper::start(folder.place(false), Settings::default(), said).unwrap();
        for now in changes() {
            keeper.keep(&now);
        }
        drop(turn);
        begins(move || drop(keeper)).recv_timeout(LIMIT).unwrap();
        // The first attempt can have begun before the second choice was made.
        let attempts = hears.into_iter().inspect(|why| assert!(why.is_some())).count();
        assert!((1..=2).contains(&attempts), "{attempts}");
    }

    /// A window that goes on with the Mikro of another one writes also what
    /// still waits there. Whichever of the two has its turn first: each choice
    /// is written once, and the newer ones after the older ones.
    #[test]
    fn what_waits_in_the_window_before_is_written_once() {
        use MikroMode::{Mute, Pads, Select, Solo};
        let _alone = crate::alone();
        let choice = |on, mode| Settings { mikro: MikroChoice { on, mode }, ..Settings::default() };
        for before_is_first in [true, false] {
            let folder = Folder::new("before");
            choice(true, Solo).save(&folder.file()).unwrap();
            // The two of them have locks in two folders here, so that the
            // test can say who has its turn.
            let start = |name: &str| {
                let place = Place { runtime_dir: folder.0.join(name), ..folder.place(false) };
                let turn = claim(&place.runtime_dir, SETTINGS_LOCK).unwrap();
                let (told, hears) = mpsc::channel();
                let said = move |why| _ = told.send(why);
                (Keeper::start(place, choice(true, Solo), said).unwrap(), hears, turn)
            };
            let (before, before_hears, before_turn) = start("before");
            let (next, next_hears, next_turn) = start("next");
            before.keep(&choice(false, Pads));
            let (had, older) = Keeper::give(&before.choices, Pads);
            assert_eq!(had, MikroChoice { on: false, mode: Pads });
            next.goes_on(&choice(false, Pads), older);
            next.keep(&choice(true, Pads));
            // What comes there now is for nobody to write.
            before.keep(&choice(true, Select));

            let (first, second, then) = if before_is_first {
                ((before_turn, before_hears), (next_turn, next_hears), choice(false, Pads))
            } else {
                ((next_turn, next_hears), (before_turn, before_hears), choice(true, Pads))
            };
            drop(first.0);
            assert_eq!(first.1.recv_timeout(LIMIT).unwrap(), None);
            assert_eq!(folder.has(), then);
            // A third window chooses something, and nothing is written over it
            // that was in the file before.
            choice(then.mikro.on, Mute).save(&folder.file()).unwrap();
            drop(second.0);
            // They end when all is written.
            begins(move || drop((before, next))).recv_timeout(LIMIT).unwrap();
            assert!(second.1.into_iter().all(|why| why.is_none()));
            assert_eq!(folder.has(), choice(true, Mute));
            // The one that had nothing to write any more wrote nothing.
            let last = if before_is_first { choice(false, Mute) } else { then };
            assert_eq!(Settings::load(&folder.file().with_extension("bak")).unwrap(), last);
        }
    }

    /// A window goes on with what another one had, also when the file says
    /// something else. That is no choice, so the file keeps what it says.
    #[test]
    fn what_goes_on_from_another_window_is_not_written() {
        let _alone = crate::alone();
        let folder = Folder::new("goes");
        let (told, hears) = mpsc::channel();
        let said = move |why| told.send(why).unwrap();
        let there =
            Settings { mikro: MikroChoice { on: false, mode: MikroMode::Solo }, ..Settings::default() };
        there.save(&folder.file()).unwrap();
        let keeper = Keeper::start(folder.place(true), there.clone(), said).unwrap();
        let mut now = Settings { mikro: MikroChoice { on: true, mode: MikroMode::Pads }, ..there.clone() };
        keeper.goes_on(&now, None);
        now.keyboard = Some("Keys".into());
        keeper.keep(&now);
        assert_eq!(hears.recv_timeout(LIMIT).unwrap(), None);
        assert_eq!(folder.has(), Settings { keyboard: Some("Keys".into()), ..there });
        now.mikro.mode = MikroMode::Mute;
        keeper.keep(&now);
        assert_eq!(hears.recv_timeout(LIMIT).unwrap(), None);
        assert_eq!(folder.has().mikro, MikroChoice { on: false, mode: MikroMode::Mute });
    }

    /// A window without a recorder never writes over a file that it cannot
    /// read, and what was not kept is kept with the next change.
    #[test]
    fn what_could_not_be_kept_comes_with_the_next_change() {
        let folder = Folder::new("next");
        fs::write(folder.file(), "{ not json").unwrap();
        let (told, hears) = mpsc::channel();
        let said = move |why| told.send(why).unwrap();
        let mut now = Settings::default();
        let keeper = Keeper::start(folder.place(false), now.clone(), said).unwrap();
        now.mikro.on = false;
        keeper.keep(&now);
        let why = hears.recv_timeout(LIMIT).unwrap().unwrap();
        let begin = format!("The settings in {} cannot be read: ", folder.file().display());
        assert!(why.starts_with(&begin), "{why}");
        assert_eq!(fs::read_to_string(folder.file()).unwrap(), "{ not json");
        assert!(!folder.file().with_extension("bak").exists());

        // The user mended it, with another choice.
        fs::write(folder.file(), r#"{"keyboard": "Keys"}"#).unwrap();
        now.surface = Some("Mixer".into());
        keeper.keep(&now);
        assert_eq!(hears.recv_timeout(LIMIT).unwrap(), None);
        let has = Settings { keyboard: Some("Keys".into()), ..now.clone() };
        assert_eq!(folder.has(), has);

        // What was kept is no change any more: another window changes it back.
        let theirs = Settings { mikro: MikroChoice::default(), ..has.clone() };
        folder.place(false).keep(&changed(&has, &theirs)).unwrap();
        now.synths[3] = Some("Synth".into());
        keeper.keep(&now);
        assert_eq!(hears.recv_timeout(LIMIT).unwrap(), None);
        assert!(folder.has().mikro.on && folder.has().synths == now.synths);
    }

    /// So it is when the file could not be written.
    #[test]
    fn what_could_not_be_written_comes_with_the_next_change() {
        let folder = Folder::new("unwritten");
        let (told, hears) = mpsc::channel();
        let said = move |why| told.send(why).unwrap();
        let keeper = Keeper::start(folder.place(true), Settings::default(), said).unwrap();
        // There is no folder for it.
        let config = folder.0.join("config");
        fs::remove_dir(&config).unwrap();
        fs::write(&config, "").unwrap();
        let all = changes();
        keeper.keep(&all[0]);
        assert!(hears.recv_timeout(LIMIT).unwrap().is_some());
        fs::remove_file(&config).unwrap();
        fs::create_dir(&config).unwrap();
        fs::write(folder.file(), r#"{"keyboard": "Other"}"#).unwrap();
        keeper.keep(&all[1]);
        assert_eq!(hears.recv_timeout(LIMIT).unwrap(), None);
        assert_eq!(folder.has(), all[1]);
    }
}
