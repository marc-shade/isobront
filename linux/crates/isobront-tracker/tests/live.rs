//! A private ALSA sequencer source into the installed program path. Only the
//! sampler subscribing to that source receives notes. No broadcast or hardware.
use alsa::seq::{Addr, EvNote, Event, EventType, PortCap, PortSubscribeIter, PortType, QuerySubsType, Seq};
use isobront_engine::Song;
use isobront_tracker::{Kit, Player, TRIP_HOP};
use std::{
    env, fs,
    process::{Child, Command},
    thread::sleep,
    time::{Duration, Instant},
};

struct Sampler(Child);

impl Drop for Sampler {
    fn drop(&mut self) {
        if self.0.try_wait().unwrap().is_none() {
            self.0.kill().unwrap();
        }
        self.0.wait().unwrap();
    }
}

#[test]
#[ignore = "Needs the Linux ALSA sequencer. Uses one private software MIDI port and file PCM."]
fn midi_into_isolated_left_channel() {
    let seq = Seq::open(None, Some(alsa::Direction::Playback), false).unwrap();
    seq.set_client_name(c"Isobront tracker test").unwrap();
    let source = Addr {
        client: seq.client_id().unwrap(),
        port: seq
            .create_simple_port(
                c"Atari sequencer",
                PortCap::READ | PortCap::SUBS_READ,
                PortType::MIDI_GENERIC | PortType::APPLICATION,
            )
            .unwrap(),
    };
    let id = format!("{}:{}", source.client, source.port);
    let dir = env::temp_dir().join(format!("isobront-tracker-listen-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let sink = dir.join("live.raw");
    let config = dir.join("alsa.conf");
    fs::write(
        &config,
        format!(
            "seq.default {{ type hw }}\npcm.null {{ type null }}\n\
         pcm.iec958 {{ type file slave.pcm \"null\" file \"{}\" format \"raw\" }}\n",
            sink.display()
        ),
    )
    .unwrap();
    let sampler = env!("CARGO_BIN_EXE_isobront-tracker");
    // The read-only device list uses the system ALSA hints. The playback
    // process below can open only the file PCM defined here.
    let ports = Command::new(sampler).arg("ports").output().unwrap();
    assert!(ports.status.success(), "{}", String::from_utf8_lossy(&ports.stderr));
    let names = String::from_utf8(ports.stdout).unwrap();
    let name = names
        .lines()
        .filter_map(|line| line.strip_prefix("MIDI  "))
        .find(|n| n.contains("Atari sequencer") && n.ends_with(&id))
        .expect("private source not listed");

    let song = Song::from_midi(TRIP_HOP).unwrap().song;
    let kick = song.notes(0, 0, 6)[0];
    let mut reference = Player::new(Kit::default(), 44100).unwrap();
    reference.midi(0x90, kick.key, kick.velocity);
    let expected: Vec<_> =
        (0..4096).map(|_| ((reference.parts()[0] * 8388607.0).round() as i32) << 8).collect();
    let mut listener = Sampler(
        Command::new(sampler)
            .args(["listen", name, "--device", "iec958", "--spdif", "--pair", "1"])
            .env("ALSA_CONFIG_PATH", &config)
            .spawn()
            .unwrap(),
    );
    let begin = Instant::now();
    let dest = loop {
        assert!(listener.0.try_wait().unwrap().is_none(), "sampler exited");
        let receiver = PortSubscribeIter::new(&seq, source, QuerySubsType::READ)
            .map(|subscription| subscription.get_dest())
            .find(|&a| {
                seq.get_any_client_info(a.client).unwrap().get_name().unwrap() == "Isobront sampler"
                    && seq.get_any_port_info(a).unwrap().get_name().unwrap() == "Atari tracker"
            });
        if let Some(a) = receiver
            && sink.metadata().is_ok_and(|m| m.len() > 0)
        {
            break a;
        }
        assert!(begin.elapsed() < Duration::from_secs(15), "sampler never subscribed");
        sleep(Duration::from_millis(5));
    };
    let mut note = Event::new(
        EventType::Noteon,
        &EvNote { channel: 0, note: kick.key, velocity: kick.velocity, ..EvNote::default() },
    );
    note.set_source(source.port);
    note.set_dest(dest);
    note.set_direct();
    seq.event_output_direct(&mut note).unwrap();
    let start = sink.metadata().unwrap().len();
    let until = Instant::now() + Duration::from_secs(5);
    while sink.metadata().unwrap().len() < start + 8 * 44100 {
        assert!(Instant::now() < until, "no PCM after the MIDI note");
        sleep(Duration::from_millis(10));
    }
    drop(listener);
    let pcm = fs::read(sink).unwrap();
    let frames = pcm.as_chunks::<8>().0;
    let offset = frames.iter().position(|f| f[..4] != [0; 4]).expect("silent MIDI input")
        - expected.iter().position(|v| *v != 0).unwrap();
    assert!(frames.iter().all(|f| f[4..] == [0; 4]), "left bled into right");
    for (frame, word) in frames[offset..offset + expected.len()].iter().zip(&expected) {
        assert_eq!(&frame[..4], &word.to_ne_bytes());
    }
    eprintln!("PASS live MIDI input. First {} kick frames match. Right channel silent.", expected.len());
    fs::remove_dir_all(dir).unwrap();
}
