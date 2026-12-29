# Songs on the Tracker Page Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A song is saved and opened by name on the Tracker page, and it comes back with the kit it was saved with.

**Architecture:** The song store (`SongFiles` in `isobront-link`) keeps a kit note in a file of its own beside each song. The engine's session tells when another song came. The window watches that on every page and loads the noted kit; it writes the note at every Save. The Tracker page gets a list of the songs, a name field and Save.

**Tech Stack:** Rust 1.99 (pinned), egui 0.38.1 with egui_kittest, the crates `isobront-engine`, `isobront-link`, `isobront`, `isobrontctl`. No new dependency.

**Spec:** `docs/superpowers/specs/2026-12-27-tracker-songs-agents-contest-design.md`, Part 1 and its six rules of the kit note.

## Global Constraints

- No new dependency, no `unsafe`. The build is offline.
- Never change `linux/Cargo.toml`, `linux/crates/isobront-engine/tests/model.rs`, `linux/crates/isobront-engine/tests/common/mod.rs`, `proofs.json`. Never set `PROOFGATE_RULES_OK`.
- No expected value of a committed test changes. The two buttons "Jungle 172" and "Trip hop 84" stay as they are: seven steps of committed tests use them.
- A test opens no real device. It uses the software models, the ALSA PCMs `null` and `file`, and its own folders (`ISOBRONT_DATA_DIR`, `ISOBRONT_CONFIG_DIR`, `ISOBRONT_KITS_DIR`, `XDG_RUNTIME_DIR`), as `alone()` in `isobront/tests/tracker.rs` sets them.
- A new test is seen failing first. Every new line is broken on purpose on a copy of the repository, and a test must notice.
- Done means the seven gates of the repository pass on the final tree: `cargo fmt --check`, clippy with 0 warnings, the three test suites, `python3 conformance/build.py --check`, `proofgate check` with exit 0.
- The repository is public. Test kits and songs have neutral names ("Bright", "Soft", "Night", "Plain"). No name from a real kits folder.
- Documents have no em dash. Commits are signed as `Phoenix Agent (music)`, files are staged by name, nobody pushes.
- On this node every build and test runs on processor socket 1, at low priority, with at most 4 heavy processes over all agents.
- From the spec: "The list and Save wait while the song plays, as the Kit list does." "Opening a song does not change the kit that is kept for the next start."

## Review Focus

Conditions the spec implies and that are likely to meet a user, most likely first. Each has its test in the task named.

1. A name that cannot be a file name is typed (empty, `a/b`, a leading dot, a space at the end): Save says why and writes nothing. Task 4.
2. The kit note of a song names a folder that is there but holds no sound, or the note itself cannot be read: the built-in sounds play and the page says why. Task 3.
3. The folder of the songs cannot be read or written: the page shows the reason where the list is, and the rest of the page works. Task 5.
4. The kit's folder has a path that is no text or holds a line break: the song is saved, the note is not, and Save says so. Tasks 1 and 4.
5. Two programs write the same song and its note at the same time: each file is whole afterwards. Task 1.

---

### Task 1: The store keeps a kit note beside a song

**Files:**
- Modify: `linux/crates/isobront-link/src/files.rs` (beside `MOVES`, and in `impl SongFiles`)
- Modify: `linux/crates/isobront-link/src/lib.rs` (export `KitNote`)
- Test: `linux/crates/isobront-link/tests/files.rs`

**Interfaces:**
- Produces:

```rust
/// The kit that a saved song was made with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KitNote { BuiltIn, Folder(PathBuf) }

impl SongFiles {
    /// Writes the note of the song NAME, or takes it away with `None`.
    pub fn note_kit(&self, name: &str, kit: Option<&KitNote>) -> Result<(), String>;
    /// The note of NAME. `Ok(None)`: the song has none.
    pub fn kit(&self, name: &str) -> Result<Option<KitNote>, String>;
    /// TO gets the note of FROM. Without FROM, or when FROM has none, TO has none after it.
    pub fn carry_kit(&self, from: Option<&str>, to: &str) -> Result<(), String>;
}
```

