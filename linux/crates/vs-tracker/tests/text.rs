//! Songs as text: what a text says is what the song has, and what the page
//! can edit.
use vs_engine::Song;
use vs_tracker::{Cell, LANES, Pattern, Step, text};

/// A pattern of 16 rows. `head` stands behind "pattern ". `cells`: the row
/// from 1, the place in the row from 0, the cell. Every other cell is a dot.
fn pattern(head: &str, lanes: usize, cells: &[(usize, usize, &str)]) -> String {
    let mut lines = vec![format!("pattern {head}")];
    for row in 1..=16 {
        let cell =
            |place| cells.iter().find(|(r, p, _)| (*r, *p) == (row, place)).map_or(".", |(_, _, cell)| *cell);
        let cells: Vec<_> = (0..lanes).map(cell).collect();
        lines.push(format!("{row:02} {}", cells.join(" ")));
    }
    lines.join("\n")
}

/// The head, the patterns, "order" and its lines, without empty lines. So the
/// first pattern stands in line 3 and its row N in line 3 + N; with one
/// pattern, "order" is line 20 and the first line of the order line 21.
fn song(patterns: &[String], order: &str) -> String {
    format!("vs-tracker-song 1\ntempo 120\n{}\norder\n{order}\n", patterns.join("\n"))
}

/// Start, length, key and velocity of the notes of a lane.
fn notes(song: &Song, lane: u8) -> Vec<(u32, u32, u8, u8)> {
    song.notes(lane, 0, song.end()).iter().map(|n| (n.start, n.length, n.key, n.velocity)).collect()
}

#[test]
fn a_text_is_the_song_that_it_says() {
    let beat = [
        (1, 0, "C4"),
        (1, 4, "F1/90~11"),
        (3, 3, "R16+2"),
        (5, 2, "C4/70*3"),
        (16, 3, "S01"),
        (6, 2, "C4*2"),
    ];
    let pad = [(1, 0, "F3~90"), (1, 1, "c5~90")];
    let text = song(
        &[pattern("beat", 8, &beat), pattern("pad lanes Keys Air", 2, &pad)],
        "1-2 beat\n3 .\n4 beat + pad",
    );
    let read = text::read(text.as_bytes()).unwrap();
    assert_eq!((read.song.bars(), read.song.bpm()), (4, 120));
    assert_eq!((read.title, read.kit, read.notes), (None, None, vec![]));
    assert_eq!(notes(&read.song, 0), [(0, 5, 60, 104), (96, 5, 60, 104), (288, 5, 60, 104)]);
    assert_eq!(notes(&read.song, 4)[0], (0, 11, 29, 90));
    assert_eq!(notes(&read.song, 3)[..2], [(14, 5, 91, 104), (90, 5, 60, 104)]);
    let rolls = [(24, 1, 60, 70), (26, 1, 60, 70), (28, 1, 60, 70), (30, 2, 60, 104), (33, 2, 60, 104)];
    assert_eq!(notes(&read.song, 2)[..5], rolls);
    assert!(read.song.is_bar_empty(2));
    let pads = (notes(&read.song, 6), notes(&read.song, 7));
    assert_eq!(pads, (vec![(288, 90, 53, 104)], vec![(288, 90, 72, 104)]));
    // The page can edit every cell of it.
    let cells = (0..4).flat_map(|bar| Pattern::read(&read.song, bar).steps.into_iter().flatten());
    assert!(cells.into_iter().all(|cell| cell != Cell::Complex));
}

#[test]
fn a_cell_without_options_is_what_one_click_writes() {
    let keys = ["C4", "C4", "C4", "S01", "F1", "F2", "F3", "F4"];
    let cells: Vec<_> = keys.iter().enumerate().map(|(lane, key)| (1, lane, *key)).collect();
    let read = text::read(song(&[pattern("a", 8, &cells)], "1 a").as_bytes()).unwrap();
    let row = Pattern::read(&read.song, 0).steps[0];
    for (lane, name) in LANES.iter().enumerate() {
        assert_eq!(row[lane], Cell::Hit(Step::brush(lane)), "{name}");
    }
}

#[test]
fn comments_empty_lines_tabs_and_line_ends_change_nothing() {
    let beat = [(1, 3, "S01"), (2, 4, "F1/90~11+2"), (3, 2, "C4/70*2")];
    let patterns = [pattern("beat", 8, &beat), pattern("pad lanes Keys Air", 2, &[(1, 0, "F3~90")])];
    let plain = song(&patterns, "1-2 beat\n3 beat+pad");
    let head = "title Night bus\ntempo 84\nkit My Set / 01-Dark";
    let plain = text::read(plain.replace("tempo 120", head).as_bytes()).unwrap();
    assert_eq!((plain.song.bpm(), plain.title.as_deref()), (84, Some("Night bus")));
    assert_eq!(plain.kit, Some((4, "My Set / 01-Dark".to_owned())));
    assert_eq!(notes(&plain.song, 4), [(8, 11, 29, 90), (104, 11, 29, 90), (200, 11, 29, 90)]);

    // The same song, written as another hand would write it.
    let first = patterns[0]
        .replace("\n01 ", "\n1 ")
        .replace("S01", "S1")
        .replace("F1/90~11+2", "F1+2~11/90")
        .replace(' ', " \t ")
        .replace("\n05", "\n\n   # the second beat\n05");
    let other = format!(
        "\n# A song.\n\n  vs-tracker-song\t1\n\n{first}\n\ttitle   Night bus  \n\
         kit\tMy Set / 01-Dark\t\ntempo 84\n\n{}\n\norder\n# all of it\n 1-2\tbeat\n\n3  beat  +\tpad\n\n# end",
        patterns[1]
    );
    for text in [other.clone(), other.replace('\n', "\r\n")] {
        let read = text::read(text.as_bytes()).unwrap();
        assert_eq!((&read.song, &read.title), (&plain.song, &plain.title), "{text}");
        let line = text.lines().position(|line| line.starts_with("kit")).unwrap() + 1;
        assert_eq!(read.kit, Some((line, "My Set / 01-Dark".to_owned())));
        assert_eq!(read.notes, []);
    }
}
