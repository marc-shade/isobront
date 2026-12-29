use isobront_engine::{Command, Engine, Note, Song, SongCommand};
use isobront_tracker::{
    Bus, Cell, Device, JUNGLE, Kit, Pattern, Player, RATES, ROOTS, Render, Step, TRIP_HOP, edit, export,
    tick_frame,
};
use std::{fs, path::PathBuf, time::Duration};

fn apply(engine: &mut Engine, change: SongCommand) {
    engine.command(Command::Song(change), Duration::ZERO).unwrap();
}

#[test]
fn native_songs_are_editable_in_every_bar() {
    for (bytes, bpm, bars) in [(JUNGLE, 172, 96), (TRIP_HOP, 84, 96)] {
        let opened = Song::from_midi(bytes).unwrap();
        let song = opened.song;
        assert!(opened.own && opened.changes.is_empty());
        assert_eq!(song.to_midi(), bytes);
        assert_eq!((song.bpm(), song.bars()), (bpm, bars));
        assert_eq!(song.too_big_for_atari(), None);
        let mut attacks = 0;
        let mut filled = [0_usize; 8];
        for bar in 0..bars {
            let p = Pattern::read(&song, bar);
            for row in p.steps {
                for (lane, cell) in row.iter().enumerate() {
                    assert_ne!(*cell, Cell::Complex, "bar {bar} lane {lane}");
                    if let Cell::Hit(s) = cell {
                        attacks += usize::from(s.hits);
                        filled[lane] += 1;
                    }
                }
            }
        }
        assert!(filled.iter().all(|n| *n > 0));
        assert_eq!(attacks * 2, song.events().len());
    }
}

#[test]
fn rolls_delay_gate_and_non_tracker_notes_survive_disk_and_undo() {
    let mut engine = Engine::new(16);
    let external = Note { start: 6, channel: 12, key: 69, velocity: 119, length: 23 };
    apply(&mut engine, SongCommand::Notes { remove: vec![], add: vec![external] });
    let roll = Step { hits: 3, gate: 1, ..Step::brush(1) };
    let late = Step { gate: 15, delay: 3, ..Step::brush(4) };
    for (row, lane, step) in [(1, 1, roll), (2, 4, late)] {
        let change = edit(&engine.state().session.song, 0, row, lane, Some(step)).unwrap();
        apply(&mut engine, change);
    }
    let song = engine.state().session.song.clone();
    let strikes = song.notes(1, 0, 96);
    assert_eq!(strikes.iter().map(|n| (n.start, n.length)).collect::<Vec<_>>(), [(6, 1), (8, 1), (10, 1)]);
    let held = song.notes(4, 0, 96);
    assert_eq!((held[0].start, held[0].length), (15, 15));
    assert_eq!(song.notes(12, 0, 96), [external]);
    let disk = Song::from_midi(&song.to_midi()).unwrap().song;
    assert_eq!(disk, *song);
    assert_eq!(Pattern::read(&disk, 0).steps[1][1], Cell::Hit(roll));
    assert_eq!(Pattern::read(&disk, 0).steps[2][4], Cell::Hit(late));
    assert!(edit(&disk, 0, 3, 4, Some(Step::brush(4))).is_err(), "overlap");
    assert!(edit(&disk, song.bars() - 1, 15, 4, Some(late)).is_err(), "past song end");
    apply(&mut engine, edit(&disk, 0, 1, 1, None).unwrap());
    assert_eq!(engine.state().session.song.events().len(), 4);
    apply(&mut engine, SongCommand::Undo);
    assert_eq!(engine.state().session.song, song);
    assert!(engine.poll(Duration::ZERO).is_empty());
    assert!(engine.played().is_empty());
}