The note is the file `NAME.kit` beside `NAME.mid`. Its first line is `built-in` or `folder PATH`; a second line says in words what the file is. `SongFiles::save` does not touch it. `note_kit` takes the lock that `save` takes and writes with `put`. A path that is no text or holds a line break is refused with a reason and nothing is written.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn a_song_keeps_the_kit_it_was_saved_with() {
    // store in a temp folder; song "Night" saved with files.save("Night", &song(2, &[]), false)
    assert_eq!(files.kit("Night"), Ok(None));
    files.note_kit("Night", Some(&KitNote::Folder("/kits/Bright One".into()))).unwrap();
    assert_eq!(files.kit("Night"), Ok(Some(KitNote::Folder("/kits/Bright One".into()))));
    files.save("Night", &song(3, &[]), false).unwrap();          // a saver that knows no kit
    assert_eq!(files.kit("Night"), Ok(Some(KitNote::Folder("/kits/Bright One".into()))));
    assert_eq!(files.names(), Ok(vec!["Night".to_owned()]));       // the note is no song
    files.note_kit("Night", Some(&KitNote::BuiltIn)).unwrap();
    assert_eq!(files.kit("Night"), Ok(Some(KitNote::BuiltIn)));
    files.note_kit("Night", None).unwrap();
    assert_eq!(files.kit("Night"), Ok(None));
    files.note_kit("Night", None).unwrap();                        // twice is no fault
}

#[test]
fn the_kit_note_goes_with_a_song_to_a_new_name() {
    // "A" has Folder("/kits/Soft"), "Bare" has none, "B" has BuiltIn from a song it replaces
    files.carry_kit(Some("A"), "B").unwrap();
    assert_eq!(files.kit("B"), Ok(Some(KitNote::Folder("/kits/Soft".into()))));
    files.carry_kit(Some("Bare"), "B").unwrap();
    assert_eq!(files.kit("B"), Ok(None));
    files.note_kit("B", Some(&KitNote::BuiltIn)).unwrap();
    files.carry_kit(None, "B").unwrap();
    assert_eq!(files.kit("B"), Ok(None));
    files.carry_kit(Some("A"), "A").unwrap();                      // onto itself changes nothing
    assert_eq!(files.kit("A"), Ok(Some(KitNote::Folder("/kits/Soft".into()))));
}

#[test]
fn a_kit_note_that_cannot_be_written_or_read_says_so() {
    let bad = KitNote::Folder("/kits/two\nlines".into());
    assert!(files.note_kit("Night", Some(&bad)).unwrap_err().contains("Night"));
    assert_eq!(files.kit("Night"), Ok(None));                      // nothing was written
    // a path that is no text (OsString::from_vec(vec![b'/', 0xff])) is refused the same way
    assert!(files.note_kit("a/b", Some(&KitNote::BuiltIn)).is_err());
    fs::write(folder.join("Night.kit"), "what is this\n").unwrap();
    assert!(files.kit("Night").unwrap_err().contains("Night.kit"));
}

