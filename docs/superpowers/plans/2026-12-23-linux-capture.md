# Recording on Linux, step 1: `isobrontctl capture`

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** a command that records chosen channels of an ALSA input into one 24-bit WAV file each, and never hides a hole.

**Architecture:** `isobront-tracker` gets a public module `capture`. A reader thread turns the input into numbered blocks and does nothing else. A writer thread takes them from a queue of 10 seconds and writes the files. Every block carries the number of its first frame, so lost sound shows as a jump in the numbers, whatever lost it. `isobrontctl capture` is a thin command around the module. The Record page (step 3) uses the same module.

**Tech Stack:** Rust 2024, `alsa` 0.12 (present), `serde_json` (present), `rustix` for free disk space, `signal-hook` for Ctrl+C.

**Spec:** docs/superpowers/specs/2026-12-23-linux-recording-design.md

## Global Constraints

- 24-bit PCM WAV, one mono file per channel, with a `bext` chunk. Song zero is written as 1 second in its time reference; without a known place the time reference is 0.
- `recordings/SONG/take-NNN/NN-NAME.wav` and `take.json` in the data folder. A folder that exists is never written to.
- The queue holds 10 s. The device is asked for 0.5 s of buffer in periods of 10 ms, with no conversion of the rate.
- Headers and `take.json` are renewed every second. A header never claims more than was synced to the disk.
- Refused under 10 minutes of room beyond the 1 GB reserve. A take is closed when 1 GB is left, and before a file reaches 4 GB.
- Nothing is sent to the recorder. No take is deleted.
- `unsafe` stays denied. Each new test is run against code broken on purpose.
- No sound device of this computer is opened by the ordinary tests.

## Review Focus

1. The input is unplugged during a take: the take is closed with what came, and the command says why. (Task 3)
2. The computer sleeps during a take: elapsed time is not known afterwards, so the take ends there with that reason, and no gap of a guessed length is written. (Task 3)
3. The same channel is asked for twice, channel 0, or more channels than the input has: refused before anything is created. (Task 4)
4. A song or channel name with `/`, a leading dot, or nothing but spaces: a safe file name, never another folder. (Task 2)
5. A source that delivers only digital silence (no lock, wrong plug): the take is kept, and the command says so and ends with 1. (Task 4)

---

### Task 1: the WAV file

**Files:** create `isobront-tracker/src/capture/{mod,wave}.rs`; modify `isobront-tracker/src/lib.rs`, `Cargo.toml`.

**Interfaces:** `Wave::create(media, rate, &Bext) -> io::Result<Wave>`, `write(&[i32])`, `silence(u64)`, `renew(frames)` (sync, then a header for `frames`), `close(frames)`. `Media` is `Write + Seek + Send` with `sync` and `cut`. `Disk` creates media and tells free space, so that tests can be slow or full.

- [x] Test: exact header bytes (`RIFF`, `bext` of 602 bytes with version 1 and the time reference in two halves, `fmt ` tag 1 with 24 bits, `data`), samples read back with `hound`, an odd byte count is padded, a file cut off after `renew` opens with the renewed length.
- [x] Build, break (padding, order of the halves), commit.

### Task 2: takes on disk

**Files:** create `isobront-tracker/src/capture/take.rs`.

**Interfaces:** `Take` (serde: song, number, started in UTC, input, rate, frames, place, gaps, channels with name, file and peak, measured rate, `closed`, `ended`), `takes(&Path) -> Result<Vec<(PathBuf, Take)>>`, `Gap { frame, frames, cause: Cause::{Input, Disk} }`.

- [x] Tests: numbers go up and never fill holes, an existing folder is left alone, names are made safe, a damaged `take.json` is listed as damaged and hides no other take.
- [x] Build, break, commit.

### Task 3: reader, writer, gaps, start

**Files:** create `isobront-tracker/src/capture/{clock,input}.rs`; extend `mod.rs`.

