# Tracker Songs as Text Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking. Every task also needs the sections "The text form", "The faults" and "Commands and exit codes".

**Goal:** An AI agent or a person writes a whole Tracker song as one text file, and commands of `isobront-tracker` say what is wrong in which line, make the song file, and put the song into the library with its kit.

**Architecture:** The new module `text` of the crate `isobront-tracker` reads and writes the text form. It makes notes with the page's `Step::strikes` and reads songs with the page's `Pattern::read`, and a test lets the page write the same songs, so the text and the page cannot disagree. The commands are a module of the program, `tools`. `isobront-tracker` gets the crate `isobront-link` for the library, the folder of the kits and the rule for names.

**Tech Stack:** Rust 1.99 (pinned), clap 4, serde_json, the crates `isobront-engine`, `isobront-link`, `isobront-tracker`, `isobront`. No new external crate.

**Spec:** `docs/superpowers/specs/2026-12-27-tracker-songs-agents-contest-design.md`, Part 2: the commands `guide`, `text`, `check`, `build`, `save`, and `export` and `play` with the text form. The commands `kit` and `report` are the plan "Tracker Kit and Report", which is built second because it uses the text form, the way a song is opened and the exit codes of this one.

## Global Constraints

- No new external crate, no `unsafe`. The build is offline (`cargo ... --offline`).
- Never change `linux/Cargo.toml`, `linux/crates/isobront-engine/tests/model.rs`, `linux/crates/isobront-engine/tests/common/mod.rs`, `proofs.json`. Never set `PROOFGATE_RULES_OK`.
- No expected value of a committed test changes.
- `isobront-tracker` depends on `isobront-link` from Task 2 on: one line in `linux/crates/isobront-tracker/Cargo.toml` (`isobront-link.workspace = true`; the workspace names that path already) and one line in `linux/Cargo.lock` (`"isobront-link",` in the entry of `isobront-tracker`). `isobront-link` depends on `isobront-proto`, `isobront-engine`, `midir`, `hidapi`, `serde` and `serde_json`, all in the lock file, and not on `isobront-tracker`: there is no circle and nothing to fetch. The program `isobront-tracker` links the libraries for HID and MIDI from then on, and opens no device with them. Both lines are committed, because `install.sh` builds with `--locked`.
- `isobront-engine` is not changed. A song is made through its public `Deserialize`, which checks the bars, the tempo, and that every event is valid, inside the song and in order.
- A test opens no real device and plays no sound. A test that starts the program gives it its own folders (`HOME`, `ISOBRONT_DATA_DIR`, `ISOBRONT_KITS_DIR`, `XDG_RUNTIME_DIR`) and its own `ALSA_CONFIG_PATH`, in which only the PCM `null` exists, as `tests/live.rs` does.
- A new test is seen failing first. Every new line is broken on purpose on a copy of the repository, and a test must notice.
- Done means the seven gates pass on the final tree: `cargo fmt --check`; clippy with 0 warnings; `cargo test --offline --no-fail-fast -p isobront-proto -p isobront-engine -p isobront-link -p isobront-tracker -p isobrontctl`; the same with `-p isobront --lib --test window --test tracker` and with `-p isobront --bin isobront`; `python3 conformance/build.py --check`; `proofgate check` with exit 0.
- The repository is public. Test songs and kits have neutral names ("Night", "Bright", "Soft"). Nothing from a real kits folder.
- Documents and messages have no em dash. Commits are signed as `Phoenix Agent (music)`, files are staged by name, nobody pushes.
- On this node every build and test runs on processor socket 1, at low priority, with at most 4 heavy processes over all agents.
- From the spec: "each note is a cell that the page can edit"; "`text` refuses a song that has cells the page shows as MULTI, and names their places"; "A kit that cannot be found stops these commands with its name and the folder that was searched: they never go on with other sounds without a word. `check` only notes it"; "`save` does not replace a song that is in the library unless it is told to with an option".

## Review Focus

Conditions the spec implies and that are likely to meet a user, most likely first. Each has its test in the task named.

1. The answer of a model is not only the song: a sentence or a code fence stands before the first line. One fault, line 1, and nothing else. Task 2.
2. One mistake repeats in every row, for example rows numbered from 00. It is told once for each pattern. Task 2.
3. The text is long or absurd (`1-60000 beat`, hundreds of bad cells): the program stays small and quick and prints at most 50 faults and their number. Tasks 2 and 5.
4. A `--kit` folder is given relative to where the agent stands. The library must hold the whole path, because the window starts elsewhere. Task 7.
5. The agent runs `build` or `save` again and again on the same name: nothing is replaced without `--yes`, and the message names that option. Tasks 5 and 7.

## The text form

```
isobront-song 1
title Night bus
tempo 84
kit My Set / 01-Dark

pattern beat
#   Kick  Snare  Hats   Break  Sub    Reese  Keys  Air
01  C4    .      C4     .      F1~11  .      .     .
02  .     .      .      .      .      .      .     .
03  .     .      C4/70  S03    .      .      .     .
...
16  .     .      C4*3   R16+2  .      .      .     .

pattern pad lanes Keys Air
01  F3~90  C5~90
02  .      .
...

order
1-4  beat
5-8  beat+pad
9    .
```

(`...` stands for rows that this document leaves out. A real pattern has all 16.)

The file is UTF-8 text. A line ends with a line feed, with or without a carriage return. Words are parted by spaces or tabs. An empty line, and a line whose first character that is no space is `#`, are allowed everywhere and mean nothing. Lines are counted from 1, all of them. Every word of the form is written as it stands here, in small letters.

| Part | Rule |
|---|---|
| First line | `isobront-song 1`, before everything but empty lines and comments. The number is the version of the form. |
| `title TEXT` | At most once. The name under which `save` stores the song. The rest of the line without spaces at its ends, by the store's own rule for names: not empty, at most 60 bytes, no `/`, no control character, no dot in front. |
| `tempo N` | Exactly once. A whole number from 30 to 250 (`isobront_engine::TEMPI`). |
| `kit TEXT` | At most once. A name as the Kit list shows it (`Factory kit` is the built-in one), or a folder that begins at the root. Without this line: the built-in kit. |
| `pattern NAME` | One bar with all eight lanes. NAME: 1 to 24 letters, digits, `-` and `_` (ASCII), once in a song. |
| `pattern NAME lanes LANE ...` | One bar with these lanes only, in this order. The names are `Kick Snare Hats Break Sub Reese Keys Air`, each at most once. |
| Rows | The 16 lines below `pattern`: the number of the row, `01` to `16` as on the page (`1` is taken too), then one cell for each lane. All 16 rows are written, in order. |
| `order` | The last part, once. Each line: a bar `5` or bars `5-8`, then the patterns that play there with `+` between them (spaces around it are allowed), or `.` for empty bars. The first line begins with bar 1, each other line with the bar behind the line before. The last bar is the length of the song, at most 128. |
| Together in a bar | Patterns that play together must not both have a note in the same lane. An empty column does not count, so `beat+pad` above is allowed. |

