//! The ports of the keyboard and the synthesizers.

use crate::{
    port::{Input, Output, PortInfo, Source, way_back},
    settings::Settings,
    worker::Event,
};
use isobront_engine::{Keys, Played};
use std::{collections::BTreeMap, sync::mpsc::Sender};

struct Synth {
    output: Output,
    /// What it was told to hold down.
    keys: Keys,
    /// The releases that it was sent since it was last seen plugged in. A
    /// port that is gone takes them without an error, and nobody gets them.
    late: Vec<[u8; 3]>,
    /// A key was struck since the port was opened.
    struck: bool,
    /// It got a sign of life, and waits for the next one.
    signed: bool,
}

impl Synth {
    /// `late`: the releases that it just got.
    fn new(output: Output, late: Vec<[u8; 3]>) -> Self {
        Self { output, keys: Keys::default(), late, struck: false, signed: false }
    }
}

struct Keyboard {
    name: String,
    input: Input,
    /// The port on which it would hear its own notes.
    back: Option<String>,
}

/// Ports plugged in now, without the recorder's.
#[derive(Default)]
pub(crate) struct Present {
    pub inputs: Vec<PortInfo>,
    pub outputs: Vec<PortInfo>,
}

/// Ports that are played, with what each was told to hold down.
#[derive(Default)]
pub(crate) struct Outputs {
    open: BTreeMap<String, Synth>,
    /// The releases that a port did not get before it went away. It gets
    /// them when it is back, whoever opens it, also when it is not chosen
    /// any more.
    owed: BTreeMap<String, Vec<[u8; 3]>>,
}

impl Outputs {
    /// The ports were looked for just now, and these are plugged in. So what
    /// they were sent has reached them.
    pub fn found(&mut self, present: &[PortInfo]) {
        for synth in self.open.values_mut().filter(|synth| synth.output.is_present(present)) {
            synth.late.clear();
        }
    }

    /// Some port did not get its releases yet, or it is not known whether it
    /// did. The next look tells.
    pub fn owes(&self) -> bool {
        !self.owed.is_empty() || self.open.values().any(|synth| !synth.late.is_empty())
    }