#[test]
fn chords_and_irregular_hits_are_protected() {
    let mut engine = Engine::new(16);
    let root = Note { start: 6, channel: 6, key: 53, velocity: 95, length: 5 };
    let third = Note { key: 56, ..root };
    apply(&mut engine, SongCommand::Notes { remove: vec![], add: vec![root, third] });
    let song = &engine.state().session.song;
    assert_eq!(Pattern::read(song, 0).steps[1][6], Cell::Complex);
    assert!(edit(song, 0, 1, 6, None).is_err());
    assert!(edit(song, 0, 1, 6, Some(Step::brush(6))).is_err());
    assert!(edit(song, 0, 16, 6, None).is_err());
    assert!(edit(song, 0, 0, 8, None).is_err());
    assert!(Step { hits: 0, ..Step::brush(1) }.strikes(0, 1).is_err());
    assert!(Step { velocity: 128, ..Step::brush(1) }.strikes(0, 1).is_err());
}

#[test]
fn nearest_frame_timing_is_absolute_at_all_supported_rates() {
    for rate in RATES {
        for bpm in [30, 84, 121, 172, 250] {
            for tick in 0..=128 * 96 {
                let frame = tick_frame(tick, bpm, rate);
                let distance = (frame * 24 * u64::from(bpm)).abs_diff(u64::from(tick) * 60 * u64::from(rate));
                assert!(distance <= 12 * u64::from(bpm));
            }
        }
    }
}

#[test]
fn arrange_location_keeps_the_whole_song_for_repeat() {
    let song = Song::from_midi(JUNGLE).unwrap().song;
    let mut mix = Render::new(&song, Kit::default(), 48000, None, true).unwrap();
    let end = tick_frame(song.end(), song.bpm(), 48000);
    let opening: Vec<_> = (0..1024).map(|_| mix.next_parts().unwrap()).collect();
    assert!(opening.iter().flatten().any(|&level| level != 0.0));
    assert!(mix.locate(end).is_err());
    mix.locate(end - 1).unwrap();
    assert_eq!(mix.next_parts(), Some([0.0; 8]));
    assert_eq!(mix.elapsed(), end);
    for parts in opening {
        assert_eq!(mix.next_parts(), Some(parts));
    }
    assert_eq!(mix.elapsed(), 1024);
}

