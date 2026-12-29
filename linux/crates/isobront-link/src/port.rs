use crate::{LinkError, earlier, worker::Event};
use midir::{Ignore, MidiInput, MidiInputConnection, MidiOutput, MidiOutputConnection};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::Sender,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const CLIENT: &str = "Isobront";
const O_NONBLOCK: i32 = 0o4000;
/// How often a keyboard or mixer that is a file is looked at.
const LOOK: Duration = Duration::from_millis(1);
/// The sound cards that the kernel has now.
const CARDS: &str = "/sys/class/sound";

/// Where the recorder is.
#[derive(Clone, Debug, Default)]
pub enum Target {
    /// Ask every MIDI port until a VS-1680 answers.
    #[default]
    Auto,
    /// The port whose name contains this text, in any letter case.
    Named(String),
    /// Two named pipes, for the recorder model.
    Pipes { rx: PathBuf, tx: PathBuf },
}

/// A MIDI interface that can both send and receive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortInfo {
    /// Its ALSA address. An interface that is plugged in again gets the same.
    id: String,
    /// Which plugging in or reset it was. The open ports of the one before are dead.
    plug: Option<String>,
    /// Without a number.
    plain: String,
    pub name: String,
}

/// ALSA names look like `UM-ONE:UM-ONE MIDI 1 24:0`.
fn readable(name: &str) -> String {
    let name = match name.rsplit_once(' ') {
        Some((name, address)) if address.contains(':') => name,
        _ => name,
    };
    name.split_once(':').map_or(name, |(_, port)| port).into()
}

/// MIDI interfaces present now that can send and receive, without ALSA's
/// loopback port and our own.
pub fn ports() -> Result<Vec<PortInfo>, LinkError> {
    scan().map(|found| found.both())
}

/// Everything that is plugged in.
pub(crate) struct Found {
    pub inputs: Vec<PortInfo>,
    pub outputs: Vec<PortInfo>,
}

#[cfg(test)]
impl PortInfo {
    pub fn unplugged(name: &str) -> Self {
        Self::at(&format!("no {name}"), name)
    }

    pub fn at(id: &str, name: &str) -> Self {
        Self { id: id.into(), plug: None, plain: name.into(), name: name.into() }
    }
}

impl Found {
    pub fn both(&self) -> Vec<PortInfo> {
        self.outputs.iter().filter(|o| self.inputs.iter().any(|i| i.id == o.id)).cloned().collect()
    }
}

/// The output on which whoever is heard on this input gets its own notes back.
/// A keyboard with MIDI sockets can have more inputs than outputs. Its keys
/// come first, and nothing leads back to them: what is sent to it leaves at
/// its MIDI OUT, for the instrument that is plugged into its MIDI IN too.
pub(crate) fn way_back(name: &str, inputs: &[PortInfo], outputs: &[PortInfo]) -> Option<String> {
    let Some(input) = inputs.iter().find(|p| p.name == name) else { return Some(name.into()) };
    let client = |p: &PortInfo| p.id.split_once(':').map_or(p.id.clone(), |(client, _)| client.into());
    let of_it = |ports: &[PortInfo]| -> Vec<PortInfo> {
        ports.iter().filter(|p| client(p) == client(input)).cloned().collect()
    };
    let (inputs, outputs) = (of_it(inputs), of_it(outputs));
    let back = match inputs.len().saturating_sub(outputs.len()) {
        0 => outputs.iter().find(|p| p.id == input.id),
        keys => inputs[keys..].iter().position(|p| p.id == input.id).and_then(|i| outputs.get(i)),
    };
    back.map(|p| p.name.clone())
}