`title`, `tempo`, `kit` and the patterns stand in any order before `order`.

A cell is `.` for nothing, or a key with options behind it and no space inside:

| Piece | Meaning | Range | Left out |
|---|---|---|---|
| key | `C4`, `F#3`, `Bb3`: what `isobront_engine::key_named` takes. C4 is key 60 | C-1 to G9 | not possible |
| slice | In the lane Break in place of a key: `S01` to `S16` forward (keys 60 to 75), `R01` to `R16` backwards (76 to 91), as the page names them. `S1` is taken too. Any other key is written by its name | | not possible |
| `/N` | velocity | 1 to 127 | 104 |
| `~N` | gate in ticks, 6 to a row, 24 to a beat | 1 to 95 | 5 |
| `+N` | delay in ticks | 0 to 5 | 0 |
| `*N` | hits in the row, a roll | 1 to 3 | 1 |

Options stand in any order, each at most once. The defaults are `Step::brush`, what one click on the page writes. A roll (`*2`, `*3`) takes no `~` and no `+`, because the page sets them itself.

`text` writes one form only: the head in the order of the example; one pattern for each different bar, named `barN` after the first bar that has it; `lanes` with the lanes that have a note, in the order of the page, and no `lanes` when all eight have one; the comment with the names of the lanes; a cell with only the options that differ from the defaults, in the order `/ ~ + *`; keys with sharps; each column as wide as its longest cell or name and two spaces, no spaces at the end of a line; equal bars that follow each other as one line of the order; one empty line before each pattern and before `order`.

**The same song.** `text SONG` followed by `build` gives the same tempo, the same number of bars, and on lanes 1 to 8 the same notes: start, length, key and velocity of each. Both built-in songs come back byte for byte. What the text cannot hold is never lost without a word:

- A bar with a cell that the page shows as MULTI (`Cell::Complex`), a note on channels 9 to 16, a song without a note, and a song that is too big for the Atari: `text` writes nothing and says why, with the places.
- Events that are no notes (mixer moves, program changes): they are left out, and `text` says how many on the error output.

## The faults

A fault is a line number and a sentence. All are sentences of the form below; the words in capitals are filled in. They are told in the order of the lines. The rules marked (song) are looked at only when no other fault is there.

| Where | Sentence |
|---|---|
| the first line that means something | `a song begins with the line "isobront-song 1".` Nothing below is read. |
| any line | `this line is not UTF-8 text.` Nothing below is read. |
| before `order` | `"WORD" begins no line of a song. The lines begin with title, tempo, kit, pattern and order.` |
| before `order` | `this row belongs to no pattern: a pattern has 16 rows, 01 to 16, below its line "pattern NAME".` For a line that begins with a digit. |
| title, tempo, kit | `this is the second line "WORD". The first is line N.` |
| `tempo` | `"TEXT" is no tempo. Write a whole number from 30 to 250.` |
| `title` | what `SongFiles::check_name` says |
| `kit` | `the line "kit" needs a name from the Kit list or a folder.` |
| the first line | `the song has no line "tempo N".` |
| the last line of the file | `the song has no "order". It says which patterns play in which bars.` |
| `pattern` | `"NAME" is no name for a pattern. Use 1 to 24 letters, digits, "-" and "_".` |
| `pattern` | `the pattern "NAME" is there already, in line N.` |
| `pattern` | `"WORD" is not understood here. Behind the name of a pattern stands nothing, or "lanes" and its lanes.` |
| `pattern` | `"WORD" is no lane. The lanes are Kick Snare Hats Break Sub Reese Keys Air.` Also with an empty WORD when `lanes` stands alone. |
| `pattern` | `the lane LANE is named twice.` |
| `pattern` | `the pattern "NAME" has N rows. It needs 16, from 01 to 16.` |
| a row | `this is row 05 of the pattern "NAME", and the line begins with "WORD". Rows go from 01 to 16.` Only the first such row of a pattern. |
| a row | `this row has N cells for the M lanes LANES. An empty cell is a dot.` |
| a cell | `LANE "CELL": "KEY" is no key. Keys are written like C4 or F#3, from C-1 to G9.` |
| a cell of Break | `Break "CELL": "KEY" is no slice. The slices are S01 to S16 forward and R01 to R16 backwards.` |
| a cell of Break | `Break "CELL": this key is the slice S01. Write S01.` For the name of a key from 60 to 91. |
| a cell | `LANE "CELL": the velocity goes from 1 to 127.` and in the same way `the gate goes from 1 to 95 ticks.`, `the delay goes from 0 to 5 ticks.`, `a roll has 1 to 3 hits.` Also when no number stands there. |
| a cell | `LANE "CELL": "/" stands twice.` |
| a cell | `LANE "CELL": a roll has no gate and no delay of its own.` |
| the order | `"WORD" is no bar. Write 5, or 5-8 for the first and the last.` |
| the order | `the next bar is N, and this line begins with M.` |
| the order | `a song has at most 128 bars.` |
| the order | `no pattern is named. Write names with "+" between them, or a dot for empty bars.` |
| the order | `there is no pattern "NAME". The patterns are NAMES.` |
| the order | `"A" and "B" both have notes in the lane LANE. Patterns that play together must not.` |
| the order | `"WORD" stands below "order". The order is the last part of a song.` For title, tempo, kit, pattern, order. Nothing below is read. |
| `order` | `the order names no bar.` |
| `order` (song) | `the song has no note.` |
| `order` (song) | `the song has N events, and the Tracker holds 4096. Each strike is two.` |
| a cell (song) | `LANE "CELL" in bar B: the gate is G ticks, and R are left in the song there.` |
| a cell (song) | `LANE "CELL" in bar B still sounds when KEY begins again in bar C, row 07. D ticks are between them.` With ` So also in N more bars.` when it is so in others. Each cell is told once. |

After a faulty line reading goes on, except where the table says so. A line that begins with title, tempo, kit, pattern or order ends the pattern above it; every other line there is a row. A pattern whose lanes are not understood has its rows counted and its cells not looked at. A pattern that is in no bar is no fault but a note: `the pattern "NAME" plays in no bar.`

## Commands and exit codes

SONG is `jungle`, `triphop`, a MIDI file (it begins with `MThd`) or a song text (everything else). FILE is a song text.

