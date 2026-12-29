//! Songs as text: what a text says is what the song has, and what the page
//! can edit.
use isobront_engine::{Command, Engine, Note, Song, SongCommand, key_name};
use isobront_tracker::{Cell, JUNGLE, Kit, LANES, Pattern, Player, Step, TRIP_HOP, edit, text};
use std::time::Duration;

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
    format!("isobront-song 1\ntempo 120\n{}\norder\n{order}\n", patterns.join("\n"))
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
    assert_eq!(notes(&read.song, 3)[..2], [(14, 3, 91, 104), (90, 5, 60, 104)]);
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
fn a_delay_moves_only_the_start_of_a_note_without_a_gate() {
    // It ends where it ends without the delay, but it has one tick at least. So the same key may
    // stand in the next row, and also the last row of the song takes a delay of up to 4 ticks.
    for (delay, gate) in [(0, 5), (1, 4), (2, 3), (3, 2), (4, 1), (5, 1)] {
        let late = format!("C4+{delay}");
        let last = format!("C4+{}", delay.min(4));
        let cells = [(1, 0, late.as_str()), (2, 0, "C4"), (16, 0, last.as_str())];
        let read = text::read(song(&[pattern("a", 8, &cells)], "1 a").as_bytes()).unwrap();
        let first = notes(&read.song, 0)[0];
        assert_eq!(first, (delay, gate, 60, 104), "{late}");
        // Written again, the gate is not named. Another one is.
        let written = text::write(&read.song, None, None).unwrap();
        let cell = if delay == 0 { "C4".to_owned() } else { late };
        assert!(written.contains(&format!("\n01  {cell}\n")), "{written}");
    }
    let named = [(1, 0, "C4~5+2"), (3, 0, "C4~1+4"), (5, 0, "C4~2+5"), (7, 0, "C4~3+2")];
    let read = text::read(song(&[pattern("a", 8, &named)], "1 a").as_bytes()).unwrap();
    assert_eq!(notes(&read.song, 0).iter().map(|note| note.1).collect::<Vec<_>>(), [5, 1, 2, 3]);
    let written = text::write(&read.song, None, None).unwrap();
    for row in ["01  C4~5+2", "03  C4+4", "05  C4~2+5", "07  C4+2"] {
        assert!(written.contains(&format!("\n{row}\n")), "{row}: {written}");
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
        "\n# A song.\n\n  isobront-song\t1\n\n{first}\n\ttitle   Night bus  \n\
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

/// The faults of a text: the line and the sentence.
fn faults(text: &str) -> Vec<(usize, String)> {
    let faults = text::read(text.as_bytes()).err();
    assert_ne!(faults.as_deref(), Some(&[][..]), "refused without a fault:\n{text}");
    faults.unwrap_or_default().into_iter().map(|fault| (fault.line, fault.why)).collect()
}

/// A song of one bar with one note. Its lines are counted at [`song`].
fn good() -> String {
    song(&[pattern("a", 8, &[(1, 0, "C4")])], "1 a")
}

#[test]
fn a_cell_that_is_not_understood_is_told_with_what_is_allowed() {
    for (lane, cell, why) in [
        (2, "H4", r#"Hats "H4": "H4" is no key. Keys are written like C4 or F#3, from C-1 to G9."#),
        (0, "S01", r#"Kick "S01": "S01" is no key. Keys are written like C4 or F#3, from C-1 to G9."#),
        (4, "/90", r#"Sub "/90": "" is no key. Keys are written like C4 or F#3, from C-1 to G9."#),
        (
            3,
            "S17",
            r#"Break "S17": "S17" is no slice. The slices are S01 to S16 forward and R01 to R16 backwards."#,
        ),
        (
            3,
            "S00",
            r#"Break "S00": "S00" is no slice. The slices are S01 to S16 forward and R01 to R16 backwards."#,
        ),
        (
            3,
            "S/9",
            r#"Break "S/9": "S" is no slice. The slices are S01 to S16 forward and R01 to R16 backwards."#,
        ),
        (3, "C4", r#"Break "C4": this key is the slice S01. Write S01."#),
        (3, "E5/90", r#"Break "E5/90": this key is the slice R01. Write R01."#),
        (3, "G6", r#"Break "G6": this key is the slice R16. Write R16."#),
        (2, "C4/200", r#"Hats "C4/200": the velocity goes from 1 to 127."#),
        (2, "C4/", r#"Hats "C4/": the velocity goes from 1 to 127."#),
        (2, "C4/-9", r#"Hats "C4/-9": the velocity goes from 1 to 127."#),
        (4, "F1/128", r#"Sub "F1/128": the velocity goes from 1 to 127."#),
        (4, "F1~0", r#"Sub "F1~0": the gate goes from 1 to 95 ticks."#),
        (4, "F1~96", r#"Sub "F1~96": the gate goes from 1 to 95 ticks."#),
        (4, "F1+6", r#"Sub "F1+6": the delay goes from 0 to 5 ticks."#),
        (2, "C4*0", r#"Hats "C4*0": a roll has 1 to 3 hits."#),
        (2, "C4*4", r#"Hats "C4*4": a roll has 1 to 3 hits."#),
        (2, "C4*999", r#"Hats "C4*999": a roll has 1 to 3 hits."#),
        (2, "C4/90/80", r#"Hats "C4/90/80": "/" stands twice."#),
        (2, "C4*2~3", r#"Hats "C4*2~3": a roll has no gate and no delay of its own."#),
        (2, "C4+1*3", r#"Hats "C4+1*3": a roll has no gate and no delay of its own."#),
    ] {
        let text = song(&[pattern("a", 8, &[(5, lane, cell)])], "1 a");
        assert_eq!(faults(&text), [(8, why.to_owned())]);
    }
    // One hit is no roll, and a key of the lane Break that is no slice is
    // taken by its name: C3 is key 48, B3 is 59 and G#6 is 92.
    let fine = [(1, 3, "C3"), (2, 3, "B3"), (3, 3, "G#6"), (4, 0, "C4*1~3+1")];
    let read = text::read(song(&[pattern("a", 8, &fine)], "1 a").as_bytes()).unwrap();
    assert_eq!(notes(&read.song, 3).iter().map(|n| n.2).collect::<Vec<_>>(), [48, 59, 92]);
    assert_eq!(notes(&read.song, 0), [(19, 3, 60, 104)]);
}

#[test]
fn the_text_takes_the_numbers_that_the_page_takes() {
    let brush = Step::brush(0);
    let mut taken = 0;
    for number in 0..=200u8 {
        for (sign, step) in [
            ('/', Step { velocity: number, ..brush }),
            ('~', Step { gate: number, ..brush }),
            // Alone it leaves the end of the note where it is, and at least one tick.
            ('+', Step { delay: number, gate: 5_u8.saturating_sub(number).max(1), ..brush }),
            ('*', Step { hits: number, ..brush }),
        ] {
            let text = song(&[pattern("a", 8, &[(1, 0, &format!("C4{sign}{number}"))])], "1 a\n2 .");
            let read = text::read(text.as_bytes()).ok().map(|read| notes(&read.song, 0));
            let page = step.strikes(0, 0).ok();
            taken += u32::from(page.is_some());
            let page = page.map(|notes| {
                notes.iter().map(|n| (n.start, n.length, n.key, n.velocity)).collect::<Vec<_>>()
            });
            assert_eq!(read, page, "C4{sign}{number}");
        }
    }
    assert_eq!(taken, 127 + 95 + 6 + 3);
}

#[test]
fn every_fault_of_a_line_has_its_sentence() {
    let good = good();
    assert_eq!(faults(&good), []);
    // What stands in place of what, the line of the fault, and its sentence.
    for (old, new, line, why) in [
        // The head.
        (
            "tempo 120",
            "tempo 120\nbpm 90",
            3,
            r#""bpm" begins no line of a song. The lines begin with title, tempo, kit, pattern and order."#,
        ),
        (
            "tempo 120",
            "tempo 120\n01 C4",
            3,
            r#"this row belongs to no pattern: a pattern has 16 rows, 01 to 16, below its line "pattern NAME"."#,
        ),
        ("tempo 120", "tempo 120\ntempo 90", 3, r#"this is the second line "tempo". The first is line 2."#),
        ("\norder", "\ntempo 90\norder", 20, r#"this is the second line "tempo". The first is line 2."#),
        (
            "tempo 120",
            "tempo 120\ntitle a\ntitle a",
            4,
            r#"this is the second line "title". The first is line 3."#,
        ),
        ("tempo 120", "tempo 120\nkit a\nkit b", 4, r#"this is the second line "kit". The first is line 3."#),
        ("tempo 120", "tempo 84.5", 2, r#""84.5" is no tempo. Write a whole number from 30 to 250."#),
        ("tempo 120", "tempo +84", 2, r#""+84" is no tempo. Write a whole number from 30 to 250."#),
        ("tempo 120", "tempo 29", 2, r#""29" is no tempo. Write a whole number from 30 to 250."#),
        ("tempo 120", "tempo 251", 2, r#""251" is no tempo. Write a whole number from 30 to 250."#),
        ("tempo 120", "tempo", 2, r#""" is no tempo. Write a whole number from 30 to 250."#),
        ("tempo 120\n", "", 1, r#"the song has no line "tempo N"."#),
        ("isobront-song 1\ntempo 120\n", "\n# a\nisobront-song 1\n", 3, r#"the song has no line "tempo N"."#),
        ("tempo 120", "tempo 120\ntitle a/b", 3, r#""a/b" cannot be the name of a file."#),
        ("tempo 120", "tempo 120\nkit", 3, r#"the line "kit" needs a name from the Kit list or a folder."#),
        // The line "pattern".
        (
            "pattern a",
            "pattern a 8",
            3,
            r#""8" is not understood here. Behind the name of a pattern stands nothing, or "lanes" and its lanes."#,
        ),
        (
            "pattern a",
            "pattern a lanes",
            3,
            r#""" is no lane. The lanes are Kick Snare Hats Break Sub Reese Keys Air."#,
        ),
        (
            "pattern a",
            "pattern a lanes Bass",
            3,
            r#""Bass" is no lane. The lanes are Kick Snare Hats Break Sub Reese Keys Air."#,
        ),
        ("pattern a", "pattern a lanes Keys Air Keys", 3, "the lane Keys is named twice."),
        // The rows.
        ("\n16 . . . . . . . .", "", 3, r#"the pattern "a" has 15 rows. It needs 16, from 01 to 16."#),
        (
            "\n05 ",
            "\n5th ",
            8,
            r#"this is row 05 of the pattern "a", and the line begins with "5th". Rows go from 01 to 16."#,
        ),
        (
            "\n05 . . . . . . . .",
            "\n05 . . . . . . .",
            8,
            "this row has 7 cells for the 8 lanes Kick Snare Hats Break Sub Reese Keys Air. An empty cell is a dot.",
        ),
        (
            "\n05 . . . . . . . .",
            "\n05",
            8,
            "this row has 0 cells for the 8 lanes Kick Snare Hats Break Sub Reese Keys Air. An empty cell is a dot.",
        ),
        // The order.
        ("\n1 a", "\nall a", 21, r#""all" is no bar. Write 5, or 5-8 for the first and the last."#),
        ("\n1 a", "\n0 a", 21, r#""0" is no bar. Write 5, or 5-8 for the first and the last."#),
        ("\n1 a", "\n8-5 a", 21, r#""8-5" is no bar. Write 5, or 5-8 for the first and the last."#),
        ("\n1 a", "\n1-2-3 a", 21, r#""1-2-3" is no bar. Write 5, or 5-8 for the first and the last."#),
        ("\n1 a", "\n1- a", 21, r#""1-" is no bar. Write 5, or 5-8 for the first and the last."#),
        ("\n1 a", "\n2 a", 21, "the next bar is 1, and this line begins with 2."),
        ("\n1 a", "\n1-4 a\n4-6 a\n7 a", 22, "the next bar is 5, and this line begins with 4."),
        ("\n1 a", "\n1-129 a", 21, "a song has at most 128 bars."),
        ("\n1 a", "\n1-60000 a", 21, "a song has at most 128 bars."),
        // Told once, however many lines come after it.
        ("\n1 a", "\n1-129 a\n130 a\n131 a", 21, "a song has at most 128 bars."),
        ("\n1 a", "\n1-99999999999 a", 21, "a song has at most 128 bars."),
        (
            "\n1 a",
            "\n1",
            21,
            r#"no pattern is named. Write names with "+" between them, or a dot for empty bars."#,
        ),
        (
            "\n1 a",
            "\n1 a +",
            21,
            r#"no pattern is named. Write names with "+" between them, or a dot for empty bars."#,
        ),
        ("\n1 a", "\n1 b", 21, r#"there is no pattern "b". The patterns are a."#),
        (
            "\n1 a",
            "\n1 a+a",
            21,
            r#""a" and "a" both have notes in the lane Kick. Patterns that play together must not."#,
        ),
        (
            "\n1 a",
            "\n1 a\ntempo 90",
            22,
            r#""tempo" stands below "order". The order is the last part of a song."#,
        ),
        (
            "\n1 a",
            "\n1 a\npattern b\n01 . . . . . . . .",
            22,
            r#""pattern" stands below "order". The order is the last part of a song."#,
        ),
        (
            "\norder",
            "\norder 1-4 a",
            20,
            r#""1-4 a" is not understood here. Behind "order" stands nothing: its bars are the lines below."#,
        ),
        ("\n1 a", "", 20, "the order names no bar."),
        ("\norder\n1 a", "", 19, r#"the song has no "order". It says which patterns play in which bars."#),
    ] {
        assert_eq!(good.matches(old).count(), 1, "{old:?}");
        let text = good.replace(old, new);
        assert_eq!(faults(&text), [(line, why.to_owned())], "{text}");
    }
    // A cell that is not understood stands in its lane all the same: the writer
    // learns of both faults at once.
    let two = [("a", "C4"), ("b", "H4")].map(|(name, cell)| pattern(name, 8, &[(1, 0, cell)]));
    let [cell, clash] = <[_; 2]>::try_from(faults(&song(&two, "1 a+b"))).unwrap();
    assert!(cell.0 == 21 && cell.1.starts_with("Kick \"H4\": "), "{cell:?}");
    let why = r#""a" and "b" both have notes in the lane Kick. Patterns that play together must not."#;
    assert_eq!(clash, (38, why.to_owned()));
    let (longest, long) = ("Az-_09".repeat(4), "x".repeat(25));
    let named = |name: &str, order: &str| faults(&song(&[pattern(name, 8, &[(1, 0, "C4")])], order));
    assert_eq!(named(&longest, &format!("1 {longest}")), []);
    for name in ["", "a!", "caf\u{e9}", &long] {
        let order = if name.is_empty() { "1 .".to_owned() } else { format!("1 {name}") };
        let why =
            format!("\"{name}\" is no name for a pattern. Use 1 to 24 letters, digits, \"-\" and \"_\".");
        assert_eq!(named(name, &order), [(3, why)]);
    }
    // The names that there are, as long as a reader can use them.
    let empty: Vec<_> = (1..=25).map(|n| pattern(&format!("p{n:02}"), 8, &[])).collect();
    let missing = |patterns: &[String]| {
        let [(_, why)] = <[_; 1]>::try_from(faults(&song(patterns, "1 tune"))).unwrap();
        why
    };
    let known: Vec<_> = (1..=20).map(|n| format!("p{n:02}")).collect();
    let known = known.join(", ");
    assert_eq!(missing(&[]), r#"there is no pattern "tune". The song has none."#);
    assert_eq!(missing(&empty[..20]), format!(r#"there is no pattern "tune". The patterns are {known}."#));
    assert_eq!(
        missing(&empty),
        format!(r#"there is no pattern "tune". The patterns are {known}, and 5 more."#)
    );
    // Two lanes that are none, a 17th row, a missing row, and a cell too many
    // beside a lane of its own.
    let no_lane =
        |word| (3, format!("\"{word}\" is no lane. The lanes are Kick Snare Hats Break Sub Reese Keys Air."));
    assert_eq!(named("a lanes Bass Kick Drum", "1 a"), [no_lane("Bass"), no_lane("Drum")]);
    let over = good.replace("\norder", "\n17 . . . . . . . .\norder");
    let gone = good.replace("\n05 . . . . . . . .", "");
    let wide = song(&[pattern("a lanes Air", 1, &[(5, 0, "F4 F4")])], "1 a");
    let row = |n, word| {
        format!(
            "this is row {n} of the pattern \"a\", and the line begins with \"{word}\". Rows go from 01 to 16."
        )
    };
    let rows = |n| format!("the pattern \"a\" has {n} rows. It needs 16, from 01 to 16.");
    assert_eq!(faults(&over), [(3, rows(17)), (20, row("17", "17"))]);
    assert_eq!(faults(&gone), [(3, rows(15)), (8, row("05", "06"))]);
    let why = "this row has 2 cells for the 1 lane Air. An empty cell is a dot.";
    assert_eq!(faults(&wide), [(8, why.to_owned())]);
    // A text that was cut off in the middle of a pattern.
    let (cut, _) = good.split_once("\n06").unwrap();
    let why = r#"the song has no "order". It says which patterns play in which bars."#;
    assert_eq!(faults(cut), [(3, rows(5)), (8, why.to_owned())]);
}

#[test]
fn a_fault_is_told_beside_those_of_other_lines_in_the_order_of_the_lines() {
    let beat = pattern("beat lanes Kick Sub", 2, &[(1, 0, "C4"), (3, 1, "F1~99"), (4, 1, "F1")]);
    let keys = pattern("keys lanes Keys Sub", 2, &[(1, 0, "F3"), (9, 1, "F1")]);
    let bass = pattern("beat lanes Sub", 1, &[(2, 0, "Q1")]);
    let text = song(&[beat, keys, bass], "1-2 beat+keys\n4 beat+tune\n5-6 keys\n8 .")
        .replace("tempo 120", "tempo fast");
    let told: Vec<_> = faults(&text);
    assert_eq!(
        told,
        [
            (2, r#""fast" is no tempo. Write a whole number from 30 to 250."#),
            (6, r#"Sub "F1~99": the gate goes from 1 to 95 ticks."#),
            (37, r#"the pattern "beat" is there already, in line 3."#),
            (39, r#"Sub "Q1": "Q1" is no key. Keys are written like C4 or F#3, from C-1 to G9."#),
            (
                55,
                r#""beat" and "keys" both have notes in the lane Sub. Patterns that play together must not."#
            ),
            (56, "the next bar is 3, and this line begins with 4."),
            (56, r#"there is no pattern "tune". The patterns are beat, keys."#),
            (58, "the next bar is 7, and this line begins with 8."),
        ]
        .map(|(line, why)| (line, why.to_owned()))
    );
}

/// Songs from before the program had its name begin with another word. The
/// same text comes back with the word of today.
#[test]
fn a_song_from_before_the_name_opens() {
    let today = good();
    let earlier = today.replacen("isobront-song 1", "vs-tracker-song 1", 1);
    assert_ne!(today, earlier);
    let read = text::read(earlier.as_bytes()).unwrap();
    assert_eq!(read.song, text::read(today.as_bytes()).unwrap().song);
    let written = text::write(&read.song, None, None).unwrap();
    assert_eq!(written.lines().next(), Some("isobront-song 1"));
    let newer = earlier.replacen("song 1", "song 2", 1);
    assert_eq!(faults(&newer), [(1, r#"a song begins with the line "isobront-song 1"."#.to_owned())]);
}

#[test]
fn an_answer_that_is_not_only_a_song_has_one_fault() {
    let good = good();
    let begins = r#"a song begins with the line "isobront-song 1"."#.to_owned();
    for (text, line) in [
        (format!("Here is the song:\n{good}"), 1),
        (format!("\n```\n{good}```\n"), 2),
        (good.replace("song 1", "song 2"), 1),
        (String::new(), 1),
    ] {
        assert_eq!(faults(&text), [(line, begins.clone())]);
    }
    // Bytes that are no text, in row 6 of the pattern: nothing is said about
    // what stands below them.
    let mut bytes = good.replace("tempo 120\n", "tempo 120\n\n").into_bytes();
    let at = bytes.windows(4).position(|four| four == b"\n06 ").unwrap();
    bytes[at + 4] = 0xff;
    let why = "this line is not UTF-8 text.".to_owned();
    assert_eq!(text::read(&bytes), Err(vec![text::Fault { line: 10, why }]));
}

#[test]
fn an_empty_cell_of_another_tracker_is_empty_too() {
    let cells = [(1, 0, "C4"), (7, 4, "F1")];
    let dots = song(&[pattern("a", 8, &cells)], "1 a");
    let same = text::read(dots.as_bytes()).unwrap();
    for empty in ["-", "--", "---", "..", "..."] {
        let text = dots.replace(" .", &format!(" {empty}"));
        assert_eq!(text::read(text.as_bytes()).as_ref(), Ok(&same), "{text}");
    }
    // What ends a note there means nothing here.
    let text = song(&[pattern("a", 8, &[(1, 0, "C4"), (2, 0, "===")])], "1 a");
    let why = r#"Kick "===": "===" is no key. Keys are written like C4 or F#3, from C-1 to G9."#;
    assert_eq!(faults(&text), [(5, why.to_owned())]);
}

#[test]
fn a_key_in_the_lane_break_that_is_no_slice_is_noted_with_what_it_plays() {
    let slices = pattern("slices", 8, &[(1, 3, "S02"), (2, 3, "R16"), (3, 4, "F1")]);
    let one = pattern("one", 8, &[(1, 3, "S02"), (2, 3, "F1/90")]);
    let three = pattern("three", 8, &[(4, 3, "C3"), (9, 3, "G#6"), (16, 3, "B3")]);
    let text = song(&[slices, one, three], "1 slices\n2 one\n3 three");
    let read = text::read(text.as_bytes()).unwrap();
    let noted: Vec<_> = read.notes.into_iter().map(|note| (note.line, note.why)).collect();
    let why = |cell, slice, more| format!("Break \"{cell}\": this key is no slice. It plays {slice}.{more}");
    let more = " So also in 2 more cells of the pattern.";
    assert_eq!(noted, [(22, why("F1/90", "S02", "")), (41, why("C3", "S05", more))]);

    // It is the slice that the sampler plays.
    let sound = |key: u8| {
        let mut player = Player::new(Kit::default(), 48000).unwrap();
        player.midi(0x93, key, 104);
        (0..2000).map(|_| player.parts()[3].to_bits()).collect::<Vec<_>>()
    };
    for key in (0..60).chain(92..128) {
        let text = song(&[pattern("a", 8, &[(1, 3, &key_name(key))])], "1 a");
        let [note] = &text::read(text.as_bytes()).unwrap().notes[..] else { panic!("{text}") };
        let slice = note.why.split_once(" plays S").and_then(|(_, slice)| slice.strip_suffix('.')).unwrap();
        assert_eq!(sound(key), sound(59 + slice.parse::<u8>().unwrap()), "{}", note.why);
    }
}

#[test]
fn a_mistake_in_every_row_is_told_once_and_other_faults_are_still_found() {
    // Rows counted from 0, as the page of another tracker has them.
    let from_0 = |name: &str| {
        let mut rows: Vec<_> = pattern(name, 8, &[(3, 2, "H4")]).lines().map(str::to_owned).collect();
        for (row, line) in rows.iter_mut().skip(1).enumerate() {
            line.replace_range(..2, &format!("{row:02}"));
        }
        rows.join("\n")
    };
    let row = |name| {
        format!(
            "this is row 01 of the pattern \"{name}\", and the line begins with \"00\". Rows go from 01 to 16."
        )
    };
    let cell = r#"Hats "H4": "H4" is no key. Keys are written like C4 or F#3, from C-1 to G9."#.to_owned();
    assert_eq!(
        faults(&song(&[from_0("a"), from_0("b")], "1 a\n2 b")),
        [(4, row("a")), (6, cell.clone()), (21, row("b")), (23, cell)]
    );

    // Rows with another number of cells than the pattern has lanes: one fault
    // for each number of cells, and it names the rows.
    let lanes = |cells: usize, more: &str| {
        let s = if cells == 1 { "" } else { "s" };
        format!("this row has {cells} cell{s} for the 2 lanes Kick Snare. An empty cell is a dot.{more}")
    };
    let all = pattern("a lanes Kick Snare", 3, &[(1, 0, "C4")]);
    let more = " The rows 02, 03, 04, 05, 06, 07, 08, 09, 10, 11, 12, 13, 14, 15, 16 have 3 too.";
    assert_eq!(faults(&song(&[all], "1 a")), [(4, lanes(3, more))]);
    let some = pattern("a lanes Kick Snare", 2, &[(1, 0, "C4")])
        .replace("\n05 . .", "\n05 .")
        .replace("\n09 . .", "\n09 . . .")
        .replace("\n12 . .", "\n12 .");
    let some = song(&[some], "1 a");
    assert_eq!(faults(&some), [(8, lanes(1, " The row 12 has 1 too.")), (12, lanes(3, ""))]);
    // They are told too when nothing below a line can be read.
    let mut bytes = some.into_bytes();
    let at = bytes.windows(4).position(|four| four == b"\n07 ").unwrap();
    bytes[at + 4] = 0xff;
    let told: Vec<_> = text::read(&bytes).unwrap_err().into_iter().map(|f| (f.line, f.why)).collect();
    assert_eq!(told, [(8, lanes(1, "")), (10, "this line is not UTF-8 text.".to_owned())]);
    // However many rows there are, a sentence has an end.
    let many = (1..=500).map(|row| format!("{row:02} .\n")).collect::<String>();
    let many = format!("isobront-song 1\ntempo 120\npattern a lanes Kick Snare\n{many}order\n1 a\n");
    assert!(faults(&many).iter().all(|(_, why)| why.len() < 300), "{:?}", faults(&many));
    assert!(faults(&many)[1].1.ends_with(" 20, 21, and 479 more have 1 too."), "{:?}", faults(&many));
}

#[test]
fn a_pattern_that_plays_in_no_bar_is_noted() {
    let note = [(1, 0, "C4")];
    let read = text::read(song(&[pattern("a", 8, &note), pattern("b", 8, &note)], "1 a").as_bytes()).unwrap();
    let why = r#"the pattern "b" plays in no bar."#.to_owned();
    assert_eq!(read.notes, [text::Fault { line: 20, why }]);
    // All notes stand in the order of the lines.
    let parts = [pattern("a", 8, &note), pattern("b", 8, &[(1, 3, "F1")]), pattern("c", 8, &note)];
    let read = text::read(song(&parts, "1 b").as_bytes()).unwrap();
    assert_eq!(read.notes.iter().map(|note| note.line).collect::<Vec<_>>(), [3, 21, 37]);
}

#[test]
fn a_gate_that_is_too_long_is_told_with_the_ticks_there_are() {
    let air = |row, cell| faults(&song(&[pattern("a lanes Air", 1, &[(row, 0, cell)])], "1-2 a"));
    assert_eq!(air(1, "F4~95"), []);
    let why = r#"Air "F4~95" in bar 2: the gate is 95 ticks, and 89 are left in the song there."#;
    assert_eq!(air(2, "F4~95"), [(5, why.to_owned())]);
    assert_eq!(air(2, "F4~89"), []);
    let why = r#"Air "F4~5+1" in bar 2: the gate is 5 ticks, and 4 are left in the song there."#;
    assert_eq!(air(16, "F4~5+1"), [(19, why.to_owned())]);
    let why = r#"Air "F4+5" in bar 2: the gate is 1 tick, and 0 are left in the song there."#;
    assert_eq!((air(16, "F4+4"), air(16, "F4+5")), (vec![], vec![(19, why.to_owned())]));
    let why = r#"Air "F4~2+4" in bar 2: the gate is 2 ticks, and 1 is left in the song there."#;
    assert_eq!(air(16, "F4~2+4"), [(19, why.to_owned())]);
    let why = r#"Air "F4~1+5" in bar 2: the gate is 1 tick, and 0 are left in the song there."#;
    assert_eq!(air(16, "F4~1+5"), [(19, why.to_owned())]);
    // A roll is always short enough.
    assert_eq!((air(16, "F4*2"), air(16, "F4*3")), (vec![], vec![]));

    let sub =
        |cells: &[(usize, usize, &str)], order| faults(&song(&[pattern("a lanes Sub", 1, cells)], order));
    let why = r#"Sub "F1~37" in bar 1 still sounds when F1 begins again in bar 1, row 07. 36 ticks are between them."#;
    let long = [(1, 0, "F1~37"), (7, 0, "F1")];
    assert_eq!(sub(&long, "1 a"), [(4, why.to_owned())]);
    assert_eq!(sub(&long, "1-2 a"), [(4, format!("{why} So also in 1 more bar."))]);
    assert_eq!(sub(&long, "1 a\n2-3 .\n4-6 a"), [(4, format!("{why} So also in 3 more bars."))]);
    // A cell that is too long for two reasons has two faults.
    let end = r#"Sub "F1~13" in bar 2: the gate is 13 ticks, and 11 are left in the song there."#;
    let why = r#"Sub "F1~13" in bar 1 still sounds when F1 begins again in bar 2, row 01. 12 ticks are between them."#;
    assert_eq!(sub(&[(1, 0, "F1"), (15, 0, "F1~13")], "1-2 a"), [(18, end.to_owned()), (18, why.to_owned())]);
    // C4 is a slice in the lane Break alone.
    let kick = pattern("a lanes Kick", 1, &[(1, 0, "C4~37"), (7, 0, "C4")]);
    let why = r#"Kick "C4~37" in bar 1 still sounds when C4 begins again in bar 1, row 07. 36 ticks are between them."#;
    assert_eq!(faults(&song(&[kick], "1 a")), [(4, why.to_owned())]);
    // It may end where the key begins again, and another key cuts it.
    assert_eq!(sub(&[(1, 0, "F1~36"), (7, 0, "F1")], "1-4 a"), []);
    assert_eq!(sub(&[(1, 0, "F1~60"), (7, 0, "C2")], "1-4 a"), []);
    // The delay of both counts, and a roll begins at its first hit.
    let why = r#"Sub "F1~3+5" in bar 1 still sounds when F1 begins again in bar 1, row 02. 2 ticks are between them."#;
    assert_eq!(sub(&[(1, 0, "F1~3+5"), (2, 0, "F1+2")], "1 a"), []);
    assert_eq!(sub(&[(1, 0, "F1~3+5"), (2, 0, "F1+1")], "1 a"), [(4, why.to_owned())]);
    let why = r#"Sub "F1~2+5" in bar 1 still sounds when F1 begins again in bar 1, row 02. 1 tick is between them."#;
    assert_eq!(sub(&[(1, 0, "F1~2+5"), (2, 0, "F1*3")], "1 a"), [(4, why.to_owned())]);
    // Over the line between two bars, and into another pattern. Bar 3 is empty.
    let why = r#"Sub "F1~7" in bar 1 still sounds when F1 begins again in bar 2, row 01. 6 ticks are between them."#;
    assert_eq!(sub(&[(1, 0, "F1"), (16, 0, "F1~7")], "1-2 a\n3 ."), [(19, why.to_owned())]);
    let a = pattern("a lanes Break", 1, &[(16, 0, "S03~9")]);
    let b = pattern("b", 8, &[(2, 3, "S03"), (2, 4, "F1")]);
    let why = r#"Break "S03~13" in bar 2 still sounds when S03 begins again in bar 3, row 02. 12 ticks are between them."#;
    assert_eq!(faults(&song(&[a.clone(), b.clone()], "1-2 a\n3 b")), []);
    assert_eq!(faults(&song(&[a.replace("~9", "~13"), b], "1-2 a\n3 b")), [(19, why.to_owned())]);
}

#[test]
fn a_song_that_is_too_big_or_empty_is_told_at_its_order() {
    let cells: Vec<_> = (0..128).map(|n| (n / 8 + 1, n % 8, if n % 8 == 3 { "S01" } else { "C3" })).collect();
    let full = |order| text::read(song(&[pattern("a", 8, &cells)], order).as_bytes());
    let largest = full("1-16 a").unwrap().song;
    assert_eq!((largest.events().len(), largest.too_big_for_atari()), (4096, None));
    let why = "the song has 4352 events, and the Tracker holds 4096. Each strike is two.";
    assert_eq!(full("1-17 a"), Err(vec![text::Fault { line: 20, why: why.to_owned() }]));

    let one = pattern("a", 8, &[(1, 0, "C4")]);
    let longest = text::read(song(std::slice::from_ref(&one), "1-128 a").as_bytes()).unwrap().song;
    assert_eq!((longest.bars(), longest.too_big_for_atari()), (128, None));
    let why = "the song has no note.".to_owned();
    assert_eq!(faults(&song(&[one], "1-4 .")), [(20, why.clone())]);
    assert_eq!(faults(&song(&[pattern("a", 8, &[])], "1-4 a")), [(20, why)]);
}

#[test]
fn the_rules_of_the_whole_song_wait_until_every_line_is_understood() {
    let cells = [(1, 0, "F1~37"), (7, 0, "F1"), (9, 0, "F1/0")];
    let why = r#"Sub "F1/0": the velocity goes from 1 to 127."#.to_owned();
    assert_eq!(faults(&song(&[pattern("a lanes Sub", 1, &cells)], "1 a")), [(12, why)]);
    // Then each cell is told, by line and by lane.
    let cells = [(1, 1, "F1~37"), (7, 1, "F1"), (15, 0, "S01~20"), (15, 1, "F1~90")];
    assert_eq!(
        faults(&song(&[pattern("a lanes Break Sub", 2, &cells)], "1 a")),
        [
            (4, r#"Sub "F1~37" in bar 1 still sounds when F1 begins again in bar 1, row 07. 36 ticks are between them."#),
            (18, r#"Break "S01~20" in bar 1: the gate is 20 ticks, and 11 are left in the song there."#),
            (18, r#"Sub "F1~90" in bar 1: the gate is 90 ticks, and 11 are left in the song there."#),
        ]
        .map(|(line, why)| (line, why.to_owned()))
    );
}

/// Numbers that look drawn and are the same in every run.
struct Dice(u64);

/// Bar, row, lane, and what the page writes there.
type Place = (u16, usize, usize, Step);

impl Dice {
    /// From 0 to one less than `sides`.
    fn roll(&mut self, sides: u32) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 33) as u32 % sides
    }

    fn step(&mut self, lane: usize) -> Step {
        let keys: [u8; 3] = if lane == 3 { [60, 79, 48] } else { [60, 29, 121] };
        let brush = Step { key: keys[self.roll(3) as usize], ..Step::brush(lane) };
        let velocity = 1 + self.roll(127) as u8;
        match self.roll(4) {
            0 => Step { velocity, hits: 2 + self.roll(2) as u8, ..brush },
            1 => brush,
            _ => {
                let longest = if self.roll(9) == 0 { 95 } else { 11 };
                let gate = 1 + self.roll(longest) as u8;
                Step { velocity, gate, delay: self.roll(12).saturating_sub(6) as u8, ..brush }
            }
        }
    }

    /// The cell of this step. What a step has anyway is sometimes written too.
    fn cell(&mut self, step: Step, lane: usize) -> String {
        let mut cell = match (lane, step.key) {
            (3, key @ 60..=75) => format!("S{:02}", key - 59),
            (3, key @ 76..=91) => format!("R{:02}", key - 75),
            (_, key) => key_name(key),
        };
        let brush = Step::brush(lane);
        let mut say = |sign, value, usual| {
            if value != usual || self.roll(3) == 0 {
                cell += &format!("{sign}{value}");
            }
        };
        say('/', step.velocity, brush.velocity);
        if step.hits > 1 {
            say('*', step.hits, 1);
        } else {
            say('+', step.delay, brush.delay);
            say('~', step.gate, 5_u8.saturating_sub(step.delay).max(1));
        }
        cell
    }

    /// A song of 1 to 3 bars, each with a pattern of its own: its text, its
    /// bars, and its cells in the order of time.
    fn song(&mut self) -> (String, u16, Vec<Place>) {
        let bars = 1 + self.roll(3) as u16;
        let (mut patterns, mut order, mut places) = (Vec::new(), Vec::new(), Vec::new());
        for bar in 0..bars {
            let mut cells = Vec::new();
            for row in 0..16 {
                for lane in [0, 3, 4] {
                    if self.roll(3) == 0 || (bar, row, lane) == (0, 0, 0) {
                        let step = self.step(lane);
                        places.push((bar, row, lane, step));
                        cells.push((row + 1, lane, self.cell(step, lane)));
                    }
                }
            }
            let cells: Vec<_> = cells.iter().map(|(row, lane, cell)| (*row, *lane, cell.as_str())).collect();
            patterns.push(pattern(&format!("p{bar}"), 8, &cells));
            order.push(format!("{} p{bar}", bar + 1));
        }
        (song(&patterns, &order.join("\n")), bars, places)
    }
}

/// The song that the page makes of these cells, one after the other.
fn by_the_page(bars: u16, places: &[Place]) -> Result<Song, String> {
    let mut engine = Engine::new(16);
    let mut change = |change| engine.command(Command::Song(change), Duration::ZERO).unwrap();
    change(SongCommand::Bars { bars });
    for (bar, row, lane, step) in places {
        let song = engine.state().session.song.clone();
        let step = edit(&song, *bar, *row, *lane, Some(*step))?;
        engine.command(Command::Song(step), Duration::ZERO).unwrap();
    }
    Ok((*engine.state().session.song).clone())
}

#[test]
fn the_text_and_the_page_take_the_same_songs() {
    let (mut dice, mut taken, mut refused) = (Dice(1), 0, 0);
    for _ in 0..500 {
        let (text, bars, places) = dice.song();
        match (text::read(text.as_bytes()), by_the_page(bars, &places)) {
            (Ok(read), Ok(page)) => {
                for lane in 0..8 {
                    assert_eq!(notes(&read.song, lane), notes(&page, lane), "lane {lane}\n{text}");
                }
                taken += 1;
            }
            (Err(_), Err(_)) => refused += 1,
            (read, page) => panic!("{text}\nthe text: {read:?}\nthe page: {page:?}"),
        }
    }
    assert!(taken >= 50 && refused >= 50, "{taken} taken, {refused} refused");
}

#[test]
fn the_built_in_songs_come_back_byte_for_byte() {
    for bytes in [JUNGLE, TRIP_HOP] {
        let song = Song::from_midi(bytes).unwrap().song;
        let text = text::write(&song, Some("Night"), Some("My Set / 01-Dark")).unwrap();
        let read = text::read(text.as_bytes()).unwrap();
        assert_eq!(read.song.to_midi(), bytes);
        assert_eq!((read.title.as_deref(), read.notes), (Some("Night"), vec![]));
        assert_eq!(read.kit, Some((4, "My Set / 01-Dark".to_owned())));
        assert_eq!(text::write(&read.song, Some("Night"), Some("My Set / 01-Dark")), Ok(text));
    }
}

/// The 16 rows of a pattern as they are written: these where they are given by
/// their number, and for every other one its number and `dots`.
fn rows(given: &[&str], dots: &str) -> String {
    let row = |row: usize| {
        let number = format!("{row:02}");
        given
            .iter()
            .find(|line| line.starts_with(&number))
            .map_or(format!("{number}  {dots}"), |line| (*line).into())
    };
    (1..=16).map(|n| row(n) + "\n").collect()
}

#[test]
fn a_song_is_written_in_one_form() {
    let one = pattern("one", 8, &[(1, 0, "C4+0~5"), (5, 2, "c4*3/70")]);
    let two = pattern("two lanes Sub Break", 2, &[(1, 0, "Db2~11/90"), (3, 1, "R16+2/104")]);
    let read = text::read(song(&[two, one], "1 one\n2 one\n3 .\n4 two").replace("120", "84").as_bytes());
    let song = read.unwrap().song;
    let patterns = [
        "pattern bar1 lanes Kick Hats\n#   Kick  Hats\n",
        &rows(&["01  C4    .", "05  .     C4/70*3"], ".     ."),
        "\npattern bar4 lanes Break Sub\n#   Break  Sub\n",
        &rows(&["01  .      C#2/90~11", "03  R16+2  ."], ".      ."),
        "\norder\n1-2  bar1\n3    .\n4    bar4\n",
    ];
    let patterns = patterns.concat();
    assert_eq!(text::write(&song, None, None), Ok(format!("isobront-song 1\ntempo 84\n\n{patterns}")));
    let head = "isobront-song 1\ntitle Night bus\ntempo 84\nkit /home/a b/Dark";
    let text = text::write(&song, Some("Night bus"), Some("/home/a b/Dark"));
    assert_eq!(text, Ok(format!("{head}\n\n{patterns}")));

    // A bar that comes back later has its pattern again, which is written once.
    let [one, two] = [("one", "C4"), ("two", "D4")].map(|(name, key)| pattern(name, 8, &[(1, 0, key)]));
    let again = self::song(&[one, two], "1 one\n2 two\n3 one\n4 two\n5 one");
    let again = text::write(&text::read(again.as_bytes()).unwrap().song, None, None).unwrap();
    assert_eq!(again.matches("\npattern ").count(), 2, "{again}");
    assert!(again.ends_with("\norder\n1  bar1\n2  bar2\n3  bar1\n4  bar2\n5  bar1\n"), "{again}");

    // All eight lanes have a note: they are not named behind the pattern. A
    // column is as wide as its longest cell.
    let all: Vec<_> = (0..8).map(|lane| (2, lane, if lane == 3 { "S01" } else { "C4/1~10" })).collect();
    let all = text::read(self::song(&[pattern("all", 8, &all)], "1 all").as_bytes()).unwrap().song;
    let dots = ".        .        .        .      .        .        .        .";
    let names = "#   Kick     Snare    Hats     Break  Sub      Reese    Keys     Air";
    let cells = "02  C4/1~10  C4/1~10  C4/1~10  S01    C4/1~10  C4/1~10  C4/1~10  C4/1~10";
    let all = text::write(&all, None, None).unwrap();
    let rows = rows(&[cells], dots);
    assert_eq!(all, format!("isobront-song 1\ntempo 120\n\npattern bar1\n{names}\n{rows}\norder\n1  bar1\n"));
}

#[test]
fn every_song_that_the_text_takes_comes_back() {
    let (mut dice, mut taken) = (Dice(2), 0);
    for _ in 0..500 {
        let (text, ..) = dice.song();
        let Ok(read) = text::read(text.as_bytes()) else { continue };
        let written = text::write(&read.song, None, None).unwrap();
        let again = text::read(written.as_bytes()).unwrap();
        assert_eq!(again.song, read.song, "{text}\n{written}");
        assert_eq!(text::write(&again.song, None, None), Ok(written));
        taken += 1;
    }
    assert!(taken >= 50, "{taken} taken");
}

#[test]
fn what_the_text_cannot_hold_is_refused_with_its_place() {
    let note = |start, channel, key| Note { start, channel, key, velocity: 100, length: 5 };
    let refused = |bars, add: Vec<Note>| {
        let mut engine = Engine::new(16);
        for change in [SongCommand::Bars { bars }, SongCommand::Notes { remove: vec![], add }] {
            engine.command(Command::Song(change), Duration::ZERO).unwrap();
        }
        text::write(&engine.state().session.song, None, None).unwrap_err()
    };
    let chord = |start, channel| [note(start, channel, 60), note(start, channel, 64)];
    let multi = |places: &str| {
        format!(
            "Cells that the Tracker shows as MULTI cannot be written as text: {places}. Edit their notes in Arrange."
        )
    };
    assert_eq!(refused(4, chord(6, 6).into()), multi("Keys in bar 1, row 02"));
    // By their time and then by their lane, however many notes are in one.
    let mut two = [chord(582, 7), chord(576, 7), chord(6, 6)].concat();
    two.extend([note(576, 0, 60), note(576, 0, 62), note(576, 0, 64), note(12, 0, 60)]);
    let places = "Keys in bar 1, row 02; Kick in bar 7, row 01; Air in bar 7, row 01; Air in bar 7, row 02";
    assert_eq!(refused(8, two), multi(places));
    let chords = |count| (0..count).flat_map(|n| chord(n * 6, 6)).collect::<Vec<_>>();
    let place = |n: usize| format!("Keys in bar {}, row {:02}", n / 16 + 1, n % 16 + 1);
    let places = (0..20).map(place).collect::<Vec<_>>().join("; ");
    assert_eq!(refused(4, chords(20)), multi(&places));
    assert_eq!(refused(4, chords(25)), multi(&format!("{places}; and 5 more")));

    let far = "cannot be written as text.";
    assert_eq!(
        refused(4, vec![note(0, 0, 60), note(102, 12, 60)]),
        format!(
            "1 note on channels 9 to 16 {far} It is in bar 2 on channel 13. Move it into lanes 1 to 8 in Arrange."
        )
    );
    assert_eq!(
        refused(4, vec![note(0, 0, 60), note(300, 8, 60), note(102, 12, 60), note(102, 15, 60)]),
        format!(
            "3 notes on channels 9 to 16 {far} The first is in bar 2 on channel 13. Move them into lanes 1 to 8 in Arrange."
        )
    );
    assert_eq!(
        refused(129, vec![note(0, 0, 60)]),
        "The Atari opens songs of up to 128 bars. This one has 129."
    );
    assert_eq!(
        text::write(&Song::default(), None, None),
        Err("The song has no note on lanes 1 to 8.".into())
    );
}