    /// Opens the ports of these names that are plugged in, and closes the
    /// rest, each when it has its releases. One that got a sign of life stays
    /// open. `on`: whether a port plays a channel. What sounds on another one
    /// ends. Returns why a port cannot be used now, by its name. `recorder`
    /// is open already, as the port of that name.
    pub fn look_after<'a>(
        &mut self,
        names: impl Iterator<Item = &'a String>,
        on: impl Fn(&str, u8) -> bool,
        present: &[PortInfo],
        recorder: Option<&str>,
    ) -> BTreeMap<String, String> {
        let mut troubles = BTreeMap::new();
        // What the recorder's port took over is closed here, after its keys.
        let on = |name: &str, channel: u8| recorder != Some(name) && on(name, channel);
        let owed = &mut self.owed;
        self.open.retain(|name, synth| {
            let mut after = synth.keys.clone();
            let offs = after.release(|channel| !on(name, channel));
            let here = synth.output.is_present(present);
            if here && offs.iter().all(|off| synth.output.send(off).is_ok()) {
                synth.keys = after;
                synth.late.extend(offs);
                // Without the sign the instrument also cuts what others hold
                // on it: a hand on the keyboard, or a sound that fades.
                let waits = recorder != Some(name) && (synth.signed || !synth.late.is_empty());
                return waits || (0..16).any(|channel| on(name, channel));
            }
            let mut offs = std::mem::take(&mut synth.late);
            offs.extend(synth.keys.release(|_| true));
            if !offs.is_empty() {
                owed.entry(name.clone()).or_default().extend(offs);
            }
            false
        });
        let mut names: Vec<_> = names.collect();
        names.sort_unstable();
        names.dedup();
        for name in names {
            if recorder == Some(name) || self.open.contains_key(name) {
                continue;
            }
            match Output::open(name, present) {
                Ok(mut output) => {
                    let offs = self.take_owed(name);
                    if offs.iter().all(|off| output.send(off).is_ok()) {
                        self.open.insert(name.clone(), Synth::new(output, offs));
                    } else {
                        self.owe(name, offs);
                        troubles.insert(name.clone(), format!("{name} does not take what is sent to it."));
                    }
                }
                Err(why) => _ = troubles.insert(name.clone(), why),
            }
        }
        // Releases also go to a port that is not open, as one that is not
        // chosen any more. It is opened only for them.
        let away: Vec<_> = self
            .owed
            .keys()
            .filter(|name| recorder != Some(name) && !self.open.contains_key(*name))
            .cloned()
            .collect();
        for name in away {
            // Not there yet: tried again at the next look.
            let Ok(mut output) = Output::open(&name, present) else { continue };
            let offs = self.take_owed(&name);
            if offs.iter().all(|off| output.send(off).is_ok()) {
                self.open.insert(name, Synth::new(output, offs));
            } else {
                self.owe(&name, offs);
            }
        }
        troubles
    }

    /// Releases that `port` did not get.
    pub fn owe(&mut self, port: &str, offs: Vec<[u8; 3]>) {
        if !offs.is_empty() {
            self.owed.entry(port.into()).or_default().extend(offs);
        }
    }

    pub fn take_owed(&mut self, port: &str) -> Vec<[u8; 3]> {
        self.owed.remove(port).unwrap_or_default()
    }

    /// Some instrument was struck since its port was opened.
    pub fn struck(&self) -> bool {
        self.open.values().any(|synth| synth.struck)
    }

    /// MIDI's active sensing to each of these. From the first one on, an
    /// instrument that knows it ends its notes when nothing comes for 300 ms.
    /// So it goes on until the end, also while nothing is held.
    pub fn sign(&mut self) {
        for synth in self.open.values_mut().filter(|synth| synth.struck) {
            // The next note or the next look finds a port that is gone.
            let _ = synth.output.send(&[0xFE]);
            synth.signed = true;
        }
    }

    /// Sends this message to the port, if it is open.
    pub fn send(&mut self, port: &str, message: &[u8]) {
        let Some(synth) = self.open.get_mut(port) else { return };
        let mut before = synth.keys.clone();
        // The release of a key that was struck on another port says nothing here.
        if !synth.keys.follow(message) {
            return;
        }
        if synth.output.send(message).is_ok() {
            synth.struck |= !synth.keys.is_empty();
            if before.ends(message)
                && let [status, key, value] = *message
            {
                synth.late.push([status, key, value]);
            }
            return;
        }
        // Opened again at the next look, or reported then.
        let mut offs = std::mem::take(&mut synth.late);
        offs.extend(before.release(|_| true));
        self.open.remove(port);
        self.owe(port, offs);
    }
}