| Command | On the output | Files |
|---|---|---|
| `isobront-tracker guide` | the guide | |
| `isobront-tracker text SONG` | the song in the text form. The title and the kit of a text are kept; a MIDI file has neither, so there is no such line | |
| `isobront-tracker check FILE` | `Valid. 32 bars at 84 BPM, 912 of 4096 events.` and the notes, or the faults | |
| `isobront-tracker build FILE OUT.MID [--yes]` | `OUT.MID: 32 bars at 84 BPM, 912 of 4096 events.` | OUT.MID |
| `isobront-tracker save FILE [--name NAME] [--yes]` | `Saved PATH with the kit KIT.` | the song and its kit note in the library |
| `isobront-tracker export SONG FOLDER`, `play SONG` | as today | as today |

What was asked for is on the output, everything else on the error output. A fault is printed as `FILE:LINE: SENTENCE`, a note as `FILE:LINE: note: SENTENCE`. `check` prints its faults on the output, because they were asked for; the other commands print them on the error output. At most 50 faults are printed, then `50 of N faults are shown.`

| Code | Meaning |
|---|---|
| 0 | Done. For `check`: the song is valid. |
| 1 | Not done. `isobront-tracker: REASON` is on the error output. `build` and `save` wrote nothing, except where the message begins with "Saved". |
| 2 | The command line is not understood (clap). |
| 3 | The song text has faults. Nothing was written, and no output was opened. |

`--kit` wins over the line `kit`. It takes a folder as today, and also a name as the line `kit` takes it; a folder that is there is taken first. `export`, `play` and `save` stop with code 1 when the kit is not found or cannot be loaded. `check` and `build` need no sound: they print it as a note and go on.

---

### Task 1: A song text is read into a song

**Files:**
- Create: `linux/crates/isobront-tracker/src/text.rs`
- Modify: `linux/crates/isobront-tracker/src/lib.rs` (`pub mod text;`)
- Test: `linux/crates/isobront-tracker/tests/text.rs`

**Interfaces:**
- Consumes: `isobront_engine::{Event, Song, Note, TICKS_PER_BAR, key_named}`, `isobront_tracker::{LANES, Step}`, `Step::strikes`, `Step::brush`.
- Produces:

```rust
//! text.rs
/// What is wrong or to be noted, and in which line, counted from 1.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fault { pub line: usize, pub why: String }

/// A song as its text says it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Written {
    pub song: Song,
    pub title: Option<String>,
    /// The kit, and the line that names it.
    pub kit: Option<(usize, String)>,
    /// What is no fault and likely a mistake.
    pub notes: Vec<Fault>,
}

/// The song of a text, or every fault that was found, in the order of the lines.
pub fn read(text: &[u8]) -> Result<Written, Vec<Fault>>;
```

This task reads a text without faults. A text with a fault gives `Err` with at least one `Fault`; its sentence is the matter of Task 2.

- [ ] **Step 1: Write the failing tests**

```rust
/// A pattern of 16 rows. `head` stands behind "pattern ". `cells`: the row from 1, the place in
/// the row from 0, the cell. Every other cell is a dot.
fn pattern(head: &str, lanes: usize, cells: &[(usize, usize, &str)]) -> String;
/// "isobront-song 1", "tempo 120", the patterns, "order" and its lines, without empty lines.
/// So the first pattern stands in line 3 and its row N in line 3 + N; with one pattern, "order"
/// is line 20 and the first line of the order 21.
fn song(patterns: &[String], order: &str) -> String;
/// (start, length, key, velocity) of the notes of a lane.
fn notes(song: &Song, lane: u8) -> Vec<(u32, u32, u8, u8)>;

#[test]
fn a_text_is_the_song_that_it_says() {
    let beat = [(1, 0, "C4"), (1, 4, "F1/90~11"), (3, 3, "R16+2"), (5, 2, "C4/70*3"), (16, 3, "S01"), (6, 2, "C4*2")];
    let pad = [(1, 0, "F3~90"), (1, 1, "c5~90")];
    let text = song(&[pattern("beat", 8, &beat), pattern("pad lanes Keys Air", 2, &pad)], "1-2 beat\n3 .\n4 beat + pad");
    let read = text::read(text.as_bytes()).unwrap();
    assert_eq!((read.song.bars(), read.song.bpm()), (4, 120));
    assert_eq!((read.title, read.kit, read.notes), (None, None, vec![]));
    assert_eq!(notes(&read.song, 0), [(0, 5, 60, 104), (96, 5, 60, 104), (288, 5, 60, 104)]);
    assert_eq!(notes(&read.song, 4)[0], (0, 11, 29, 90));
    assert_eq!(notes(&read.song, 3)[..2], [(14, 5, 91, 104), (90, 5, 60, 104)]);
    let roll = [(24, 1, 60, 70), (26, 1, 60, 70), (28, 1, 60, 70), (30, 2, 60, 104), (33, 2, 60, 104)];
    assert_eq!(notes(&read.song, 2)[..5], roll);
    assert!(read.song.is_bar_empty(2));
    assert_eq!((notes(&read.song, 6), notes(&read.song, 7)), (vec![(288, 90, 53, 104)], vec![(288, 90, 72, 104)]));
    // The page can edit every cell of it.
    let cells = (0..4).flat_map(|bar| Pattern::read(&read.song, bar).steps.into_iter().flatten());
    assert!(cells.into_iter().all(|cell| cell != Cell::Complex));
}

#[test]
fn a_cell_without_options_is_what_one_click_writes() {
    // the keys C4 C4 C4 S01 F1 F2 F3 F4 in row 1 of the eight lanes:
    // Pattern::read(song, 0).steps[0][lane] == Cell::Hit(Step::brush(lane)) for each lane
}

#[test]
fn comments_empty_lines_tabs_and_line_ends_change_nothing() {
    // one song with title, tempo and kit; the same text with comments and empty lines before the
    // first line, inside a pattern and inside the order, with tabs, with "\r\n", with the lines
    // title, tempo and kit between two patterns, with "1" for "01", with "S1" for "S01", and with
    // the options of a cell in another order: read() gives the same song, title and kit. The
    // number of the kit's line is the one in that text.
}
```

- [ ] **Step 2: Run them and see each fail**

Run: `cargo test --offline -p isobront-tracker --test text`
Expected: does not compile (no module `text`). With `read` that gives `Err(vec![])`: all three fail at `unwrap()`.

- [ ] **Step 3: Implement `read` in `text.rs`**

Notes come from `Step::strikes`. The events are sorted by `(tick, status, key, velocity)`: at one tick the releases come first, and both by lane. That is the order of the built-in files. The song is `serde_json::from_value` of `{"bars", "bpm", "events"}`.

- [ ] **Step 4: Run the tests of the crate**

Run: `cargo test --offline -p isobront-tracker`
Expected: all pass.

- [ ] **Step 5: Commit** (`src/text.rs`, `src/lib.rs`, `tests/text.rs`): "Tracker: a song can be read from a text"

### Task 2: Every fault of a line is told with its line