#[test]
fn live_input_and_offline_audio_share_the_voice_and_release() {
    for lane in 0..8u8 {
        let mut p = Player::new(Kit::default(), 44100).unwrap();
        let step = Step { delay: 1, ..Step::brush(usize::from(lane)) };
        let mut preview = Render::audition(Kit::default(), 44100, lane, step, 172).unwrap();
        assert!(preview.sounds(Bus::Pair(lane / 2)));
        assert!(!preview.sounds(Bus::Pair((lane / 2 + 1) % 4)));
        let mut peak = 0.0_f32;
        for frame in 0..preview.frames() {
            if frame == tick_frame(1, 172, 44100) {
                p.midi(0x90 + lane, step.key, step.velocity);
            }
            if frame == tick_frame(6, 172, 44100) {
                p.midi(0x90 + lane, step.key, 0);
            }
            let parts = p.parts();
            let sample = parts[usize::from(lane)];
            assert!(
                parts.iter().enumerate().all(|(i, v)| v.is_finite() && (i == usize::from(lane) || *v == 0.0))
            );
            assert_eq!(preview.next_parts(), Some(parts));
            assert_eq!(Bus::Solo(lane).stereo(parts), [sample; 2]);
            assert_eq!(Bus::Pair(lane / 2).stereo(parts)[usize::from(1 - lane % 2)], 0.0);
            peak = peak.max(sample.abs());
        }
        assert_eq!(preview.next_parts(), None);
        assert_eq!(p.parts(), [0.0; 8]);
        assert!(peak > 0.025 && peak < 1.0);
        p.midi(0x90 + lane, ROOTS[lane as usize], 127);
        p.midi(0xb0 + lane, 123, 0);
        assert_eq!(p.parts(), [0.0; 8]);
    }
    assert!(Player::new(Kit::default(), 96000).is_err());
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("isobront-tracker-{name}-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    dir
}

#[test]
fn break_reverses_only_one_slice_and_reopens_from_a_portable_kit() {
    let dir = scratch("chop");
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: 48000,
        bits_per_sample: 24,
        sample_format: hound::SampleFormat::Int,
    };
    let path = dir.join("04.wav");
    let mut source = hound::WavWriter::create(&path, spec).unwrap();
    for slice in 0..16 {
        for sample in 0..512 {
            let y = if slice == 8 { sample * 8192 } else { -2_500_000 };
            source.write_sample(y).unwrap();
            source.write_sample(y / 2).unwrap();
        }
    }
    source.finalize().unwrap();
    let mut kit = Kit::load(&dir).unwrap();
    assert_eq!(kit.names[3], "04.wav");
    let mut source = hound::WavWriter::create(dir.join("silent.wav"), spec).unwrap();
    for _ in 0..2048 {
        source.write_sample(0_i32).unwrap();
    }
    source.finalize().unwrap();
    assert!(kit.replace(3, &dir.join("silent.wav")).is_err());
    assert_eq!(kit.names[3], "04.wav");
    let play = |kit: Kit, key| {
        let mut player = Player::new(kit, 48000).unwrap();
        player.midi(0x93, key, 112);
        (0..650).map(|_| player.parts()[3]).collect::<Vec<_>>()
    };
    let forward = play(kit.clone(), 68);
    let backward = play(kit.clone(), 84);
    assert!(forward[100] > 0.0 && forward[100] < forward[400]);
    assert!(backward[100] > backward[400] && backward[400] > 0.0);
    for i in 60..450 {
        assert_eq!(forward[i], backward[511 - i]);
    }
    assert!(backward[512..].iter().all(|v| *v == 0.0));
    // The source can be moved after import. The snapshot must use the
    // in-memory fold, and the renderer must never overwrite a prior take.
    fs::rename(&path, dir.join("before.wav")).unwrap();
    let mut engine = Engine::new(16);
    apply(&mut engine, SongCommand::Bars { bars: 1 });
    apply(&mut engine, SongCommand::Tempo { bpm: 250 });
    let change =
        edit(&engine.state().session.song, 0, 0, 3, Some(Step { key: 68, ..Step::brush(3) })).unwrap();
    apply(&mut engine, change);
    let folder = dir.join("printed");
    let song = &engine.state().session.song;
    let n = export(song, kit.clone(), 48000, &folder).unwrap();
    assert!(export(song, kit, 48000, &folder).is_err());
    let restored = Kit::load(&folder.join("kit")).unwrap();
    assert_eq!(play(restored, 68), forward);
    let track = hound::WavReader::open(folder.join("04-Break.wav")).unwrap();
    assert_eq!(track.spec().bits_per_sample, 24);
    assert_eq!(u64::from(track.duration()), n);
    assert_eq!(fs::read(folder.join("SONG1.MID")).unwrap(), song.to_midi());
    assert!(folder.join("session.json").is_file());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn digital_devices_are_explicit() {
    for n in ["iec958", "spdif", "iec958:CARD=Digital,DEV=0", "hw:1,0"] {
        assert!(Device::is_digital_name(n), "{n}");
    }
    for n in ["", "default", "hw:", "spdif-mix", "iec958virtual", "plughw:0", "pulse"] {
        assert!(!Device::is_digital_name(n), "{n}");
    }
}

#[test]
fn calibration_is_shared_by_all_four_pairs() {
    let midi = include_bytes!("../../../../tracker/CHECK.MID");
    let song = Song::from_midi(midi).unwrap().song;
    assert_eq!(song.to_midi(), midi);
    assert_eq!((song.bpm(), song.bars()), (120, 4));
    for bar in 0..song.bars() {
        let p = Pattern::read(&song, bar);
        for (row, cells) in p.steps.iter().enumerate() {
            for (lane, cell) in cells.iter().enumerate() {
                let struck = if lane % 2 == 0 { row == 0 } else { row == 8 || row == 10 };
                if struck {
                    assert!(matches!(cell, Cell::Hit(step) if step.hits == 1 && step.delay == 0));
                } else {
                    assert_eq!(*cell, Cell::Empty);
                }
            }
        }
    }
}
