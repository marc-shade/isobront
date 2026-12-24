//! The drum pads of the Maschine Mikro, and the Tracker's bar that they play into.
use std::time::Duration;
use vs_engine::{
    Command, Engine,
    pattern::{Cell, LANES, Pattern, ROOTS, Step, edit},
};

#[test]
fn the_engine_edits_a_bar_as_the_tracker_does() {
    let mut engine = Engine::new(16);
    let step = Step { velocity: 90, ..Step::brush(1) };
    let change = edit(&engine.state().session.song, 0, 4, 1, Some(step)).unwrap();
    engine.command(Command::Song(change), Duration::ZERO).unwrap();
    let song = &engine.state().session.song;
    assert_eq!(Pattern::read(song, 0).steps[4][1], Cell::Hit(step));
    assert_eq!(edit(song, 0, 4, 1, Some(step)), Err("Cell unchanged.".to_owned()));
    assert_eq!(edit(song, 0, 16, 1, None), Err("Outside the song.".to_owned()));
    assert_eq!((LANES[1], ROOTS[1], LANES[4], ROOTS[4]), ("Snare", 60, "Sub", 29));
}