**Interfaces:** `trait Source { fn read(&mut self, &mut Vec<i32>) -> Result<Heard> }` with `Heard::{Sound, Restarted}`; `InputClock::{note(frame, Instant), frame_at(Instant), measured()}`; `Capture::{start(Setup), begin(Begin { at, before, place }), stop(), progress(), finish() -> Result<Take>}`. After an overrun the reader restarts the input and continues at the frame number that the clock gives for that moment. The clock uses the earliest of the observations of each second, because a late thread can only make them late.

- [x] Tests with a made-up source and disk: counted signal exact on all chosen channels; an overrun of a known length gives that gap at that frame and the sound after it is in its place; a disk that sleeps shorter than the queue makes no gap, longer makes one with the cause `Disk` and the right length; a full disk closes the take with equal lengths; begin with 100 ms before; stop before begin leaves nothing; unplugged; asleep; the clock under jitter, and 44.1 kHz found on an input set to 48 kHz.
- [x] Build, break each, commit.

### Task 4: ALSA and the command

**Files:** extend `input.rs`; modify `isobrontctl/{Cargo.toml,src/main.rs}`, `isobront-link/src/{files,lib}.rs` (`recordings_folder()`); create `isobrontctl/src/capture.rs`, `isobrontctl/tests/capture.rs`, `isobrontctl/tests/loopback.rs`.

**Interfaces:** `inputs() -> Result<Vec<Input>>` (name `hw:CARD=ID,DEV=N`, card, channels, rates, digital, busy). `isobrontctl capture inputs`, `isobrontctl capture take --input NAME [--rate 44100] [--channels 1,2] [--names Kick,Snare] [--song NAME] [--seconds N]`, `isobrontctl capture list [SONG]`. Exit 0 for a take without a fault, 1 otherwise. Ctrl+C ends the take properly.

- [x] Tests through ALSA's own file input in a private configuration: every sample at 44.1 and 48 kHz with 2, 8 and 18 channels; `kill -9` leaves files that open and hold all but the last second; Ctrl+C closes the take; a file size limit of the system closes it with a reason; bad channels are refused.
- [x] An ignored test on the kernel's loopback device in real time, with a reader stopped (`SIGSTOP`) longer than the buffer. Run by hand on ai-lab.
- [x] README part, full gates (`cargo test --workspace`, clippy, fmt, conformance, proofgate), commit.

## What came out otherwise

- ALSA's file input always takes 32 bits. So 16 and 24 bits are tried in the unit test `every_format_gives_the_same_samples` and not through ALSA.
- The command starts a take with the first sound the input gives, not with the moment it was typed.
- With `--json`, a take also has its `folder` and its `faults`, and a take whose note is damaged is in the list with these two alone.
- 60 changes were made to the final code on purpose, and a test notices each one. One more changed nothing, and the superfluous code it was in is gone. Two were missed at first, and the tests for the clock's drift and for a start inside a block were made better for them.
- Codex read the code and found 12 faults, 11 of which are fixed here: lost sound that nobody was told of when an overrun came before the clock's first reading; an input held up, and so overrun, after an hour when its clock is a little fast; a new start whose moment was taken too late; a gap that a killed program had not told yet; a file that did not close and was called closed; an input that starts again for ever; the silence for a long gap eating the reserve; a system limit for files that killed the program; an odd last byte that was not there yet; a note with rate 0 that stopped the list; a wrong rate in a take under 10 s. The twelfth is a folder that is moved, with another put in its place, while a take is recorded. The README asks not to.
- In real time on the loopback card: 12 s complete, measured at 48000.006 Hz. After a stop of 1.5 s, 72481 frames were lost, and the sound after them was 1 frame from its place. After an overrun the first reading gives the place and not the moment of the new start, because a device can take some milliseconds to start.

## Gaps / not covered

- Start with the recorder, the song's place and the accuracy measurement are step 2 and need the VS-1680. The parts they use (`Begin`, `InputClock`) are built and tested here.
- No real audio interface, no S/PDIF signal and no Mac Pro is used in this step.
- A power cut is not tried, only a killed program.
- The design wants the files' place checked in Ardour in this step. A take has no place before it starts with the recorder, so that belongs to step 2.
