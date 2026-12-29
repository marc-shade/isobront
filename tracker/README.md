# Isobront Tracker

Write a pattern on the Atari or Linux. The same MIDI file opens on both. Linux plays the samples. Send a mono mix, a stereo mix or all eight lanes separately to the VS-1680. The Mac Pro target runs Linux. Use optical S/PDIF first, with stereo analog line out as the other option.

## Start without touching the recorder

From a local release folder, run `bin/isobront --offline`. This opens Tracker without connecting to MIDI or the Isobront control socket. With a user installation, use `isobront --offline` or the desktop action **Open Tracker offline**.

1. Choose **Jungle 172** and go to bar 5 for the break, or **Trip hop 84** for a slower groove. These are original arrangements of 96 bars each: 2:14 at 172 BPM and 4:34 at 84 BPM. Each opens with its first theme, leaves it for other parts and comes back to it. Both use the built-in sounds. Both stay inside what the Atari loads (128 bars and 2048 notes), and each leaves room for about 100 notes of your own.
2. Under **Stereo out**, select **HDMI** for a display or TV. Check its name and start at a low volume. For speakers connected to the computer, select **RCA line** and the desired PCM.
3. Click the top **Play** triangle or **Play mix** to hear the full song. Use **Space** to toggle playback, **P** to play and **S** to stop. The top square and **Stop audio** end the same preview. At its end the song starts again. **LOOP SONG** switches that off and on, also while the song plays: without it the song ends at its end. The choice is kept for the next start. **Loop bar** and **Solo lane** repeat the selected bar in any case. **Hear pair** plays the two selected lanes.
4. Select a cell. Try **Break**, click a section in the waveform to audition it, or right-click a section to hear it backwards. Press **Enter** to put the selection in the song. On the grid, right-click clears a cell.
5. Type a new name in **Name** and click **Save**. The list **Song** opens it again. **Export WAV + MIDI** works even with no audio device. It writes a new folder and shows its location.

## Listen over HDMI

In the offline window, the top **Play** and **Stop** buttons stay available on every page. Press **8** to choose a song and output. In **Arrange** (key **6**), use the ruler to choose the starting bar. **Play Song**, the top triangle, **Space** and **Shift+Space** all use the sampler on channels 1 to 8. Stop keeps your place in Arrange. To hear the mix from the beginning, return to Tracker and use **Play mix**. The **LOOP** switch in Arrange is the same one as **LOOP SONG** in Tracker.

The offline window selects the only HDMI output when PipeWire reports exactly one. For multiple displays, choose one in the list. After connecting or changing a display, click **Scan**. A display that you chose is used again when it is back. No other one takes its place until you choose it. The app leaves the desktop default output and volume alone.

Named display playback uses the PipeWire ALSA plug-in, `pw-dump` and `timeout`. On systems with direct ALSA HDMI ports, select the specific port by hand and check the TV volume first. Direct ALSA can bypass desktop volume controls. Some advertised ports may be unplugged.

If the computer briefly runs out of audio to send, the HDMI preview can resume on the same display. The window reports the gap. A song that starts again at its end, and a bar that repeats, go on after each gap. What plays once retries each interrupted block once, up to three times. If playback stops, check the selected device and reduce the load on the computer before retrying. Recording passes never use this recovery.

HDMI starts at 48 kHz. The sample rate selector also sets the WAV export rate. The window remembers the HDMI rate separately from the recorder rate and keeps a separate device selection for each output, also after a restart.

In a connected session the bar at the top is the Tracker's while its page is open. The top **Play** and **Stop**, **Space**, **P** and **S** start and stop the local sampler, as **Play mix** does. Play never goes to the VS-1680 there, and **Z**, **W**, **F**, **R** and **O** do nothing. **Esc** or **Stop audio** ends the preview too. **LOOP SONG** counts for it and for **PLAY** on the Mikro in PAD MODE. A recording pass plays the song once, whatever the switch says. **LOOP** in Arrange belongs to the MIDI song there. While the recorder is known to run, while it asks before recording, and while a recording pass is cued, the top bar is the recorder's on this page too, so that **Stop** reaches it. While the recorder has not shown that it stands still, for example because it does not answer or its settings are being read, **Stop** in the Tracker's bar is sent to the recorder too. On every other page the top transport and **Space** operate the VS-1680. HDMI is for monitoring only. Select **S/PDIF** or **RCA line** for a synchronized recording pass.

