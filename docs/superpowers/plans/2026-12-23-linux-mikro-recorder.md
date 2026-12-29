# Maschine Mikro, part 1: recorder control and display

**Goal:** the Mikro runs the VS-1680's transport, chooses, mutes, solos and arms its tracks, moves their levels, pans and sends, asks before it records, and shows all that on its display and lamps.

**Architecture:** `isobront-link` owns the device: one thread turns reports into touches and writes lamps and pictures. `isobront-engine` owns the meaning: a touch and the state give commands, lamps and a page, without I/O. The window shares the selected strip and the record question through the state.

**Tech stack:** Rust 1.95, the present workspace, one new crate `hidapi` 2.6.7 (MIT, feature `linux-native-basic-udev`, no C library) in `isobront-link` only.

**Spec:** `docs/superpowers/specs/2026-12-23-linux-maschine-mikro-design.md`

**Carried out** natively, in this session, with a whole-branch review by Codex at the end.

## Global constraints

- `unsafe` stays denied. No code of others is copied; the dot font is drawn here.
- `linux/Cargo.toml` is one of the proof's rule files: it is not changed. The new crate goes into `crates/isobront-link/Cargo.toml`.
- `Record` keeps its rule. `proofgate check` has to end with 0.
- Existing tests are not weakened. `Fake` in `tests/window.rs` learns the new command and nothing else changes there.
- Only the window's own link uses the USB device, and only after `Link::use_mikro`. No test and no `isobrontctl` opens the real one.
- Nothing is written to interface 1 of the device.

## Review focus

1. The Mikro is unplugged, or the recorder is lost, while a wind button or REC is held: the recorder does not wind on, and nothing records. (Tasks 2, 4)
2. Another track is armed on the recorder between the question and ENTER: nothing records, the new tracks are shown. (Task 2)
3. ENTER while a Tracker pass is cued never becomes a plain recording, also when the window does not answer. (Tasks 2, 5)
4. The knob turned when the recorder's own fader was moved a moment ago: the level goes on from there. (Task 2)
5. A long song or track name, one with signs that are not ASCII, and a refusal of 130 letters fit the display. (Tasks 2, 3)

## Names used everywhere

```rust
// isobront-engine
pub enum Button { F1, F2, F3, Main, Nav, Previous, Next, Enter, Browse, Sampling, Group, NoteRepeat,
    Restart, Back, Ahead, Grid, Play, Rec, Erase, Shift, Scene, Pattern, PadMode, View, Duplicate,
    Select, Solo, Mute, Knob }            // Button::ALL, in this order
pub enum Touch { Press(Button), Release(Button), Turn(i8), Hit { pad: u8, pressure: u16 }, Lift(u8) }
pub enum MikroMode { Select, Mute, Solo } // snake_case in JSON; default Select
pub enum Turns { Level, Pan, Fx1, Fx2 }   // what the knob moves
pub struct Mikro { pub on: bool, pub open: bool, pub mode: MikroMode, pub turns: Turns,
    pub shift: bool, pub arming: bool, pub message: Option<String> }      // State::mikro
pub struct Question { pub number: u64, pub pass: Option<String>, pub answered: bool } // State::question
pub enum Pass { Free, Held(String), Cued(String) }                         // default Free
pub enum Page { Dark, Text { lines: Vec<String>, foot: Option<String> }, Desk(Desk) }
pub struct Lamps { pub buttons: [u8; 29], pub warm: [u8; 16], pub blue: [u8; 8] }     // 0 to 31
impl State { pub fn page(&self) -> Page }                                  // pure
impl Page { pub fn text(&self) -> String }                                 // for isobrontctl
impl Engine {
    pub fn mikro_open(&mut self, open: bool, now: Duration);
    pub fn mikro_touched(&mut self, touch: Touch, now: Duration);
    pub fn mikro_lamps(&mut self) -> Lamps;
    pub fn mikro_drawn(&mut self);         // the page of this state went to the device
    pub fn pass(&mut self, pass: Pass);
}
Command::Select { strip } | Command::Ask { on } | Command::Mikro { on }
State::selected: Strip                     // Track 1 at first
// isobront-link
pub trait Wire: Send { fn read(&mut self, into: &mut [u8], limit: Duration) -> io::Result<usize>;
    fn write(&mut self, report: &[u8]) -> io::Result<()>; fn light(&mut self, on: bool) -> io::Result<()>; }
pub enum MikroAt { Usb, Wire(Box<dyn Wire>) }
impl Link { pub fn use_mikro(&self, at: MikroAt) }
trait Desk { fn select(&self, strip: Strip) {} fn pass(&self, pass: Pass) {} }  // default: nothing
```

