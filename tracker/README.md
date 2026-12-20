# VS Studio Tracker

Write a pattern on the Atari or Linux. The same MIDI file opens on both. Linux plays the samples, and the VS-1680 records two separate tracks per pass. The Mac Pro target runs Linux. Use optical S/PDIF first, with stereo analog line out as the other option.

## Start without touching the recorder

From a local release folder, run `bin/vs-studio --offline`. This opens Tracker without connecting to MIDI or the VS Studio control socket. With a user installation, use `vs-studio --offline` or the desktop action **Open Tracker offline**.

1. Choose **Jungle 172** and go to bar 5 for the break, or **Trip hop 84** for a slower groove. These are original arrangements of 32 and 16 bars. Both use the built-in sounds.
2. Under **Stereo out**, select **HDMI** for a display or TV. Check its name and start at a low volume. For speakers connected to the computer, select **RCA line** and the desired PCM.
3. Click the top **Play** triangle or **Play mix** to hear the full song. Use **Space** to toggle playback, **P** to play and **S** to stop. The top square and **Stop audio** end the same preview. **Loop bar** and **Solo lane** repeat the selected bar. **Hear pair** plays the two selected lanes.
4. Select a cell. Try **Break**, click a section in the waveform to audition it, or right-click a section to hear it backwards. Press **Enter** to put the selection in the song. On the grid, right-click clears a cell.
5. Press **6** for Arrange. Give the song a new name and use **Save**. Press **8** to come back. **Export WAV + MIDI** works even with no audio device. It writes a new folder and shows its location.

## Listen over HDMI

In the offline window, the top **Play** and **Stop** buttons stay available on every page. Press **8** to choose a song and output. In **Arrange** (key **6**), use the ruler to choose the starting bar. **Play Song**, the top triangle, **Space** and **Shift+Space** all use the sampler on channels 1 to 8. Stop keeps your place in Arrange. To hear the mix from the beginning, return to Tracker and use **Play mix**. The **Loop** switch in Arrange repeats the full mix.

The offline window selects the only HDMI output when PipeWire reports exactly one. For multiple displays, choose one in the list. After connecting or changing a display, click **Scan**. A missing selection requires a new choice. The app leaves the desktop default output and volume alone.

Named display playback uses the PipeWire ALSA plug-in, `pw-dump` and `timeout`. On systems with direct ALSA HDMI ports, select the specific port by hand and check the TV volume first. Direct ALSA can bypass desktop volume controls. Some advertised ports may be unplugged.

If the computer briefly runs out of audio to send, the HDMI preview can resume on the same display. The window reports the gap. It retries each interrupted block once, up to three times per preview. If playback stops, check the selected device and reduce the load on the computer before retrying. Recording passes never use this recovery.

HDMI starts at 48 kHz. The sample rate selector also sets the WAV export rate. The window remembers the HDMI rate separately from the recorder rate and keeps a separate device selection for each output until you close it.

In a connected session, **Play mix** still previews the local sampler and **Esc** or **Stop audio** ends the preview. The top transport and **Space** operate the VS-1680. HDMI is for monitoring only. Select **S/PDIF** or **RCA line** for a synchronized recording pass.

## Move a song between machines

- **Atari to Linux**. Open `VSTUDIO.PRG` in ST Medium with its resource file alongside it. Use **8**, **T** or **Arrange → Tracker**. **J** and **H** load the two scores after confirmation. Press **4** for Session, choose an unused slot and save. Drop the resulting `SONG1.MID` through `SONG9.MID` onto the Linux Tracker. Stop audio first. A MIDI drop loads the notes with mixer moves off.
- **Linux to Atari**. An export contains a `SONG1.MID`. Place a copy under an unused `SONGn.MID` name on the working disk and load the matching number in Session. Check for existing songs and backups first. Never overwrite the only copy of a song. The two scores on the distributed disk have their own names, `JUNGLE.MID` and `TRIPHOP.MID`.
- **Remote GEM control**. The separate `VSCTRL.ST` build expects the control bridge on drive C. With the existing authorized connection, `sidecart/control.py` accepts `page tracker`, `key j` or `key h` and the corresponding prompt name `load-jungle` or `load-triphop`. Check the reported prompt before answering. Both the standard and control builds use the same song format. No cartridge firmware update is part of this build.