**Files:**
- Modify: `linux/crates/isobront-tracker/src/text.rs`, `linux/crates/isobront-tracker/Cargo.toml`, `linux/Cargo.lock`
- Modify: `linux/crates/isobront-link/src/files.rs` (`Folder::file`, `SongFiles`)
- Test: `linux/crates/isobront-tracker/tests/text.rs`, `linux/crates/isobront-link/tests/files.rs`

**Interfaces:**
- Produces: the sentences of the table "The faults", all but those marked (song), and in `isobront-link`:

```rust
impl SongFiles {
    /// Why a song cannot be saved under this name, if so.
    pub fn check_name(name: &str) -> Result<(), String>;
}
```

`Folder::file` begins with the same function, so there is one rule. Its two sentences stay as they are.

- [ ] **Step 1: Write the failing tests**

```rust
// isobront-link/tests/files.rs
#[test]
fn a_name_is_checked_by_the_rule_that_saves() {
    // files: SongFiles in a temp folder
    for bad in ["", "..", ".hidden", "a/b", " a", "a\n", &"x".repeat(61)] {
        let why = SongFiles::check_name(bad).unwrap_err();
        assert_eq!(files.save(bad, &song(2, &[]), false), Err(why), "{bad:?}");
    }
    for good in ["Night bus", &"x".repeat(60), "a.b", "\u{e9}t\u{e9}"] {
        assert_eq!(SongFiles::check_name(good), Ok(()));
        files.save(good, &song(2, &[]), false).unwrap();
    }
}

// isobront-tracker/tests/text.rs
/// The faults of a text as (line, sentence).
fn faults(text: &str) -> Vec<(usize, String)>;

#[test]
fn a_cell_that_is_not_understood_is_told_with_what_is_allowed() {
    for (lane, cell, why) in [
        (2, "H4", "Hats \"H4\": \"H4\" is no key. Keys are written like C4 or F#3, from C-1 to G9."),
        (0, "S01", "Kick \"S01\": \"S01\" is no key. Keys are written like C4 or F#3, from C-1 to G9."),
        (3, "S17", "Break \"S17\": \"S17\" is no slice. The slices are S01 to S16 forward and R01 to R16 backwards."),
        (3, "E5/90", "Break \"E5/90\": this key is the slice R01. Write R01."),
        (2, "C4/200", "Hats \"C4/200\": the velocity goes from 1 to 127."),
        (2, "C4/", "Hats \"C4/\": the velocity goes from 1 to 127."),
        (4, "F1~96", "Sub \"F1~96\": the gate goes from 1 to 95 ticks."),
        (4, "F1+6", "Sub \"F1+6\": the delay goes from 0 to 5 ticks."),
        (2, "C4*4", "Hats \"C4*4\": a roll has 1 to 3 hits."),
        (2, "C4/90/80", "Hats \"C4/90/80\": \"/\" stands twice."),
        (2, "C4*2~3", "Hats \"C4*2~3\": a roll has no gate and no delay of its own."),
    ] {
        let text = song(&[pattern("a", 8, &[(5, lane, cell)])], "1 a");
        assert_eq!(faults(&text), [(8, why.to_owned())]);
    }
    // A key of the lane Break that is no slice is taken by its name: C3 is key 48.
    assert!(faults(&song(&[pattern("a", 8, &[(1, 3, "C3")])], "1 a")).is_empty());
}

#[test]
fn the_text_takes_the_numbers_that_the_page_takes() {
    // for each option and each number from 0 to 200: read() takes the cell just when
    // Step { .. }.strikes(0, 0) is Ok; the song is long enough for every gate
}

#[test]
fn every_fault_of_a_line_has_its_sentence() {
    // One case for each line of the table "The faults" that is not a cell and not marked (song):
    // the text, the line, the whole sentence. Among them: a title "a/b"; a tempo "84.5" and "300";
    // "lanes" alone; a lane "Bass"; a pattern with 12 rows, told at its line "pattern"; a 17th
    // row; 7 cells for 8 lanes; an order that begins with 2; "8-5"; "1-129" and "1-60000";
    // "beat+pda"; two patterns with a note in Keys; a line "tempo 90" below "order"; no tempo;
    // no order; an order without a line.
}

#[test]
fn an_answer_that_is_not_only_a_song_has_one_fault() {
    let good = song(&[pattern("a", 8, &[(1, 0, "C4")])], "1 a");
    let begins = "a song begins with the line \"isobront-song 1\".".to_owned();
    for (text, line) in [
        (format!("Here is the song:\n{good}"), 1),
        (format!("\n```\n{good}```\n"), 2),
        (good.replace("song 1", "song 2"), 1),
        (String::new(), 1),
    ] {
        assert_eq!(faults(&text), [(line, begins.clone())]);
    }
    // bytes: the song with 0xff in line 9: one fault, line 9, "this line is not UTF-8 text."
}

#[test]
fn a_mistake_in_every_row_is_told_once_and_other_faults_are_still_found() {
    // pattern "a" with rows 00 to 15 and the cell "H4" in the third of them; pattern "b" the same:
    // the faults are the first row of a, the cell of a, the first row of b, the cell of b
    // (lines 4, 6, 21, 23), and nothing about the order
}

#[test]
fn a_pattern_that_plays_in_no_bar_is_noted() {
    // patterns "a" and "b", order "1 a": Ok, notes == [Fault { line: 20, why: the sentence for "b" }]
}
```

- [ ] **Step 2: Run them and see each fail**

Run: `cargo test --offline -p isobront-link --test files -- a_name_is` and `cargo test --offline -p isobront-tracker --test text`
Expected: the first does not compile (no `check_name`). The others fail at the first sentence they compare.

- [ ] **Step 3: Implement `check_name`, add `isobront-link.workspace = true` to `isobront-tracker/Cargo.toml`, and tell the faults in `read`**

- [ ] **Step 4: Run the tests of both crates and look at the lock file**

Run: `cargo test --offline -p isobront-link -p isobront-tracker`, then `cargo build --offline --locked -p isobront-tracker`, then `git diff linux/Cargo.lock`
Expected: all pass; the build ends with 0; the lock file has one more line, ` "isobront-link",`, and no other change.

- [ ] **Step 5: Commit** (`text.rs`, `Cargo.toml` of the crate, `Cargo.lock`, `files.rs`, both test files): "Tracker: a song text says what is wrong in which line"

### Task 3: The rules of the whole song are the page's

**Files:**
- Modify: `linux/crates/isobront-tracker/src/text.rs`
- Test: `linux/crates/isobront-tracker/tests/text.rs`

**Interfaces:**
- Consumes: `isobront_tracker::edit`, `isobront_engine::{Engine, Command, SongCommand}` in the test only.
- Produces: the sentences marked (song).

