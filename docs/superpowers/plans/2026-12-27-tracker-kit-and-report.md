# Tracker Kit and Report Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking. Every task also needs the section "The numbers".

**Goal:** An AI agent that cannot hear gets numbers about the sounds of a kit and about its song that it can use to improve the song, and each number says how sure it is.

**Architecture:** Three new modules of the crate `isobront-tracker`: `measure` (spectrum, bands, decibels), `sounds` (one sound of a kit) and `report` (a song). They take the samples from `Render`, so they measure what the sampler plays. The commands `kit` and `report` print one structure, as text or with `--json`. The structure is the interface for Part 3.

**Tech Stack:** Rust 1.99 (pinned), clap 4, serde and serde_json, `libm`, the crates `isobront-engine` and `isobront-tracker`. No new external crate: the Fourier transform is written here.

**Spec:** `docs/superpowers/specs/2026-12-27-tracker-songs-agents-contest-design.md`, Part 2: the commands `kit` and `report`. This plan is built after the plan "Tracker Songs as Text". It uses its functions `open` and `choose`, its exit codes, its test helper `Desk` and its guide.

## Global Constraints

- No new external crate, no `unsafe`, no change of a `Cargo.toml` or of `Cargo.lock`. The build is offline.
- Never change `linux/Cargo.toml`, `linux/crates/isobront-engine/tests/model.rs`, `linux/crates/isobront-engine/tests/common/mod.rs`, `proofs.json`. Never set `PROOFGATE_RULES_OK`.
- No expected value of a committed test changes. So the guide stays below the 16,000 bytes of its test, and the sound of the sampler stays the same bit for bit.
- A test opens no real device and plays no sound. All measurements run on `Render` output in memory, at 44,100 Hz. `--rate` changes nothing in them.
- A test knows the right answer before the program runs: from a formula, from a sound made for the test, or from the rule of `tracker/scores.py`, which wrote the built-in songs. No expected value is copied from the output of the program.
- Sines, logarithms and powers come from `libm`, so that every computer prints the same numbers.
- A new test is seen failing first. Every new line is broken on purpose on a copy of the repository, and a test must notice.
- Done means the seven gates pass on the final tree, as in the first plan.
- The repository is public. Test kits are made by the tests and have neutral names. Nothing from a real kits folder.
- Documents and messages have no em dash. Commits are signed as `Phoenix Agent (music)`, files are staged by name, nobody pushes.
- On this node every build and test runs on processor socket 1, at low priority, with at most 4 heavy processes over all agents.
- From the spec: "The report says what it cannot judge: it measures, it does not know whether a song is good"; the pitch of a sample is printed "with how sure that is".

## Review Focus

Conditions the spec implies and that are likely to meet a user, most likely first. Each has its test in the task named.

1. A sound without a pitch (noise, a click, a low drum) gets a note that is not there, and the agent tunes its song to it. Task 3.
2. A break that is no clean bar, with a tail or silence in front: its tempo is printed as if it were sure. Task 4.
3. A lane without notes: its level is no number. It must be `null` or `-`, never 0 dB and never an infinite value that breaks the JSON. Tasks 1 and 6.
4. The same song as a text and as its MIDI file gives two different reports. Task 9.
5. A clash is not told because the sound of a lane has no sure note, and the agent takes the silence for a yes. The report names the lanes it could not judge. Task 8.

## The numbers

dB means decibels below full scale: 20 times the logarithm of the value, where 1.0 is the largest value of the output file. A value below 0.00001 (-100 dB) is no number: `null` in JSON, `-` in the text. Decibels and tempos have one decimal, seconds two; shares are whole percent, so they may add up to 99 or 101.

**The sounds of a kit.** One strike with `Render::audition`: the key of the original pitch, velocity 127, gate 95, tempo 30, all by the lane alone. It is cut to the length of the sound, at most 7.92 seconds. The lane Break is its 16 slices, struck one by one and joined.

| Number | Definition | What it does not tell |
|---|---|---|
| `seconds` | frames of the sample divided by its rate | how long it is heard. A gate ends it earlier, and another key makes it shorter or longer |
| `rings_seconds` | from the start to the end of the last block of 10 ms whose level is within 20 dB of the loudest block | whether the rest matters in a mix |
| `kind` | `hit` when `rings_seconds` is below 0.5, else `held`. `break` for the lane Break | |
| `peak_db` | the largest value | how loud it seems |
| `loud_db` | the root of the mean square over the loudest 50 ms (5 blocks) | the loudness in a song, which hangs on velocity and gate |
| `bands_percent` | the share of the energy below 60 Hz, 60 to 250, 250 to 1000, 1000 to 4000, and above | how an ear weighs it: low sounds have more energy at the same loudness |
| `notes` | see below | the note that a musician would name, when an overtone is stronger |
| `break` | see below | whether the break is one bar of music |

*Notes of a sound* (all lanes but Break). A window (Hann) over the sound until it is 40 dB below its loudest block, at most 65,536 frames, filled with zeros to 65,536. The energy of each line from 25 to 5000 Hz goes to its nearest key (A4 is 440 Hz). Keys an octave apart make one group. A group counts when it has at least 20 % of the energy of the strongest one. Its key is the lowest with at least an eighth of the group's energy. `share_percent` is the energy of the group in that of the whole sound, `cents` the mean distance from the key.