## Decisions

- **Selection.** The mixer page keeps its own index, takes over `State::selected` when that changes, and reports its own changes through `Desk::select`. So a desk without a state of its own (offline, tests) works as before.
- **The question** is `State::question`. `Command::Ask { on: true }` needs a recorder and no recording; it opens one or leaves the open one. The engine reads the tracks once a second while it is open. An accepted `Record` or `record_tracker` closes it, and so do `Ask { on: false }`, a lost recorder and another song or recorder. The window draws its modal from the state.
- **ENTER** sends `Record` with the tracks of the page that was drawn, at the earliest 300 ms after those tracks first stood there. With `Pass::Cued` it only sets `answered`; the window has one second to start its pass, then the question closes with "The window did not start the Tracker pass. Nothing was recorded.". With `Pass::Held(why)` REC shows `why` and asks nothing.
- A question that REC on the Mikro opened closes after 30 s, and when the Mikro is unplugged. One from the window does not.
- **Winding:** down sends Rewind or Forward, up sends Play if it played before, else Stop. `mikro_open(false)` counts as up for everything that is held.
- **REC:** down punches out while it records, or closes an open question; else it waits. Pads struck meanwhile arm. Up asks, if no pad was struck.
- **Knob:** one step is 1; more than one report of steps within 40 ms counts double, within 20 ms fourfold; with SHIFT always 1. When the recorder's value was not heard for 250 ms and the knob rested for 500 ms, it is asked for first, the steps wait and are added to the answer. While it records nothing is asked, as for the MIDImix. Inputs: no turning while it records.
- **Messages** (refusals and what holds something back) take the whole page for 2.5 s, or until MAIN. Any other press ends them and does its work.
- **Lamps:** dark 0, glow 3, bright 31. Blinking is half a second each. Values are checked by camera in task 6.
- **Page rows** (128 x 64): tabs 0 to 9, time at twice the size 12 to 25, song and motion 28, track and status 38, bar 49 to 54 with the number, meter 58 to 61. 21 letters fit a line; longer ones are cut with `~` where the font has no dots for more. Signs outside ASCII show as `?`.
- **Settings:** `mikro: { "on": true, "mode": "select" }`, kept with the ports. What the knob turns is not kept.
- `State::time_text()` and `State::motion_text()` move from the window's transport into the engine, for both.

## What became different while it was built

- `Command` is matched in full by the proof's own test (`tests/model.rs`), which is not changed. So choosing a strip, the question and switching the Mikro on and off are an enum of their own, `Control { Ask, Select, Mikro }`, with `Desk::control` and `Engine::control`. None of them can record: a test tries each.
- `Page` has no `Dark`: the device's thread puts the display out by itself.
- `Engine::mikro_drawn` takes the page that was drawn and ignores one that the state no longer has, so that ENTER counts only for tracks that were really on the display.
- `MikroAt::Model` makes a new `Wire` each time, because a Mikro can be pulled out and plugged in again.
- Only the program with the real window calls `Link::use_mikro(MikroAt::Usb)`. The tests that start the whole window give it a model.
- `isobrontctl mikro` prints the mode, the knob and the page. It does not list the lamps.
- The lock file for an offline window comes with part 2, the first part that such a window has a use for.

## What became different after the review

A read-only review of `06a35b0..3d57819` found 20 things. These changed:

- `Control` is `{ Ask, Start { question, tracks }, Close { question }, Select { strip }, Mikro { on } }`. A yes and a no carry the number of the question that they answer, and the engine takes each only for the question that is open. `Desk::record_tracker(target, question)` carries it too, and the cued target is kept with the question and compared.
- `Command::Record` is still immediate, because the proof's test requires that. While a window has a Tracker pass cued or held, it is refused (`PassWaits`).
- After ENTER the engine asks the recorder once more which tracks are armed, and records only when a status that was asked for after the press names the tracks that the display named. It waits 1.5 s for that.
- The device's thread says `Drawing` before it writes the first dot of another page. From then on the display names nothing until `Drawn`. The same words for another question are another page.
- A Record that waits to be sent is taken back when the recorder stops, and a stop goes out when the connection falls silent while it winds.
- Steps of the knob that wait for a value belong to one strip and one setting, and are dropped when another is chosen or the recording begins. The half second in which the knob goes on from its own value is kept: it is in the README as a limit.
- While it records, MUTE, SOLO and F1 to F3 change nothing, and their lamps say so. ENTER glows only when it counts.
- A Mikro that goes away closes the open question, whoever asked it, as the design says. Before, a question of the window stayed.
- `State::chosen` counts every choice of a strip. A window follows the state when the number changed, so the same strip chosen again elsewhere is followed too. The offline window chooses by itself.
- The device's thread opens and closes the USB device. Nothing in the worker waits for it. The end of the program waits half a second for the dark display.
- A report of another length than the Mikro sends is an error. A real one that is silent for a second is gone. After 60 ms without a look nothing counts as held (`LetGo`).
- `isobront_link::mikro_picture(page)` gives the dots of a page, and the models in the tests compare with it what was written to them.

These did not change, with the reason:

- The half second after a step of the knob (finding 9, first part): without it every step of a turn would wait for an answer of the recorder.
- A change of an input that was accepted before another client started the recording (finding 10): the order in a poll is the same for every control in the program, the MIDImix and the window included.
- The queue from the device's thread to the worker has no upper end (finding 17): the worker takes all of it at each look, and a late ENTER is refused by the time it was read at.
- The window's own "Start recording" takes a status of the tracks that is up to 3 s old, which is the rule that the proof covers. (Over since the second review: see below.)

## What became different after the second review

A second read-only review, of `3d57819..ca1075e`, said to hold the branch before recording. Where this section says something else than the two lists above, this section counts. These changed:

- **One yes for the window and the Mikro.** `Control::Start { question, tracks }` and ENTER both go to `Engine::say_yes`. Nothing is recorded at once: the status of the tracks, and for a Tracker pass its V-Tracks, are asked for in front of all other questions. The yes counts when the answer to a question that was sent after the yes names the same tracks. It is good for 1.5 s from when it was said (`YES_GOOD`), for a Tracker pass for 1 s (`TO_START`), in which the window also has to start the pass. The window's "Start recording" sends no `Command::Record` any more. `Command::Record` itself is as it was, because the proof's test requires that.
- `Question` has `held` (why nobody can say yes now), `checking` (a yes waits for the recorder) and `answered`. The question also opens while the Tracker holds the recording back, and shows the reason: the window's own one, "The armed tracks are not those of the Tracker pass." or "The Tracker pass changed. Ask again."
- A pass that changes under a yes, waiting or answered, closes the question with that last sentence. A question without a yes stays open for the window that reviews the pass, held, and a yes to it closes it. When the pass that it was asked about is cued again, the reason goes away.
- The time of an answer is the time at which its question was first sent (`Outstanding.first`). A late answer to a repeated question says nothing newer.
- A Record that waits to be sent (`Unsent`) is checked again when it goes out: the armed tracks must still be those of the moment at which it was agreed to. That those were the agreed ones is checked in one place only, `check_record`. A second comparison with the agreed tracks hid the proof's wrong change `records-on-other-tracks`, and the gate could not try it. It is taken back by Stop or punch out, from here or from the recorder, by a wind or a return to zero, and when the song or the recorder changes. The same take a waiting yes back: "Stop came before the recording began. Nothing was recorded."
- What was asked for before a recording goes out before it in the same poll. A Stop for a recorder that fell silent goes out in that poll, and before the next request for its identity.
- A press on the Mikro first closes a question that is over (the recorder records by now, or the time for an answer ended), so PLAY and REC do their work.
- The Mikro's wind ends when anything else tells the transport something, also at the recorder's panel. What the program itself told it within 0.8 s can come back as that and does not count. A recorder or song that goes away gets a Stop if the Mikro winds.
- The knob goes on from its own value for a quarter of a second (`FRESH`), not for half. Steps that wait are dropped when the strip or the setting changes, after a second, and when a recording begins.
- ENTER is judged by the time of its press, not by when it was heard. `mikro_drawn(page, at, now)` returns whether the page is still the one to show. If it is not, the device is told the page once more.
- **Lost reports.** The device's thread keeps count of how much time of reports can wait in the kernel (64 reports, 85 ms). After a look that came more than 60 ms late, or with more than 60 ms waiting, it says `LetGo` once, tells nothing of the reports that were kept, and takes the first report after them as what is held and where the knob is. The engine then holds nothing, takes back a yes from the Mikro, and lets ENTER count only when the question has stood there for 0.3 s more.
- The worker lets go when the device's thread has not looked for 100 ms (a report that the device does not take), and drops touches that it hears of more than 500 ms late. `Said::Opened` opens the engine at once, so the first touch counts.
- **Window.** "Start recording" has a room of its own, and Cancel never moves sideways. Both have ids of their own, so a press on one is never a release on the other. While the recorder is asked, the question says so and has no Start. A refused yes leaves the question open. A no in the frame in which the answer comes wins. The window that has the Tracker starts the pass when the state says `answered`. With another desk (`App::replace`) it forgets what it remembered by a question's number.
- The connected test compares the Mikro's question about the Tracker pass with lines that are written in the test, and its display with a kept picture, `isobront-link/src/mikro/pages/tracker.txt`.