A note may end at the tick where the same key begins again; it may not end later. The page takes such notes when they are written from the first row to the last, and Trip hop 84 has 104 of them. A note must end before the last tick of the song is over: start + gate is at most the end of the song minus 1. A note of another key may be cut by the next note of its lane.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn a_gate_that_is_too_long_is_told_with_the_ticks_there_are() {
    let air = |row, cell| song(&[pattern("a lanes Air", 1, &[(row, 0, cell)])], "1-2 a");
    assert!(faults(&air(1, "F4~95")).is_empty());
    let why = "Air \"F4~95\" in bar 2: the gate is 95 ticks, and 89 are left in the song there.";
    assert_eq!(faults(&air(2, "F4~95")), [(5, why.to_owned())]);
    assert!(faults(&air(2, "F4~89")).is_empty());
    // the last tick: "F4~1+5" in row 16 has 0 ticks left

    let sub = |cells: &[(usize, usize, &str)]| song(&[pattern("a lanes Sub", 1, cells)], "1-4 a");
    let why = "Sub \"F1~37\" in bar 1 still sounds when F1 begins again in bar 1, row 07. \
               36 ticks are between them. So also in 3 more bars.";
    assert_eq!(faults(&sub(&[(1, 0, "F1~37"), (7, 0, "F1")])), [(4, why.to_owned())]);
    assert!(faults(&sub(&[(1, 0, "F1~36"), (7, 0, "F1")])).is_empty());
    assert!(faults(&sub(&[(1, 0, "F1~60"), (7, 0, "C2")])).is_empty());
    // over the bar line, order "1-2 a\n3 .": "F1~7" in row 16 and "F1" in row 1: bar 1 names
    // bar 2, row 01, and 6 ticks
}

#[test]
fn a_song_that_is_too_big_or_empty_is_told_at_its_order() {
    // all 8 lanes full in 16 rows: "1-16 a" (4096 events) is valid; "1-17 a": line 20,
    // "the song has 4352 events, and the Tracker holds 4096. Each strike is two."
    // one cell: "1-128 a" is valid; "1-4 .": line 20, "the song has no note."
}

#[test]
fn the_text_and_the_page_take_the_same_songs() {
    let (mut taken, mut refused) = (0, 0);
    let mut dice = Dice(1);                       // a small generator with a fixed start
    for _ in 0..400 {
        // 1 to 3 bars, each with a pattern of its own; in Kick, Break and Sub about every third
        // cell is full, with one of 3 keys, any velocity, a gate of 1 to 95 (most under 12), a
        // delay of 0 to 5 or a roll; at least one is full. `steps`: (bar, row, lane, Step) in the
        // order of time.
        let (text, bars, steps) = dice.song();
        // Engine::new(16), Bars, Tempo, then edit() and the command for each step
        let page: Result<Song, String> = by_the_page(bars, &steps);
        match (text::read(text.as_bytes()), page) {
            (Ok(read), Ok(page)) => {
                (0..8).for_each(|lane| assert_eq!(notes(&read.song, lane), notes(&page, lane), "{text}"));
                taken += 1;
            }
            (Err(_), Err(_)) => refused += 1,
            (read, page) => panic!("{text}\n{read:?}\n{page:?}"),
        }
    }
    assert!(taken >= 50 && refused >= 50, "{taken} taken, {refused} refused");
}
```

- [ ] **Step 2: Run them and see each fail**

Run: `cargo test --offline -p isobront-tracker --test text`
Expected: the first two fail because no fault is told; the third stops at a song that the page refuses.

- [ ] **Step 3: Implement the four rules**

The bars of the order are laid out with the line and the cell of each note. For each lane and key the notes are compared in the order of time with the next one.

- [ ] **Step 4: Run the tests of the crate**

Run: `cargo test --offline -p isobront-tracker`
Expected: all pass.

- [ ] **Step 5: Commit** (`text.rs`, `tests/text.rs`): "Tracker: a song text is checked by the rules of the page"

### Task 4: A song is written as text

**Files:**
- Modify: `linux/crates/isobront-tracker/src/text.rs`
- Test: `linux/crates/isobront-tracker/tests/text.rs`

**Interfaces:**
- Consumes: `Pattern::read`, `Song::too_big_for_atari`, `key_name`.
- Produces:

```rust
/// The song in the text form. An error says what the text cannot hold, and where.
pub fn write(song: &Song, title: Option<&str>, kit: Option<&str>) -> Result<String>;
```

The refusals: what `too_big_for_atari` says; `The song has no note on lanes 1 to 8.`; `N notes on channels 9 to 16 cannot be written as text. The first is in bar 2 on channel 13. Move them into lanes 1 to 8 in Arrange.`; `Cells that the Tracker shows as MULTI cannot be written as text: Keys in bar 1, row 02; Air in bar 7, row 01. Edit their notes in Arrange.` At most 20 places are named, then `; and N more`.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn the_built_in_songs_come_back_byte_for_byte() {
    for bytes in [JUNGLE, TRIP_HOP] {
        let song = Song::from_midi(bytes).unwrap().song;
        let text = text::write(&song, Some("Night"), Some("My Set / 01-Dark")).unwrap();
        let read = text::read(text.as_bytes()).unwrap();
        assert_eq!(read.song.to_midi(), bytes);
        assert_eq!((read.title.as_deref(), read.kit, read.notes), (Some("Night"), Some((4, "My Set / 01-Dark".to_owned())), vec![]));
        assert_eq!(text::write(&read.song, Some("Night"), Some("My Set / 01-Dark")), Ok(text));
    }
}

#[test]
fn a_song_is_written_in_one_form() {
    // Bars 1 and 2: Kick C4 in row 1, Hats C4/70*3 in row 5. Bar 3 is empty. Bar 4: Break R16+2
    // in row 3, Sub Db2/90~11 in row 1. Tempo 84. The whole text, compared as one string:
    let rows = |first: &str| /* the other rows, dots at the places of `first` */;
    // isobront-song 1
    // tempo 84
    //
    // pattern bar1 lanes Kick Hats
    // #   Kick  Hats
    // 01  C4    .
    // 02  .     .
    // ...
    // 05  .     C4/70*3
    // ...
    //
    // pattern bar4 lanes Break Sub
    // #   Break  Sub
    // 01  .      C#2/90~11
    // 02  .      .
    // 03  R16+2  .
    // ...
    //
    // order
    // 1-2  bar1
    // 3    .
    // 4    bar4
}

#[test]
fn every_song_that_the_text_takes_comes_back() {
    // the songs of Dice of Task 3 that are taken: read(write(song)).song == song, and
    // write() of that gives the same text
}

#[test]
fn what_the_text_cannot_hold_is_refused_with_its_place() {
    // made through the engine as in tests/music.rs: a chord in Keys, bar 1, row 02; a note on
    // channel 13 in bar 2; 129 bars; no note at all: each gives the sentence above, whole.
    // 25 chords: 20 places and "; and 5 more"
}
```

- [ ] **Step 2: Run them and see each fail**

