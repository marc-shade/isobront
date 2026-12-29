//! Transfer layouts use recorder track numbers, independently of input type.
mod common;
use common::Bench;
use isobront_engine::{Command, Note, PrintPlan, PrintSetup, Song, SongCommand, Value};
use isobront_proto::{Param, Strip};

#[test]
fn read_tracks_refreshes_the_recorders_own_take_selection() {
    let mut bench = Bench::online();
    let track = Strip::Track(2);
    let take = track.address(Param::Take).unwrap();
    assert_ne!(bench.engine.state().strip(track)[Param::Take], Value::Reported(3));
    bench.registers.insert(take.bytes(), 3);
    bench.engine.command(Command::ReadTracks, bench.now).unwrap();
    bench.run(100);
    let state = bench.engine.state();
    assert!(state.tracks_checked);
    assert_eq!(state.strip(track)[Param::Take], Value::Reported(3));
    assert_eq!(state.armed(), 0);
}

#[test]
fn every_destination_uses_its_own_bus_and_intended_input() {
    for (digital, left, right) in [(false, 0, 1), (true, 8, 9)] {
        for track in 0..16 {
            let mono = PrintPlan::Mono { track };
            assert_eq!(mono.mask(), 1 << track);
            assert_eq!(mono.feeds(digital).collect::<Vec<_>>(), [(track, Strip::Input(left))]);
        }
        for pair in 0..8 {
            let odd = pair * 2;
            let expected = [(odd, Strip::Input(left)), (odd + 1, Strip::Input(right))];
            let stereo = PrintPlan::Stereo { pair };
            let lanes = PrintPlan::Individual { pair: pair % 4, bank: pair / 4 };
            for plan in [stereo, lanes] {
                assert_eq!(plan.mask(), 3 << odd);
                assert_eq!(plan.feeds(digital).collect::<Vec<_>>(), expected);
            }
        }
    }
    for plan in [
        PrintPlan::Mono { track: 16 },
        PrintPlan::Stereo { pair: 8 },
        PrintPlan::Individual { pair: 4, bank: 0 },
        PrintPlan::Individual { pair: 0, bank: 2 },
        PrintPlan::Individual { pair: 255, bank: 255 },
    ] {
        assert_eq!(plan.destinations(&Song::default()), 0);
        assert!(plan.feeds(true).next().is_none());
    }
}

#[test]
fn skip_empty_partners_on_either_side_and_in_either_bank() {
    let mut bench = Bench::new();
    bench.start();
    for lane in 0..8 {
        let note = Note { start: 0, length: 12, channel: lane, key: 60, velocity: 100 };
        let add = SongCommand::Notes { remove: vec![], add: vec![note] };
        bench.engine.command(Command::Song(add), bench.now).unwrap();
        for bank in 0..2 {
            let track = 8 * bank + lane;
            let plan = PrintPlan::Individual { pair: lane / 2, bank };
            let state = bench.engine.state();
            let empty = PrintPlan::Individual { pair: (lane / 2 + 1) % 4, bank };
            assert!(PrintSetup::read(state, empty, false).is_err());
            for digital in [false, true] {
                let setup = PrintSetup::read(state, plan, digital).unwrap();
                assert_eq!(setup.destinations, 1 << track);
                let input = if digital { 8 } else { 0 } + lane % 2;
                assert_eq!(setup.changes().collect::<Vec<_>>(), [(track, Strip::Input(input), true)]);
            }
            let mut linked = state.clone();
            for value in [Value::Unknown, Value::Sent(0), Value::Reported(1)] {
                linked.strips[track as usize][Param::Link] = value;
                assert!(PrintSetup::read(&linked, plan, true).is_err());
                assert!(PrintSetup::read(&linked, PrintPlan::Mono { track }, false).is_err());
            }
        }
        let remove = SongCommand::Notes { remove: vec![note], add: vec![] };
        bench.engine.command(Command::Song(remove), bench.now).unwrap();
    }
}