These did not change, with the reason:

- The form that `Control::Ask` had on the socket before (`{"control":"ask","on":false}`) is not read as a no. It was only in commits of this branch, which was never installed.
- A change that was accepted before a recording still goes out, before it. It is the user's value and is not dropped. When the recording begins at the recorder itself, such a change can go out a moment after its start: within one look of the worker (2 to 20 ms) and one gap between writes (30 ms). To drop it would be worse: a track that was armed, or taken out of recording, just before would stay as it was for the whole take. Only a change of a V-Track is dropped then and read back, as before.
- The queue from the device's thread to the worker still has no upper end. Touches that wait in it for too long are dropped by their age.

Known and left as they are:

- The recorder's answers carry no number. One to a question from before a yes is told from a later one only by the time at which its question was sent.
- A Stop at the recorder's panel within 0.8 s of the Mikro's own wind command counts as the echo of that command.
- After lost reports a button that was held through them is told as pressed once more, so PLAY would act twice. After a stall of the worker or of the device's thread, a held SHIFT or REC counts only when it is pressed again or another button changes.
- The count of what waits in the kernel takes 750 pad reports a second, and that a read which returns at once had a report waiting. Neither was tried on the real device, and the kernel's limit for a write was not either.
- If the state never shows what became of the window's own yes, "Start recording" comes back after 2 s.
- `GET_REPORT` for report 0x01 answers on the real device within 0.4 ms, with no button held (`hidapi` has `get_input_report`). With a button held it could say exactly what is down after a loss. That was not tried and is not built.

## What became different after the third review

A third read-only review, of `825727e`, still said to hold the branch before recording: of 30 earlier findings 23 were closed, six partly and one not, and it had 15 new ones. Where this section says something else than the lists above, this section counts. These changed:

- **Changes that did not go out before a recording are not made after it** (finding 10; over with this: the second "did not change" above). A change to an input or to the routing that still waits when the recording begins, behind our own Record or at the recorder itself, is dropped (`drop_late_changes`). Its value is read back, and the line on top says "The recording began before a change to ... was sent. It was not made." A track's playback level and its status still go out.
- `Control::Ask` is `{"control":"ask_to_record"}` on the socket (Q6; over with this: the first "did not change" above). The old name `ask` came with `on`, and serde does not refuse extra keys on a variant without fields, so `{"control":"ask","on":false}` would have asked. The old name is an unknown request now.
- **Whose word it was** (W2, N12). `Engine::receive_at(bytes, at, now)` takes the time at which the bytes arrived at the port, and the port's threads stamp them. What the recorder says of its transport is the answer to our last command only if it arrived within 0.8 s after it and is of the kind that comes back: the same button, or the clock's Stop after a wind or a locator recall (`is_ours`). What arrived before the command says nothing about it. Storing a locator is no word to the transport. REC or PLAY at the recorder during the Mikro's wind takes the wind over.
- **The Record that waits** (N6, N7, N11). `Unsent` keeps the pass, what the recorder did and said before, what the transport was told last before it, whether the song began with it, and how many wait. It is taken back when the target of its pass does not stand any more, V-Tracks included. Taking it back leaves what the recorder said since, ends only a song that it began, takes its count back so that a held wind still ends, and puts back the last word to the transport. `Command::Identify` keeps a Stop and a punch out that wait, and turns a Play that waits into a Stop.
- **A wind at the recorder** (N4) takes back a Record and a yes that wait: "The recorder was wound before the recording began. Nothing was recorded." When the recorder records by itself, the question is closed before a reply is taken as its answer.
- **Late answers** (N5). The reads that were sent and can still be answered are kept in order for 5 s (`waits`). A reply answers the oldest one that fits, and reads from before that one are answered no more. What a reply says is as old as that read, also when it comes in pieces.
- **What a yes waits for** (N9, N10, N14) goes to the front of the queue, also when it was queued already, and before read-backs that come due. No answer about the V-Tracks ends only a yes to a pass. Other armed tracks end the yes at once and leave the question open.
- **ENTER** (N1, N3, N8). A page counts no sooner than its question was asked. A Stop is noted with its time, and an ENTER from before it starts nothing: "Stop came after ENTER. Press ENTER once more to record." An ENTER or a window's yes is judged against the end of the question by the time of the press.
- **ENTER after lost reports** (N2). The device's thread knows since when nobody knows whether ENTER is up (`unsure`): from opening, after as many kept reports as the kernel keeps (63, counted on the device on 12-24), after a second gap inside them, and when the last kept report shows it down. An ENTER that is found down then is told first in its report and as old as that time, so the rule of the 0.3 s refuses it. Its lamp is dark meanwhile (`Mikro::knows_enter`, `Engine::mikro_knows_enter`). A new press after a loss counts.
- **PLAY and REC that were kept or heard late** (N15) end a recording that ran already when they were pressed, and do nothing else (`Said::Late`, `Engine::mikro_pressed_late`).
- **A read that comes back late** (15). The time that reports can have waited runs from when the read found the kernel empty (`Wire::found_empty`).
- **The same page again** (N13). When what the display named was taken away and the page stayed the same, the display is told the page once more (`Engine::mikro_page_again`).

These did not change, with the reason:

- The queue from the device's thread to the worker has no upper end (17). The thread says only what changes under the hands, never the 750 pad reports a second. 10,000 old touches are worked off in under 10 ms.
- A Stop between the poll that takes the Record and the write to the port (N3, second case). The poll is the point of no return. The Stop goes out at the next look, 2 to 20 ms later, as a Stop that was ordered that much later would.
- A new press among reports that were kept is not told (Q1, the rest of N15). Tests that are in the branch since the second review fix that nothing of what was kept is told. The exact way is to ask the device for its buttons at opening and after a loss (`GET_REPORT`). That waits for the guided run on the device.

Known and left as they are:

- After reports that the kernel lost, and after opening, the first press of ENTER starts nothing when ENTER is the first button that is touched. Its lamp is dark until then.
- An answer that comes more than 5 s late can be taken for one to a newer read of the same kind.
- A Stop at the recorder within 0.8 s after the Mikro's wind command, or after a locator recall, counts as the clock that stops for that.
- After a late PLAY acted as Stop, a PLAY that is still held and found down later can start playback.
- A recorder that never answers about the V-Tracks twice in a row lets a plain yes time out.
- A Record can be agreed to while the recorder winds.
- The 63 kept reports and the 750 reports a second were counted on one unit.

## What became different after the buttons were measured

The guided run on the device (12-24) gave the tables of the buttons and the pads, and showed that the Mikro answers `GET_REPORT` for report 0x01 with what is down. Where this section says something else than the sections above, this section counts.

