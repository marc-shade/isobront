# Maschine Mikro, part 2: drum pads

**Goal:** in PAD MODE the pads play the Tracker's eight sounds on this computer within 20 ms of the strike, plus the delay of the output. PLAY runs the Tracker's song here, and REC puts the strikes into the song at the place that was heard.

**Architecture:** the device's thread turns a strike into a lane and a key with a small pure type from `isobront-engine`, and gives it at once to a sink that the window provides: the queue of the Tracker's output thread. That thread mixes the strike into what it plays and knows which tick of the song is heard at any time. The engine is told afterwards what was played and where, and puts it into the song when capture is on. The window keeps the output open while PAD MODE is on, and gives the output thread each changed song.

**Tech stack:** as part 1. No new crate. The lock file uses `std::fs::File::try_lock`.

**Spec:** `docs/superpowers/specs/2026-12-23-linux-maschine-mikro-design.md`, with part 1's plan `2026-12-23-linux-mikro-recorder.md` for what is built already.

**Carried out** natively, in one session, with a whole-branch review by Codex at the end, as part 1 was.

## Global constraints

- All of part 1's hold: `unsafe` stays denied, no code of others is copied, the proof's rule files (`linux/Cargo.toml`, `isobront-engine/tests/model.rs`, `isobront-engine/tests/common/mod.rs`, `proofs.json`) are not changed, `proofgate check` ends with 0, no existing test is weakened.
- No test opens the real Mikro or a real sound device. Device tests use a `Wire` model, output tests the ALSA PCMs `null` and `file`.
- A cued pass takes no strike and no changed song. What `Mode::Cue` does stays as it is, to the sample.
- While the recorder records, no pad sounds and nothing local plays. (Marc is asked whether this stays: see Gaps.)
- `Playback::start`, `Playback::preview_hdmi`, `Render::new`, `Device`, `Link::use_mikro` and `Hands::hear` keep their signatures. What is new gets names of its own.
- The Tracker's files change here: `isobront-tracker/src/{lib,render,output,hdmi}.rs`, `isobront/src/tracker.rs`, `isobront/src/tracker/{deck,outputs}.rs`. Codex is told before the work starts, and the branch is put on the Tracker's newest commit before task 5.
- From the strike to the write of its sound: at most 9 ms for a picture that is being sent, 4 ms for the peak, one block of the output (128 frames, 2.9 ms at 44.1 kHz). Task 6 measures it.

## Review focus

1. A pad is struck while the output goes away (the stream ends or fails, another preview begins, a pass is cued): what did not sound is not captured, and no note hangs. (Tasks 2, 3, 5)
2. Two pads in the same moment, and a roll that is faster than the window is drawn: each strike goes into the song, although the song changed between them. (Tasks 2, 4)
3. A strike just before the round ends, in the first frames before anything is heard, and in the rest after a song that does not go round: the right bar, or nothing. (Tasks 2, 4)
4. Reports are lost, PAD MODE is left, or the Mikro is unplugged while a long note is held: the note is let go. (Task 3)
5. The song changes under the output: other notes are taken over without a gap and without a strike heard twice, another tempo or length stops it, and the recorder that begins to record closes it. (Tasks 2, 5)

## Names used everywhere