impl Drop for Outputs {
    fn drop(&mut self) {
        for synth in self.open.values_mut() {
            for off in synth.keys.release(|_| true) {
                // Nobody is left to hear about an error.
                let _ = synth.output.send(&off);
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct Synths {
    outputs: Outputs,
    keyboard: Option<Keyboard>,
    /// Tells the keyboard's bytes from those of one that was closed.
    generation: u64,
}

impl Synths {
    /// Opens what is chosen and plugged in, and closes the rest. Returns a
    /// sentence for every choice that cannot be used now. `recorder` is open
    /// already, as the port of that name.
    pub fn look_after(
        &mut self,
        chosen: &Settings,
        present: &Present,
        recorder: Option<&str>,
        events: &Sender<Event>,
    ) -> Vec<String> {
        let on = |name: &str, channel: u8| chosen.synths[usize::from(channel)].as_deref() == Some(name);
        let names = chosen.synths.iter().flatten();
        let troubles = self.outputs.look_after(names, on, &present.outputs, recorder);
        let mut troubles: Vec<_> = troubles.into_values().collect();

        let wanted = chosen.keyboard.as_deref();
        let same = |open: &Keyboard| {
            wanted == Some(&open.name)
                && recorder != Some(&open.name)
                && open.input.is_present(&present.inputs)
        };
        if self.keyboard.as_ref().is_some_and(|open| !same(open)) {
            // What is still on its way from there is nobody's any more.
            self.keyboard = None;
            self.generation += 1;
        }
        match wanted {
            // Its notes arrive with the recorder's messages.
            Some(name) if recorder == Some(name) || self.keyboard.is_some() => {}
            Some(name) => {
                self.generation += 1;
                match Input::open(name, &present.inputs, Source::Keyboard, self.generation, events.clone()) {
                    Ok(input) => self.keyboard = Some(Keyboard { name: name.into(), input, back: None }),
                    Err(why) => troubles.push(why),
                }
            }
            None => {}
        }
        // At every look: the ports of a new device do not all come at once.
        if let Some(open) = &mut self.keyboard {
            open.back = way_back(&open.name, &present.inputs, &present.outputs);
        }
        troubles
    }

    /// As [`Outputs::found`].
    pub fn found(&mut self, present: &Present) {
        self.outputs.found(&present.outputs);
    }

    pub const fn generation(&self) -> u64 {
        self.generation
    }

    pub const fn has_keyboard(&self) -> bool {
        self.keyboard.is_some()
    }

    /// The keyboard's pipe ended.
    pub fn keyboard_closed(&mut self) {
        self.keyboard = None;
    }

    /// As [`Outputs::owe`].
    pub fn owe(&mut self, port: &str, offs: Vec<[u8; 3]>) {
        self.outputs.owe(port, offs);
    }

    pub fn take_owed(&mut self, port: &str) -> Vec<[u8; 3]> {
        self.outputs.take_owed(port)
    }

    /// Sends to the chosen port. A keyboard does not get its own notes back.
    pub fn play(&mut self, port: &str, played: &Played) {
        let own = self.keyboard.as_ref().is_some_and(|keyboard| keyboard.back.as_deref() == Some(port));
        if !(own && played.from_keyboard) {
            self.outputs.send(port, &played.message);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs::{self, File, OpenOptions},
        io::Read,
        os::unix::fs::OpenOptionsExt,
        path::{Path, PathBuf},
        process::Command,
        sync::mpsc,
    };

    /// No trouble.
    const NONE: [String; 0] = [];

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("isobront-synths-unit-{}-{name}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The other end of a pipe, which does not wait for bytes.
    fn end(path: &str) -> File {
        OpenOptions::new().read(true).write(true).custom_flags(0o4000).open(path).unwrap()
    }

    fn pipe(dir: &Path, name: &str) -> (String, File) {
        let path = dir.join(name);
        assert!(Command::new("mkfifo").arg(&path).status().unwrap().success());
        let path = path.to_str().unwrap().to_owned();
        let end = end(&path);
        (path, end)
    }

    fn heard(end: &mut File) -> Vec<u8> {
        let mut bytes = vec![0; 256];
        let count = end.read(&mut bytes).unwrap_or(0);
        bytes.truncate(count);
        bytes
    }

    fn note(message: &[u8]) -> Played {
        Played {
            channel: message[0] & 15,
            message: message.to_vec(),
            synth_only: false,
            from_keyboard: false,
            ends_nothing: false,
        }
    }

    /// The search for the recorder can come to a port that plays a
    /// synthesizer or is the keyboard.
    #[test]
    fn a_port_the_recorder_takes_over_is_released_and_closed() {
        let _alone = crate::alone();
        let dir = folder("taken");
        let ((out, mut at_out), (keys, _at_keys)) = (pipe(&dir, "out"), pipe(&dir, "keys"));
        let mut chosen = Settings::default();
        (chosen.synths[2], chosen.keyboard) = (Some(out.clone()), Some(keys.clone()));
        let (events, _inbox) = mpsc::channel();
        let (mut synths, present) = (Synths::default(), Present::default());
        assert_eq!(synths.look_after(&chosen, &present, None, &events), NONE);
        assert!(synths.has_keyboard());
        // Struck twice, released once, and a release for a key that is not down.
        for message in [[0x92, 60, 100], [0x92, 60, 90], [0x92, 64, 100], [0x82, 64, 0], [0x82, 70, 0]] {
            synths.play(&out, &note(&message));
        }
        assert_eq!(heard(&mut at_out), [0x92, 60, 100, 0x92, 60, 90, 0x92, 64, 100, 0x82, 64, 0]);
        // The recorder gets its port also after a sign of life.
        synths.outputs.sign();
        assert_eq!(heard(&mut at_out), [0xfe]);

        let keyboard = synths.generation();
        assert_eq!(synths.look_after(&chosen, &present, Some(&keys), &events), NONE);
        assert!(!synths.has_keyboard(), "its bytes come with the recorder's now");
        assert_ne!(synths.generation(), keyboard, "and what was on its way from there is not the keyboard's");
        assert_eq!(heard(&mut at_out), [0; 0], "the synthesizer is not the recorder's port");
        synths.look_after(&chosen, &present, Some(&out), &events);
        assert_eq!(heard(&mut at_out), [0x82, 60, 0, 0x82, 60, 0]);
        assert!(synths.outputs.open.is_empty());
        // And it is opened again when the recorder is found elsewhere.
        synths.look_after(&chosen, &present, None, &events);
        assert!(synths.outputs.open.contains_key(&out) && synths.has_keyboard());
        assert_eq!(heard(&mut at_out), [0; 0]);
        drop(synths);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_port_that_went_away_gets_its_releases_when_it_is_back() {
        let _alone = crate::alone();
        let dir = folder("away");
        let (out, mut at_out) = pipe(&dir, "out");
        let mut chosen = Settings::default();
        chosen.synths[2] = Some(out.clone());
        let (events, _inbox) = mpsc::channel();
        let (mut synths, present) = (Synths::default(), Present::default());
        synths.look_after(&chosen, &present, None, &events);
        synths.play(&out, &note(&[0x92, 60, 100]));
        synths.play(&out, &note(&[0xB2, 64, 127]));
        assert_eq!(heard(&mut at_out).len(), 6);
        // Unplugged. The release finds nobody.
        drop(at_out);
        synths.play(&out, &note(&[0x82, 60, 0]));
        assert!(synths.outputs.open.is_empty());
        assert_eq!(synths.look_after(&chosen, &present, None, &events).len(), 1);
        synths.play(&out, &note(&[0x92, 61, 100]));
        let mut at_out = end(&out);
        assert_eq!(synths.look_after(&chosen, &present, None, &events), NONE);
        assert_eq!(heard(&mut at_out), [0x82, 60, 0, 0xB2, 64, 0], "and nothing of what it never heard");
        // Closed and opened once more.
        synths.look_after(&chosen, &present, Some(&out), &events);
        synths.look_after(&chosen, &present, None, &events);
        assert!(synths.outputs.open.contains_key(&out));
        assert_eq!(heard(&mut at_out), [0; 0], "once");
        drop(synths);
        fs::remove_dir_all(&dir).unwrap();
    }

    /// It was chosen for another channel, or for none, and it went away
    /// before anybody knew whether the release had reached it.
    #[test]
    fn a_port_that_is_not_chosen_any_more_gets_its_releases_too() {
        let _alone = crate::alone();
        let dir = folder("unchosen");
        let (out, mut at_out) = pipe(&dir, "out");
        let mut chosen = Settings::default();
        chosen.synths[2] = Some(out.clone());
        let (events, _inbox) = mpsc::channel();
        let (mut synths, present) = (Synths::default(), Present::default());
        synths.look_after(&chosen, &present, None, &events);
        synths.play(&out, &note(&[0x92, 60, 100]));
        chosen.synths[2] = None;
        synths.look_after(&chosen, &present, None, &events);
        assert_eq!(heard(&mut at_out), [0x92, 60, 100, 0x82, 60, 0]);
        fs::remove_file(&out).unwrap();
        let (_, mut at_out) = pipe(&dir, "out");
        for expected in [&[0x82, 60, 0][..], &[]] {
            synths.found(&present);
            synths.look_after(&chosen, &present, None, &events);
            assert_eq!(heard(&mut at_out), expected);
        }
        assert!(synths.outputs.open.is_empty());
        drop(synths);
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Its keys play the instrument at its MIDI OUT. The keys of that
    /// instrument come in at its MIDI IN, and sound there already.
    #[test]
    fn a_keyboard_with_midi_sockets_plays_what_is_plugged_into_it() {
        let _alone = crate::alone();
        let dir = folder("sockets");
        let ((keys, _k), (into, _i), (out, mut at_out)) =
            (pipe(&dir, "keys"), pipe(&dir, "in"), pipe(&dir, "out"));
        let present = Present {
            inputs: vec![PortInfo::at("32:0", &keys), PortInfo::at("32:1", &into)],
            outputs: vec![PortInfo::at("32:0", &out)],
        };
        // The system names the ports of a new device one after the other.
        let at_first = Present { inputs: present.inputs[..1].to_vec(), outputs: present.outputs.clone() };
        let mut chosen = Settings::default();
        (chosen.synths[0], chosen.keyboard) = (Some(out.clone()), Some(keys));
        let (events, _inbox) = mpsc::channel();
        let mut synths = Synths::default();
        let played = |from_keyboard, message: &[u8]| Played { from_keyboard, ..note(message) };
        assert_eq!(synths.look_after(&chosen, &at_first, None, &events), NONE);
        assert_eq!(synths.look_after(&chosen, &present, None, &events), NONE);
        synths.play(&out, &played(true, &[0x90, 60, 100]));
        synths.play(&out, &played(true, &[0x80, 60, 0]));
        assert_eq!(heard(&mut at_out), [0x90, 60, 100, 0x80, 60, 0]);
        chosen.keyboard = Some(into);
        assert_eq!(synths.look_after(&chosen, &present, None, &events), NONE);
        synths.play(&out, &played(true, &[0x90, 60, 100]));
        assert_eq!(heard(&mut at_out), [0; 0], "it does not get its own notes back");
        synths.play(&out, &played(false, &[0x90, 62, 90]));
        assert_eq!(heard(&mut at_out), [0x90, 62, 90], "but those of the song");
        drop(synths);
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A path can name anything. Only devices and pipes are ports.
    #[test]
    fn nothing_is_written_into_a_file() {
        let _alone = crate::alone();
        let dir = folder("file");
        let file = dir.join("Song.mid");
        fs::write(&file, b"a song").unwrap();
        let name = file.to_str().unwrap().to_owned();
        let mut chosen = Settings::default();
        (chosen.synths[0], chosen.keyboard) = (Some(name.clone()), Some(name.clone()));
        let (events, inbox) = mpsc::channel();
        let (mut synths, present) = (Synths::default(), Present::default());
        let troubles = synths.look_after(&chosen, &present, None, &events);
        let expected = format!("{name} is neither a MIDI device nor a pipe.");
        assert_eq!(troubles, [expected.clone(), expected]);
        synths.play(&name, &note(&[0x90, 60, 100]));
        drop(synths);
        assert_eq!(fs::read(&file).unwrap(), b"a song");
        assert!(inbox.try_recv().is_err(), "and nothing is read from it as if it were played");
        fs::remove_dir_all(&dir).unwrap();
    }
}