#[test]
fn a_song_and_its_kit_note_written_at_the_same_time_are_whole() {
    // as songs_saved_at_the_same_time_are_whole: threads call save() and note_kit() of one
    // name with two different kits; afterwards load() gives a song and kit() is one of the two
}
```

- [ ] **Step 2: Run them and see each fail**

Run: `cargo test --offline -p isobront-link --test files -- kit`
Expected: does not compile (`KitNote` is not there). After empty bodies that return `Ok(None)` and `Ok(())`: each of the four fails on its first assertion that needs the note.

- [ ] **Step 3: Implement `KitNote`, `note_kit`, `kit` and `carry_kit` in `files.rs`, and export `KitNote` from `lib.rs`**

- [ ] **Step 4: Run the tests of the crate**

Run: `cargo test --offline -p isobront-link`
Expected: all pass, the four new ones among them.

- [ ] **Step 5: Commit** (`isobront-link/src/files.rs`, `isobront-link/src/lib.rs`, `isobront-link/tests/files.rs`): "Songs: the store keeps the kit of a song in a note beside it"

### Task 2: The session tells when another song came

**Files:**
- Modify: `linux/crates/isobront-engine/src/state.rs` (`Session`)
- Modify: `linux/crates/isobront-engine/src/engine/sequencer.rs` (`replace_song`)
- Test: `linux/crates/isobront-engine/tests/song.rs`

**Interfaces:**
- Produces: `Session::since: u64`, with `#[serde(default)]`. It is 0 at the start and gets the session's new `revision` each time a song replaces the one before (`SongCommand::Open`, `SongCommand::New`). Nothing else changes it.

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn the_session_tells_when_another_song_came() {
    // b: the engine of the other tests in this file; since() reads b's state.session.since
    assert_eq!(since(&b), 0);
    song(&mut b, SongCommand::Open { name: Some("Night".into()), song: two_bars(), moves: false, confirmed: false }).unwrap();
    let first = since(&b);
    assert!(first > 0);
    // an edit, an undo and Saved { name: "Other", revision } do not count
    assert_eq!(since(&b), first);
    // a refused open (the song has unsaved edits, confirmed: false) does not count
    assert_eq!(since(&b), first);
    song(&mut b, SongCommand::New { confirmed: true }).unwrap();
    assert!(since(&b) > first);
}
```

- [ ] **Step 2: Run it and see it fail**

Run: `cargo test --offline -p isobront-engine --test song -- the_session_tells`
Expected: does not compile (no field `since`); with the field and no assignment it fails at `first > 0`.

- [ ] **Step 3: Add the field and set it in `replace_song`, where `seq.since` is set**

- [ ] **Step 4: Run the engine's tests and the proof gate**

Run: `cargo test --offline -p isobront-engine` and, from the repository root, `proofgate check`
Expected: all pass; `proofgate` ends with exit 0.

- [ ] **Step 5: Commit** (`state.rs`, `sequencer.rs`, `tests/song.rs`): "Engine: the session tells when another song came"

### Task 3: The window loads the kit of the song that came

**Files:**
- Modify: `linux/crates/isobront/src/tracker.rs` (`Tracker`, `init`, `follow`), `linux/crates/isobront/src/tracker/kits.rs`
- Modify: `linux/crates/isobront/src/console.rs` (hand the store to the Tracker where `Arrange::new(Ok(songs))` gets it)
- Test: `linux/crates/isobront/tests/tracker.rs`

**Interfaces:**
- Consumes: `SongFiles::kit`, `KitNote` (Task 1); `Session::since` (Task 2).
- Produces: `Tracker::songs_at(&mut self, files: Result<SongFiles, String>)`, called by the console with the store it gives ARRANGE. A private `Tracker::song_came(&mut self, session: &Session)`, called from `follow` on every page.

Behaviour: when `session.since` is another number than the last one seen and the song has a name, the note of that name decides. `Folder(path)`: `Kit::load(path)` and `play_kit(kit, Some(path))`. `BuiltIn`: `play_kit(Kit::default(), None)`. No note, or a song without a name: the kit stays. A note that cannot be read, or a kit that cannot be loaded: the built-in kit plays, and `Kits::not_loaded` gets "The kit of the song NAME was not loaded, so the built-in sounds play. REASON" (the notice on the other pages is the short one that exists). `deck.outputs.keep_kit` is not called: the kit of the next start stays. In a window whose Tracker is not set up (`self.kit` is `None`), the note waits and `init` applies it after `kept_kit`.

- [ ] **Step 1: Write the failing tests** (helpers that exist: `alone`, `file_and_null`, `Room::connected`, `Room::started`, `kit_at`, `strikes_as`, `settings`, `KIT`, `FACTORY_KIT`, `NOT_LOADED`, `room.bench.change`)

```rust
/// The store of a test: dir/private/songs.
fn library(dir: &Path) -> SongFiles;
/// A song of two bars saved as NAME with this note.
fn saved(dir: &Path, name: &str, kit: Option<KitNote>);
/// Opens it as `isobrontctl song open` does: through the engine, not through the page.
fn opened_from_outside(room: &mut Room, name: &str);

