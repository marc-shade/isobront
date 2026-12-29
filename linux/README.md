# Isobront for Linux

Use `isobront --offline` to write music without opening the MIDI link. Choose **Jungle 172**, check **Stereo out → HDMI** for the display name and click **Play** or **Play mix**. **Space** toggles local playback. The [Tracker guide](../tracker/README.md) covers HDMI discovery, the Atari files, S/PDIF and analog outputs, the `isobront-tracker` sampler and recording a mono mix, a stereo mix or eight separate lanes on the VS-1680.

Controls a Roland VS-1680 recorder over MIDI: transport, 16 tracks and 10 inputs
with level, pan, mute, solo, arming and meters, and EQ, sends and effect inserts
of every strip, V-Tracks, bus routing and the four effect units. It is the Linux port of the Atari
program in the folder above, and follows its MIDI behaviour message by message.

![Mixer page while the recorder plays: 16 tracks and 10 inputs with faders and meters, and EQ, inserts and sends of track 1](screenshots/mixer.png)

| | |
|---|---|
| ![Arrange page: the song's 16 channels by bars, and the notes of one channel](screenshots/arrange.png) | ![Audio page: the waveform of a V-Track with a part marked for an edit](screenshots/audio.png) |
| ARRANGE: the sequencer's song and the notes of a bar | AUDIO: the waveform of a V-Track, with a part marked |
| ![Session page: the recorder's settings, song, locators, mixes and gamepad](screenshots/session.png) | |
| SESSION: the recorder's settings, song, locators and mixes, and the gamepad | |

The pictures show the program with the [model of the recorder](#without-a-recorder)
and a made-up song.

## Install

Needs Rust (the version in `rust-toolchain.toml`) and, on Fedora,
`alsa-lib-devel libxkbcommon-devel wayland-devel`.

    ./install.sh              # for your user; --uninstall removes it

Connect a MIDI interface in both directions. On the recorder's MIDI page set
SysEx Rx and SysEx Tx to On, and Control Change Rx to On. Isobront asks every
interface for a VS-1680 and takes the one that answers, whatever its Device ID.

### Coming from VS Studio

Isobront was called VS Studio until December 2026. `install.sh` does not run
while a VS Studio window is open. It removes `vs-studio`, `vsctl`, `vs-tracker`
and their launcher, and renames the folders `vs-studio` in `~/.local/share` and
`~/.config` to `isobront`. A link with the earlier name stays there, for scripts
that use it. When both folders are there, it moves nothing and says so.

Without the installer Isobront uses the earlier folder for as long as it is the
only one. `VS_STUDIO_DATA_DIR` and the other variables that began with
`VS_STUDIO_` still work where the one with `ISOBRONT_` is not set. Songs as text
that begin with `vs-tracker-song 1` can be read. The commands have new names:
`vs-studio` is `isobront`, `vsctl` is `isobrontctl`, and `vs-tracker` is
`isobront-tracker`.

## Window

| Control | Use |
|---|---|
| TRACKER, key `8` | Eight lanes, bar editing, mono or stereo mixdown and separate tracks. On this page the top bar is the Tracker's, also when the recorder is connected: **Play**, **Stop**, Space, `P` and `S` start and stop the song on this computer, like **Play mix**, and Play never goes to the recorder. The other transport keys do nothing there. The recorder has the bar there only while it is known to run, while it asks before recording, and while a pass to it is cued, so that Stop reaches it. While the recorder has not shown that it stands still, Stop in the Tracker's bar is sent to it too. The gamepad follows the bar: its Play, Stop and Play / Stop work the song on this computer, and its locators do nothing then. The **Open Tracker offline** desktop action gives the top transport to the sampler on every page. The list **Song**, the field **Name** and **Save** open and save songs there: see [Songs as files](#songs-as-files). |
| Fader, pan | drag; Shift for fine; wheel or arrow keys for single steps; double-click for 0 dB or centre |
| Number at the top of a strip, left and right arrow | select the strip for the panel below |
| EQ / FX, key `E` | open or close that panel: phase, fader group, EQ, sends, inserts |
| Coloured word on a track | click to choose play, arm, source or mute |
| Keys | `Z` zero, `W` rewind, `F` forward, `S` stop, `P` play, `R` record, `O` punch out, Space play or stop. On the TRACKER page they are the Tracker's: see that row |
| ROUTING, key `2` | which strip feeds which of the 16 busses; save it under a name and restore it |
| V-TRACKS, key `3` | which V-Track each track uses; changes only while the recorder stands still |
| EFFECTS, key `4` | the four effect units: every field, return level and master insert; loads another effect or a patch after a question. Left and right arrow choose the unit |
| AUDIO, key `5` | name, number of pieces and waveform of any V-Track, and the recorder's own edits: copy, move, insert, cut, erase, swap, undo and redo, each after a question. Drag over the waveform to mark a part, turn the wheel to zoom, hold Shift to scroll |
| ARRANGE, key `6` | the sequencer's song: 16 channels by bars, each cell with its number of notes. Arrow keys, Home and End move; Enter opens the bar's notes; `C` copies the bar and `V` pastes it into an empty one; Delete clears it; `L` moves the song there; Ctrl+Z and Ctrl+Y undo and redo; Ctrl+S saves; Shift+Space plays the song without the recorder |
| SESSION, key `7` | the recorder itself: model and Device ID, its seven MIDI settings, the title of its song and how many songs its disk has, its 8 locators, and mixes (levels and pans of the 16 tracks) saved under names. The page reads settings and song when it opens. Changing the sync generator, renaming the song, storing a locator and recalling a mix each ask first; the first three and the mix are read back from the recorder, and the line on top tells the result. A recall saves the mix from before as "Before recall 1", 2 and so on. New song... shows the steps on the recorder and the number of songs before and now |
| Gamepad | the Atari's joystick. The left stick or the hat is up, down, left and right; the first two buttons are Fire (A and B on a pad that has those). The SESSION page says what each of the five does: one of the Atari's four presets, or any of its 24 actions for each input. Save writes the Atari's file format to `~/.config/isobront/joymap.cfg` and keeps the file from before as `joymap.bak`; a `JOYMAP.CFG` copied there from the Atari's disk is read, and replaced at the next save. Without a saved map: on the mixer left and right choose the strip and up and down move its fader one step, the strip first when both come together; on EFFECTS and AUDIO left and right choose the unit or the track; on the other pages the directions do nothing, as on the Atari; Fire plays, or stops while the recorder or the song goes. A stick counts from half of its way until it is back at a quarter. Record asks as the `R` key does. On the SESSION page a press only chooses its input. The gamepad counts only while this window has the focus, so that a game played with it moves nothing here; while a text field or a question has the keyboard, it does nothing either. On the TRACKER page it follows the bar there: see that row |
| Akai MIDImix | a USB mixer whose faders move the recorder's. Choose its port once on the SESSION page. The eight columns are tracks 1 to 8, or 9 to 16 after BANK RIGHT: fader level, knobs from the top FX1 send level, FX2 send level and pan, MUTE and REC ARM as the window's M and ARM. These two do nothing to a track's status while the recorder records. The lamps show what the recorder has. A fader or knob moves nothing until it passes the recorder's value, which is read again first if it was not heard in the last quarter of a second; until then a pink outline on the mixer page shows where it stands and which way to go. A pink line marks the eight tracks it works now. SEND ALL tells the window where all controls stand. It does not record. MASTER and SOLO do nothing |
| Maschine Mikro | Native Instruments' pad controller, the first generation (USB 17cc:1110), as remote control with a display. It is used as soon as it is plugged in, also while the window is hidden; the SESSION page or `isobrontctl mikro off` leaves it alone. PLAY plays, and stops what goes; with PAD MODE, and after it while the Tracker's song plays, it is for that song (see "The Tracker's sound on this computer"). RESTART returns to zero. The arrows beside it wind while they are held. SELECT, MUTE and SOLO say what the 16 pads do to the 16 tracks; the arrows beside NAV choose the track before or after. F1, F2 and F3 let the knob turn level, pan or a send to FX1; F3 again takes FX2. Turned quickly, or not with SHIFT, a step counts up to four. REC held together with pads arms and disarms their tracks. REC alone asks on the display, which names the armed tracks: ENTER starts the recording, anything else does not. ENTER counts when the display has named the tracks for a moment, and the recorder is then asked once more which tracks are armed; with other tracks than those nothing is recorded, and the display names the new ones. The window shows the same question, and either can answer, once; a yes in the window gets the same check. REC while it records punches out. While the recorder records, only PLAY, REC, the choice of a track and the knob work; MUTE, SOLO and F1 to F3 keep what they had. A lit button is on, a glowing one does something now, a dark one does nothing |
| Notes of a bar | arrows move by the grid, Page Up and Down by a bar, Shift with up or down by an octave; Enter puts a note or takes the one there away; with a note selected, `+` and `-` change its velocity, `[` and `]` its length, Delete removes it; Esc goes back to the bars |
| METERS | asks the recorder to send its meters; it is off when the recorder starts |

Restoring a routing checks each row of switches on the recorder before it sends
the next one, and saves the routing from before as "Before restore 1", 2 and so on. The
files are in `~/.local/share/isobront/routing`, in the format of the Atari's
`ROUTE1.SYX`.

A mix is the level and pan of the 16 tracks. `isobrontctl mix save NAME` reads both
rows and keeps them in `~/.local/share/isobront/mixes`, in the format of the
Atari's `VSMIX.SYX`; `isobrontctl mix restore NAME --yes` sends them, reads both rows
back, and saves the mix from before as "Before recall 1", 2 and so on. A mix
saved from a recorder with another Device ID is not used. Before a recall, in
the window and in `isobrontctl`, both rows are read from the recorder again, and the
mix from before is kept only as the recorder reported it: when one of the 32
values did not come, nothing is recalled. In the window the recall is given up
when the recorder or its song changes, or the page is left, before that read
is done. A result of a change that another program sent is shown there with
"sent from elsewhere".

Recording always asks first, and reads from the recorder which tracks are armed
while it asks. After the yes it asks the recorder once more and records only if
the same tracks are armed. The question says so while it waits, for at most a
second and a half; with other tracks it names those, and you answer again. The recorder has no way to report that it records, so the display
says "Record sent" until it stops; "Recording" appears when REC was pressed on
the recorder itself. Check its REC light.

`--` means the recorder has not reported a value. A dim number or an outlined
button was sent and is not confirmed yet. Values changed on the recorder itself
show up within about ten seconds, or at once if it sends control changes. EQ
shows the recorder's own numbers from 0 to 127: its manual does not say which
number stands for which frequency. Strips linked as a stereo pair have one EQ
and one set of sends; the panel shows those of the pair. The middle band is
there only while the recorder's EQ Mode is 3-band. The effects' fields are the
recorder's numbers too. While it records, only its position is read.

The real VS-1680 gives its position only while it stands or winds. While it
plays it answers the question with "busy", and that answer is how the program
knows that it plays. The time then runs on in the computer, from the last
position the recorder gave: it is shown dim, `isobrontctl` prints "about" before it,
and in JSON `position_counted` is true. The recorder's own position is back
when it stands. With the recorder's sync generator on MTC the time is the
recorder's own all the while.

## Song and synthesizers

The song plays with the recorder: Play, Stop, Record and Zero in Isobront
start, stop and place both. "Clock: computer" keeps the time here, and Play
pressed on the recorder itself starts only the recorder. "Clock: recorder"
follows the MIDI clock the recorder sends, and the song waits for it. With
Capture on, what is played on the keyboard and moved on the mixer while the
song plays goes into the song. When the song stops, every note that still
sounds is ended and the sustain pedal is lifted.

Each channel plays on the recorder's port or on a port of its own, chosen at
the left of its row; the keyboard can have its own port too. The choice is kept
in `~/.config/isobront/settings.json`. A port given as a path has to be a MIDI
device or a named pipe. Messages that load a sound on a synthesizer (program
change, bank select) never go to the recorder, where they would load a scene or
an effect.

"Keys" beside the keyboard's port chooses the channel that a keyboard on a port
of its own plays on: "as played", which is the channel that it sends, or one of
the channels 1 to 16. Its keys, wheels, pedals and program changes then all go
to the synthesizer of that channel, and with Capture on into the song. The
recorder gets nothing from the keyboard, so on a channel without a synthesizer
of its own the keyboard is silent. When the choice changes, held keys and the
pedal end on the channel where they sound. Notes that come through the
recorder's port stay on their channels. This choice is kept with the ports.

A keyboard does not get its own notes back, because its keys sound there
already. With a keyboard that has MIDI sockets and more inputs than outputs this
holds for the instrument at its MIDI IN and not for its own keys: what is sent
to such a keyboard leaves at its MIDI OUT.

Controllers that the recorder takes as mixer moves are sent to it only while
"Mixer moves" is on. It is off for files of other programs. A save writes the
choice into a file `NAME.moves` beside the song, because the Atari version
cannot open a song with anything but notes, controllers and tempo in it. That
file names the exact song file it is about. A song file that was changed or
put back by hand, or by another program, opens with "Mixer moves" off. A song
with no such file, such as one from the Atari's disk, opens with it on when VS
Studio wrote it. The choice is part of the song: changing it makes the song
unsaved. A bar copied from a song with "Mixer moves" off is pasted into a song
with it on without the controllers that would move the mixer, and the window
says so.

Note timing, measured on this computer through pipes at 137 BPM: 95 of 100
notes start within 0.7 ms of one another, and the first note of a run came
2.2 ms late.

## The Tracker's sound on this computer

With PAD MODE on, the pads of the Maschine Mikro play the Tracker's sounds, and
PLAY starts and stops the Tracker's song on this computer. At its end the song
starts again, unless **LOOP SONG** on the TRACKER page is off. SELECT, MUTE or SOLO
ends PAD MODE, and a song that plays goes on, so that you can choose and mute
tracks while you hear it. The next PLAY then only stops the song, and the
recorder gets nothing. The PLAY after that runs the recorder again. The display
of the Mikro says "PLAY stops the song" as long as PLAY is for this computer, or
"PLAY stops the sound" for a single sound that the window plays. A recorder that
plays, winds or records comes first: PLAY stops the recorder, and the song here
goes on. In the offline window it is the same without a recorder.

The output that you choose under STEREO OUT on the TRACKER page is kept in
`~/.config/isobront/settings.json` and used again after a restart, with the
recorder and offline: S/PDIF, RCA line or HDMI, the PCM name of the first two,
the display, and the sample rate. If PAD MODE was on, the output opens by itself
at the start, and the pads sound at once. Without PAD MODE nothing opens before
you play something.

The **Kit** list on the TRACKER page names the kit folders in
`~/Music/Tracker-Kits` and one level below: folders with any of `01.wav` to
`08.wav`. The kit that you choose there or drop as a folder is kept in the same
file and loaded again at the next start, also for the pads of the Mikro.
**Factory** chooses the built-in sounds again. A folder that is gone at the next
start leaves the built-in sounds: the window says so once on the page that is
open, and below the list until you choose a kit. A single WAV on a lane is not
kept, and the list then names the kit with "(changed)". While the song plays the
list waits, as **Factory** does. A saved song loads the kit noted for it, and
that does not change the kit kept here: see [Songs as files](#songs-as-files).

Each track plays on its samples, on an instrument on a MIDI port, or on both.
The button below the name of the track on the TRACKER page chooses that, with
the port, the channel and, for tracks 1 to 4, the drum key. It is kept in the
same file, and it is the same for every song. Passes to the recorder and exports
have the samples of all tracks. See
[Tracks on an instrument](../tracker/README.md#tracks-on-an-instrument).

A click on an output, a name, a display or a sample rate is a choice, also when
it was selected already. With two windows the last click counts. A name that you
typed is a choice when you leave its field with Enter, with Escape or with a
click beside it, but not when you go to another page meanwhile. An output that
Isobront found by itself, such as the only S/PDIF output or the only display,
is used and not kept.

When the kept output is not there, the window names it and takes no other one.
Isobront notices that at the start, at a click on Scan, and when the output
does not open, fails or stalls. While PAD MODE is on or the TRACKER page is
open, it then looks for it again every few seconds, and uses it when it is back.
A kept S/PDIF output opens only for the pads. A cue or a recording never begins
by itself. An older version works with the same file, but the output, the
Tracker's kit and the instruments of the tracks are no longer in it after that
one wrote it, and LOOP SONG is on again. If a window is still open then, its next
click under STEREO OUT writes down again the output that was chosen there. The
kit and the instruments have to be chosen again.

## Songs as files

Songs are MIDI files in `~/.local/share/isobront/songs`, 24 ticks a quarter
note, as the Atari version writes and reads them. Saving keeps the file from
before as `NAME.bak`, and says so when a song has more than the 128 bars or
4096 events the Atari version can open. Saving under the name of another song
asks first in the window and needs `--yes` in `isobrontctl song save`; the file of
the song that is open is saved again without a question. Files of other
programs open with their notes moved to the nearest tick; the window says how
many moved, and when a file holds more tracks than its header counts.

It is one library. ARRANGE, `isobrontctl song` and the TRACKER page open and save the
same files. On the TRACKER page the list **Song** names the saved songs, then
**Jungle 172 (built-in)** and **Trip hop 84 (built-in)**, and the field **Name**
with the button **Save** stores the open song. The list and **Save** wait while
the song plays, and **Save** asks before it replaces the file of another song.
Both pages show a song of more than 128 bars as it is.

A saved song notes its kit:

- The note is a file of its own, `NAME.kit` beside `NAME.mid`. A program that
  does not know it leaves it alone. The Atari version reads no such note: there
  a song is its MIDI file only.
- In a window that uses the Tracker, every Save, on the TRACKER page and in
  ARRANGE, notes the kit that plays.
- A window that has not used the Tracker yet has loaded no kit. A Save in
  ARRANGE there keeps the song's note, and under a new name the song takes the
  note with it. A song without a note leaves none on a file that it replaces.
  `isobrontctl song save` does the same.
- The window loads the kit when a song with a note becomes the open song,
  whichever page or command opened it. In a window that has not used the Tracker
  yet, the kit is there when the Tracker is first used.
- The built-in kit is noted too, and such a song brings the built-in sounds back.
- A kit with one sound changed by a dropped WAV is noted without that sound, and
  Save says so.
- Opening a song does not change the kit that is kept for the next start. Only
  the **Kit** list, a dropped kit folder and **Factory** do.
- A kit that you chose and did not save with the song counts as an edit that is
  not saved: `Not saved.` stands on both pages, and they ask before another song
  takes that choice away.

The [guide](GUIDE.md#2-read-the-window) says what the page tells you, also when
a song or its note cannot be read or written.

A song without a note leaves the kit as it is. A noted folder that is gone or
holds no kit gives the built-in sounds: the window says so and names the reason
below the **Kit** list. Those sounds are not the kit of that song, so a Save
leaves its note as it is, and says so, until you choose a kit.

## Command line

`isobrontctl` uses the window's connection when it is open, and its own otherwise. It
ends with code 0 only when the recorder confirmed the change, with 3 for a record
command, locator recall or effect patch, which the recorder cannot confirm, and otherwise with 1.

    isobrontctl status                 isobrontctl set t3 level 100
    isobrontctl --json status          isobrontctl set i1 pan 64
    isobrontctl watch                  isobrontctl arm t3
    isobrontctl transport play         isobrontctl transport record --yes
    isobrontctl recall 2               isobrontctl store 2 --yes
    isobrontctl meters on              isobrontctl read
    isobrontctl status t3              isobrontctl set t3 low-gain 70
    isobrontctl set i2 fx1-switch post isobrontctl set t3 insert1-send -6
    isobrontctl set t5 bus3 on         isobrontctl set t3 take 2
    isobrontctl routes save live       isobrontctl routes restore live --yes
    isobrontctl mix save rough         isobrontctl mix restore rough --yes
    isobrontctl recorder               isobrontctl recorder rename "Scratch 2" --yes
    isobrontctl sync mtc --yes         isobrontctl sync clock --yes
    isobrontctl fx 1                   isobrontctl fx 1 set "Reverb: Effect Level" 40
    isobrontctl effects                isobrontctl fx 1 algorithm 14 --yes
    isobrontctl fx 1 return 90         isobrontctl fx 1 patch 12 --yes
    isobrontctl audio show t1v1        isobrontctl audio wave t1v1 0 1:30
    isobrontctl audio undo --yes       isobrontctl audio copy t1v1 0 12.5 t2v1 1:00 --yes
    isobrontctl song                   isobrontctl song open "First take" --yes
    isobrontctl song tempo 137         isobrontctl song add 2 3.1 C4 12 90
    isobrontctl song notes 2 3         isobrontctl song remove 2 3.1 C4
    isobrontctl song play              isobrontctl song port 2 "D-20 MIDI 1"
    isobrontctl song save              isobrontctl song keyboard recorder
    isobrontctl song keyboard-channel 9      isobrontctl song keyboard-channel as-played
    isobrontctl surface "MIDI Mix MIDI 1"    isobrontctl surface none
    isobrontctl mikro                  isobrontctl mikro off

The `song` commands need the window to be open: it keeps the song. Places are
bar, beat and tick, `3`, `3.2` or `3.2.12`; a note's length is in ticks, 24 to
a beat. `song play` plays without the recorder, `transport play` plays both.
`surface` needs the window too. Without a port it tells which tracks the
MIDImix works and which of its controls have not taken over yet. `mikro` tells
whether the Maschine Mikro is used, and prints the page that its display is to
show. The display itself has it a moment later.

Programs under the same user account can send one JSON object per line to
`$XDG_RUNTIME_DIR/isobront/control.sock`. Use `{"ask":"state"}` for a snapshot
or `{"ask":"watch"}` to follow changes. The request `{"ask":"show_tracker"}`
brings up Tracker in the MIDI owner's window. The reply is `{"tracker":true}`
when a window accepts the request. This leaves transport alone.

A command such as `{"cmd":"set","strip":"t3","param":"level","value":100}`
returns its number. States whose `commands` is at least that number include it.
During a Tracker pass you can still adjust track levels, pan and FX send levels.
The window that owns MIDI handles the synchronized recording confirmation.

`isobrontctl status` waits up to 15 seconds for the recorder to answer and ends with
code 1 when it does not. `isobrontctl status --now` prints at once what is known, and
which state the connection is in (`link` in the JSON: `lost`, `connecting`,
`online` or `silent`): of use while the window is open, which has asked the
recorder already. The `atari` mod's `/atari vs linux` reads the window so.

With `--json`, the output is the state alone, or the list that was asked for
(`song list`, `song notes`). What a command says besides, such as the note it
added or that a song is too long for the Atari, goes to the error output.

## Record into this computer

`isobrontctl capture` records channels of an audio input into one 24-bit WAV file
each. It needs neither the window nor the recorder, and sends nothing to it.

    isobrontctl capture inputs
    isobrontctl capture take --input hw:CARD=PCH,DEV=2 --rate 44100 --song Jungle
    isobrontctl capture take --input hw:CARD=USB,DEV=0 --channels 1,2,5 --names Kick,Snare,Bass
    isobrontctl capture list Jungle

Ctrl+C ends a take, and `--seconds` does so by itself. The rate is that of the
song on the recorder; a digital input has to follow the recorder's clock. The
files are in `~/.local/share/isobront/recordings/SONG/take-001`, `take-002`
and so on, with a note `take.json` beside them. A take never replaces another,
and none is deleted here.

Lost sound is always told. When this computer or its disk was too slow, silence
of the same length takes the place of what is missing, and the take says where
and how long. `isobrontctl` then ends with code 1. It also does when a take was cut
off, when it is nothing but digital silence, and when the input runs at another
rate than the one asked for, which a take of less than 4 seconds may not show.
The files are kept in every case. `capture list` shows these faults again later.

The files on the disk are brought up to date every second: a program that was
killed loses the last second at most. At least 10 minutes have to fit on the
disk before a take starts, and it ends when 1 GB is left or a file reaches 4 GB.
Do not rename or move the folder of a take while it is recorded.

A take cannot start with the recorder yet, and does not know its place in the
song. A rate that is a little off, as with an input that follows its own clock
and not the recorder's, cannot be found by measuring: set the input's clock
source to its digital input.

## Without a recorder

Run `isobront --offline` for the local Tracker with no MIDI connection.
Stop playback and click **Connect VS-1680** to keep editing in the same window
with live control. **Tracker with VS-1680** or `isobront --tracker` opens the
connected Tracker, using the existing MIDI window when one is active.
For the complete mixer against the virtual recorder, use two pipes.

    ../conformance/recorder_pipe.py --rx /tmp/vs-rx --tx /tmp/vs-tx &
    isobront --pipes /tmp/vs-tx /tmp/vs-rx

## Code

| Crate | Holds |
|---|---|
| `isobront-proto` | messages and registers; no I/O |
| `isobront-engine` | what is known about the recorder, and what to send when; no I/O, no clock |
| `isobront-link` | MIDI port, the Mikro's USB device, control socket, the thread that runs the engine |
| `isobrontctl`, `isobront` | command line and window |
| `isobront-tracker` | tracker steps, songs as text (`text`), a kit and a song in numbers (`sounds`, `report`), sample playback, ALSA output, WAV export and recording (`capture`) |

`../conformance/build.py` runs the Atari sources and writes down what they send;
`cargo test` compares this port with that. Run both after changing either port.

Two rules have to hold in every case, so they are proved and not only tested:
a mixer's fader never makes a level jump, and recording is sent only for tracks
that the user agreed to. They are in `proofs/Spec.lean`, and `proofgate check`
proves them, compares their model with the engine (`tests/model.rs`) and tries
wrong changes that it has to refuse. `proofgate hook` makes every push of a clone
do that. A change that is refused is wrong: do not change a rule to pass.

## Gaps / not covered

Tracker hardware recording and clock lock are pending on the Linux Mac Pro.

Recording into this computer was tried on ALSA's file input and in real time
on the kernel's loopback card (`crates/isobrontctl/tests/loopback.rs`). It was not
tried with an audio interface, a digital signal, a Mac Pro or a power cut.

Nothing of the Atari version is known to be missing here. `isobrontctl` cannot copy, paste
or clear a bar of the song, and it cannot choose the Tracker's kit or what its
tracks play on: `song open` only brings the kit noted for the song. The notes for
an instrument were measured against the sound of the computer inside the computer
only, see `HARDWARE.md`: not at the socket of a sound card, and not at the
instrument, which needs its own time to answer. The gamepad was tried with a
virtual one through the kernel's joystick device, and its reader with a real one:
see `HARDWARE.md`. Of mixers with faders, only the Akai MIDImix with the numbers it
is delivered with is known here: there is no table for other ones. It is read from `/dev/input/js0` to `js7`, which Linux has and
macOS has not.
`HARDWARE.md` lists what has been tried on a real VS-1680: the
sequencer, the synthesizer ports and the audio edits have run only against the
model of the recorder and against pipes. The macOS build has not been tried.

The proofs say what the engine sends, not what the recorder does with it. Of
the commands, `tests/model.rs` tries one of each kind, not every value.

Known limits:

- No song is deleted or renamed in the window. The kit note of a song that was
  removed by hand stays as a small file.
- While the recorder records, nothing is read from it. A fader of the MIDImix
  then passes the value that was heard last. If somebody moved the recorder's
  own fader meanwhile and the recorder did not send that as a control change,
  the level can jump.
- The time that is counted while the recorder plays is wrong after a locator
  was pressed on the recorder itself, until it stops. After one that was
  recalled from here, no time is shown until then.
- A position that the computer counts is as good as the two clocks and as the
  moment the recorder really started: on the VS-1680 here it was within 0.07 s
  after 4 and after 16 seconds. It is wrong if the recorder plays at another
  speed (Vari Pitch). The "Set" buttons of the AUDIO page do not take it.
  Whether the recorder also answers "busy" while it records was not tried.
- Play that was pressed on the recorder is seen up to 0.3 s later, and the
  counted time starts that late.
- Two ports with the same name are told apart by a number, which changes when
  one of them is unplugged.
- What a channel plays in the moment it gets another port, before it was sent,
  reaches neither port.
- The recorder's waveform answers do not say which question they belong to. An
  answer that comes after its question was given up is told from the next one
  only by their order.
- Stopping in the same tick as a key was struck leaves a note of no length in
  the song, as on the Atari. A song saved in that tick has the note with no
  length too: a key that is held has its release at the place that plays.
- Two notes of one key on one channel that start on the same tick (from
  `isobrontctl song add` or a file) read as one note of no length and one that ends
  at the first release. Taking both out leaves the later release in the bar,
  because a note is taken out up to the next strike of its key, as on the
  Atari, and the bar no longer counts as empty.
- With "Clock: computer", Play pressed on the recorder itself starts only the
  recorder, as on the Atari. Play here starts both.
- A keyboard given as a path is read once a millisecond.
- Of a gamepad, only the left stick, the first hat and the first two buttons
  are used, and which buttons those are is the gamepad's choice. Two gamepads:
  the one with the lower number is read. A device without a button of a
  joystick or gamepad is not read, because some keyboards and mice come as
  joysticks, and neither is one that also has letter keys or a mouse button.
  Axes renamed with `jscal` are not known here: the stick and the hat are
  taken where the kernel's own list has them.
- The MIDImix has no motors. After another song, another bank, or a change
  made in the window or at the recorder, a control has to pass the new value
  before it moves it again.
- When Isobront is killed instead of closed, the lamps of the MIDImix stay as
  they were until it starts again.
- A MIDImix whose numbers were changed with Akai's editor does other things
  than its labels say, or nothing.
- The Maschine Mikro's buttons, knob and pads were measured on one unit
  (`HARDWARE.md`). On that unit, with a model of the recorder, the choice of a
  track with the pads and PLAY were tried by hand, and a camera read the
  display and the lamps. MUTE, SOLO, the knob, arming and a recording were
  tried only with a model of the Mikro. It was not used with a real VS-1680.
- Of the Maschines, only the first Maschine Mikro is known. Its reports were
  measured on one of them, because no description was found. Its steps,
  locators and effects are not there yet: BROWSE, SAMPLING, GROUP, NOTE REPEAT,
  SCENE, PATTERN, NAV, VIEW and DUPLICATE do nothing. GRID and ERASE work only
  in PAD MODE.
- The knob of the Mikro asks for a value that was not heard for a quarter of a
  second before it moves it. For a quarter of a second after a step it goes on
  from the value that it set and asks nothing, so that a turn is not held up by
  its own steps. A change made at the recorder in that time is not seen, and
  the next step counts from the knob's value. While the recorder records it
  cannot ask, so the limit of the MIDImix's faders above holds here too. Steps
  that waited for the recorder's answer when a recording began move nothing.
- The Mikro's reports are read every few milliseconds, and the kernel keeps 63
  of them, which is 84 ms. When the computer was so busy that more than 60 ms
  of them can have waited, some can be lost, and a button's release among
  them. Then nothing counts as held: winding ends, a yes from the Mikro that
  the recorder had not confirmed yet is taken back, and what was touched in
  the reports that were kept does nothing. ENTER counts again when the
  question has stood on the display for a moment after that. PLAY or REC that
  went down in the reports that were kept still ends a recording that ran
  already.
- The Mikro says its buttons only when one changes. So after such a loss, and
  when it is plugged in, the program asks it which buttons are down and where
  its knob is. A button that was up before the loss and is down in the answer
  went down meanwhile: it does once what a press does, and it counts as held.
  A button that was down before the loss can be held since then, so the
  answer presses nothing for it. It counts again with the next report that
  shows it down, as one more press: PLAY held through a loss acts twice if
  another button is pressed before it is let go, and REC or SHIFT may have to
  be pressed again. What is down when the Mikro is plugged in does nothing.
  A press that began and ended within the lost reports is lost, but for PLAY
  and REC that end a recording. The answer counts when the Mikro reports no
  button for 25 ms after it: a report that comes sooner says the same by
  itself, and it can be older than the answer. The 25 ms are a guess, not a
  measurement. A Mikro that does not answer, or that takes more than 30 ms
  for it, is not asked again until it is plugged in again.
- A Mikro can stop answering requests while its pads still report: a request
  with too little room for the answer does that to it (measured, see
  `HARDWARE.md`). Isobront leaves room for its longest report, so its own
  requests do not. If another program did it, Isobront says "The Maschine
  Mikro stopped working" with a protocol error, again and again. It cannot
  reset the port. Pull the Mikro's plug and put it in again.
- ENTER is the exception: one that is found down is no yes, in a report and
  in an answer. After the Mikro was plugged in, and after reports that the
  kernel can have lost, nobody knows whether ENTER is up until the answer
  counts or the Mikro reports its buttons once. Until then the lamp of ENTER
  is dark, and that is a few hundredths of a second with a Mikro that
  answers. When ENTER is the first button that is touched in that time, or
  it was held through the loss, that press starts nothing and the next one
  does. When fewer reports waited than the kernel keeps, none was lost, and
  ENTER counts as before if the last of them shows it up.
- When the program could not listen to the Mikro for half a second, what was
  touched before does nothing and nothing counts as held. Only PLAY and REC
  still end a recording that ran already when they were pressed. A wind also ends
  when the Mikro does not take a lamp or a part of the picture for a tenth of
  a second: nobody would hear that the button was let go.
- The recorder's answers carry no number. One that answers a question from
  before a yes is told from a later one only by the time its question was
  sent.
- A change to an input or to the routing that had not gone to the recorder
  when a recording began is not made, because it would change what is being
  recorded in the middle of the take. The value is read from the recorder
  again, and the line on top says "The recording began before a change to
  ... was sent. It was not made."
- Forward or rewind at the recorder's own buttons takes back a yes that the
  recorder had not confirmed yet, as Stop does: "The recorder was wound
  before the recording began. Nothing was recorded."
- While an arrow of the Mikro is held, a transport button on the recorder
  itself takes the wind over: letting go of the arrow changes nothing then.
  One case cannot be told apart. The recorder's clock stops when it winds
  or goes to a locator, and Stop on the recorder within 0.8 s after the
  arrow went down, or after a locator was recalled, looks the same. Letting
  go of the arrow then still sends Stop, or Play if it played before.
- A Mikro that sends nothing for a second, or a part of a report, is closed and
  looked for again every second. The SESSION page names one that ends within
  three seconds after it was opened.
- A Mikro is used by the window that has the recorder's connection, or by the
  offline window. `isobrontctl` without a window leaves it alone.
- With PAD MODE off, PLAY goes by what the program last heard of its own
  output. When the song here ends by itself at the moment of a press, that
  press starts nothing, and the next one is for the recorder. When PLAY is
  pressed twice within some hundredths of a second, the first press ends the
  song and the second one runs the recorder.
- An S/PDIF or line output that was pulled out is used again when ALSA opens it
  under the same name. A display has to come back with the same name and on the
  same connection. This was tried with files and a model of the desktop in the
  place of outputs, not with a plug that was pulled. What the desktop does with
  an output that is open while its display is unplugged is not known: Isobront
  names that display only when the output then fails or stalls.
- One direction of the gamepad counts at a time. Up or down that comes while
  left or right is held, or the other way round, counts for nothing until it
  is let go, because a real d-pad gave "up" by itself while "left" was
  pressed. The Atari takes both directions of a joystick held at an angle.
- On the V-TRACKS page the gamepad's directions do nothing. The Atari moves
  its marker there, and this page has none: a click chooses at once.
- On the SESSION page a press on the gamepad only chooses its input, also
  when that input is Stop. The Atari has a page of its own for the map.
- A recall of a mix in the window takes as long as the read of the mixer
  before it. A second yes during that read takes the place of the first
  recall without a word. `isobrontctl mix restore` reads and sends within some
  milliseconds: a recorder exchanged in between gets the mix. "Sent from
  elsewhere" is also said of a change that an earlier run of the window sent.
- A take that changes nothing is no step to undo, but it empties what could be
  done again, and Undo pressed in the middle of such a take still makes one
  empty step.
- A key held on the keyboard while its channel is given to another
  synthesizer is released on the old one at once. If the song then plays the
  same key on the new one, letting the key go ends that note early.
- With "Clock: recorder", a song waits as long as the recorder plays without
  sending a clock; set its Sync Gen. to MIDI clock.
- Only one file from before is kept. After a second save, the song that a
  save replaced with a yes is gone.
- Of two song files whose names differ only in the case of the ending
  (`Take.MID`, `Take.Mid`), the list shows one and the one with capitals opens.
- The recorder closes every answer about audio with the same message that
  confirms an edit. Isobront counts the closings it is owed and holds an edit
  back while one is out. A closing of an answer kind it has not seen closed
  before is waited for 500 ms; one that comes later than that, in the moment
  after an edit left, would be taken for the edit's confirmation.
- An answer to an edit that comes sooner than a MIDI cable can carry the edit
  (0.32 ms a byte) is not believed. A software recorder on a faster link has
  to wait that long, as the model in `conformance/recorder_pipe.py` does.
- `isobrontctl audio wave` leaves out the last part of a span that ends within one
  step of the highest place the recorder has, about 27 hours in.
- An edit goes out only after the recorder showed its song once and the same
  position twice. That it asks for the song again first is not covered by a
  test of its own: with today's timeouts the order of the questions gives the
  same result.