/// Equal names get numbers, so that each can be chosen. A number never makes
/// the name of another port, and a port listed twice keeps its first name.
fn listed(ports: impl Iterator<Item = (String, String)>) -> Vec<PortInfo> {
    let ports: Vec<_> = ports
        .filter(|(_, name)| {
            !["Midi Through", CLIENT, earlier::CLIENT].iter().any(|own| name.starts_with(own))
        })
        .map(|(id, name)| (id, readable(&name)))
        .collect();
    let taken = |list: &[PortInfo], shown: &str| {
        ports.iter().any(|(_, plain)| plain == shown) || list.iter().any(|p| p.name == shown)
    };
    let mut list: Vec<PortInfo> = Vec::new();
    for (id, name) in &ports {
        if list.iter().any(|p| p.id == *id) {
            continue;
        }
        let same = list.iter().filter(|p| p.plain == *name).count();
        let mut shown = name.clone();
        let mut number = same + 1;
        while same > 0 && taken(&list, &shown) {
            shown = format!("{name} ({number})");
            number += 1;
        }
        list.push(PortInfo { id: id.clone(), plug: None, plain: name.clone(), name: shown });
    }
    list
}

pub(crate) fn scan() -> Result<Found, LinkError> {
    let error = |e: midir::InitError| LinkError::Midi(e.to_string());
    let input = MidiInput::new("Isobront scan").map_err(error)?;
    let output = MidiOutput::new("Isobront scan").map_err(error)?;
    // A port without a name went away just now.
    let (inputs, outputs) = (input.ports(), output.ports());
    let mut found = found(
        inputs.iter().filter_map(|p| Some((p.id(), input.port_name(p).ok()?))).collect(),
        outputs.iter().filter_map(|p| Some((p.id(), output.port_name(p).ok()?))).collect(),
    );
    found
        .inputs
        .iter_mut()
        .chain(&mut found.outputs)
        .for_each(|port| port.plug = plugged(Path::new(CARDS), &port.id));
    Ok(found)
}

/// The sound card of an ALSA address like `24:0`. The kernel gives every card
/// four clients, from 16 on.
fn card(id: &str) -> Option<u32> {
    let client: u32 = id.split_once(':')?.0.parse().ok()?;
    (16..128).contains(&client).then(|| (client - 16) / 4)
}

/// The number that the kernel gave the sound card of a port when it made it.
/// A card that is plugged in again, or whose USB port was reset, is made anew
/// and has another number. Its USB address does not tell a reset.
fn plugged(cards: &Path, id: &str) -> Option<String> {
    let card = fs::metadata(cards.join(format!("card{}", card(id)?))).ok()?;
    Some(card.ino().to_string())
}

/// The ports from their ids and ALSA names. A port that sends and receives
/// has one name in both lists, and no name stands for two ports, so that the
/// keyboard, a synthesizer and the recorder are never taken for one another.
fn found(inputs: Vec<(String, String)>, outputs: Vec<(String, String)>) -> Found {
    let all = listed(inputs.iter().chain(&outputs).cloned());
    let named = |ports: &[(String, String)]| {
        ports.iter().filter_map(|(id, _)| all.iter().find(|p| p.id == *id).cloned()).collect()
    };
    Found { inputs: named(&inputs), outputs: named(&outputs) }
}

impl Target {
    pub(crate) fn matching(&self, ports: Vec<PortInfo>) -> Vec<PortInfo> {
        match self {
            Self::Named(wanted) => {
                let wanted = wanted.to_lowercase();
                ports.into_iter().filter(|p| p.name.to_lowercase().contains(&wanted)).collect()
            }
            _ => ports,
        }
    }
}

/// An open connection. Received bytes go to the channel as [`Event::Bytes`]
/// with `generation`, so leftovers of a closed port can be told apart.
pub(crate) enum Port {
    Midi { info: Box<PortInfo>, output: MidiOutputConnection, _input: MidiInputConnection<()> },
    Pipes { output: File },
}