```rust
// isobront-engine/src/pattern.rs: moved as they are from isobront-tracker/src/lib.rs, which re-exports them
pub const LANES: [&str; 8];  pub const ROOTS: [u8; 8];
pub struct Step { .. }  pub enum Cell { .. }  pub struct Pattern { .. }
pub fn edit(song: &Song, bar: u16, row: usize, lane: usize, set: Option<Step>) -> Result<SongCommand, String>;

// isobront-engine/src/engine/pads.rs
pub const SCALE: [u8; 8] = [0, 2, 3, 5, 7, 8, 10, 12];
pub struct Strike { pub pad: u8, pub lane: u8, pub key: u8, pub velocity: u8 }
pub enum Played { Struck(Strike), Lifted { pad: u8, lane: u8, key: u8 }, Erase { pad: u8, lane: u8, key: Option<u8> } }
pub struct Pads { .. }                    // what a pad plays now; pure; kept by the device's thread
impl Pads {
    pub fn new(sound: u8) -> Self;
    pub fn sound(&self) -> u8;
    pub fn pressed(&mut self, button: Button, down: bool);       // SHIFT and ERASE
    pub fn struck(&mut self, pad: u8, pressure: u16) -> Played;  // Struck, or Erase while ERASE is held
    pub fn lifted(&mut self, pad: u8) -> Option<Played>;         // Lifted, if that pad holds a note of lanes 5 to 8
    pub fn let_go(&mut self) -> Vec<Played>;                     // all that is held; SHIFT and ERASE are up
}
pub fn velocity(pressure: u16) -> u8;     // 1 to 127; its table is measured in task 6
pub enum MikroMode { Select, Mute, Solo, Pads }
pub struct Mikro { .., pub sound: u8, pub grid: bool, pub capture: bool, pub held: u16, pub local: Local }
pub struct Local { pub open: bool, pub heard: Option<u32>, pub span: Option<(u32, u32)>, pub why: Option<String> }
impl State { pub fn pads(&self) -> bool } // PAD MODE, the Mikro is open, the recorder does not record
impl Engine {
    pub fn mikro_played(&mut self, played: Played, sounded: bool, heard: Option<u32>, now: Duration);
    pub fn mikro_sound(&mut self, local: Local);          // what the output said at this look
    pub fn take_song_wish(&mut self) -> Option<bool>;     // PLAY in PAD MODE: play or stop, asked once
}

// isobront-link
pub trait Sounds: Send + Sync {
    fn play(&self, lane: u8, key: u8, velocity: u8) -> bool;  // velocity 0 lets it go; false: no output took it
    fn song(&self, play: bool) -> bool;                       // the song from its start, round and round, or stop
    fn at(&self, time: Instant) -> Local;                     // what is open and which tick is heard at that time
}
impl Link { pub fn use_sounds(&self, sounds: Arc<dyn Sounds>) }
Said::Played { played: Played, sounded: bool, heard: Option<u32>, at: Instant }
pub struct MikroHost { .. }               // runs a Mikro for an engine without a link (the offline window)
impl MikroHost { pub fn start(engine: Arc<Mutex<Engine>>, at: MikroAt, sounds: Arc<dyn Sounds>,
    since: Instant, changed: Box<dyn Fn() + Send>) -> Self }   // Drop ends its thread

// isobront-tracker
impl Render { pub fn live(song: &Song, kit: Kit, rate: u32, bar: Option<u16>) -> Result<Self> }  // no note is no error
impl Playback {
    pub fn live(device: Device, render: Render, bus: Bus) -> Result<Self>;       // stays open, rests until told
    pub fn live_hdmi(display: HdmiOutput, render: Render, bus: Bus) -> Result<Self>;
    pub fn handle(&self) -> Option<Live>;                   // None for a cued pass
    pub fn take_over(&self, render: Render) -> Result<()>;  // other notes, same tempo and length, at the place that plays
    pub fn load(&self, render: Render, play: bool) -> Result<()>;  // another song or bar, from its start. Live only
}
#[derive(Clone)] pub struct Live { .. }
impl Live {
    pub fn play(&self, lane: u8, key: u8, velocity: u8) -> bool;
    pub fn song(&self, play: bool) -> bool;
    pub fn heard(&self, at: Instant) -> Option<u32>;        // tick of the song that was heard then
    pub fn span(&self) -> Option<(u32, u32)>;               // first tick and end of the round that plays
    pub fn delay(&self) -> Option<Duration>;                // from a write to the sound, as ALSA says
}
```

## Decisions