#[test]
fn a_song_brings_its_kit_whoever_opens_it() {
    // kits/Bright (period 100), kits/Soft (period 37); "Night" notes Bright, "Stock" notes
    // BuiltIn, "Plain" has no note; the settings keep Soft as the kit of the start
    opened_from_outside(&mut room, "Night");
    assert_eq!(room.value(KIT), "Bright");
    strikes_as(&mut room, &analog, &bright, "the song's kit");
    opened_from_outside(&mut room, "Plain");
    assert_eq!(room.value(KIT), "Bright");                         // no note: the kit stays
    opened_from_outside(&mut room, "Stock");
    assert_eq!(room.value(KIT), FACTORY_KIT);
    strikes_as(&mut room, &analog, &Kit::default(), "the built-in kit of the song");
    assert!(settings(dir).contains("Soft") && !settings(dir).contains("Bright"));
}

#[test]
fn a_song_whose_kit_cannot_be_loaded_plays_the_built_in_sounds_and_says_so() {
    // three songs: "Gone" notes kits/Gone (no folder), "Empty" notes kits/Empty (a folder
    // without sounds), "Odd" has a file Odd.kit with the line "what is this"
    for name in ["Gone", "Empty", "Odd"] {
        // the kit Bright plays before, chosen in the list
        opened_from_outside(&mut room, name);
        room.until("the notice on the open page", |room| room.shows(NOT_LOADED));
        assert_eq!(room.value(KIT), FACTORY_KIT);
        strikes_as(&mut room, &analog, &Kit::default(), name);
        // page 8 names the song and the reason until a kit is chosen
        assert!(room.shows_part(&format!("The kit of the song {name} was not loaded")));
    }
}