Run: `cargo test --offline -p isobront-tracker --test text -- built_in written_in comes_back cannot_hold`
Expected: does not compile (no `write`). With `write` that gives an empty text: each fails at its first comparison.

- [ ] **Step 3: Implement `write`**

- [ ] **Step 4: Run the tests of the crate**

Run: `cargo test --offline -p isobront-tracker`
Expected: all pass.

- [ ] **Step 5: Commit** (`text.rs`, `tests/text.rs`): "Tracker: a song can be written as text and comes back the same"

### Task 5: The commands `text`, `check` and `build`, and the text form in `export` and `play`

**Files:**
- Create: `linux/crates/isobront-tracker/src/tools.rs` (a module of the program)
- Modify: `linux/crates/isobront-tracker/src/main.rs`
- Test: `linux/crates/isobront-tracker/tests/tools.rs`

**Interfaces:**
- Consumes: `text::{read, write, Fault}`.
- Produces, in the program:

```rust
//! tools.rs
/// Why a command ends early.
pub enum Stop { Why(String), Faults(Vec<String>) }          // code 1, code 3
impl From<String> for Stop { .. }

/// A song in any form, with what its text says beside the notes.
pub struct Opened { pub song: Song, pub title: Option<String>, pub kit: Option<(usize, String)>, pub notes: Vec<Fault> }

/// `jungle`, `triphop`, a MIDI file or a song text.
pub fn open(name: &str) -> Result<Opened, Stop>;
/// A song text and nothing else.
pub fn open_text(file: &str) -> Result<Opened, Stop>;
/// To the output. A reader that has seen enough ends nothing with an error.
pub fn say(text: &str) -> Result<(), Stop>;
```

`main` gives the codes of the table. A file is read up to 4 MiB as today; a longer one is `FILE is longer than 4 MiB.` `build` makes OUT with `create_new`, and with `--yes` replaces it; without, `OUT is there already. Add --yes to replace it.` What a MIDI file has differently is printed as today (`MIDI import: ...`). `text` prints `N events that are no notes are left out of the text.` on the error output when there are any.

- [ ] **Step 1: Write the failing tests**

```rust
/// A folder for one test, in which the program finds its home, library, kits and an ALSA
/// configuration with the PCM `null` alone.
struct Desk { dir: PathBuf }
impl Desk {
    fn run(&self, args: &[&str]) -> (i32, String, String);      // code, output, error output
    fn write(&self, name: &str, text: &str) -> String;          // the path of the file
}

#[test]
fn check_says_valid_or_every_fault_with_file_and_line() {
    let (code, out, err) = desk.run(&["check", &good]);
    assert_eq!((code, out.as_str(), err.as_str()), (0, "Valid. 4 bars at 120 BPM, 8 of 4096 events.\n", ""));
    // two bad cells, in lines 5 and 7
    let (code, out, err) = desk.run(&["check", &bad]);
    assert_eq!((code, out.lines().count(), err.as_str()), (3, 2, ""));
    assert!(out.starts_with(&format!("{bad}:5: Kick \"H4\": ")));
    // a pattern in no bar: code 0, "Valid. ..." and "FILE:20: note: the pattern "b" plays in no bar."
    // no such file: code 1, "isobront-tracker: " with the path on the error output
    // "check" without a file: code 2
}

#[test]
fn at_most_fifty_faults_are_printed() {
    // 60 bad cells: 51 lines, the last one "50 of 60 faults are shown."
}

#[test]
fn build_makes_the_file_that_the_tracker_opens_and_replaces_nothing() {
    // build GOOD song.mid: code 0, "PATH: 4 bars at 120 BPM, 8 of 4096 events."; the file is
    //   text::read(..).song.to_midi(), and Song::from_midi says `own`
    // again: code 1, "--yes" in the message, the file as it was (another text, so that it differs)
    // again with --yes: code 0, the new song
    // a faulty text with --yes: code 3, the faults on the error output, the file as it was
    // OUT in a folder that is not there: code 1 with the path
}

#[test]
fn text_takes_every_form_of_a_song() {
    let (code, out, _) = desk.run(&["text", "jungle"]);
    assert_eq!((code, text::read(out.as_bytes()).unwrap().song.to_midi()), (0, JUNGLE.to_vec()));
    // a MIDI file: the same as text::write(song, None, None)
    // a text with a title and a kit: both are in the output, and so is the song
    // a MIDI file with one controller: code 0, "1 events that are no notes are left out" on the
    //   error output; a MIDI file with a chord: code 1, nothing on the output, "MULTI" in the message
}

#[test]
fn export_and_play_take_a_song_text() {
    // export GOOD folder: code 0; folder/SONG1.MID is what build makes
    // play GOOD --device null: code 0
    // export BAD folder and play BAD --device null: code 3, the faults on the error output, and
    //   there is no folder
}

#[test]
fn a_reader_that_has_seen_enough_is_no_error() {
    // "text triphop" with the output closed at once (it is longer than a pipe holds):
    // the error output is empty, and the code is 0
}
```

- [ ] **Step 2: Run them and see each fail**

Run: `cargo test --offline -p isobront-tracker --test tools`
Expected: each fails with code 2 in the place of its own, because clap does not know the commands, or takes the text for a MIDI file with code 1 ("This is not a MIDI file.").

- [ ] **Step 3: Implement `tools.rs`, and let `export` and `play` open their song with `open`**

- [ ] **Step 4: Run the tests of the crate**

Run: `cargo test --offline -p isobront-tracker`
Expected: all pass.

- [ ] **Step 5: Commit** (`tools.rs`, `main.rs`, `tests/tools.rs`): "isobront-tracker: text, check and build, and songs as text in export and play"

### Task 6: The kit that a song text names

**Files:**
- Modify: `linux/crates/isobront-tracker/src/kit.rs`, `linux/crates/isobront-tracker/src/lib.rs`, `linux/crates/isobront-tracker/src/tools.rs`, `linux/crates/isobront-tracker/src/main.rs`
- Modify: `linux/crates/isobront/src/tracker/kits.rs` (its constant `FACTORY` becomes the shared one)
- Test: `linux/crates/isobront-tracker/tests/kits.rs`, `linux/crates/isobront-tracker/tests/tools.rs`

**Interfaces:**
- Consumes: `kit_folders`, `Kit::load`, `isobront_link::kits_folder()`.
- Produces:

```rust
// kit.rs, exported by the crate
/// The name that the Kit list has for the built-in sounds.
pub const FACTORY_KIT: &str = "Factory kit";
/// The folder of the kit with this name: a line of the Kit list for `root`, or a folder that
/// begins at the root. `Ok(None)`: the built-in kit.
pub fn kit_named(root: Option<&Path>, name: &str) -> Result<Option<PathBuf>>;

// tools.rs
/// The kit of a song: `--kit`, else the line of its text, else the built-in one. With its name.
pub struct Chosen { pub name: String, pub folder: Option<PathBuf>, pub kit: Kit }
pub fn choose(asked: Option<&Path>, line: Option<&str>) -> Result<Chosen, String>;
```