- **The device is asked which buttons are down** (Q1, the rest of N15; over with this: the third "did not change" above, and the line that says it is not built). `Wire::ask` reads report 0x01 when the device is opened, and after a loss once all that the kernel kept is read. A button that was up before the loss and is down in the answer is told as `Touch::Found`: the engine presses it once and holds it. A button that was down before the loss can be held since then. It stays unknown until a report shows it, as before.
- **The answer waits for the reports.** The answer and the reports come on two ways. The answer counts when nothing waits in the kernel 25 ms after it came and no report of the buttons came since (`LAG`). Such a report says all of it and takes the answer's place. A new loss drops an answer that waits.
- **ENTER.** An answer that shows ENTER up ends the time in which nobody knows it (`unsure`), also at opening. `Touch::Found(Button::Enter)` is no yes in the engine. ENTER that was down before the loss and is down in the answer stays unknown.
- **A late PLAY or REC that is found** has done its work: the engine keeps the buttons whose late press ended a recording (`Player::ended`) until the next loss, and a `Touch::Found` of one of them does nothing. If the late press could not be told to the recorder, the found one is a press.
- **A Mikro that is slow to answer** (more than 30 ms) is not asked again while it is open, because its answer keeps the thread from reading.
- **It is asked with room for its longest report** (65 bytes), and only an answer of 6 bytes counts (`asked`). A request with too little room for what the Mikro sends ends all its answers until its USB port is reset: a deliberate break of the test for the real one did that (it asked for the pads report with room for 6 bytes, and the Mikro sent 11). The measurements are in `linux/HARDWARE.md`. The program cannot reset the port, so the documents say to pull the plug.

Known and left as they are, in place of the first and the fourth line of the list above:

- ENTER starts nothing while nobody knows whether it is up: for about 25 ms after opening and after a loss with a Mikro that answers, until the next report of the buttons with one that does not, and for as long as it is held through a loss.
- After a late PLAY acted as Stop, a PLAY that is still held starts playback only if a report shows it down before an answer counted.
- A button that is held through a loss is pressed once more by the next report that shows it down.
- A press that began and ended within lost reports is lost, but for PLAY and REC that end a recording.
- The 25 ms are a guess. On the real Mikro only the answer was read (20 of 20, nothing held). No button was held through a loss there.

## Tasks

- [ ] **1. Selection and question in the state.** `isobront-engine/src/{command,state,engine}.rs`, `engine/mikro.rs` (question part), `isobront/src/{mixer,transport,console}.rs`, `isobront-link/src/{lib,worker,client}.rs`.
  Tests in `isobront-engine/tests/question.rs`: `a_question_reads_the_tracks_every_second_until_it_is_closed`, `an_accepted_recording_closes_it`, `it_ends_with_the_connection_and_with_another_song`, `it_is_not_asked_while_the_recorder_records`. In `isobront/tests/window.rs`: `the_window_shows_a_question_that_was_asked_elsewhere`, `the_window_follows_a_selection_that_was_made_elsewhere`; every present test passes.
- [ ] **2. What the Mikro does.** `isobront-engine/src/engine/mikro.rs`; tests `isobront-engine/tests/mikro.rs`, one for each row of the control table from PLAY to MAIN, and: `winding_ends_when_the_mikro_is_unplugged`, `enter_records_only_what_the_display_named`, `a_cued_pass_is_never_a_plain_recording`, `while_it_records_only_these_work`, `the_knob_goes_on_from_a_level_moved_on_the_recorder`, `a_page_names_what_is_unknown`, `lamps_follow_the_recorder_and_not_the_press`.
- [ ] **3. The picture.** `isobront-link/src/mikro/{font,draw}.rs`: `pub fn draw(page: &Page) -> [u8; 1024]`. Tests compare with pictures as text in `isobront-link/src/mikro/pages/*.txt`: the desk, a pan left of the middle, unknown values, the question with 16 tracks, the longest refusal.
- [ ] **4. The device.** `isobront-link/src/mikro.rs`: reports to touches, lamps and quarters out, open and close, `Event::Touched`, settings, troubles, `Link::use_mikro`. Unit tests with recorded reports of the real one: every button and pad, both directions of the knob over its end, two pads at once, a rest that trembles, a short report, a wire that fails while a button is down, only changed quarters are sent, dark at the end. In `isobront-link/tests/mikro.rs`: from a press on a `Wire` to the virtual recorder and back to the lamp and the page.
- [ ] **5. Window and `isobrontctl`.** SESSION group MASCHINE MIKRO (use it or not, connected, mode, trouble); `Desk::pass` from the transport's own policy; the answer from the Mikro for a cued pass; `isobrontctl mikro [on|off]`. Tests in `window.rs`, `tracker.rs` (a cued pass confirmed from the state, and one that changed meanwhile), `isobrontctl/tests/exit_codes.rs`.
- [ ] **6. The real one.** Lamps and pages by camera, presses by Marc, the times of a write and of a press; `README`, `GUIDE`, `HARDWARE`; full suites, conformance, proofgate, Codex's review.

Each task ends with its tests, each seen to fail once with the code broken on purpose, and a commit.