| Verdict | When, in this order | Printed |
|---|---|---|
| none | more than 5 groups count, or together they have less than 40 % of the energy | `no clear note` |
| not sure | they have less than 70 % | `not sure (much of it is noise): F#3` |
| not sure | two of the keys are neighbours | `not sure (two neighbouring keys): F#1 G1` |
| not sure | the strongest is more than 35 cents from its key | `not sure (between two keys): F4 +45 cents` |
| sure | else | `F3 G#3 C4 D#4` |

*Tempo of a break.* `bpm` is 240 divided by `seconds`: at this tempo its 16 slices fill one bar. That is exact. What is not sure is whether the slices cut it well. So the hits are counted: a block of 5 ms with at least four times the energy of the quieter of the two blocks before it, not more than 30 dB below the loudest block, and more than 30 ms after the hit before. The first block counts as a hit when it is loud enough. `on_slices` is the number of hits within 10 ms of the start of a slice. `sure` is true when there are at least 4 hits and at least three quarters of them are on slices. Printed: `160.0 BPM (12 of 12 hits are on slices)`, or `133.3 BPM, not sure (3 of 16 hits are on slices)`.

**A song.** The whole song and each section of 8 bars from bar 1 on have the same numbers. The last section may be shorter. A range is its bars; the 0.75 seconds behind the last bar are in no range. A note belongs to the bar in which it begins.

| Number | Definition | What it does not tell |
|---|---|---|
| `lanes[].notes` | strikes that begin in the range | |
| `lanes[].peak_db`, `level_db` | the largest value, and the root of the mean square over all frames of the range, of the lane before the mix | loudness while it plays: a lane that plays seldom has a low level |
| `lanes[].cut` | the places of notes that still sound when the next note of their lane begins | whether the cut is wanted |
| `mix.peak_db`, `level_db` | the same for the stereo mix, over both sides | |
| `mix.bands_percent` | as above, for the mix | where mud is. Much energy from 60 to 250 Hz in several lanes is a hint |
| `mix.limited_percent`, `limited_most_db` | the limiter always bends a little. The share of frames in which it takes at least 1 dB from a side, and the most that it takes | whether one hears it |
| `kick.with[]` | for Sub and Reese: how many kicks sound together with a note there, and in which bars | whether that is wrong. In some styles it is the plan |
| `clashes[]` | two lanes of Sub, Reese, Keys and Air sound together, and a note of the one is a semitone from a note of the other in any octave | whether it is wanted. A major seventh is told too |
| `sounding[]` (whole song) | for these four lanes: each written key, its number of notes, and the keys that really sound | |
| `not_judged[]` (whole song) | those of the four lanes with notes whose sound has no sure note. They have no `sounding` and no clash | |
| `different_bars`, `longest_run` (whole song) | bars with different notes on lanes 1 to 8; the longest run of equal bars and where it begins. An empty bar is a bar | small changes of the sound, such as another velocity, do make a bar different |
| `map` (whole song) | a line for each lane, a sign for each bar: `x` when a note begins in it, else `.` | |

A note *sounds* from its start to its end, to the next strike of its lane, or to the end of its sample at that key, whichever comes first. The fade after a gate is not counted. The keys that sound are the sure notes of the sound, moved by the distance of the written key from the original pitch.

## Commands

```
isobront-tracker kit [--kit NAME] [--json]
isobront-tracker report SONG [--kit NAME] [--json]
```

SONG, the choice of the kit, the exit codes and what goes to the error output are those of the first plan: 1 for a kit that is not found, 3 for a faulty text. `kit` without `--kit` measures the built-in kit. `report` refuses a song that `export` refuses, with the same words. With `--json` the output is one JSON value and nothing else. The names of the fields are those above and below; Part 3 reads them.

```
Factory kit
Lane   Sound         Length  Rings  Kind   Peak   Loud  <60  -250  -1k  -4k  >4k  Notes
Sub    Studio Sub     5.00s  5.00s  held   -2.9   -5.2   97     3    0    0    0  F1
```

```
32 bars at 84 BPM, 912 of 4096 events, 91.43 seconds. Kit: Factory kit.
12 different bars. Longest run of equal bars: 4 from bar 9.

Kick   xxxxxxxx xxxx....
...
Keys F3 sounds F3 G#3 C4 D#4 (12 notes)
Not judged for clashes: Reese

Bars 1 to 32
Lane   Notes   Peak  Level  Cut
Kick     128   -3.1  -15.2  0
...
Mix            -1.4  -12.0  30 % below 60 Hz, 41 % to 250, 20 % to 1000, 6 % to 4000, 3 % above
Limiter: 1 dB or more in 3 % of the time, at most 2.4 dB
Kick: 64 of 128 sound with Sub (bars 1-16), 0 with Reese
Clash: Keys F3 with Air F#4, 3 times in bars 5, 13, 21: F3 and F#4
Cut: Keys bar 3 row 05

Bars 1 to 8
...
```

(The numbers in these two examples only show the form.)

---

### Task 1: The spectrum, the bands and the decibels

**Files:**
- Create: `linux/crates/isobront-tracker/src/measure.rs` (private module with its tests inside, as in `render.rs`)
- Modify: `linux/crates/isobront-tracker/src/lib.rs`

**Interfaces:**
- Produces, inside the crate:

```rust
//! measure.rs
pub(crate) const RATE: u32 = 44100;
/// The energy at each line k * RATE / n for k from 0 to n / 2. n = x.len() is a power of two.
/// The sum is the energy of `x`.
pub(crate) fn spectrum(x: &[f64]) -> Vec<f64>;
/// Energy below 60 Hz, below 250, below 1000, below 4000, and above, of a stream of samples.
pub(crate) struct Bands { .. }
impl Bands {
    pub(crate) fn new() -> Self;
    pub(crate) fn push(&mut self, x: f64);
    /// The five parts. Their sum is the energy of all that was pushed.
    pub(crate) fn finish(self) -> [f64; 5];
}
/// Whole percent of the sum. None when there is no energy.
pub(crate) fn percent(parts: [f64; 5]) -> Option<[u32; 5]>;
/// Decibels below full scale with one decimal. None below -100 dB.
pub(crate) fn db(x: f64) -> Option<f64>;
```

`Bands` uses windows of 8192 frames that begin 4096 frames apart, shaped as half a sine, with 4096 zeros in front. The squares of two such windows add up to 1 everywhere, so no energy is lost.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn the_spectrum_is_the_sum_that_defines_it() {
    // x: 16 fixed numbers. For each k: |sum of x[i] * e^(-2 pi i k / 16)|^2 / 16, twice that for
    // k from 1 to 7: the same as spectrum(x) within 1e-12
}

#[test]
fn a_tone_is_in_its_band_and_no_energy_is_lost() {
    for (band, hz) in [30.0, 120.0, 500.0, 2000.0, 9000.0].into_iter().enumerate() {
        let parts = bands(&sine(hz, 0.5, 44100));
        assert_eq!(percent(parts).unwrap()[band], 100, "{hz}");
    }
    for frames in [1, 4096, 5000, 100_000] {
        // x: a sine of 440 Hz plus one of 5000 Hz: the sum of the parts is that of the squares,
        // within a part in 1e9
    }
    // tones of 50, 70, 240, 260, 980, 1020, 3950 and 4050 Hz: at least 98 percent in their band
}

#[test]
fn silence_is_no_number() {
    assert_eq!((db(1.0), db(0.5), db(1.0e-5), db(0.9e-5), db(0.0)), (Some(0.0), Some(-6.0), Some(-100.0), None, None));
    assert_eq!(percent([0.0; 5]), None);
    assert_eq!(percent([1.0, 1.0, 0.0, 2.0, 0.0]), Some([25, 25, 0, 50, 0]));
}
```

- [ ] **Step 2: Run them and see each fail**

Run: `cargo test --offline -p isobront-tracker --lib -- measure`
Expected: does not compile. With functions that give zeros: each fails at its first comparison.

- [ ] **Step 3: Implement `measure.rs`**

The transform is the plain one for powers of two, in `f64`, with its factors made once for each length.

- [ ] **Step 4: Run the tests of the crate**

Run: `cargo test --offline -p isobront-tracker`
Expected: all pass.

- [ ] **Step 5: Commit** (`measure.rs`, `lib.rs`): "Tracker: a spectrum and levels of what the sampler plays"

### Task 2: Length, ring and level of a sound

**Files:**
- Create: `linux/crates/isobront-tracker/src/sounds.rs`
- Modify: `linux/crates/isobront-tracker/src/lib.rs` (`pub mod sounds;`)
- Test: `linux/crates/isobront-tracker/tests/sounds.rs`

**Interfaces:**
- Consumes: `measure`, `Render::audition`, `Kit`.
- Produces:

```rust
//! sounds.rs
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Sound {
    pub lane: &'static str,
    /// The name of its file, or of the built-in sound.
    pub sound: String,
    pub seconds: f64,
    pub rings_seconds: f64,
    /// "hit", "held" or "break".
    pub kind: &'static str,
    pub peak_db: Option<f64>,
    pub loud_db: Option<f64>,
    pub bands_percent: Option<[u32; 5]>,
}
pub fn sound(kit: &Kit, lane: usize) -> Result<Sound>;
/// What the sampler plays of the sound alone. The lane Break: its 16 slices in turn.
pub(crate) fn played(kit: &Kit, lane: usize) -> Result<Vec<f64>>;
```

- [ ] **Step 1: Write the failing tests**

```rust
/// A kit of made-up sounds at 44,100 Hz in 32-bit float: (lane, samples).
fn kit(name: &str, sounds: &[(usize, Vec<f32>)]) -> Kit;
/// A sine with its amplitude, and one that fades: amplitude * e^(-fade * t).
fn sine(hz: f64, amplitude: f64, seconds: f64) -> Vec<f32>;
fn pluck(hz: f64, amplitude: f64, fade: f64, seconds: f64) -> Vec<f32>;

#[test]
fn a_sound_has_the_level_that_the_sampler_gives_it() {
    // Kick: a sine of 100 Hz, 0.5, 1 second. The lane has the gain 0.84.
    let sound = sounds::sound(&kit, 0).unwrap();
    near(sound.peak_db, -7.5);          // 0.42, within 0.1
    near(sound.loud_db, -10.5);         // 0.42 / sqrt(2)
    assert_eq!((sound.seconds, sound.rings_seconds, sound.kind), (1.0, 1.0, "held"));
    assert_eq!((sound.lane, sound.sound.as_str(), sound.bands_percent), ("Kick", "01.wav", Some([0, 100, 0, 0, 0])));
}

#[test]
fn a_sound_that_fades_is_a_hit() {
    // pluck(440, 0.5, 23.03): 20 dB down after 0.10 s; rings_seconds is 0.10 or 0.11, "hit".
    // pluck(440, 0.5, 4.2): after 0.55 s: "held". Both files are 2 seconds long.
}