A name must be the same as in the list, letter for letter. The folder of `--kit` is made absolute with `std::path::absolute`. The sentences: `The kit "NAME" is not in ROOT.`; for a folder `The kit "FOLDER" is not there.`; without a kits folder `The kit "NAME" cannot be looked for: HOME is not set.`; for a kit that cannot be loaded `The kit "NAME" was not loaded. REASON` with the reason of `Kit::load`.

- [ ] **Step 1: Write the failing tests**

```rust
// tests/kits.rs
#[test]
fn a_kit_is_found_by_the_name_in_the_list() {
    // root: "Night Set/01-High", "Flat"
    assert_eq!(kit_named(Some(&root), "Night Set / 01-High"), Ok(Some(root.join("Night Set/01-High"))));
    assert_eq!(kit_named(Some(&root), root.join("Flat").to_str().unwrap()), Ok(Some(root.join("Flat"))));
    assert_eq!((kit_named(Some(&root), FACTORY_KIT), kit_named(None, FACTORY_KIT)), (Ok(None), Ok(None)));
    for name in ["01-High", "flat", "Night Set/01-High", "Night Set", "./Flat"] {
        assert_eq!(kit_named(Some(&root), name), Err(format!("The kit \"{name}\" is not in {}.", root.display())));
    }
    // "/no/such" and None as root: the two other sentences
}

// tests/tools.rs; the kits "Bright" (01.wav only) and "Soft" (02.wav only) are in the kits folder
#[test]
fn export_takes_the_kit_of_the_text_unless_another_is_asked_for() {
    // voices(folder): "voices" of folder/session.json
    // text with "kit Bright": voices[..2] == ["01.wav", "Studio Snare"]
    // the same with --kit FOLDER of Soft, and with --kit Soft: ["Studio Kick", "02.wav"]
    // the same with --kit "Factory kit", and a text without the line: ["Studio Kick", "Studio Snare"]
}

#[test]
fn a_kit_that_is_not_there_stops_what_needs_its_sounds() {
    // text with "kit Gone" in line 3:
    // export and play --device null: code 1, `The kit "Gone" is not in KITS.` on the error
    //   output, no folder
    // check: code 0, "Valid. ..." and "FILE:3: note: The kit "Gone" is not in KITS."
    // build: code 0, that note on the error output, and the file is there
    // a folder without a sound: "was not loaded" and "No samples found"
}
```

- [ ] **Step 2: Run them and see each fail**

Run: `cargo test --offline -p isobront-tracker --test kits --test tools -- kit`
Expected: the first does not compile. With `kit_named` that gives `Ok(None)`: the first fails at its first name, the second at `voices` (the built-in sounds), the third at the code 0 of `export`.

- [ ] **Step 3: Implement `kit_named` and `choose`, use them in every command, and use `FACTORY_KIT` in the window**

- [ ] **Step 4: Run the tests of the crate and of the window's kits**

Run: `cargo test --offline -p isobront-tracker` and `cargo test --offline -p isobront --test tracker -- kit`
Expected: all pass.

- [ ] **Step 5: Commit** (`kit.rs`, `lib.rs`, `tools.rs`, `main.rs`, `isobront/src/tracker/kits.rs`, both test files): "isobront-tracker: a song text names its kit"

### Task 7: `save` puts the song into the library with its kit note

**Files:**
- Modify: `linux/crates/isobront-tracker/src/tools.rs`, `linux/crates/isobront-tracker/src/main.rs`
- Test: `linux/crates/isobront-tracker/tests/tools.rs`

**Interfaces:**
- Consumes: `isobront_link::{SongFiles, KitNote}`: `SongFiles::open()`, `holds`, `save(name, &song, false)`, `note_kit(name, Some(&note))`; `choose` (Task 6).
- Produces: the command `save FILE [--name NAME] [--yes]`.

The name is `--name`, else the title. The kit is loaded before anything is written. The song is saved, then the note: `KitNote::Folder` with the whole path, or `KitNote::BuiltIn`. Mixer moves are off, because the text has none. The sentences: `Saved PATH with the kit KIT.`; `The song has no name. Add a line "title NAME" or use --name NAME.`; `Another song is saved as NAME. Add --yes to replace it.` as `isobrontctl` says it; `Saved PATH. The kit of "NAME" is not noted: REASON` with code 1, the second half in the words of the store. A kit folder whose path is not one line of text cannot be noted, so it is refused before anything is written: `The folder of the kit is not one line of text, so the library cannot note it.`

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn save_puts_the_song_into_the_library_with_its_kit() {
    // library: SongFiles::at(desk.dir.join("data/songs"))
    // text with "title Night" and "kit Bright": code 0, the message names the path and the kit
    assert_eq!(library.load("Night").unwrap().0.song, text::read(text.as_bytes()).unwrap().song);
    assert_eq!(library.load("Night").unwrap().1, false);
    assert_eq!(library.kit("Night"), Ok(Some(KitNote::Folder(kits.join("Bright")))));
    // without a line "kit": KitNote::BuiltIn
    // --name Other: "Other" is there and "Night" as it was
    // --kit "Bright", run in the folder of the kits: KitNote::Folder(the whole path)
}

#[test]
fn save_replaces_nothing_without_a_yes() {
    // "Night" (4 bars) is in the library with the note Bright; a text "title Night" of 2 bars
    // without a kit: code 1, "Another song is saved as Night. Add --yes to replace it."; the song
    // has 4 bars and the note is as it was. With --yes: 2 bars, KitNote::BuiltIn, Night.bak
}

#[test]
fn save_writes_nothing_when_something_is_wrong() {
    // each: the code, a part of the message, and an empty library:
    // a faulty text: 3; no title and no --name: 1, "--name NAME"; --name a/b: 1, "cannot be the
    // name of a file"; "kit Gone": 1, "is not in"; --kit with a folder whose name holds a line
    // break: 1, "not one line of text"
}