## Tracks on an instrument

On Linux each of the eight tracks can play on a synthesizer or drum machine on a MIDI port, in time with the sound of the computer. Below the name of each track a button says what the track plays on: **Samples**, **Instrument** or **Both**. It opens a menu:

- **Samples** plays the sounds of the kit, as before. **Instrument** sends the notes of the track to the instrument, and its samples are silent. **Both** does both.
- **MIDI port of the instrument** lists the ports that are plugged in. While the recorder answers, its port is not in the list, and a track that has this port plays its samples. A click on a port switches a track from **Samples** to **Instrument**. A track that you switch for the first time takes the port that another track has.
- **Channel** is 1 to 16. Tracks 1 to 4 begin on channel 10, the channel of the drums, and tracks 5 to 8 on the channel of their number.
- **Drum key** is there for tracks 1 to 4, whose notes choose a sample and no pitch. Every note of the track strikes this key. The keys begin as bass drum 36, snare 38, closed hi-hat 42 and open hi-hat 46. Tracks 5 to 8 strike the keys of their notes.

The choice counts at once, also while the song plays. It is the same for every song, and it is kept for the next start in `~/.config/isobront/settings.json`.

It counts for everything that you hear on this computer: **Play mix**, **Loop bar**, **Solo lane**, **Hear pair**, **Audition**, and the pads and **PLAY** of the Maschine Mikro. A recording pass to the VS-1680 and **Export WAV + MIDI** always have the samples of all eight tracks, and send no note to an instrument.

If an instrument cannot be used, its buttons turn orange, and a line below the grid says why. A track on **Instrument** is silent until its port is back. A track with no port plays its samples.

What to know about it:

- The sound of the instrument does not go through the computer. Connect it to your speakers, or to the recorder, by its own cable.
- Only notes are sent: when a key is struck, how hard, and when it is released. From the first note on the instrument also gets a sign of life ten times a second (MIDI's active sensing). Isobront changes no sound, volume or setting in the instrument. Choose its sounds there, for each channel that you use.
- A track strikes one key at a time. A chord that is inside a sample, as in some sounds for tracks 7 and 8, becomes the single note that is written.
- The notes follow the sound output. If no output is open, no note is sent. Over HDMI, a display that delays its sound comes later than the instrument.
- Every key is released when the song stops, when the output fails or hangs, also while the window is minimized, and when you close the window. An instrument whose MIDI port was unplugged gets the releases when the port is back.
- If the program is killed, the sign of life stops. An instrument that knows it then goes silent by itself, after about 0.3 seconds. A Roland D-20 did so when it was tried. An instrument that does not know it can hold a key: use its panic function, or switch it off and on.
- The sign goes on until you close the window, also when no track plays on that port any more. When it ends, an instrument that knows it cuts all that still sounds there.

## Move a song between machines

- **Atari to Linux**. Open `ISOBRONT.PRG` in ST Medium with its resource file alongside it. Use **8**, **T** or **Arrange → Tracker**. **J** and **H** load the two scores after confirmation. Press **4** for Session, choose an unused slot and save. Drop the resulting `SONG1.MID` through `SONG9.MID` onto the Linux Tracker. Stop audio first. A MIDI drop loads the notes with mixer moves off.
- **Linux to Atari**. An export contains a `SONG1.MID`. Place a copy under an unused `SONGn.MID` name on the working disk and load the matching number in Session. Check for existing songs and backups first. Never overwrite the only copy of a song. The two scores on the distributed disk have their own names, `JUNGLE.MID` and `TRIPHOP.MID`.
- **A song as text**. A song can also be one text file that a person or an agent writes. `isobront-tracker guide` tells the whole form, with an example. `isobront-tracker text SONG` prints a song in it, with the kit that a song of the library has. `isobront-tracker build FILE OUT.MID` makes the MIDI file. Both built-in songs come back byte for byte. A text holds the notes of the eight lanes and the tempo. A complex cell, or a note on channels 9 through 16, stops `text` with its place. Mixer moves are left out, and `text` says how many events those are.
- **Remote GEM control**. The separate `ISOCTRL.ST` build expects the control bridge on drive C. With the existing authorized connection, `sidecart/control.py` accepts `page tracker`, `key j` or `key h` and the corresponding prompt name `load-jungle` or `load-triphop`. Check the reported prompt before answering. Both the standard and control builds use the same song format. No cartridge firmware update is part of this build.

The common format is a format 0 Standard MIDI File with one tempo, 4/4, 24 ticks per quarter note, up to 128 bars and 4,096 channel events. One bar is one editable pattern with 16 rows. Rolls are separate MIDI strikes and releases. Each lane plays one voice at a time. For chords and irregular figures, use the note editor. Tracker protects complex cells. Notes on channels 9 through 16 remain in the song but block recording or export until moved into the eight lanes.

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

On Linux the **Kit** list above the sounds names every kit folder in `~/Music/Tracker-Kits` and in the folders one level below it, for example `My Set / 01-Dark`. A kit folder is a folder with any of `01.wav` through `08.wav`. The list is read each time it opens. The kit that you choose there, or drop as a folder, is kept in `~/.config/isobront/settings.json` and loaded again at the next start, with the recorder and offline. **Factory**, and the line **Factory kit** of the list, choose the built-in sounds, and that is kept too. A single WAV on a lane is not kept, and the list then names the kit with "(changed)". If the folder cannot be loaded at the next start, the built-in sounds play. The window says so once on the page that is open, and below the list until you choose a kit. The setting stays, so the kit is back when its folder is. An absolute `ISOBRONT_KITS_DIR` names another folder for the list. `isobront-tracker` takes a kit of this list by its name, from `--kit` or from the line `kit` of a song text.

Trim a break to its exact endpoints before loading `04.wav`. Use at least 512 frames. Keys 60 through 75 pick the 16 equal slices in order. Keys 76 through 91 reverse the corresponding slices. Slices play at their original rate. The gate controls how long each can ring. The preview mix pans and soft-limits the parts. In Individual mode each side carries only its own lane.

The list **Song** on the Tracker page names the saved songs, then **Jungle 172 (built-in)** and **Trip hop 84 (built-in)**. The field **Name** and the button **Save** store the open song. **Save** asks before it replaces the file of another song. The list and **Save** wait while the song plays. It is one library: ARRANGE and `isobrontctl song` open and save the same files.

The list shows the name of the open song, or `Untitled`, and reads the folder each time it opens. `Not saved.` means the song has edits that are not saved, or that you chose another kit than the song has. A saved song from the list gives `Opened NAME.` A built-in song or a dropped MIDI file has no name, and the page says `Save keeps this song under a name.` or what it changed in the file. Before unsaved edits are lost the page asks `Discard the unsaved edits?` with `Cancel and save to keep this song.` and the buttons **Cancel** and **Discard and load**. When only your choice of a kit would be lost, it asks `Discard the choice of the kit?` with `This song is not saved with KIT. Cancel and save to keep it.` A song file that cannot be read says why, and the open song stays. If the folder of songs cannot be read, the list says why, and the built-in songs stay. With no place for files at all, the reason stands in place of the list and **Save**.

A saved song notes its kit:

- The note is a file of its own beside the song: `NAME.kit` beside `NAME.mid`. A program that does not know it leaves it alone. The Atari reads no such note. There a song is its MIDI file only.
- In a window that uses the Tracker, every **Save**, on the Tracker page and in ARRANGE, notes the kit that plays. In ARRANGE, a kit with one changed sound gives `The song NAME notes the kit KIT. The single sound on a lane is not kept.`
- A window that has not used the Tracker yet has loaded no kit. A **Save** in ARRANGE there keeps the song's note, and under a new name the song takes the note with it. A song without a note leaves none on a file that it replaces. `isobrontctl song save` does the same.
- If a note cannot be written or carried, the song is saved without a note, and the note of a replaced file does not stay. The Tracker page says `Saved NAME. The kit of "NAME" is not noted: REASON`. ARRANGE shows the part from `The kit of "NAME"` on. `isobrontctl song save` prints `Saved PATH.` and then that part, and ends with code 0. If the older note cannot be taken away either, the message says `The note that was there before stays.`
- The window loads the kit when a song with a note becomes the open song, whichever page or command opened it. If the window has not used the Tracker yet, the kit is there when you first use it.
- The built-in kit is noted too. Such a song brings the built-in sounds back.
- A kit with one sound changed by a dropped WAV is noted without that sound. **Save** says so: `Saved NAME with the kit KIT. The single sound on a lane is not kept.` For the built-in sounds these messages say `the Factory kit`.
- Opening a song does not change the kit that is kept for the next start. Only the **Kit** list, a dropped kit folder and **Factory** do that.

A song without a note leaves the kit as it is. If the noted folder is gone or holds no kit, the built-in sounds play. The window says so and names the reason below the **Kit** list.

The built-in sounds that play then are not the kit of that song. So a **Save** leaves its note as it is, and under a new name the song takes the note with it. The Tracker page says `Saved NAME. The song keeps the note of its kit, which was not loaded.` ARRANGE shows `The song NAME keeps the note of its kit, which was not loaded.` When you choose a kit, with the **Kit** list, a dropped kit folder or **Factory**, that kit is the kit of the song from the next **Save** on.

**Save** stores the MIDI song and notes its kit, not the samples. **Export WAV + MIDI** also preserves the loaded custom sounds as mono float WAVs in `kit/`. Reopen the MIDI and drop that kit folder to restore them. MIDI alone carries no samples. With the factory kit, use **Factory** to reproduce the built-in sounds.

Linux stores songs and exports under `~/.local/share/isobront/songs` and `~/.local/share/isobront/prints` by default. An absolute `ISOBRONT_DATA_DIR` replaces the base folder. Otherwise `XDG_DATA_HOME` is respected. Each export has a stereo `Mix.wav`, eight mono WAVs, four stereo `Pair-*.wav` files, `SONG1.MID` and a `session.json` manifest written last. A missing manifest means the export did not finish. The 24-bit WAVs share the same start and duration including a 750 ms release tail. The two-second recording lead is added only during a synchronized pass.

## Prepare the VS-1680

Use a new test song or backed-up empty V-Tracks. Recording replaces audio from the current position. Verify the song title, input levels, available disk space and every destination V-Track on the recorder before every pass. Isobront cannot determine that the selected audio can safely be replaced.

- **Song**. Choose the same rate on both devices. The supported choices are 44.1, 48 and 32 kHz. For eight playback tracks, the recorder's MAS mode fits tracks 1 through 8. See [Roland Owner's Manual, page 58](https://static.roland.com/assets/media/pdf/VS-1680_OM.pdf#page=58).
- **S/PDIF**. Select the actual IEC958 or S/PDIF PCM on Linux. For an optical output use DIGITAL IN 2 and `MasterClk DIGIN2`. For coaxial use DIGITAL IN 1 and `DIGIN1`. Keep only the intended digital source selected. **Cue mix** or **Cue pair** opens a silent stereo stream. Wait for **Digital In Lock** on the Roland. If it reports Unlock, stop and check the clock, rate and source. See [Roland, pages 74 and 75](https://static.roland.com/assets/media/pdf/VS-1680_OM.pdf#page=74).
- **Analog stereo phono**. Here phono means left and right RCA connectors carrying line level. Use the compatible line output, suitable line cables or adapters and two line inputs on the VS. The app expects inputs 1 and 2 and `MasterClk INT`. Avoid a turntable phono preamp. Set gain on both sides using the recorder's meters. The Tracker meters show the source signal before the analog path.
- **MIDI**. Use a two-way MIDI interface to the Roland for transport and feedback. Set MMC Slave, MIDI OUT/THRU to Out, SysEx transmit and receive on, and Sync Generator to MIDIClk. Match the Roland tempo map to the song for a useful beat display. The sampler uses MIDI Start for the start time and the audio device clock for the music. See [Roland, page 133](https://static.roland.com/assets/media/pdf/VS-1680_OM.pdf#page=133).

The two digital input channels appear as IN 09 and IN 10 in Isobront and DIGITAL on the recorder. When using EZ Routing, stereo-link the intended recording pair on the Roland for DIGITAL. Assign it to just that pair. Check that the readback shows left only on the odd bus and right only on the even bus. Keep unintended sends, effects returns and processing out of the recording. If the hardware reports a different route, stop and inspect it. See [Roland User's Guide, page 69](https://cdn.roland.com/assets/media/pdf/VS-1680_UG.pdf#page=69) and [EZ Routing, page 110](https://cdn.roland.com/assets/media/pdf/VS-1680_UG.pdf#page=110).

## Send a mix or separate lanes to the VS-1680

Open **Tracker with VS-1680** from the desktop or run `isobront --tracker`. If Isobront already owns MIDI this opens Tracker in that window. **8** does the same from any page. In an offline window, stop the preview and click **Connect VS-1680** to keep the song, edits, undo history and kit in the same window. If another window already has the connection, the offline editor keeps its song. Click **Save** and choose the song in the **Song** list of the connected window. Its kit comes with it. A single sound that you dropped on a lane does not: export, and drop the exported kit folder there. A control socket can operate the mixer, but synchronized recording requires the window that owns MIDI and the local audio clock.

Choose the output under **Stereo out** and a mode under **Send to VS-1680**. HDMI lets you hear the selection without a recording. Use **RCA line** or **S/PDIF** to send audio to the recorder. **Play mix** always previews the stereo master. **Hear output** or **Hear pair** previews the selected transfer.

| Mode | Audio | VS destination |
|---|---|---|
| **Mono mix** | Average of the finished left and right mix on the left output. The right output is silent. | One unlinked track, T1 through T16. |
| **Stereo mix** | Left and right master in a single pass. | Choose T1+2, T3+4 and so on through T15+16. |
| **Individual** | Each lane stays separate. A two-channel connection carries up to two lanes per pass. | Choose T1 to T8 or T9 to T16. Lanes 1 and 2 go to the first two tracks of the bank, 3 and 4 to the next two, and so on. |

In **Individual**, select the first pair that contains notes. Empty lanes are skipped. A right-only lane stays on the right input and records on the even track. Its partner stays unarmed. **Next pair + zero** skips empty pairs. On the VS, turn Link off for a single destination and for independent control of paired faders. With linked destinations, verify left/right separation and input panning. MAS songs can use only tracks 1 to 8. See the [Roland guide on recording modes](https://cdn.roland.com/assets/media/pdf/VS-1680_UG.pdf#page=52), [input panning](https://cdn.roland.com/assets/media/pdf/VS-1680_UG.pdf#page=57) and [Stereo Link](https://cdn.roland.com/assets/media/pdf/VS-1680_UG.pdf#page=77).

Read the piece count beside each destination. Amber means the VS reported existing audio on that V-Track. **0 pieces** means the last read found none. **unread** means the count is unknown. Stop the VS and use **Read VS** to refresh. The routing and recording dialogs also request a fresh count. To protect existing audio, choose another take in **V-Tracks** (**3**) and check it before arming. Tracker never switches takes for you.

### Record a pass

1. Check the physical audio connection, rate and master clock above. The MIDI interface carries commands and timing. Connect audio separately. For a channel check, load `CHECK.MID` with the factory kit. In **Individual** select **1 + 2** and **Hear pair**. Listen for one hit on the left followed by two on the right. Stop the preview, load the music and select the mode and destination.
2. In Arrange (**6**) turn off **Moves** and **Capture**. In **V-Tracks** (**3**) choose empty or backed-up takes. Confirm the VS song and takes on the recorder. Return to zero with **Z** on that page, wait for Stop, then click **Read VS** in Tracker (**8**). On the Tracker page **Z** reaches the recorder only while the top bar is the recorder's, for example while a pass is cued. If needed, **Set MIDI clock…** asks before changing the sync generator. This is separate from the audio master clock.
3. **Route & arm…** shows exactly which inputs will feed the selected busses, which feeds will be removed and which other armed tracks will return to Play. **Apply routing and arms** saves the previous routing under **Before restore** in Routing (**2**) when it changes. The recorder stays stopped and the takes stay selected. If the setup already matches, continue to cue. You can also route and arm manually in Routing and Mixer.
4. Choose **Cue mix** or **Cue pair**. Tracker queues silence and checks that ALSA is running before showing **Carrier open**. Check analog levels or digital lock on the VS. Resolve any message in Tracker. **Review…** or **R** checks the arms and shows the exact track and V-Track for each input. Only click **Start recording** if those takes may be replaced. Check the physical REC indicator.
5. After MIDI Start, the music begins with two seconds of lead-in. Switch to **Mixer** (**1**) and adjust track levels, pan or effects send levels while the pass runs. A second controller can also adjust those controls. Input changes, new routes, takes, arms and song edits are blocked during a pass. Click **Tracker (8)** to return. **S** stops early. A missing Start times out after three seconds. Continue or another Start interrupts the pass.
6. The app requests Stop after the tails and an extra second. Confirm Stop and check the take. For individual lanes, **Next pair + zero** keeps the output open, cues the next occupied pair and returns the VS to zero. Repeat the routing and recording confirmations. For a retake use **Re-cue** and **Z**. Neither action starts recording.
7. Verify the start and end of each take against the stereo mix. MIDI and host latency can shift starts. After the last Stop, disarm the tracks, restore any desired routing and sync settings, return to internal clock if appropriate, and use **Release output**. Save the song on the recorder. A routing backup contains routing switches only.

If MIDI, audio, clock lock or the app fails, check the recorder immediately and use its physical Stop if necessary. A command sent over MIDI does not prove that the hardware recorded or stopped. Keep an interrupted take separate until checked.

During a pass, Tracker checks submitted frames against the MIDI start time. If writes miss their schedule by more than 25 ms plus 100 parts per million of elapsed time, the player reports the delay and the window requests Stop. A cue with no successful write for 250 ms blocks recording. If a write stays blocked that long during recording, the window can request Stop independently of the audio thread. These limits detect a stall at the player. A downstream mixer or recorder can still drop audio after accepting it. Check the take for gaps, especially on a busy computer.

## Use the Atari as a live sequencer

For the direct MIDI option, give the Atari its own Linux MIDI input. Choose that exact input in `isobront-tracker listen`. Atari **Play** sends its song over MIDI. The Linux sampler plays incoming notes on channels 1 through 8 and releases the voices on MIDI Stop. This path does not arm tracks or send transport to the VS. Keep the Roland's own MIDI link separate. One MIDI output needs appropriate distribution to feed multiple devices.

For repeatable passes with the Roland, move the saved MIDI file to Linux and run the synchronized procedure above. The Linux owner then renders the whole score against one audio clock, including the roll spacing and the silent bars.

## Command line on Linux

From a release folder, list the real playback device and MIDI port names first. Set `OPTICAL_PCM`, `LINE_PCM` and `ATARI_INPUT` to the corresponding names on this machine before using the commands that play sound.

```sh
bin/isobront-tracker ports
bin/isobront-tracker export jungle Jungle48 --rate 48000
bin/isobront-tracker export triphop TripHop44 --rate 44100
bin/isobront-tracker export SONG2.MID MyTake --kit MyKit
bin/isobront-tracker play CHECK.MID --device "$LINE_PCM" --pair 1
bin/isobront-tracker play jungle --device "$OPTICAL_PCM" --spdif --pair 2 --rate 44100
bin/isobront-tracker listen "$ATARI_INPUT" --device "$OPTICAL_PCM" --spdif --rate 44100
```

Songs as text need no playback device:

```sh
bin/isobront-tracker guide
bin/isobront-tracker text jungle > jungle.txt
bin/isobront-tracker check jungle.txt
bin/isobront-tracker build jungle.txt SONG3.MID
bin/isobront-tracker save jungle.txt --name "Night bus" --kit "My Set / 01-Dark"
```

`check` says `Valid.` with the size of the song, or tells each fault with its line and with what is allowed there. `save` puts the song into the library that the list **Song**, ARRANGE and `isobrontctl song` use. It notes the kit, and mixer moves are off. The name is the line `title` of the text, or `--name`. `build` and `save` replace nothing without `--yes`. The song that `save` replaces stays as `NAME.bak`.

`export` and `play` take a song text too, and then the kit that it names. With a song of the library they take the kit that is noted beside it. `--kit` wins over both. It takes a name of the **Kit** list or a folder. A kit that is not there or cannot be loaded stops `export`, `play` and `save`. `check` and `build` need no sound, so they note it and go on.

Two commands measure what the sampler plays, for somebody who cannot hear it:

```sh
bin/isobront-tracker kit --list
bin/isobront-tracker kit --kit "My Set / 01-Dark"
bin/isobront-tracker report jungle.txt
bin/isobront-tracker report jungle.txt --json
```

`kit` tells of each sound its length, level and notes, where its energy is, and the tempo of the break. Without `--kit` it is the built-in kit. `kit --list` prints the names of the **Kit** list. `report` measures a whole song and then each 8 bars of it: the levels of the lanes and of the mix, the limiter, repeated bars, notes whose sound is over before their gate, cut notes, kicks that sound with a bass, and notes of two lanes that clash: first those a semitone apart, then the major sevenths. It takes the same songs and the same kit as `export`, and refuses what `export` refuses. Both calculate at 44.1 kHz, whatever `--rate` says, and open no output. `--json` prints the same numbers as one JSON value. The text shows 8 clashes and sevenths and 8 cut notes of a part, the JSON all.

**Not sure** stands beside a note when much of the sound is noise, when two keys are neighbours, or when the strongest tone is more than 35 cents from its key. A lane without a sure note takes no part in the search for clashes, and the report names it. The notes are the tones that are strong in a sound, down to 7 dB below the strongest. A tone 19, 28, 31 or 34 semitones above another one counts as its overtone. It is told and takes no part in a clash, and a real note at such a distance is taken for one too. The tempo of a break is exact for its length. It is sure when at least 4 of the 16 slices begin with a hit, and these are three quarters of all hits or of the slices. The report measures. It does not know whether a song is good.

The exit code is 0 for done, 1 for not done or not all of it, 2 for a command line that is not understood and 3 for a song text with faults. With 3 nothing was written and no output was opened.

Export requires a new folder. `play` and `listen` use the preview mix unless `--pair 1` through `--pair 4` selects an isolated stereo pair. Stop the sampler with **Ctrl+C**. The digital option requests a two-channel PCM at the song rate, disables ALSA rate conversion and requires an `iec958`, `spdif` or explicit `hw:` device. Verify that a hardware name actually selects the optical connector. A desktop mixer can hold that device open. Resolve that conflict before recording. A playback error never switches the device automatically. Check the negotiated format displayed by Tracker. A 16-bit output cannot preserve a 24-bit export's full resolution.

## A contest of AI programs

`contest/contest.py` lets several AI programs each write a song for the same brief. They judge the songs without names, and you have the last word. It needs Python 3.12, bubblewrap (`bwrap`), `isobront-tracker` on the search path, and the AI programs with their own sign-ins. **It spends what their accounts allow.** The makers of these programs get your brief, the guide, and the names of the kit and of its sounds.

A brief is a text file that you write. The lines with a word at their beginning come first, and the style comes below them. The tempo and the length are one number or a range, and every song has to keep to them. `rounds` and `repairs` are 3 when they are not there.

```text
tempo 80-90
bars 48-64
kit Factory kit
rounds 3
repairs 3
Slow and heavy, with drums far away.
The melody comes late, and comes back changed.
```

These commands start in the folder `tracker`. With a link to `contest.py` in a folder of your search path they start everywhere. Begin with `trial`, which says whether the programs are signed in and what they can see.

```sh
contest/contest.py trial
contest/contest.py run "Night bus" --brief brief.txt
contest/contest.py rank "Night bus" B A C
```

`run` first looks for the programs, the kit and the names in the song library. Then it says what it read in the brief and how many answers it asks for, and begins on your word. Three programs with 3 rounds and 3 repairs give 12 answers when nothing has a fault, and 48 at most.

It gives each program the guide, the table of the kit's sounds, the numbers of the two built-in songs for a comparison, and the brief. From round 2 on the program also gets its own last song and the report of it. An answer with faults goes back with its faults, at most `repairs` times in a round. The last song without a fault counts.

A program that ends with an error is asked three times. One that is late or whose answer is empty is asked once, because that can cost as much as a song. Neither uses up a repair. If there is still no answer, `run` stops and says so. The same command goes on where it was, also after **Ctrl+C**, and pays for no answer twice. With `--as-is` it goes on with the songs that are there, and asks for none that failed.

After the last round each song gets a letter by lot. It loses its title, its comments and the names of its patterns, because a program can sign its work there. All songs get the same loudness. `run` writes them into the page `results.html`, puts them into the song library as `Contest Night bus A` and so on, and lets each program rank all of them with one sentence for each. No program is told that one of the songs is its own. The page is there before the programs judge, so you can listen meanwhile. `rank` enters your ranking, once. Only then the page names the makers. It shows all rankings side by side, and for each song the rounds, the faults, the time and the tokens. To rank before all programs have judged, stop `run` with **Ctrl+C**, enter your ranking, and start `run` again.

A contest is a folder in `~/Music/Tracker-Contests`, or in the folder behind `--folder`. It keeps every prompt and every answer, and only you can read it. Its folders `work` and `judges` and its file `sealed.json` tell who made which song: look into them after your ranking.

The programs stand in `contest/contestants.json`. A `contestants.json` in the folder of the contests, or the file behind `--contestants`, takes its place: for another model, another account, or one more program. An entry has these fields:

- `name`, and `command` as a list of words.
- `kind`: how the program takes the prompt and gives the answer. `claude`, `codex` and `agy` are the forms of Claude Code, Codex and Antigravity. A program of the kind `text` reads the prompt and prints the song.
- `reads`: what the program may read of your home folder. `keeps`: what it may also change, which is its sign-in. `covers`: what it finds empty in both, for example your own instructions and your older sessions.
- `keyring`: the marks of the entry in the keyring of the desktop that holds its sign-in, as Antigravity has one. The program can read and renew this entry and sees no other. This needs `xdg-dbus-proxy`.
- `env`: variables for the program. `minutes`: how long an answer may take, 30 when it is not there. A contest keeps its own copy of the list: change `minutes` there when a program was late, and go on.
- `tools`: what the program can use beside its model, in words for the page. The commands in the list switch off what they can. What is left: nothing for Claude Code, small calculations in JavaScript for Codex, and the search in the web, sub-agents and pictures for Antigravity. The task asks all of them to work without tools.

Each program runs in a box of bubblewrap. It sees the system, an empty folder, and of your home folder only what its entry names. It keeps the network, because its model is there. `trial` tries whether a program is closed: it hides two secret words and asks for them, and then it asks for the instructions about you. It compares the answer with your own instructions and shows how it begins. That costs two calls for each program. `--open` runs the programs without the box, and the page says so.

One contest is one song of each program. Another try can end in another order. The judges read notes and measured numbers, and hear nothing.

## Build and reproduce

From the source root, use the [Linux build prerequisites](../linux/README.md) and [Atari tools](../README.md#build-on-linux). Use the Rust toolchain specified in `linux/rust-toolchain.toml`. A user install replaces the user's existing Isobront commands. To keep the current install intact, run the binaries in `linux/target/release` directly.

```sh
python3 build_studio.py
python3 build_studio.py --sidecart-control C
cd linux
cargo build --workspace --release --locked
target/release/isobront --offline
```

Run the following checks from the source root with an owned TOS ROM in `TOS_ROM`. The Hatari runs use working copies of the images and a private X display. The audio checks require NumPy. The optional live MIDI test requires the Linux ALSA sequencer. It creates a temporary software port and sends notes only to the sampler using a file PCM. No hardware recording is part of these checks. The tests of the contest run inside `cargo test`: they call no AI program, and they need Python 3.12 with PyGObject, bubblewrap, `dbus-daemon` and `xdg-dbus-proxy`.

```sh
python3 test_tracker_hatari.py
python3 test_tracker_hatari.py --sidecart-control
python3 test_tracker_audio.py
python3 conformance/build.py --check
z3 tracker/timing.smt2
z3 tracker/destinations.smt2
cd linux
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo test -p isobront --bin isobront --locked offline_buttons_and_keys -- --nocapture
cargo test -p isobront --bin isobront --locked connected_transfer -- --nocapture
cargo test -p isobront-tracker --lib --locked cue_buffers -- --nocapture
cargo test -p isobront-tracker --test stall --locked -- --nocapture
cargo test -p isobront-tracker --test live --locked -- --ignored --nocapture
```

To compare the same edit on both systems, set `ISOBRONT_TRACKER_COMPARE_MIDI` to the absolute path of `SONG2.MID` in the Hatari test's evidence directory. Then run `cargo test -p isobront --test tracker --locked -- --nocapture` from `linux`. The integration test compares the saved bytes and drops the Atari file back onto the grid. The existing project command `proofgate check` in the source root also checks the mixer and recording rules against their Lean models. The Z3 checks cover timing, lane mapping, bank coverage and separation. Each file should return `unsat` three times. The connected UI test compares ALSA output with the renderer while operating the mixer and a second control client. It also replays the captured PCM and readbacks through the virtual VS-1680 to check its 16-bit V-Track contents.

## Gaps / not covered

Physical Mac Pro PCM names, optical lock, channel routing, converter levels, pass alignment and recording on the actual VS-1680 require a bench check. The Atari disk has emulator coverage. Physical 1040ST stability remains open. The sampler uses eight mono lanes. It does not time-stretch samples or transfer audio over MIDI or SidecarTridge. The **Kit** list on Linux was tried with small test kits and files in the place of outputs, not by ear. The Atari has no such list. No song is deleted or renamed in the window. If you remove a song file by hand, its kit note stays as a small file. A window that has a song open does not notice when `isobront-tracker save --yes` replaces its file. A text may let a note last until its key begins again, as Trip hop 84 does. The page plays and shows such a cell. It refuses a change that keeps the key and the gate, with `This key would overlap another note.` The contest was tried with programs that stand in for the AI programs, not yet with these.