#[test]
fn a_long_sound_and_one_of_another_rate_keep_their_length() {
    // 10 seconds: seconds == 10.0, rings_seconds from 7.9 to 7.92.
    // a file of 22,050 Hz and 1 second: seconds == 1.0, and its level as at 44,100 Hz
}

#[test]
fn the_break_is_measured_whole() {
    // 1.6 seconds: 100 Hz in the first 8 slices and 2000 Hz in the others, both 0.5:
    // kind "break", seconds 1.6, bands_percent [0, 50, 0, 50, 0] within 1
}
```

- [ ] **Step 2: Run them and see each fail**

Run: `cargo test --offline -p isobront-tracker --test sounds`
Expected: does not compile. With `sound` on a silent buffer: each fails at its first number.

- [ ] **Step 3: Implement `sound` and `played`**

- [ ] **Step 4: Run the tests of the crate**

Run: `cargo test --offline -p isobront-tracker`
Expected: all pass.

- [ ] **Step 5: Commit** (`sounds.rs`, `lib.rs`, `tests/sounds.rs`): "Tracker: length, level and bands of a kit's sounds"

### Task 3: The notes of a sound, and how sure they are

**Files:**
- Modify: `linux/crates/isobront-tracker/src/sounds.rs`
- Test: `linux/crates/isobront-tracker/tests/sounds.rs`

**Interfaces:**
- Produces: the field `notes: Option<Notes>` of `Sound`, `None` for the lane Break, and

```rust
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Notes {
    pub sure: bool,
    /// Why not. None when it is sure.
    pub why: Option<&'static str>,
    /// From the lowest key. Empty: no clear note.
    pub keys: Vec<Tone>,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Tone { pub key: String, pub share_percent: u32, pub cents: i32 }
```

`why` is one of `no clear note`, `much of it is noise`, `two neighbouring keys`, `between two keys`.

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn the_notes_of_a_sound_are_told_with_how_sure_they_are() {
    let hz = |key: f64| 440.0 * 2f64.powf((key - 69.0) / 12.0);
    // Each sound in the lane Keys, 1.5 seconds: the verdict and the keys.
    // sure:
    //   one sine A4                            -> A4, 0 cents, share 100
    //   sines C4 and E4                        -> C4 E4
    //   F3 A3 C4 E4 (a major seventh chord)    -> all four
    //   a saw at F2, 1/h for each harmonic     -> F2 alone
    //   saws at C3 D#3 G3 A#3                  -> these four
    //   F1 at 0.45, F2 at 1, C3 at 0.6         -> F1 C3: the lowest key of the group
    //   a sine 30 cents above F4               -> F4, 30 cents
    //   A4 that fades 40 dB in 0.15 s          -> A4
    //   C1                                     -> C1
    // not sure:
    //   a sine 45 cents above F4               -> "between two keys", F4, 45 cents
    //   F4 and F#4                             -> "two neighbouring keys"
    //   A4 at 0.3 with even noise at 0.27      -> "much of it is noise", A4
    //   a sine of 43.65 Hz for 0.3 s           -> "two neighbouring keys"
    // no clear note, no keys:
    //   even noise; noise that fades in 0.1 s; one click 20 ms after the start (the lane fades
    //   in, so a click in the first frame is not heard); six sines F3 G3 A3 C4 D4 E4
}

#[test]
fn the_built_in_sounds_have_the_notes_that_their_author_used() {
    // tracker/scores.py, SOUNDS: Sub and Reese the key alone, Keys 0 3 7 10 above it, Air 0 and 7
    assert_eq!(keys(4), (true, "F1"));
    assert_eq!(keys(5), (true, "F2"));
    assert_eq!(keys(6), (true, "F3 G#3 C4 D#4"));
    assert_eq!(keys(7), (true, "F4 C5"));
    // Hats, which are noise by their making: no clear note
}
```

- [ ] **Step 2: Run them and see each fail**

Run: `cargo test --offline -p isobront-tracker --test sounds -- notes`
Expected: does not compile. With `notes: None`: both fail at their first sound.

- [ ] **Step 3: Implement the notes by the rules under "The numbers"**

- [ ] **Step 4: Run the tests of the crate**

Run: `cargo test --offline -p isobront-tracker`
Expected: all pass.

- [ ] **Step 5: Commit** (`sounds.rs`, `tests/sounds.rs`): "Tracker: the notes of a sound, with how sure they are"

### Task 4: The tempo of a break

**Files:**
- Modify: `linux/crates/isobront-tracker/src/sounds.rs`
- Test: `linux/crates/isobront-tracker/tests/sounds.rs`

**Interfaces:**
- Produces: the field `#[serde(rename = "break")] pub tempo: Option<Tempo>` of `Sound`, `None` for all lanes but Break, and

```rust
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Tempo { pub bpm: f64, pub sure: bool, pub hits: usize, pub on_slices: usize }
```

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn a_break_is_sure_only_when_its_hits_are_on_slices() {
    // clicks(times, seconds): at each time a tone of 900 Hz that fades by e^(-60 t)
    let grid = |step: f64, n: usize, from: f64| (0..n).map(|k| from + k as f64 * step).collect::<Vec<_>>();
    let tempo = |bpm, sure, hits, on_slices| Tempo { bpm, sure, hits, on_slices };
    let s = 0.09375;                                                              // 1.5 s / 16
    assert_eq!(of(clicks(&grid(s, 16, 0.0), 1.5)), tempo(160.0, true, 16, 16));
    assert_eq!(of(clicks(&grid(2.0 * s, 8, 0.0), 1.5)), tempo(160.0, true, 8, 8));
    // Not cut to the bar: a tail behind it, silence before it, two bars in one file.
    assert!(!of(clicks(&grid(s, 16, 0.0), 1.8)).sure);                            // 133.3 BPM
    assert!(!of(clicks(&grid(s, 16, 0.04), 1.54)).sure);
    assert_eq!(of(clicks(&grid(s, 32, 0.0), 3.0)), tempo(80.0, false, 32, 16));
    // Every second hit 20 ms late: 8 of 16. A held tone has one hit; three hits are too few.
    assert_eq!(of(swung), tempo(160.0, false, 16, 8));
    assert_eq!(of(sine(200.0, 0.5, 1.5)), tempo(160.0, false, 1, 1));
    assert_eq!(of(clicks(&grid(4.0 * s, 3, 0.0), 1.5)), tempo(160.0, false, 3, 3));
    // The built-in break is made with a hit in each of its 16 parts of 1.5 seconds.
    let built_in = sounds::sound(&Kit::default(), 3).unwrap().tempo.unwrap();
    assert_eq!((built_in.bpm, built_in.sure), (160.0, true));
}
```

- [ ] **Step 2: Run it and see it fail**

Run: `cargo test --offline -p isobront-tracker --test sounds -- a_break_is_sure`
Expected: does not compile. With `hits: 0` and `sure: false`: fails at the first break.

- [ ] **Step 3: Implement the tempo by the rules under "The numbers"**

- [ ] **Step 4: Run the tests of the crate**

Run: `cargo test --offline -p isobront-tracker`
Expected: all pass.

- [ ] **Step 5: Commit** (`sounds.rs`, `tests/sounds.rs`): "Tracker: the tempo of a break, with how well its slices fit"

### Task 5: The command `kit`

**Files:**
- Modify: `linux/crates/isobront-tracker/src/sounds.rs`, `linux/crates/isobront-tracker/src/tools.rs`, `linux/crates/isobront-tracker/src/main.rs`, `linux/crates/isobront-tracker/src/guide.md`
- Test: `linux/crates/isobront-tracker/tests/tools.rs`

**Interfaces:**
- Consumes: `choose` and `say` of the first plan.
- Produces: the command, and in `sounds.rs`

```rust
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Sounds { pub kit: String, pub lanes: Vec<Sound> }
pub fn sounds(kit: &Kit, name: &str) -> Result<Sounds>;
impl std::fmt::Display for Sounds { .. }      // the table under "Commands"
```

The guide gets a part on `kit`, because its test wants every command: what the columns say and what they do not tell, in the words of "The numbers".

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn kit_prints_its_sounds_as_a_table_and_as_json() {
    // the kit "Bright": 05.wav a sine F1 of 1 second, 04.wav 16 clicks in 1.5 seconds,
    // 08.wav even noise; the other lanes are built in
    let (code, out, err) = desk.run(&["kit", "--kit", "Bright"]);
    // code 0, nothing on the error output, 10 lines; the line of Sub holds "05.wav", "1.00s",
    // "held" and ends with "F1"; that of Break ends with "160.0 BPM (16 of 16 hits are on slices)";
    // that of Air ends with "no clear note"; that of Kick holds "Studio Kick"
    let (code, out, _) = desk.run(&["kit", "--kit", "Bright", "--json"]);
    let json: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!((code, &json["kit"], json["lanes"].as_array().unwrap().len()), (0, &"Bright".into(), 8));
    assert_eq!(json["lanes"][4]["notes"]["keys"][0]["key"], "F1");
    assert_eq!(json["lanes"][3]["break"]["bpm"], 160.0);
    assert!(json["lanes"][3]["notes"].is_null() && json["lanes"][4]["break"].is_null());
    // --kit Gone: code 1, "is not in", nothing on the output
    // without --kit: "Factory kit"
}
```

- [ ] **Step 2: Run it and see it fail**

Run: `cargo test --offline -p isobront-tracker --test tools -- kit_prints`
Expected: fails with code 2, because clap does not know `kit`. After the command is there and before the guide is: `the_guide_is_true_and_short` fails.

- [ ] **Step 3: Implement the command, the table and the part of the guide**

- [ ] **Step 4: Run the tests of the crate**

Run: `cargo test --offline -p isobront-tracker`
Expected: all pass.

- [ ] **Step 5: Commit** (`sounds.rs`, `tools.rs`, `main.rs`, `guide.md`, `tests/tools.rs`): "isobront-tracker: kit measures the sounds of a kit"

### Task 6: Levels, limiter and bands of a song, whole and by section

**Files:**
- Create: `linux/crates/isobront-tracker/src/report.rs`
- Modify: `linux/crates/isobront-tracker/src/lib.rs` (`pub mod report;`), `linux/crates/isobront-tracker/src/render.rs`
- Test: `linux/crates/isobront-tracker/tests/report.rs`

**Interfaces:**
- Consumes: `measure`, `Render::new`, `tick_frame`.
- Produces:

```rust
//! render.rs
impl Bus { /// The two sides of the mix as they go into the limiter: `stereo` is tanh(x) * 0.89 of them.
           pub(crate) fn pushed(parts: [f32; 8]) -> [f32; 2]; }
/// What cannot be printed, in the words that `export` has today. `export` and `report` ask it.
pub(crate) fn printable(song: &Song) -> Result<()>;

//! report.rs
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Report {
    pub kit: String, pub bars: u16, pub bpm: u16, pub events: usize, pub seconds: f64,
    pub whole: Part, pub sections: Vec<Part>,
}
/// Bars `from` to `to`, counted from 1.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Part { pub from: u16, pub to: u16, pub lanes: Vec<Lane>, pub mix: Mix }
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Lane { pub lane: &'static str, pub notes: usize, pub peak_db: Option<f64>, pub level_db: Option<f64> }
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Mix {
    pub peak_db: Option<f64>, pub level_db: Option<f64>, pub bands_percent: Option<[u32; 5]>,
    pub limited_percent: u32, pub limited_most_db: f64,
}
pub fn report(song: &Song, kit: &Kit, name: &str) -> Result<Report>;
```

One pass of `Render` feeds all ranges. The energy of the whole song in each band is the sum of its sections.

- [ ] **Step 1: Write the failing tests**

```rust
/// A song from a text: 120 BPM, so that a bar is 88,200 frames.
fn song(patterns: &[&str], order: &str) -> Song;
/// A sample that stands at one value for 3 seconds: its level in the song is known exactly.
fn flat(value: f32) -> Vec<f32>;

#[test]
fn the_levels_are_those_of_the_kit() {
    // Kick and Sub flat 0.5, "C4~90" and "F1~90" in row 1 of bars 1 to 8; bars 9 and 10: Kick
    // alone. The 6 ticks between two notes are longer than the fade of a lane, so no two add up.
    let r = report::report(&song, &kit, "Flat").unwrap();
    assert_eq!((r.whole.from, r.whole.to, r.sections.len()), (1, 10, 2));
    assert_eq!((r.sections[1].from, r.sections[1].to), (9, 10));
    let first = &r.sections[0];
    near(first.lanes[0].peak_db, -7.5);           // 0.5 * 0.84
    near(first.lanes[0].level_db, -7.8);          // 90 of 96 ticks, and the fade
    near(first.lanes[4].peak_db, -8.6);           // 0.5 * 0.74
    near(first.mix.peak_db, -6.6);                // tanh(0.79 * 0.74) * 0.89
    near(r.sections[1].mix.peak_db, -11.4);       // tanh(0.42 * 0.74) * 0.89
    assert_eq!((first.lanes[0].notes, first.lanes[4].notes, r.whole.lanes[0].notes), (8, 8, 10));
    assert_eq!((first.lanes[1].peak_db, first.lanes[1].level_db), (None, None));
    assert_eq!(r.sections[1].lanes[4].peak_db, None);
    assert_eq!((r.seconds, r.events), (20.0, 36));
}

#[test]
fn the_limiter_is_told_when_it_takes_a_decibel() {
    // the same two lanes flat 0.5: 0.9 dB, so 0 percent; flat 0.6: 1.3 dB, 93 to 95 percent
    // Kick alone at 0.6: 0.4 dB, 0 percent
}

#[test]
fn the_bands_are_those_of_the_mix() {
    // Kick a sine of 100 Hz, Sub one of 2000 Hz, both 0.2: [0, 56, 0, 44, 0] within 1:
    // (0.2 * 0.84)^2 against (0.2 * 0.74)^2
    // a song whose second section has only Sub: that section is [0, 0, 0, 100, 0]
}

#[test]
fn a_song_that_cannot_be_printed_has_no_report() {
    // no note; a note on channel 13; 129 bars: the same words as export()
}
```

- [ ] **Step 2: Run them and see each fail**

Run: `cargo test --offline -p isobront-tracker --test report`
Expected: does not compile. With an empty `Report`: each fails at its first number.

- [ ] **Step 3: Take `pushed` and `printable` out of the code that has them, and implement `report`**

- [ ] **Step 4: Run the tests of the crate**

Run: `cargo test --offline -p isobront-tracker`
Expected: all pass, also those that compare the mix with fixed values.

- [ ] **Step 5: Commit** (`report.rs`, `render.rs`, `lib.rs`, `tests/report.rs`): "Tracker: levels, limiter and bands of a song"

### Task 7: Repeats, the map, cut notes, kick and bass

**Files:**
- Modify: `linux/crates/isobront-tracker/src/report.rs`
- Test: `linux/crates/isobront-tracker/tests/report.rs`

**Interfaces:**
- Produces, as new fields:

```rust
// Report: pub different_bars: usize, pub longest_run: Run, pub map: Vec<String> (eight lines)
// Lane:   pub cut: Vec<Place>
// Part:   pub kick: Kick
pub struct Run { pub bars: u16, pub from: u16 }
pub struct Place { pub bar: u16, pub row: u8 }                       // both from 1, the note that is cut
pub struct Kick { pub notes: usize, pub with: Vec<With> }            // Sub, then Reese
pub struct With { pub lane: &'static str, pub times: usize, pub bars: Vec<u16> }
```

All derive what `Report` derives. In the crate: `sounding(song, kit) -> Vec<Heard>`, each note of lanes 1 to 8 with its lane, key, start and the tick at which it stops to sound; Task 8 uses it too.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn equal_bars_are_counted() {
    // bars a a b a a a . . with b = a with another velocity: different_bars 3,
    // longest_run { bars: 3, from: 4 }; map[0] == "xxxxxx..", map[1] == "........"
    // two runs of the same length: the first one is told
}

#[test]
fn a_note_that_the_next_one_cuts_is_told() {
    // Sub: "F1~30" in row 1 and "G1" in row 5 (24 ticks): cut == [bar 1, row 1]
    // "F1~24": nothing. "F1~7" in row 16 and "G1" in the next bar: [bar 1, row 16], told in the
    // section of bar 1
    // Kick with a sound of 0.05 s, "C4~30" and "D4" in row 5: nothing, it has ended by itself
    // the same with "C2~30": two octaves lower it lasts 0.2 s and is cut (row 5 is at 0.5 s: so
    // the second note stands in row 2, at 0.125 s)
}

#[test]
fn kicks_that_sound_with_a_bass_are_counted() {
    // Kick in rows 1, 5, 9 and 13 of bars 1 and 2 with gate 5; Sub "F1~24" in row 1 of bar 1;
    // Reese "F2~5" in row 6 of bar 2, which begins when no kick sounds; Kick's sound is long:
    // notes 8, with == [Sub 1 time, bars [1]], [Reese 0 times, []]
    // a bass that begins at the tick where the kick ends does not count
}

#[test]
fn the_built_in_songs_have_no_equal_bars_and_no_cut_notes() {
    // tracker/scores.py refuses a note that begins while its lane still holds one (`midi`). A
    // count in Python over both MIDI files gave 96 different bars of 96.
    // different_bars == 96, longest_run == { bars: 1, from: 1 }, no cut
}
```

- [ ] **Step 2: Run them and see each fail**

Run: `cargo test --offline -p isobront-tracker --test report`
Expected: does not compile. With empty fields: each of the four fails at its first number.

- [ ] **Step 3: Implement them from the notes of the song and the lengths of the samples**

- [ ] **Step 4: Run the tests of the crate**

Run: `cargo test --offline -p isobront-tracker`
Expected: all pass.

- [ ] **Step 5: Commit** (`report.rs`, `tests/report.rs`): "Tracker: repeats, cut notes, and kicks with a bass"

### Task 8: The notes that sound, and clashes

**Files:**
- Modify: `linux/crates/isobront-tracker/src/report.rs`
- Test: `linux/crates/isobront-tracker/tests/report.rs`

**Interfaces:**
- Consumes: `sounds::sound` (Task 3), `sounding` (Task 7).
- Produces, as new fields:

```rust
// Report: pub sounding: Vec<Sounding>, pub not_judged: Vec<&'static str>
// Part:   pub clashes: Vec<Clash>
pub struct Sounding { pub lane: &'static str, pub key: String, pub notes: usize, pub sounds: Vec<String> }
/// Notes of two lanes, always the same two keys. `between`: the keys that sound a semitone apart.
pub struct Clash {
    pub lanes: [&'static str; 2], pub keys: [String; 2], pub between: Vec<[String; 2]>,
    pub times: usize, pub ticks: u32, pub bars: Vec<u16>,
}
```

A clash belongs to the bar in which the later of the two notes begins. `ticks` is how long they sound together, over all times. The clash with the most ticks comes first.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn a_clash_is_told_and_the_same_song_without_it_has_none() {
    // Kit: Keys a sine F3, Air a sine F4 (their original keys). 10 bars.
    // Keys "F3~48" in row 1; Air "F#4~24" in row 5 of bars 3 and 9:
    //   whole: one Clash: Keys and Air, F3 and F#4, between [[F3, F#4]], times 2, ticks 48,
    //   bars [3, 9]; the sections have one each
    // Air "F4~24" in its place, and Air "F#4~24" in row 9, where Keys has ended: none
    // Keys E4 with Air F4 and Keys F3 with Air E5: a clash too, the octave does not matter
}

#[test]
fn what_sounds_is_the_chord_in_the_sample() {
    // Keys holds F3 and A3 together, Air F4. Keys "G3", Air "C4":
    // sounding == [Keys G3, 1 note, [G3, B3]], [Air C4, 1 note, [C4]]
    // one clash, B3 with C4, although the written keys G and C are far apart
}

#[test]
fn a_lane_without_a_sure_note_is_named_and_not_judged() {
    // Air is noise; the song of the first test: no clash, not_judged == ["Air"], no sounding of Air
    // a lane that is not sure and has no note is not named
}

#[test]
fn the_built_in_songs_have_no_clash() {
    // tracker/scores.py refuses to write a song with one (`clashes`), by the same rule.
    // not_judged is empty for both
}
```

- [ ] **Step 2: Run them and see each fail**

Run: `cargo test --offline -p isobront-tracker --test report`
Expected: does not compile. With empty lists: the first three fail. The last one passes with empty lists, so it is proven by a break: with two semitones in the place of one it must fail.

- [ ] **Step 3: Implement the notes that sound and the clashes**

- [ ] **Step 4: Run the tests of the crate**

Run: `cargo test --offline -p isobront-tracker`
Expected: all pass.

- [ ] **Step 5: Commit** (`report.rs`, `tests/report.rs`): "Tracker: the notes that really sound, and where lanes clash"

### Task 9: The command `report`

**Files:**
- Modify: `linux/crates/isobront-tracker/src/report.rs`, `linux/crates/isobront-tracker/src/tools.rs`, `linux/crates/isobront-tracker/src/main.rs`, `linux/crates/isobront-tracker/src/guide.md`
- Test: `linux/crates/isobront-tracker/tests/tools.rs`

**Interfaces:**
- Consumes: `open`, `choose`, `say` of the first plan; `report::report`.
- Produces: the command and `impl Display for Report`, the text under "Commands". Lists of bars are written as `1-4, 9`. More than 8 clashes or cut notes of a part: the first 8, then `and N more`. A part without one has no such line. The JSON has all.

The guide gets a part on `report`: each number with what it does not tell, and the sentence `The report measures. It does not know whether a song is good.`, which also ends the text of every report.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn report_prints_the_whole_song_and_its_sections() {
    // a kit and a song of 10 bars with one clash, one cut note, a kick with Sub and an empty lane:
    // the whole text is compared as one string, but for the numbers of dB, which are replaced by
    // "#" first; no line holds "inf" or "NaN"
    // --json: parses; whole.lanes has 8, sections 2; the level of the empty lane is null;
    // clashes[0].keys == ["F3", "F#4"]
}

#[test]
fn a_text_and_its_midi_file_have_the_same_report() {
    // report GOOD --json and report song.mid --json (made by build) give the same output;
    // with "kit Bright" in the text, the same as the MIDI file with --kit Bright
}

#[test]
fn report_stops_as_the_other_commands_do() {
    // a faulty text: code 3, faults on the error output, nothing on the output
    // "kit Gone": code 1, "is not in". A MIDI file with a note on channel 13: code 1
    // 12 cut notes: 8 are printed, then "and 4 more"; the JSON has 12
}
```

- [ ] **Step 2: Run them and see each fail**

Run: `cargo test --offline -p isobront-tracker --test tools -- report`
Expected: each fails with code 2, because clap does not know `report`.

- [ ] **Step 3: Implement the command, the text and the part of the guide**

- [ ] **Step 4: Run the tests of the crate**

Run: `cargo test --offline -p isobront-tracker`
Expected: all pass, `the_guide_is_true_and_short` among them.

- [ ] **Step 5: Commit** (`report.rs`, `tools.rs`, `main.rs`, `guide.md`, `tests/tools.rs`): "isobront-tracker: report measures a song"

### Task 10: The documents, the gates, the breaks, the install

**Files:**
- Modify: `tracker/README.md` ("Command line on Linux"), `linux/GUIDE.md`, `linux/README.md` (the table "Code")

- [ ] **Step 1: Write the documents:** the two commands, what each number tells and does not tell, and how "not sure" is meant.
- [ ] **Step 2: Run the seven gates on the final tree** and note the counts and the clippy warnings (0).
- [ ] **Step 3: Break every new line on purpose on copies of the repository**, the limits in "The numbers" among them (20 %, an eighth, 40 %, 70 %, 35 cents, 5 groups, 10 ms, three quarters, 4 hits, 1 dB). Each break is noticed by a test, or a test is added that notices it.
- [ ] **Step 4: Have a second reader read the whole change** and mend what it finds, each fault seen failing in a test first.
- [ ] **Step 5: Measure the time of `report jungle` and `report triphop` with the release program** (`time`), and write both into the note for the lead. Over 20 seconds: stop and say so, because the contest runs it in every round.
- [ ] **Step 6: Commit the documents, build the release with `--locked`, back up the installed programs, install, and try the installed program:** `kit`, `kit --json`, `report jungle`, `report triphop --json`. None of them opens a sound output.

## Decided in this plan

The most consequential first.

1. **A sound's notes are the tones that are strong in it, not its fundamental.** That is what clashes are about, and it finds the chord in a sample. The price: a strong overtone is told as a note.
2. **"Sure" has fixed limits** (70 % of the energy, 35 cents, no neighbours, at most 5 groups). They were tried on 22 made-up sounds and 7 built-in ones. A lane that is not sure takes no part in the clashes and is named.
3. **A clash is a semitone in any octave, between lanes 5 to 8.** It is the rule by which the author of the built-in songs checked them.
4. **Sections are 8 bars from bar 1,** for every song. The order of a text has no names for sections, and a MIDI file has no order; so both give the same report.
5. **The tempo of a break is exact by its length, and "sure" is about its slices.** Nothing guesses a tempo from the music.
6. **The limiter counts from 1 dB on.** It bends every sample a little, so "reaches the limiter" needs a limit. One lane alone at full level takes about 1 dB, so the number tells of lanes that are loud together.
7. **Levels are peak and mean square, not loudness units.** They have simple known answers. The spec asks for levels.
8. **The mix has its energy in five bands.** The spec says that the report can show mud, but names no number for it. This is the number.
9. **Together means by the notes, not by the audio.** The fade after a gate is not counted, so a kick just before a bass is no hit.
10. **`report` refuses what `export` refuses.** A report on half of the notes would mislead.
11. **The text of a report is for reading, the JSON is the interface.** Part 3 reads the JSON.
12. **Everything is measured at 44,100 Hz and with `libm`,** so that two computers print the same.

## Gaps / not covered

- The limits for notes and hits were tried in a trial written in Python on made-up sounds and on copies of the built-in sounds, not on recorded kits. The first real kit may show that they are too strict or too loose.
- The spec wants a test with "silence". A silent WAV is refused by the kit loader ("Audio is truncated, silent or cancels when folded to mono."), so silence is a lane without notes here (Task 6).
- The notes of a break are not told: a break has a drum in each slice.
- Drums with a pitch are not in the clashes. The spec speaks of "two lanes"; lanes 1 to 4 have no sure note in the built-in kit, and the author's rule leaves them out.
- The notes of a sound are measured at its original key. Another key moves them, which is exact but for the filter of the sampler.
- The report does not say whether a level, a cut or a clash is good or bad.
- How long a report takes is not known before Task 10.