impl Port {
    pub fn open(info: PortInfo, generation: u64, events: Sender<Event>) -> Result<Self, String> {
        let gone = || "The MIDI interface was unplugged.".to_string();
        let busy = |e: &dyn std::fmt::Display| format!("{} cannot be opened: {e}.", info.name);
        let mut input = MidiInput::new(CLIENT).map_err(|e| busy(&e))?;
        input.ignore(Ignore::None);
        let output = MidiOutput::new(CLIENT).map_err(|e| busy(&e))?;
        let from = input.find_port_by_id(&info.id).ok_or_else(gone)?;
        let to = output.find_port_by_id(&info.id).ok_or_else(gone)?;
        let output = output.connect(&to, "to recorder").map_err(|e| busy(&e))?;
        let receive = move |_: u64, bytes: &[u8], _: &mut ()| {
            // The worker is gone only while the program is closing.
            let _ = events.send(Event::Bytes(generation, bytes.to_vec(), Instant::now()));
        };
        let _input = input.connect(&from, "from recorder", receive, ()).map_err(|e| busy(&e))?;
        Ok(Self::Midi { info: Box::new(info), output, _input })
    }

    pub fn open_pipes(
        rx: &PathBuf,
        tx: &PathBuf,
        generation: u64,
        events: Sender<Event>,
    ) -> io::Result<Self> {
        // Fails at once when nothing listens, instead of waiting for it.
        let output = OpenOptions::new().write(true).custom_flags(O_NONBLOCK).open(tx)?;
        let mut input = File::open(rx)?;
        thread::Builder::new().name("isobront-pipe".into()).spawn(move || {
            let mut buffer = [0; 4096];
            loop {
                let event = match input.read(&mut buffer) {
                    Ok(0) => Event::Closed(generation, "The recorder model ended.".into()),
                    Ok(n) => Event::Bytes(generation, buffer[..n].to_vec(), Instant::now()),
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => Event::Closed(generation, e.to_string()),
                };
                let last = matches!(event, Event::Closed(..));
                if events.send(event).is_err() || last {
                    return;
                }
            }
        })?;
        Ok(Self::Pipes { output })
    }

    pub fn send(&mut self, message: &[u8]) -> Result<(), String> {
        match self {
            Self::Midi { output, .. } => output.send(message).map_err(|e| e.to_string()),
            Self::Pipes { output } => output.write_all(message).map_err(|e| e.to_string()),
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::Midi { info, .. } => &info.name,
            Self::Pipes { .. } => "recorder model",
        }
    }

    /// False once the interface is no longer plugged in.
    pub fn present(&self, ports: &[PortInfo]) -> bool {
        match self {
            Self::Midi { info, .. } => ports.iter().any(|p| p.id == info.id && p.plug == info.plug),
            Self::Pipes { .. } => true,
        }
    }
}

fn missing(name: &str) -> String {
    format!("{name} is not plugged in.")
}

/// A path stands for a raw MIDI device or a pipe. Nothing is ever written
/// into a file that keeps it.
fn device(name: &str, file: &File) -> Result<(), String> {
    let kind = file.metadata().map_err(|e| format!("{name} cannot be opened: {e}."))?.file_type();
    if kind.is_fifo() || kind.is_char_device() {
        Ok(())
    } else {
        Err(format!("{name} is neither a MIDI device nor a pipe."))
    }
}

/// Tells a device or pipe from another one that has its path later.
fn identity(of: io::Result<fs::Metadata>) -> Option<(u64, u64)> {
    of.ok().map(|file| (file.dev(), file.ino()))
}

/// A synthesizer's port, or a raw MIDI device or pipe when the name is a path.
pub(crate) enum Output {
    Midi { info: PortInfo, connection: MidiOutputConnection },
    File { name: String, id: Option<(u64, u64)>, file: File },
}