- **Who owns what.** While pads are wanted (`State::pads`), the device's thread owns the sound that pads 9 to 16 play: it takes the engine's `Mikro::sound` at the moment the pads go live and from then on follows its own strikes. The engine follows what it is told (`Played::Struck` of pads 1 to 8), also when the strike did not sound. So the sound depends only on the order of the device's reports. The engine owns the mode. A change of the mode reaches the thread one look of the worker later (up to 25 ms): a strike in that time is lost, or sounds once more. That is a stated limit.
- **Pads.** 1 to 8: lane 1 to 8 at `ROOTS`, and that lane becomes the sound. 9 to 16: the sound at `ROOTS[sound] + SCALE[n]`, with SHIFT 12 higher. For the Break: keys 60 to 67, with SHIFT 68 to 75 (slices 9 to 16). ERASE held: no sound, `Played::Erase` (pads 1 to 8 the whole lane, 9 to 16 that key).
- **Peak.** `Touch::Hit` is told at the onset as before, so part 1 is untouched. `Hands` also follows each struck pad for 6 more values (3 reports, 4 ms) and gives the highest. The sound is made then, with `velocity(highest)`. The place in the song is the one heard at the onset.
- **Gate.** Lanes 1 to 4 sound and are captured with the gate of the brush (5 ticks), whatever the finger does. Lanes 5 to 8 sound until the pad is let go. They are captured with the brush's gate at the strike and made as long as they were held at the release (1 to 95 ticks, to the end of the round at most).
- **The output thread** learns: `Cue::Blow` (a strike or release, played at the next block, dropped when it is older than 250 ms), `Cue::Song(play)`, `Cue::Change(render)`, `Cue::Load(render, play)`. A live stream rests in `Stage::Holding` with silence, plays in `Stage::Playing`, never ends by itself, recovers from each underrun and counts it, and is paced by the clock on PCMs that take data at any speed. It is opened with a period of 128 frames and a buffer of 3 periods where the device takes that (HDMI through PipeWire: `PERIOD_BYTES=1024,BUFFER_BYTES=3072`); what the device gave is shown.
- **Heard.** After each block the thread notes the time, the frame of the song at the end of the block, and what ALSA says still waits in the device. `heard(t)` = that frame, less what waits, plus the time since then. It goes round with the song. It is `None` before the first frame of the song was heard, while the song rests, and after the end of a song that does not go round. A delay behind the PCM (a display, a receiver) is not known and not counted.
- **No strike twice.** When a changed song is taken over, a note that lies less than a sixteenth ahead, on the lane and key of a strike that sounded less than a sixteenth ago, is left out once, with its release.
- **Capture** (`Mikro::capture`, REC in PAD MODE) takes `Played::Struck` that sounded and has a tick. GRID on: the nearest sixteenth, delay 0, and the first cell of the round if that lies past its end. GRID off: the cell of the tick, with the rest as the step's delay. It goes through `pattern::edit`, as part of one take (one undo) from REC on to REC off. "Cell unchanged." says nothing. Every other refusal is shown as a message. It does not depend on the song's revision: two strikes can go in before the output has the first one.
- **ERASE + pad** takes the lane, or the key, out of the bar that is heard, as one undo step. Without a tick: "The song does not play."
- **PLAY in PAD MODE:** a recorder that plays, winds or records is stopped, as in every mode. Otherwise the song here starts from its beginning, round and round, or stops. The engine only wishes it (`take_song_wish`). The worker tells the sink and shows "No output is open for the pads." if nothing took it. RESTART and the lower arrows stay the recorder's.
- **REC in PAD MODE:** punches out while the recorder records, else switches capture. The recorder's question is not asked from the Mikro in this mode.
- **The window** (`Deck::follow`, in the window that has the Mikro: the offline one or the one with the link) opens a live stream when `State::pads` and nothing else has the output, tries again 2 s after a failure, and closes a resting one when pads are not wanted any more. It puts the stream's `Live` and the reason why none is open into the sink. A stream that rests does not count as busy: outputs can be chosen (which closes and reopens it), the song can be edited, and a pass can be cued (which closes it first).
- **Previews.** "Play mix" and "Loop bar" use the open live stream (`load`). Solo, pair and audition open their own as before, after the resting one was closed. Every stream that is no cue takes strikes and changed songs. When the revision changes, a stream that is no cue takes the new song over if tempo and length are the same, and stops otherwise. The grid can be edited while such a stream plays.
- **Hidden window.** Strikes, PLAY and capture need no drawing. Opening the output, and giving it a changed song, happen when the window is drawn: with the window hidden, what was captured is heard after it is shown again. (My call: the other way moves the previews out of the Deck, which is Codex's.)
- **Page in PAD MODE:** the large figure is bar and beat of what is heard (`12.3`, `--` while nothing plays); the line under it has the sound's name and `SONG PLAY`, `SONG REC` or `SONG STOP`; without an output it says why. The strip and the knob's value stay as they are.
- **Lamps in PAD MODE**, with or without a recorder: pads dark while no output is open. Pads 1 to 8 glow, the sound is bright. Pads 9 to 16 glow blue, bright while down. PAD MODE bright, GRID bright when on, REC bright while capture is on (blinking while the recorder records), PLAY bright while the song plays.
- **Offline window:** `MikroHost` runs the Mikro for its engine. The worker and the host share one type for that in `isobront-link/src/mikro.rs`.
- **One user:** `mikro.lock` in `runtime_dir()` is locked while the USB device is open. A second program says "The Maschine Mikro is used by another Isobront window." on its SESSION page and takes over when the lock is free.
- **Settings:** the mode `pads` is kept like the others. The sound, GRID and capture are not.

## Tasks

- [ ] **1. The pattern in the engine.** Move `Step`, `Cell`, `Pattern`, `edit`, `LANES`, `ROOTS` to `isobront-engine/src/pattern.rs`; `isobront-tracker/src/lib.rs` re-exports them. Every present test passes unchanged; `conformance/build.py --check` still says 418.
- [ ] **2. The live output.** `isobront-tracker/src/{render,output,hdmi}.rs`. Tests in `isobront-tracker/tests/live.rs`, sample for sample against a `Player` that is fed by hand: `a_strike_sounds_as_the_same_note_of_a_song`, `a_one_shot_has_the_gate_of_the_brush`, `a_held_note_ends_when_it_is_let_go`, `an_empty_song_is_silent_and_goes_round`, `a_changed_song_is_taken_over_where_it_plays`, `a_strike_that_went_into_the_song_is_not_heard_twice`, `an_old_strike_is_dropped`. Timing as a pure function: `heard_counts_back_what_waits_in_the_device`, `heard_goes_round_with_the_song`, `nothing_is_heard_before_the_first_frame_and_while_it_rests`. With the PCM `null`: `a_live_stream_rests_open_and_plays_when_told`, `it_does_not_run_ahead_of_the_clock`, `one_that_ended_takes_nothing`, `a_cued_pass_gives_no_handle_and_takes_no_song`. The present cue test and `tests/stall.rs` pass unchanged.
- [ ] **3. The device's thread.** `isobront-engine/src/engine/pads.rs`, `isobront-link/src/{mikro,worker,lib}.rs`. `isobront-engine/tests/pads.rs`: `every_pad_plays_its_lane_and_key` (all 16, SHIFT, the Break). In `isobront-link/src/mikro.rs`, with a `Sounds` that writes down what it was given: `a_strike_sounds_with_its_peak_and_is_then_told`, `one_that_no_output_took_is_told_as_not_sounded`, `pads_sound_only_while_they_are_wanted`, `the_sound_is_the_engines_when_the_pads_go_live`, `lost_reports_and_the_end_let_go_of_what_is_held`, `erase_and_a_pad_make_no_sound`. In `worker.rs`: `a_wish_for_the_song_goes_to_the_output_once`, `what_the_output_says_reaches_the_state`.
- [ ] **4. What PAD MODE does.** `isobront-engine/src/engine/{mikro,page,sequencer}.rs`, `isobront-link/src/mikro/picture.rs`. `isobront-engine/tests/pads.rs`: `pad_mode_is_entered_and_left`, `a_strike_goes_in_where_it_was_heard`, `with_grid_it_goes_to_the_nearest_sixteenth` (also past the end of the round), `nothing_goes_in_without_rec_without_a_tick_or_unsounded`, `two_strikes_go_in_though_the_song_changed_between_them`, `a_take_is_one_step_back`, `a_held_note_is_as_long_as_it_was_held`, `erase_takes_the_sound_out_of_the_bar_that_plays`, `play_stops_a_recorder_that_moves_and_else_wishes_the_song`, `rec_punches_out_or_switches_capture`, `while_it_records_no_pad_is_wanted`, `a_cell_that_cannot_be_shown_is_refused_on_the_display`, `lamps_in_pad_mode`, `the_page_names_the_sound_the_bar_and_the_song`. A picture of the page in `isobront-link/src/mikro/pages/pads.txt`.
- [ ] **5. The window.** `isobront/src/{main,console}.rs`, `tracker.rs`, `tracker/{deck,outputs}.rs`, a new `tracker/pads.rs` (the sink). Tests in `isobront/tests/tracker.rs` with `null` and `file` PCMs: `pad_mode_opens_the_output_and_leaving_it_closes_it`, `an_output_that_fails_is_tried_again_after_two_seconds`, `a_changed_song_is_taken_over_and_another_tempo_stops`, `the_grid_is_edited_while_the_song_plays`, `a_cue_closes_the_pads_output_and_takes_no_strike`, `recording_closes_it`, `play_mix_uses_the_open_output`. In `window.rs`: `the_offline_window_runs_the_mikro`, `the_second_window_says_who_has_the_mikro`. In `isobront-link/tests/mikro.rs`: from a strike on a `Wire` through the real worker to the sink and into the song.
- [ ] **6. The real one.** With Marc: the pressures of soft and hard strikes into `velocity`, the time from a strike to the write and what each output adds, shown on the SESSION page; strikes by ear against the song, GRID off, to see whether a delay behind the PCM has to be set by hand. `README`, `GUIDE`, `HARDWARE`, `isobrontctl mikro` (sound, GRID, capture). Full suites, conformance, proofgate, the deliberate breaks, Codex's review.

Each task ends with its tests, each seen to fail once with the code broken on purpose, and a commit.

## Gaps / not covered

- Nothing of this is built. The plan rests on reading the code at `825727e`, before the fixes of the third review (`21f0f3d`) changed the device's thread and the engine's Mikro code. After them, only the names that the plan says exist already were looked up again; the decisions were not read against the new code. No latency was measured, and the smallest buffer that the outputs here take is not known.
- Part 1's tables for the real Mikro (button bits, pad order, pressures) are still guesses, so part 2 is also built against a model of it until the guided run.
- Whether a pad may sound while the recorder records is the design's rule for buttons, applied to pads. It excludes playing pads into a take. Marc is asked.
- Whether the window is drawn while it is hidden on Marc's desktop was not tried.
- The Tracker's files belong to Codex's work. Whether these changes fit what is planned there is not known until Codex answers.