#[test]
fn a_song_opened_before_the_tracker_was_used_has_its_kit_when_the_pads_come() {
    // a connected window on the mixer page, no pads yet; the settings keep Soft
    opened_from_outside(&mut room, "Night");
    room.pads();
    strikes_as(&mut room, &analog, &bright, "the kit of the song, not the kept one");
}
```

- [ ] **Step 2: Run them and see each fail**

Run: `cargo test --offline -p isobront --test tracker -- a_song_`
Expected: the first fails at `room.value(KIT)` with left `Soft`; the second waits in vain for the notice; the third sounds as `Soft`.

- [ ] **Step 3: Implement `songs_at`, `song_came` and the waiting note**

- [ ] **Step 4: Run the tracker tests of the kit**

Run: `cargo test --offline -p isobront --test tracker -- kit a_song_`
Expected: all pass, the tests of the kit list of 2026-12-26 among them.

- [ ] **Step 5: Commit** (`tracker.rs`, `tracker/kits.rs`, `console.rs`, `tests/tracker.rs`): "Tracker: a song that is opened brings its kit"

### Task 4: Save on the Tracker page, and the kit note at every Save of the window

**Files:**
- Create: `linux/crates/isobront/src/tracker/songs.rs`
- Modify: `linux/crates/isobront/src/tracker.rs` (`title`), `linux/crates/isobront/src/console.rs` (where the commands of `self.arrange.ui` pass)
- Test: `linux/crates/isobront/tests/tracker.rs`

**Interfaces:**
- Consumes: `SongFiles::save`, `note_kit`, `holds` (Task 1); `Tracker::songs_at` (Task 3); `widgets::question`.
- Produces:

```rust
// tracker/songs.rs
pub(super) struct Songs { /* the store, the name as typed, the question that is open */ }
impl Songs {
    /// The name field and Save. Gives the commands for the engine and what to tell.
    pub(super) fn save_ui(&mut self, ui: &mut Ui, session: &Session, kit: Option<KitNote>, may: bool)
        -> (Vec<SongCommand>, Option<Result<String, String>>);
}
// tracker.rs
impl Tracker {
    /// What a Save notes now. `None`: the Tracker is not set up, so the note is left alone.
    fn kit_note(&self) -> Option<KitNote>;
    /// ARRANGE saved the song NAME: its kit is noted too.
    pub(super) fn song_saved(&mut self, name: &str) -> Result<(), String>;
}
```

On the page: a field labelled "Name" and a button "Save" in the title row. The field follows the session's name as ARRANGE's does. The sentence "/ Open and save in Arrange [6]" goes; the name and the mark for unsaved edits stay. Save is disabled while the page cannot be edited or the output is busy, and with an empty name. The rules are ARRANGE's: a name of another saved song asks "Replace "NAME"?" with "Another song is saved under this name. It would be replaced." and the button "Replace". Messages: "Saved NAME." and, with one sound changed, "Saved NAME with the kit KIT. The single sound on a lane is not kept." A note that cannot be written: "Saved NAME. Its kit is not noted: REASON". What ARRANGE says about a song too big for the Atari is said here too.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn a_song_is_saved_on_the_tracker_page_with_its_kit() {
    // offline room, kit Bright chosen in the list, one kick put into bar 1
    room.w.get_by_label("Name").type_text("Night");
    room.click("Save");
    room.until("the file", |_| library(dir).holds("Night"));
    assert_eq!(library(dir).kit("Night"), Ok(Some(KitNote::Folder(dir.join("kits/Bright")))));
    assert!(room.shows("Saved Night."));
    let session = &room.state().session;
    assert_eq!((session.name.as_deref(), session.unsaved), (Some("Night"), false));
    room.click("Factory");
    room.click("Save");
    room.until("the note", |_| library(dir).kit("Night") == Ok(Some(KitNote::BuiltIn)));
}

#[test]
fn save_notes_a_changed_kit_without_the_single_sound_and_says_so() {
    // kit Bright, then one WAV dropped on the selected lane
    room.w.get_by_label("Name").type_text("Night");
    room.click("Save");
    room.until("the message", |room| room.shows("Saved Night with the kit Bright. The single sound on a lane is not kept."));
    assert_eq!(library(dir).kit("Night"), Ok(Some(KitNote::Folder(dir.join("kits/Bright")))));
}

#[test]
fn save_asks_before_it_replaces_another_song_and_refuses_a_name_that_is_no_file() {
    // the library holds "Other" (4 bars); the open song has 2 bars
    for bad in ["a/b", ".hidden"] { /* type it, Save: a message with the name, no new file */ }
    // "Other": the question "Replace "Other"?"; Cancel leaves 4 bars in the file;
    // Replace: the file has 2 bars and Other.bak has 4
    // an empty name: Save is disabled
}

#[test]
fn a_kit_whose_folder_cannot_be_noted_is_said_at_save() {
    // a kit folder whose name is no text was dropped on the page and plays
    room.w.get_by_label("Name").type_text("Night");
    room.click("Save");
    room.until("the message", |room| room.shows_part("Saved Night. Its kit is not noted:"));
    assert!(library(dir).holds("Night"));
    assert_eq!(library(dir).kit("Night"), Ok(None));
}

#[test]
fn save_waits_while_the_song_plays() {
    room.play();
    room.until("the song", |room| room.local().heard.is_some());
    room.draw(30);
    assert!(!room.enabled("Save"));
}

#[test]
fn save_in_arrange_notes_the_kit_of_a_tracker_that_is_in_use_and_leaves_the_note_otherwise() {
    // window 1: page 8, kit Bright, then page 6, name "Night" typed into "Song", Save:
    //   library.kit("Night") == Some(Folder(kits/Bright))
    // window 2 (a new start, the Tracker never used): "Night" opened in ARRANGE and saved
    //   there again: the note is still Folder(kits/Bright), though the settings keep Soft
}
```

- [ ] **Step 2: Run them and see each fail**