impl Output {
    pub fn open(name: &str, present: &[PortInfo]) -> Result<Self, String> {
        let failed = |e: &dyn std::fmt::Display| format!("{name} cannot be opened: {e}.");
        if name.starts_with('/') {
            let file = OpenOptions::new().write(true).custom_flags(O_NONBLOCK).open(name);
            let file = file.map_err(|e| failed(&e))?;
            device(name, &file)?;
            return Ok(Self::File { name: name.into(), id: identity(file.metadata()), file });
        }
        let info = present.iter().find(|p| p.name == name).ok_or_else(|| missing(name))?;
        let output = MidiOutput::new(CLIENT).map_err(|e| failed(&e))?;
        let to = output.find_port_by_id(&info.id).ok_or_else(|| missing(name))?;
        let connection = output.connect(&to, "to synthesizer").map_err(|e| failed(&e))?;
        Ok(Self::Midi { info: info.clone(), connection })
    }

    pub fn is_present(&self, present: &[PortInfo]) -> bool {
        match self {
            Self::Midi { info, .. } => present.contains(info),
            Self::File { name, id, .. } => identity(fs::metadata(name)) == *id,
        }
    }

    pub fn send(&mut self, message: &[u8]) -> Result<(), String> {
        match self {
            Self::Midi { connection, .. } => connection.send(message).map_err(|e| e.to_string()),
            Self::File { file, .. } => file.write_all(message).map_err(|e| e.to_string()),
        }
    }
}

pub(crate) fn is_pipe(name: &str) -> bool {
    name.starts_with('/') && std::fs::metadata(name).is_ok_and(|m| m.file_type().is_fifo())
}

/// Who sends to us beside the recorder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    Keyboard,
    /// The mixer with faders of its own.
    Surface,
}

/// A keyboard's or a mixer's port. Its bytes arrive as [`Event::Heard`].
pub(crate) enum Input {
    Midi { info: PortInfo, _connection: MidiInputConnection<()> },
    File { _reader: Reader },
}

/// The thread that reads such a file. It ends with the file, and when this is
/// dropped, so that a keyboard that is chosen again has one reader.
pub(crate) struct Reader {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            // A panic there was already printed by the panic handler.
            let _ = thread.join();
        }
    }
}