The common format is a format 0 Standard MIDI File with one tempo, 4/4, 24 ticks per quarter note, up to 128 bars and 4,096 channel events. One bar is one editable pattern with 16 rows. Rolls are separate MIDI strikes and releases. Each lane plays one voice at a time. For chords and irregular figures, use the note editor. Tracker protects complex cells. Notes on channels 9 through 16 remain in the song but block a stereo print or export until moved into the eight lanes.

| Action | Atari and Linux |
|---|---|
| Select a step | Click a cell or use arrow keys |
| Adjust pitch, velocity, gate | `-` / `+`, `[` / `]`, comma / period |
| Shift a strike or make a roll | **D** cycles delay from 0 to 5 ticks. **X** cycles 1, 2 and 3 hits. Rolls reset the delay and set short gates. |
| Apply or clear | **Enter** writes. **Delete** or **Backspace** clears. |
| Copy a full bar | **C**, move to an empty bar, **V** |
| Change bar | **<** or **>**. Linux also takes **Page Up** and **Page Down**. |
| Set tempo or length | Session on the ST. The Tracker header on Linux. |
| Undo or redo on Linux | **Ctrl+Z** or **Ctrl+Y** |

## Sounds and files

| Pass | Left | Right | MIDI keys at original pitch |
|---|---|---|---|
| 1 | Track 1 · Kick | Track 2 · Snare | 60 and 60 |
| 2 | Track 3 · Hats | Track 4 · Break | 60 and slice keys |
| 3 | Track 5 · Sub | Track 6 · Reese | 29 and 41 |
| 4 | Track 7 · Keys | Track 8 · Air | 53 and 65 |

Select a lane and drop a WAV on Tracker. Or drop a folder containing any of `01.wav` through `08.wav`. Missing slots in a folder use the built-in sounds. **Factory** restores all eight. The sampler accepts mono or stereo PCM at 8, 16, 24 or 32 bits, or 32-bit float. Use 8 to 192 kHz, 32 to 8,000,000 frames per file. Stereo sources are averaged to mono for separate recorder tracks. Silent or invalid files are rejected.

Trim a break to its exact endpoints before loading `04.wav`. Use at least 512 frames. Keys 60 through 75 pick the 16 equal slices in order. Keys 76 through 91 reverse the corresponding slices. Slices play at their original rate. The gate controls how long each can ring. The preview mix pans and soft-limits the parts. Each printed side carries only its own lane.

**Save** in Arrange stores the MIDI song. **Export WAV + MIDI** also preserves the loaded custom sounds as mono float WAVs in `kit/`. Reopen the MIDI and drop that kit folder to restore them. MIDI alone carries no samples. With the factory kit, use **Factory** to reproduce the built-in sounds.

Linux stores songs and exports under `~/.local/share/vs-studio/songs` and `~/.local/share/vs-studio/prints` by default. An absolute `VS_STUDIO_DATA_DIR` replaces the base folder. Otherwise `XDG_DATA_HOME` is respected. Each export has a stereo `Mix.wav`, eight mono WAVs, four stereo `Pair-*.wav` files, `SONG1.MID` and a `session.json` manifest written last. A missing manifest means the export did not finish. The 24-bit WAVs share the same start and duration including a 750 ms release tail. The two-second recording lead is added only during a synchronized pass.

## Prepare the VS-1680

Use a new test song or backed-up empty V-Tracks. Recording replaces audio from the current position. Verify the song title, input levels, available disk space and the two destination V-Tracks on the recorder before every pass. VS Studio cannot determine that the selected audio can safely be replaced.