Run: `cargo test --offline -p isobront --test tracker -- save_ a_song_is_saved a_kit_whose`
Expected: each fails because no field "Name" or button "Save" is on the page; the ARRANGE test fails at the note (`Ok(None)`).

- [ ] **Step 3: Implement `Songs::save_ui`, `Tracker::kit_note`, `Tracker::song_saved`, and call `song_saved` in `console.rs` for each `SongCommand::Saved` that ARRANGE sends**

- [ ] **Step 4: Run the tests of the window**

Run: `cargo test --offline -p isobront --lib --test window --test tracker`
Expected: all pass.

- [ ] **Step 5: Commit** (`tracker/songs.rs`, `tracker.rs`, `console.rs`, `tests/tracker.rs`): "Tracker: Save on its page, and every Save of the window notes the kit"

### Task 5: The list of the songs on the Tracker page

**Files:**
- Modify: `linux/crates/isobront/src/tracker/songs.rs`, `linux/crates/isobront/src/tracker/kits.rs` (share the closing of an open list), `linux/crates/isobront/src/tracker.rs` (`title`, `pending`, `open`, the question)
- Test: `linux/crates/isobront/tests/tracker.rs`

**Interfaces:**
- Consumes: `SongFiles::names`, `load`; the page's `pending` and `need_discard`.
- Produces:

```rust
pub(super) enum Picked { Saved(String), BuiltIn(&'static [u8]) }
impl Songs {
    /// The list "Song". Reads the names when it opens. Closes itself while the page waits.
    pub(super) fn list(&mut self, ui: &mut Ui, session: &Session) -> Option<Picked>;
}
```

The list is labelled "Song" and shows the open song's name, or "Untitled". Its lines are the saved songs by name, then "Jungle 172 (built-in)" and "Trip hop 84 (built-in)". It scrolls above 400 points of height, as ARRANGE's list does. A saved song opens with its name and with what the store says about mixer moves, as in ARRANGE (`SongCommand::Open { name: Some(name), song, moves, confirmed }`); a built-in one opens as the two buttons do. The page's own question before unsaved edits are lost covers the list; its second sentence becomes "Cancel and save to keep this song." A store that cannot be opened shows its reason in the place of the list and of Save. The code that closes the Kit list while the page waits is shared, not copied.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn a_saved_song_is_opened_from_the_list_with_its_kit() {
    // "Night" (2 bars, notes Bright) and "Plain" (3 bars, no note) are in the library
    room.click("Song");
    for line in ["Night", "Plain", "Jungle 172 (built-in)", "Trip hop 84 (built-in)"] {
        assert!(room.w.query_by_label(line).is_some(), "{line}");
    }
    room.click("Night");
    room.until("the song", |room| room.state().session.name.as_deref() == Some("Night"));
    assert_eq!((room.state().session.song.bars(), room.value("Song").as_str()), (2, "Night"));
    assert_eq!(room.value(KIT), "Bright");
    room.click("Song");
    room.click("Trip hop 84 (built-in)");
    room.until("the built-in song", |room| room.state().session.song.bars() == 96);
    assert_eq!((room.state().session.name.clone(), room.value(KIT)), (None, "Bright".to_owned()));
}

#[test]
fn the_song_list_asks_before_unsaved_edits_are_lost() {
    // one kick put in, so the song is unsaved; "Night" chosen in the list
    // the question "Discard the unsaved edits?" with "Cancel and save to keep this song."
    // Cancel: the song is as it was. Again, "Discard and load": the song is "Night"
}

#[test]
fn the_song_list_is_read_when_it_opens_and_waits_while_the_song_plays() {
    // a song "Later" saved after the start is in the list at the next opening
    // the song plays: "Song" is disabled, a list that was open is closed and does not come
    // back, and the list "Sample rate" of the output still opens
}