impl Input {
    pub fn open(
        name: &str,
        present: &[PortInfo],
        source: Source,
        generation: u64,
        events: Sender<Event>,
    ) -> Result<Self, String> {
        let failed = |e: &dyn std::fmt::Display| format!("{name} cannot be opened: {e}.");
        if name.starts_with('/') {
            // Reading a pipe that we could also write to waits for bytes, also
            // while no other program has it open.
            let file = OpenOptions::new().read(true).write(is_pipe(name)).custom_flags(O_NONBLOCK).open(name);
            let mut file = file.map_err(|e| failed(&e))?;
            device(name, &file)?;
            let stop = Arc::new(AtomicBool::new(false));
            let stopped = stop.clone();
            let read = move || {
                let mut buffer = [0; 256];
                while !stopped.load(Ordering::Relaxed) {
                    let event = match file.read(&mut buffer) {
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                            thread::sleep(LOOK);
                            continue;
                        }
                        Ok(n) if n > 0 => Event::Heard(source, generation, buffer[..n].to_vec()),
                        _ => Event::Ended(source, generation),
                    };
                    let last = matches!(event, Event::Ended(..));
                    if events.send(event).is_err() || last {
                        return;
                    }
                }
            };
            let thread = thread::Builder::new().name("keys".into()).spawn(read).map_err(|e| failed(&e))?;
            return Ok(Self::File { _reader: Reader { stop, thread: Some(thread) } });
        }
        let info = present.iter().find(|p| p.name == name).ok_or_else(|| missing(name))?;
        let input = MidiInput::new(CLIENT).map_err(|e| failed(&e))?;
        let from = input.find_port_by_id(&info.id).ok_or_else(|| missing(name))?;
        let receive = move |_: u64, bytes: &[u8], _: &mut ()| {
            // The worker is gone only while the program is closing.
            let _ = events.send(Event::Heard(source, generation, bytes.to_vec()));
        };
        let connection = input.connect(&from, "from a player", receive, ()).map_err(|e| failed(&e))?;
        Ok(Self::Midi { info: info.clone(), _connection: connection })
    }

    pub fn is_present(&self, present: &[PortInfo]) -> bool {
        match self {
            Self::Midi { info, .. } => present.contains(info),
            Self::File { .. } => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The kernel keeps an address for the card, also when it is plugged in
    /// again within the second between two looks.
    #[test]
    fn a_port_that_was_plugged_in_again_is_another_one() {
        assert_eq!([card("24:0"), card("32:1"), card("16:0")], [Some(2), Some(4), Some(0)]);
        assert_eq!([card("0:1"), card("14:0"), card("128:0"), card("")], [None; 4], "no sound cards");
        let plug = |n: &str| PortInfo { plug: Some(n.into()), ..PortInfo::unplugged("MIDI Mix") };
        let (before, again) = (plug("003/008"), plug("003/009"));
        assert!([before.clone()].contains(&before) && ![again].contains(&before));
    }

    #[test]
    fn names_lose_their_alsa_addresses() {
        assert_eq!(readable("UM-ONE:UM-ONE MIDI 1 24:0"), "UM-ONE MIDI 1");
        assert_eq!(readable("plain"), "plain");
        assert_eq!(readable("two words"), "two words");
    }

    #[test]
    fn named_targets_ignore_letter_case() {
        let port =
            |name: &str| PortInfo { id: name.into(), plug: None, plain: name.into(), name: name.into() };
        let found = Target::Named("um-one".into()).matching(vec![port("UM-ONE MIDI 1"), port("Juno")]);
        assert_eq!(found, [port("UM-ONE MIDI 1")]);
    }

    #[test]
    fn two_ports_of_one_name_can_be_told_apart() {
        let ports = [("a", "X:Synth 20:0"), ("b", "Midi Through:Port 14:0"), ("c", "X:Synth 24:0")];
        let ports = listed(ports.into_iter().map(|(id, name)| (id.into(), name.into())));
        let names: Vec<_> = ports.iter().map(|p| (&p.id[..], &p.name[..])).collect();
        assert_eq!(names, [("a", "Synth"), ("c", "Synth (2)")]);
    }

    /// A reset of the USB port keeps the ALSA address and the USB number, and
    /// closes the ports all the same. The kernel makes the card anew.
    #[test]
    fn a_card_that_the_kernel_made_anew_is_another_one() {
        let cards = std::env::temp_dir().join(format!("isobront-link-cards-{}", std::process::id()));
        fs::create_dir_all(cards.join("card4")).unwrap();
        let (first, same) = (plugged(&cards, "32:0"), plugged(&cards, "32:1"));
        assert!(first.is_some());
        assert_eq!(first, same, "both ports of one card");
        // The one before stays beside it, so that they are two for sure.
        fs::rename(cards.join("card4"), cards.join("before")).unwrap();
        assert_eq!(plugged(&cards, "32:0"), None);
        fs::create_dir(cards.join("card4")).unwrap();
        let again = plugged(&cards, "32:0");
        assert!(again.is_some() && again != first, "{first:?} {again:?}");
        assert_eq!(plugged(&cards, "128:0"), None, "a program has no card");
        fs::remove_dir_all(&cards).unwrap();
    }

    fn named(ports: &[(&str, &str)]) -> Vec<(String, String)> {
        ports.iter().map(|(id, name)| ((*id).into(), (*name).into())).collect()
    }

    fn names(ports: &[PortInfo]) -> Vec<(&str, &str)> {
        ports.iter().map(|p| (&p.id[..], &p.name[..])).collect()
    }

    #[test]
    fn the_ports_of_this_program_and_of_its_earlier_name_are_no_devices() {
        let ports = [
            ("a", "Midi Through:Midi Through Port-0 14:0"),
            ("b", "Isobront scan:midir 128:0"),
            ("c", "VS Studio:midir 129:0"),
            ("d", "VS-1680 player:out 130:0"),
        ];
        let found = found(named(&ports), named(&ports));
        assert_eq!(names(&found.inputs), [("d", "out")]);
        assert_eq!(names(&found.outputs), [("d", "out")]);
    }

    #[test]
    fn a_number_never_gives_a_port_the_name_of_another() {
        let ports = [("a", "X:Synth 20:0"), ("b", "Y:Synth 24:0"), ("c", "Z:Synth (2) 28:0")];
        let found = found(named(&ports), named(&ports));
        assert_eq!(names(&found.outputs), [("a", "Synth"), ("b", "Synth (3)"), ("c", "Synth (2)")]);
        let ports = [("c", "Z:Synth (2) 28:0"), ("a", "X:Synth 20:0"), ("b", "Y:Synth 24:0")];
        let found = super::found(named(&ports), named(&ports));
        assert_eq!(names(&found.inputs), [("c", "Synth (2)"), ("a", "Synth"), ("b", "Synth (3)")]);
    }

    /// The keyboard, a synthesizer and the recorder are each found by their
    /// name, also in the other list.
    #[test]
    fn a_port_has_one_name_for_sending_and_receiving() {
        let inputs = [("a", "X:Synth 20:0"), ("b", "Y:Synth 24:0"), ("k", "K:Juno 32:0")];
        let outputs = [("b", "Y:Synth 24:0"), ("s", "S:Juno 36:0")];
        let found = found(named(&inputs), named(&outputs));
        assert_eq!(names(&found.inputs), [("a", "Synth"), ("b", "Synth (2)"), ("k", "Juno")]);
        assert_eq!(names(&found.outputs), [("b", "Synth (2)"), ("s", "Juno (2)")]);
        assert_eq!(names(&found.both()), [("b", "Synth (2)")]);
    }

    /// The keys of such a keyboard have no sound of their own, and what is
    /// sent to it leaves at its MIDI OUT. So an instrument at its two sockets
    /// is the one that would hear itself.
    #[test]
    fn the_output_of_a_keyboard_with_midi_sockets_belongs_to_its_midi_in() {
        let inputs = [("20:0", "S:Synth 20:0"), ("32:0", "K:Keys 32:0"), ("32:1", "K:Keys 32:1")];
        let outputs = [("20:0", "S:Synth 20:0"), ("32:0", "K:Keys 32:0")];
        let found = found(named(&inputs), named(&outputs));
        let back = |name: &str| way_back(name, &found.inputs, &found.outputs);
        assert_eq!(back("Keys"), None, "its keys");
        assert_eq!(back("Keys (2)"), Some("Keys".into()), "what is plugged into it");
        assert_eq!(back("Synth"), Some("Synth".into()));
        assert_eq!(back("/a/pipe"), Some("/a/pipe".into()));
    }

    #[test]
    fn each_midi_in_of_a_keyboard_has_its_midi_out() {
        let inputs = [("36:0", "B:Big 1 36:0"), ("36:1", "B:Big 2 36:1"), ("36:2", "B:Big 3 36:2")];
        let found = found(named(&inputs), named(&inputs[..2]));
        let back = |name: &str| way_back(name, &found.inputs, &found.outputs);
        assert_eq!(back("Big 1"), None, "its keys");
        assert_eq!(back("Big 2"), Some("Big 1".into()), "the first MIDI IN and the first MIDI OUT");
        assert_eq!(back("Big 3"), Some("Big 2".into()));
    }

    #[test]
    fn a_device_with_an_output_for_every_input_has_them_in_pairs() {
        let inputs = [("24:0", "D:Box A 24:0"), ("24:1", "D:Box B 24:1"), ("28:0", "O:Only in 28:0")];
        let outputs = [("24:0", "D:Box A 24:0"), ("24:1", "D:Box B 24:1"), ("24:2", "D:Box C 24:2")];
        let found = found(named(&inputs), named(&outputs));
        let back = |name: &str| way_back(name, &found.inputs, &found.outputs);
        assert_eq!([back("Box A"), back("Box B")], [Some("Box A".into()), Some("Box B".into())]);
        assert_eq!(back("Only in"), None, "nothing can be sent there");
    }
}