- **Song**. Choose the same rate on both devices. The supported choices are 44.1, 48 and 32 kHz. For eight playback tracks, the recorder's MAS mode fits tracks 1 through 8. See [Roland Owner's Manual, page 58](https://static.roland.com/assets/media/pdf/VS-1680_OM.pdf#page=58).
- **S/PDIF**. Select the actual IEC958 or S/PDIF PCM on Linux. For an optical output use DIGITAL IN 2 and `MasterClk DIGIN2`. For coaxial use DIGITAL IN 1 and `DIGIN1`. Keep only the intended digital source selected. **Cue pair** opens a silent stereo stream. Wait for **Digital In Lock** on the Roland. If it reports Unlock, stop and check the clock, rate and source. See [Roland, pages 74 and 75](https://static.roland.com/assets/media/pdf/VS-1680_OM.pdf#page=74).
- **Analog stereo phono**. Here phono means left and right RCA connectors carrying line level. Use the compatible line output, suitable line cables or adapters and two line inputs on the VS. The app expects inputs 1 and 2 and `MasterClk INT`. Avoid a turntable phono preamp. Set gain on both sides using the recorder's meters. The Tracker meters show the source signal before the analog path.
- **MIDI**. Use a two-way MIDI interface to the Roland for transport and feedback. Set MMC Slave, MIDI OUT/THRU to Out, SysEx transmit and receive on, and Sync Generator to MIDIClk. Match the Roland tempo map to the song for a useful beat display. The sampler uses MIDI Start for the start time and the audio device clock for the music. See [Roland, page 133](https://static.roland.com/assets/media/pdf/VS-1680_OM.pdf#page=133).

The two digital input channels appear as IN 09 and IN 10 in VS Studio and DIGITAL on the recorder. When using EZ Routing, stereo-link the intended recording pair on the Roland for DIGITAL. Assign it to just that pair. Check that the readback shows left only on the odd bus and right only on the even bus. Keep unintended sends, effects returns and processing out of the recording. If the hardware reports a different route, stop and inspect it. See [Roland User's Guide, page 69](https://cdn.roland.com/assets/media/pdf/VS-1680_UG.pdf#page=69) and [EZ Routing, page 110](https://cdn.roland.com/assets/media/pdf/VS-1680_UG.pdf#page=110).

## Print four stereo passes

1. In the VS Studio window that owns the MIDI connection, press **8**. To start a connected session use `vs-studio --port "UM-ONE" --tracker` if that is the intended interface. A window sharing another session's socket cannot start a synchronized print. Turn **Moves** and **Capture** off in Arrange.
2. Test the path with the supplied `CHECK.MID`, a factory kit and **Hear pair**. Expect one hit on the left followed by two on the right, repeated four times. Check channel isolation on the recorder. Stop preview, load the music and confirm the song rate.
3. Select pair **1 + 2**. Use **V-Tracks** (**3**) to choose unused takes. Set **Routing** (**2**) for those two inputs only. In **Mixer** (**1**), arm just those two tracks. Return to zero with **Z**, wait for Stop and select **Read VS**. Resolve the specific message in Tracker before recording.
4. **Cue pair** holds silence. Confirm the clock lock or analog levels. Press **R** to review the exact destination, then **Start recording** only when ready. Check the physical REC indicator. After MIDI Start the player allows two seconds before the music. Stop is sent after the tail and one extra second. **S** sends an early Stop. A missing Start times out in three seconds. Continue or a second Start aborts the pass.
5. Confirm Stop on the VS. With the carrier still open, unarm the previous pair and check the take. Repeat from zero with **3 + 4**, **5 + 6**, then **7 + 8**, setting the new routes and arms each time. Choose the next pair and **Re-cue** without closing the digital output. Keep the song, kit, rate and master clock unchanged.
6. Check the first and last transients of the passes against the reference mix. A common sample clock helps with drift, but MIDI and host latency can still shift starts. Verify the alignment before committing a mix. Return the VS to its internal clock if it no longer needs the external source. Use **Release output** after Stop and save the VS song on the recorder.

If MIDI, audio, clock lock or the app fails, check the recorder immediately and use its physical Stop if necessary. A command sent over MIDI does not prove that the hardware recorded or stopped. Keep an interrupted take separate until checked.

During a pass, Tracker checks submitted frames against the MIDI start time. If writes miss their schedule by more than 25 ms plus 100 parts per million of elapsed time, the player reports the delay and the window requests Stop. A cue with no successful write for 250 ms blocks recording. If a write stays blocked that long during recording, the window can request Stop independently of the audio thread. These limits detect a stall at the player. A downstream mixer or recorder can still drop audio after accepting it. Check the take for gaps, especially on a busy computer.

## Use the Atari as a live sequencer

For the direct MIDI option, give the Atari its own Linux MIDI input. Choose that exact input in `vs-tracker listen`. Atari **Play** sends its song over MIDI. The Linux sampler plays incoming notes on channels 1 through 8 and releases the voices on MIDI Stop. This path does not arm tracks or send transport to the VS. Keep the Roland's own MIDI link separate. One MIDI output needs appropriate distribution to feed multiple devices.

For repeatable passes with the Roland, move the saved MIDI file to Linux and run the synchronized procedure above. The Linux owner then renders the whole score against one audio clock, including the roll spacing and the silent bars.

## Command line on Linux

From a release folder, list the real playback device and MIDI port names first. Set `OPTICAL_PCM`, `LINE_PCM` and `ATARI_INPUT` to the corresponding names on this machine before using the commands that play sound.

```sh
bin/vs-tracker ports
bin/vs-tracker export jungle Jungle48 --rate 48000
bin/vs-tracker export triphop TripHop44 --rate 44100
bin/vs-tracker export SONG2.MID MyTake --kit MyKit
bin/vs-tracker play CHECK.MID --device "$LINE_PCM" --pair 1
bin/vs-tracker play jungle --device "$OPTICAL_PCM" --spdif --pair 2 --rate 44100
bin/vs-tracker listen "$ATARI_INPUT" --device "$OPTICAL_PCM" --spdif --rate 44100
```

Export requires a new folder. `play` and `listen` use the preview mix unless `--pair 1` through `--pair 4` selects an isolated stereo pair. Stop the sampler with **Ctrl+C**. The digital option requests a two-channel PCM at the song rate, disables ALSA rate conversion and requires an `iec958`, `spdif` or explicit `hw:` device. Verify that a hardware name actually selects the optical connector. A desktop mixer can hold that device open. Resolve that conflict before recording. A playback error never switches the device automatically. Check the negotiated format displayed by Tracker. A 16-bit output cannot preserve a 24-bit export's full resolution.

## Build and reproduce

From the source root, use the [Linux build prerequisites](../linux/README.md) and [Atari tools](../README.md#build-on-linux). Use the Rust toolchain specified in `linux/rust-toolchain.toml`. A user install replaces the user's existing VS Studio commands. To keep the current install intact, run the binaries in `linux/target/release` directly.

```sh
python3 build_studio.py
python3 build_studio.py --sidecart-control C
cd linux
cargo build --workspace --release --locked
target/release/vs-studio --offline
```

Run the following checks from the source root with an owned TOS ROM in `TOS_ROM`. The Hatari runs use working copies of the images and a private X display. The audio checks require NumPy. The optional live MIDI test requires the Linux ALSA sequencer. It creates a temporary software port and sends notes only to the sampler using a file PCM. No hardware recording is part of these checks.

```sh
python3 test_tracker_hatari.py
python3 test_tracker_hatari.py --sidecart-control
python3 test_tracker_audio.py
python3 conformance/build.py --check
z3 tracker/timing.smt2
cd linux
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo test -p vs-studio --bin vs-studio --locked offline_buttons_and_keys -- --nocapture
cargo test -p vs-tracker --test stall --locked -- --nocapture
cargo test -p vs-tracker --test live --locked -- --ignored --nocapture
```

To compare the same edit on both systems, set `VS_TRACKER_COMPARE_MIDI` to the absolute path of `SONG2.MID` in the Hatari test's evidence directory. Then run `cargo test -p vs-studio --test tracker --locked -- --nocapture` from `linux`. The integration test compares the saved bytes and drops the Atari file back onto the grid. The existing project command `proofgate check` in the source root also checks the mixer and recording rules against their Lean models. The three Z3 checks negate the timestamp range, nearest-frame error bound and pair mapping. Each should return `unsat`.

## Gaps / not covered

Physical Mac Pro PCM names, optical lock, channel routing, converter levels, pass alignment and recording on the actual VS-1680 require a bench check. The Atari disk has emulator coverage. Physical 1040ST stability remains open. The sampler uses eight mono lanes. It does not time-stretch samples or transfer audio over MIDI or SidecarTridge.