#[test]
fn a_kit_that_cannot_be_noted_is_told_after_the_song_is_saved() {
    // a folder with the name Night.kit stands in the library: code 1, "Saved ", and "The kit of
    // "Night" is not noted:" in the message; the song is in the library
}
```

- [ ] **Step 2: Run them and see each fail**

Run: `cargo test --offline -p isobront-tracker --test tools -- save noted`
Expected: each fails with code 2, because clap does not know `save`.

- [ ] **Step 3: Implement `save`**

- [ ] **Step 4: Run the tests of the crate**

Run: `cargo test --offline -p isobront-tracker`
Expected: all pass.

- [ ] **Step 5: Commit** (`tools.rs`, `main.rs`, `tests/tools.rs`): "isobront-tracker: save puts a song text into the library"

### Task 8: The guide, the documents, the gates, the breaks, the install

**Files:**
- Create: `linux/crates/isobront-tracker/src/guide.md` (the program holds it with `include_str!`)
- Modify: `linux/crates/isobront-tracker/src/tools.rs`, `linux/crates/isobront-tracker/src/main.rs`
- Modify: `tracker/README.md` ("Move a song between machines", "Command line on Linux" and its gaps), `linux/GUIDE.md` (section 11, Files, and a pointer), `linux/README.md` (the table "Code")
- Test: `linux/crates/isobront-tracker/tests/tools.rs`

**Interfaces:**
- Produces: `isobront-tracker guide`, which Part 3 puts into every prompt of a contest.

The guide has these parts, in this order, and nothing else: what a song is (one bar is 16 rows of 6 ticks, 24 ticks a beat, 4/4, one tempo from 30 to 250, at most 128 bars and 4096 events, two for each strike); the eight lanes with the key of their original pitch (`Step::brush`), and how the sampler plays them (one voice a lane: a new note cuts the one before; another key plays the sample faster or slower, so it is also shorter or longer; a slice of the break keeps its pitch and ends with its gate or its slice; the mix has fixed places and a soft limiter); the text form, all of it; the commands of this program that need no sound device, with their exit codes; how a fault looks; one worked example. It gives facts and no advice on style. The example has at least 8 bars and shows each of these at least once: two patterns that play together, `lanes`, a velocity, a gate, a delay, a roll, a slice forward and one backwards, an empty bar, a comment.

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn the_guide_is_true_and_short() {
    let (code, guide, err) = desk.run(&["guide"]);
    assert_eq!((code, err.as_str()), (0, ""));
    // The example: the text between the only two lines "```" that has "isobront-song 1" first.
    let read = text::read(example.as_bytes()).unwrap();
    assert!(read.song.bars() >= 8 && read.notes.is_empty() && read.title.is_some());
    // In its cells: "/", "~", "+", "*", "S" and "R"; in its order: "+" and "."; a line "lanes".
    // Every command that `--help` names, but ports, play, listen and help, stands in the guide
    // as "isobront-tracker NAME".
    for (lane, name) in LANES.iter().enumerate() {
        let row = format!("| {name} | {} |", if lane == 3 { "S01".into() } else { key_name(ROOTS[lane]) });
        assert!(guide.contains(&row), "{row}");
    }
    for fact in ["30 to 250", "128 bars", "4096 events", "1 to 127", "1 to 95", "0 to 5", "1 to 3"] {
        assert!(guide.contains(fact), "{fact}");
    }
    assert!(guide.len() <= 16_000 && !guide.contains('\u{2014}'), "{}", guide.len());
}
```

- [ ] **Step 2: Run it and see it fail**

Run: `cargo test --offline -p isobront-tracker --test tools -- the_guide`
Expected: fails with code 2.

- [ ] **Step 3: Write the guide and the command, then the documents.** The documents say: a song can be a text file; the commands and the exit codes; that the library is the one of ARRANGE and `isobrontctl song`; that `export` and `play` take the kit of the text. The sentence "`isobront-tracker` takes its kit only from `--kit`" in `tracker/README.md` is no longer true and goes.
- [ ] **Step 4: Run the seven gates on the final tree** and note the counts and the clippy warnings (0).
- [ ] **Step 5: Break every new line on purpose on copies of the repository**, with the break runner of Part 1 as the model. Each break is noticed by a test, or the test is mended and the break run again.
- [ ] **Step 6: Have a second reader read the whole change** and mend what it finds, each fault seen failing in a test first. The reader also writes one song by the guide alone and passes on what was not clear.
- [ ] **Step 7: Commit the guide and the documents, build the release with `--locked`, back up the installed programs, install, and try the installed program:** `text jungle`, `check` and `build` of that text into a temporary folder, and `cmp` of the result with `tracker/JUNGLE.MID`.

## Decided in this plan

The most consequential first.

1. **Rows are numbered 01 to 16, slices S01 to S16 and R01 to R16, bars from 1.** The sketch of the spec has 00 to 15. The page shows 01 to 16, so a person at the page and an agent say the same number.
2. **Two patterns of a bar must not both have a note in a lane.** The spec says "share no lane", but in its sketch `beat` has all eight lanes and plays with `pad`. Counting notes makes the sketch valid.
3. **A song without a line `kit` is a song for the built-in kit,** and `save` notes that. The tools play it with those sounds, so the window should too.
4. **A note may end at the tick where the same key begins again.** The page takes it in the order of time, and Trip hop 84 has 104 such notes.
5. **The exit code for a faulty text is 3,** apart from 1 for everything else. The contest must tell a song that goes back for repair from a program that failed.
6. **`text` refuses notes that it cannot hold and only tells of other events.** Notes are the song. Mixer moves are not part of what an agent writes.
7. **`text` writes no title and no kit for a MIDI file.** The file holds neither, as the spec says, so the text does not guess.
8. **`--kit` takes a name of the Kit list too.** The brief of a contest names its kit so, and `kit --kit` of the second plan needs the same.
9. **`build` replaces no file without `--yes`,** as `save`. The option has the name that `isobrontctl song save` has.
10. **All 16 rows are written, also empty ones.** A model that loses a row is told so.
11. **`save` is a command of the crate `isobront-tracker`, which depends on `isobront-link` now.** The crate also needs the kits folder and the rule for names from there. The other way, a command of `isobrontctl`, would part the tools over two programs.
12. **Songs are made through `Deserialize` of `Song`.** It is the public way in, it checks the song, and it keeps the order of the events, which makes the built-in songs come back byte for byte. No change in `isobront-engine`.
13. **At most 50 faults are printed, and the rules of the whole song wait until every line is read well.** Both keep the answer to an agent short.
14. **A pattern in no bar is noted.** The spec wants a form that an agent "cannot get wrong without being told".
15. **`text` makes one pattern for each different bar and finds no layers.** It is the simplest true form. The built-in songs become texts of about 75 and 85 KB.
16. **The guide has at most 16,000 bytes,** because it goes into every prompt of a contest. That has room for `kit` and `report`, whose plan adds to it. It leaves out `play`, which needs a sound output.

## Gaps / not covered

- `kit` and `report` are the second plan. Until then the guide does not name them.
- Read, not run: that `cargo` adds only one line to `Cargo.lock`. Task 2 checks it.
- On the page a cell that ends where the same key begins again cannot be given another velocity: `edit` refuses it with "This key would overlap another note." That is so today for 104 cells of Trip hop 84, and this plan does not change it.
- No command lists the kits or the songs of the library.
- A window that has the replaced song open does not notice a `save --yes`.
- Whether the guide is enough for a model to write a valid song is tried by one reader in Task 8, not measured.
- The Atari program is not run with a built song. The files are of the kind it opens (`own`, 128 bars, 4096 events).