#[test]
fn a_song_or_a_library_that_cannot_be_read_says_so() {
    // "Bad.mid" holds the bytes "no song": chosen in the list, a message with "Bad" is
    // shown and the open song is as it was
    // a second window whose ISOBRONT_DATA_DIR/songs is a file, not a folder: the reason
    // is shown in the place of the list, there is no "Save", and "Jungle 172" still loads
}
```

- [ ] **Step 2: Run them and see each fail**

Run: `cargo test --offline -p isobront --test tracker -- song_list a_saved_song a_song_or`
Expected: each fails because nothing on the page is labelled "Song".

- [ ] **Step 3: Implement `Songs::list`, the shared closing, and the opening of a saved song in `tracker.rs`**

- [ ] **Step 4: Run the tests of the window**

Run: `cargo test --offline -p isobront --lib --test window --test tracker`
Expected: all pass.

- [ ] **Step 5: Commit** (`tracker/songs.rs`, `tracker/kits.rs`, `tracker.rs`, `tests/tracker.rs`): "Tracker: a list of the saved songs on its page"

### Task 6: `isobrontctl song save` keeps the kit note and carries it to a new name

**Files:**
- Modify: `linux/crates/isobrontctl/src/song.rs` (`SongAction::Save`)
- Test: `linux/crates/isobrontctl/tests/exit_codes.rs`, beside its test of `song save`

**Interfaces:**
- Consumes: `SongFiles::carry_kit` (Task 1).

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn song_save_keeps_the_kit_note_and_takes_it_to_a_new_name() {
    // the open song is "Night"; its note is Folder("/kits/Bright")
    // `isobrontctl song save`: the note of "Night" is as it was
    // `isobrontctl song save Copy`: kit("Copy") == Some(Folder("/kits/Bright"))
    // "Old" is in the library with the note BuiltIn; a song without a name is open:
    // `isobrontctl song save Old --yes`: kit("Old") == None
}
```

- [ ] **Step 2: Run it and see it fail**

Run: `cargo test --offline -p isobrontctl --test exit_codes -- song_save_keeps`
Expected: fails at `kit("Copy")` with `Ok(None)`.

- [ ] **Step 3: Call `carry_kit(now.name.as_deref(), &name)` after `files.save` when the name is not the open song's**

- [ ] **Step 4: Run the tests of the crate**

Run: `cargo test --offline -p isobrontctl`
Expected: all pass.

- [ ] **Step 5: Commit** (`isobrontctl/src/song.rs`, `isobrontctl/tests/exit_codes.rs`): "isobrontctl: song save keeps the kit note of a song"

### Task 7: Documents, the gates, the breaks, the install

**Files:**
- Modify: `tracker/README.md` ("Sounds and files" and its gaps), `linux/GUIDE.md`, `linux/README.md`

- [ ] **Step 1: Write the documents.** They say: the list "Song", the field "Name" and Save on the Tracker page; one library with ARRANGE and `isobrontctl song`; the six rules of the kit note in the words of the spec; the file `NAME.kit`; that the Atari has no such note. No em dash.
- [ ] **Step 2: Run the seven gates on the final tree** and note the counts and the clippy warnings (0).
- [ ] **Step 3: Break every new line on purpose on copies of the repository** with the break runner of 2026-12-26 as the model (`breaks_kits.py`). Each break is noticed by a test, or the test is mended and the break run again.
- [ ] **Step 4: Have a second reader read the whole change** and mend what it finds, each fault seen failing in a test first.
- [ ] **Step 5: Commit the documents, build the release, back up the installed programs and the settings, install all three programs, start Isobront again.**

## Gaps / not covered

- No song is deleted or renamed by this plan. A note of a song that was removed by hand stays as a small file.
- Ctrl+S on the Tracker page is not part of it; ARRANGE keeps its own.
- The Atari program reads no kit note.
- Whether the kits fit the notes of a song is not checked here; that is Part 2 of the spec.
- The names of test helpers in the test steps (`library`, `saved`, `opened_from_outside`, `shows_part`) are to be written; the others exist in `isobront/tests/tracker.rs` as of commit 7e02fe6.
