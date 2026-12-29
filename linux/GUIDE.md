# Isobront for Linux: user guide

This guide is for working with the program. `README.md` is the reference: every
key, every `isobrontctl` command, the file formats and the known limits.

## 1. Connect

1. Connect a MIDI interface to the VS-1680 in both directions: interface OUT to
   recorder MIDI IN, recorder MIDI OUT to interface IN.
2. On the recorder's MIDI page set SysEx Rx and SysEx Tx to On, and Control
   Change Rx to On.
3. Start "Isobront" from the application menu, or type `isobront`.

Isobront asks every MIDI interface for a VS-1680 and takes the one that
answers. The Device ID can be any. At the top right a green dot and "VS-1680,
Device ID 17" show the connection. If the recorder does not answer, the window
says what to check, and it connects by itself when the recorder is back.

## 2. Read the window

- Use the bottom buttons or keys `1` through `8` for MIXER, ROUTING,
  V-TRACKS, EFFECTS, AUDIO, ARRANGE, SESSION and TRACKER in that order.
- Start `isobront --offline` or choose **Open Tracker offline**. Select
  **Jungle 172** or **Trip hop 84**. Under **Stereo out** choose **HDMI** and
  check the display name. Use **Scan** after connecting a display.
  Isobront keeps the output that you clicked last, its name and its sample
  rate, and uses them again after a restart. If that output is not there, or
  goes away before you play, the window names it and waits for it. Choose
  another one if you do not want to wait.
  Offline, the top **Play** triangle, square **Stop** and **Space** work
  on every page. Use **Play mix** in Tracker to play from the beginning.
  At its end the song starts again. Click **LOOP SONG** in Tracker to switch
  that off or on, also while the song plays. The choice is kept.
  The **Kit** list in Tracker names the kit folders in `~/Music/Tracker-Kits`.
  Choose one, or **Factory kit** for the built-in sounds. The choice is kept
  and loaded again at the next start. See
  [Sounds and files](../tracker/README.md#sounds-and-files) for what a kit folder is.
  The button below the name of each track says what the track plays on:
  **Samples**, **Instrument** or **Both**. Click it to choose, and to choose the
  MIDI port and the channel of the instrument. See
  [Tracks on an instrument](../tracker/README.md#tracks-on-an-instrument).
  In Arrange, click a bar on the ruler and choose **Play Song** to start
  there. The sampler plays channels 1 to 8, even with no MIDI interface.
- On the Tracker page the list **Song** names your saved songs, then
  **Jungle 172 (built-in)** and **Trip hop 84 (built-in)**. Choose one to open
  it. To save, type a name in **Name** and click **Save**. The window says
  `Saved NAME.` It asks first before it replaces the file of another song. The
  list and **Save** wait while the song plays. ARRANGE and `isobrontctl song` use the
  same songs: there is one library.
- The list shows the name of the open song, or `Untitled`. It reads the folder
  each time it opens. `Not saved.` beside **Save** means the song has edits that
  are not saved, or that you chose another kit than the song has. A saved song
  from the list gives `Opened NAME.` A built-in song or a dropped MIDI file has
  no name, and the page says `Save keeps this song under a name.` or what it
  changed in the file.
- Before unsaved edits are lost the page asks `Discard the unsaved edits?` with
  `Cancel and save to keep this song.` When only your choice of a kit would be
  lost, it asks `Discard the choice of the kit?` with `This song is not saved
  with KIT. Cancel and save to keep it.` Choose **Cancel** or **Discard and
  load**. When the open song has no name and the next song brings no kit of its
  own, your kit goes on playing and the page does not ask. `Not saved.` stays,
  because no song is saved with that kit yet, and the page asks before a song
  with another kit takes it away.
- The field for the bars takes 1 to 999, as in ARRANGE. A song that is longer
  than the 128 bars of the Atari version keeps all its bars on this page.
- A song file that cannot be read says why, and the open song stays. If the
  folder of songs cannot be read, the list says why, and the two built-in songs
  stay. With no place for files at all, the reason stands in place of the list
  and **Save**.
- A saved song notes its kit, and opening it loads that kit:
  - The note is a file of its own beside the song, `NAME.kit` beside
    `NAME.mid`. A program that does not know it leaves it alone. The Atari reads
    no such note: there a song is its MIDI file only.
  - In a window that uses the Tracker, every **Save**, on the Tracker page and
    in ARRANGE, notes the kit that plays. In ARRANGE, a kit with one changed
    sound gives `The song NAME notes the kit KIT. The single sound on a lane is
    not kept.`
  - A window that has not used the Tracker yet has loaded no kit. A **Save** in
    ARRANGE there keeps the song's note, and under a new name the song takes the
    note with it. A song without a note leaves none on a file that it replaces.
    `isobrontctl song save` does the same.
  - If a note cannot be written or carried, the song is saved without a note,
    and the note of a replaced file does not stay. The Tracker page says
    `Saved NAME. The kit of "NAME" is not noted: REASON`. ARRANGE shows the part
    from `The kit of "NAME"` on. `isobrontctl song save` prints `Saved PATH.` and then
    that part, and ends with code 0. If the older note cannot be taken away
    either, the message says `The note that was there before stays.`
  - The kit is loaded whichever page or command opened the song. If you have
    not used the Tracker in this window yet, the kit is there when you first do.
  - A song saved with the built-in kit brings the built-in sounds back.
  - If you changed one sound by dropping a WAV, the kit is noted without it, and
    **Save** says so: `Saved NAME with the kit KIT. The single sound on a lane
    is not kept.` For the built-in sounds these messages say `the Factory kit`.
  - Opening a song does not change the kit that is kept for the next start. Only
    the **Kit** list, a dropped kit folder and **Factory** do that.

  A song without a note leaves the kit as it is. If the noted folder is gone or
  holds no kit, the built-in sounds play. The window says so and names the
  reason below the **Kit** list.

  The built-in sounds that play then are not the kit of that song. So a
  **Save** leaves its note as it is, and under a new name the song takes the
  note with it. The Tracker page says `Saved NAME. The song keeps the note of
  its kit, which was not loaded.` ARRANGE shows `The song NAME keeps the note
  of its kit, which was not loaded.` When you choose a kit, with the **Kit**
  list, a dropped kit folder or **Factory**, that kit is the kit of the song
  from the next **Save** on.
- Use **Tracker with VS-1680** or press **8** in the connected window.
  To take the offline editor online, stop preview and click **Connect VS-1680**.
  On the Tracker page the bar at the top is the Tracker's: **Play**, **Stop**,
  **Space**, `P` and `S` start and stop the song on this computer, as
  **Play mix** does. Play never goes to the VS-1680 there, and the other
  transport keys do nothing. The bar is the recorder's there only while the
  recorder is known to run, while it asks before recording, and while a pass
  to it is cued. Then Stop reaches the recorder. While the recorder has not
  shown that it stands still, for example because it does not answer or its
  settings are being read, Stop in the Tracker's bar is sent to the recorder
  too. To return the recorder to
  zero before a pass, press `Z` on another page or cue the pass first.
  On every other page the top transport controls the VS-1680.
  HDMI is for monitoring. Connect RCA line or S/PDIF separately for audio.
- Under **Send to VS-1680**, choose **Mono mix** for one unlinked track,
  **Stereo mix** for a pair, or **Individual** for one track per lane over
  up to four passes. Stop and click **Read VS**. Amber destinations have
  reported audio. **0 pieces** is the last count and **unread** means
  the count is unknown. Choose unused takes in **V-Tracks** (**3**)
  and verify them on the recorder. Read the
  [recording steps](../tracker/README.md#record-a-pass) before recording.
  After **Route & arm…** and **Cue mix** or **Cue pair**, use **Review…**
  or **R** to check each take. Track faders and pan remain available in
  Mixer. Use **S** to interrupt a pass. **Next pair + zero** prepares the
  next occupied pair and leaves recording stopped.
- While the recorder plays, the time at the top is dim: the VS-1680 does not
  say where it is then, so the computer counts on from where it started. When
  it stands, the time is the recorder's own again. For the recorder's own time
  while it plays, set its sync generator to MTC (SESSION page).
- The transport is at the top. Keys: `Z` zero, `W` rewind, `F` forward, `S`
  stop, `P` play, `R` record, `O` punch out, Space play or stop. On the
  Tracker page the bar and these keys are the Tracker's, as said above.
- `--` means the recorder has not reported that value yet.
- A dim number or an outlined button was sent and is not confirmed yet.
- Whatever changes sound that cannot be put back by one more click asks first:
  recording, loading an effect, an audio edit, a rename, storing a locator,
  recalling a mix, restoring a routing.

## 3. Mix

- Drag a fader or a pan knob. Hold Shift for fine steps. The wheel and the
  arrow keys move one step. A double-click sets 0 dB or centre.
- Click the number at the top of a strip to select it, or use the left and
  right arrow keys. EQ / FX (key `E`) opens the panel of the selected strip:
  phase, fader group, EQ, sends and inserts.
- Click the coloured word on a track to choose play, arm, source or mute.
- METERS asks the recorder to send its meters. It is off when the recorder starts.

## 4. Record

1. Arm the tracks (coloured word on the track, or on the recorder).
2. Press `R` or the record button. The question names the armed tracks, read
   from the recorder at that moment.
3. Answer "Start recording". The recorder is asked once more which tracks are
   armed, and the question says so for a moment. If other tracks are armed by
   then, nothing is recorded: the question names them, and you answer again.

The recorder cannot report that it records. The display says "Record sent"
until it stops. Look at the recorder's REC light.

## 5. Routing, V-Tracks, effects, audio

- ROUTING: which strip feeds which of the 16 busses. Save a routing under a
  name and restore it later. A restore keeps the routing from before as
  "Before restore 1", 2 and so on.
- V-TRACKS: which V-Track each track uses. It changes only while the recorder
  stands still.
- EFFECTS: the four effect units. The left and right arrow keys choose the unit.
  Loading another effect or a patch asks first.
- AUDIO: name, pieces and waveform of any V-Track, and the recorder's own
  edits (copy, move, insert, cut, erase, swap, undo, redo). Drag over the
  waveform to mark a part. Turn the wheel to zoom. Hold Shift to scroll.

## 6. Play a song with the synthesizers

The ARRANGE page is a sequencer: 16 channels by bars.

- Play, Stop, Record and Zero start, stop and place the song and the recorder
  together. Shift+Space plays the song without the recorder.
- "Clock: computer" keeps the time in the computer. "Clock: recorder" follows
  the MIDI clock of the recorder. For that, set the recorder's Sync Gen. to
  MIDI clock (SESSION page).
- At the left of each channel choose where it plays: the recorder's port, or a
  port of its own for a synthesizer. The keyboard can have its own port too.
- A keyboard with MIDI sockets of its own can stand twice in the list of the
  keyboard: its name is its keys, and the same name with "(2)" is the instrument
  at its MIDI IN. For a channel that plays the instrument at its MIDI OUT, choose
  the keyboard's name. An instrument that then sounds twice from its own keys
  needs its Local switched off.
- "Keys" beside the keyboard's port chooses the channel that such a keyboard
  plays on. Choose the channel of a synthesizer when the keys are silent. "As
  played" is the channel that the keyboard sends.
- With Capture on, what you play on the keyboard and move on the mixer while
  the song plays goes into the song.
- Enter opens the notes of a bar. `C` copies a bar, `V` pastes it into an empty
  one, Delete clears it. Ctrl+Z and Ctrl+Y undo and redo. Ctrl+S saves.
- "Mixer moves" decides whether controllers in the song move the recorder's
  mixer. It is off for files of other programs.

Songs are MIDI files that the Atari version opens too, up to 128 bars and 4096
events. A save says when a song is larger than that. The **Song** list on the
Tracker page shows the same songs, and a Save here looks after the kit note too
(section 2). A kit that you chose and did not save with the song gives `Not
saved.` here too, and ARRANGE asks before **Open...** or **New** takes it away.

## 7. The recorder itself (SESSION)

- RECORDER and MIDI SETTINGS show what the recorder reports. The page reads
  them when it opens.
- MTC and MIDI clock change the recorder's sync generator, while it stands still.
- "Rename..." writes a new title of up to 12 characters for the song that is open.
- "New song..." shows the steps to press on the recorder, and counts the songs
  before and after.
- "Go to" recalls a locator at once. "Store" writes the place where the
  recorder is into a locator, after a question.
- A mix is the level and pan of the 16 tracks. Give it a name and press "Save
  mix". "Recall mix..." sends one back after a question. It first reads the
  levels and pans from the recorder again and keeps them as "Before recall 1",
  2 and so on. Stay on the page until it says so: when the page is left, or
  the recorder or its song changes before that, nothing is recalled.

The line at the top of the page tells how a change ended, for example "Sync
generator MTC: confirmed by the recorder." A change that another program sent,
such as `isobrontctl`, is told with "sent from elsewhere".

## 8. Gamepad

A gamepad works as the joystick of the Atari version. The left stick or the
hat gives up, down, left and right. The first two buttons are Fire: A and B
on a pad that has those. One direction
counts at a time: let go of one before you press the next.

Without a saved map, on the MIXER page left and right choose the strip, and up
and down move its fader one step. On the EFFECTS and AUDIO pages left and
right choose the unit or the track. On the other pages the directions do
nothing. Fire plays, or stops while the recorder or the song goes.

A map file from the Atari disk works here: copy `JOYMAP.CFG` to
`~/.config/isobront/`.

To change that, open the SESSION page:

1. Choose a preset (Studio, Mixer, Transport, Locators), or
2. choose an input (click it, or press it on the gamepad), then choose its
   action from the list.
3. Press "Save map".

Record from the gamepad asks first, as the `R` key does. The gamepad counts only
while the Isobront window has the focus. A game played with the same gamepad
moves nothing on the recorder.

## 9. Akai MIDImix

The faders of an Akai MIDImix move the faders of the recorder.

1. Plug it in with USB.
2. Open the SESSION page and choose its port in the group AKAI MIDIMIX. The
   choice is kept.
3. Press SEND ALL on the MIDImix. The window now knows where its controls stand.

| On the MIDImix | On the recorder |
|---|---|
| Fader | level of the track |
| Top, middle, bottom knob | send to FX1, send to FX2, pan |
| MUTE, REC ARM | mute and arm, as `M` and ARM in the window. Not while the recorder records |
| BANK LEFT, BANK RIGHT | tracks 1 to 8, tracks 9 to 16 |
| MASTER, SOLO | nothing |

A pink line on the MIXER page marks the eight tracks that it works now.

A fader moves nothing until it passes the recorder's value, so that a level
never jumps. Until then a pink outline shows where your fader stands. The arrow
in it shows which way to move. Knobs do the same with a pink arrow.

While the recorder records, this program reads nothing from it. If you move a
fader on the recorder itself then, do not use the same one on the MIDImix until
the recording ends: its level could jump.

A send knob changes the send level. The send itself is switched on in the
EQ / FX panel.

The lamps show what the recorder has: MUTE is lit for a muted track and REC ARM
for an armed one. The MIDImix does not record. With Capture on, what you move
while the song plays goes into the song.

## 10. Maschine Mikro

The first Maschine Mikro is a remote control for the recorder, with a display.
Plug it in with USB. There is nothing to choose: the SESSION page says
"connected", and it works while the window is hidden.

| On the Mikro | Does |
|---|---|
| PLAY | plays; stops what plays, winds or records. With PAD MODE it starts and stops the Tracker's song on this computer |
| PAD MODE | the pads play the Tracker's sounds on this computer. SELECT, MUTE or SOLO ends it |
| Pads, with PAD MODE | 1 to 8: the eight sounds. 9 to 16: the sound that was struck last, in the steps of a minor scale. With SHIFT an octave higher. Of the break they play slices |
| REC, with PAD MODE | while the Tracker's song plays, what you strike goes into it. REC again ends that |
| GRID, with PAD MODE | when it is bright, such a strike goes to the nearest sixteenth |
| ERASE held, and a pad | with PAD MODE, while the Tracker's song plays: pads 1 to 8 take their sound out of the bar that you hear, pads 9 to 16 only their key of the sound that was struck last |
| RESTART | returns to zero |
| Arrows beside RESTART | wind while you hold them, then the recorder goes on as before |
| SELECT, MUTE, SOLO | what the pads do: choose, mute or solo track 1 to 16. Pad 1 is at the lower left |
| Arrows beside NAV | the track before, the next track |
| F1, F2, F3 | the knob turns level, pan, the send to FX1. F3 again: the send to FX2 |
| Knob | moves that value of the chosen track. With SHIFT always in single steps |
| REC held, and pads | arm and disarm these tracks |
| REC | asks before it records. While it records: punches out |
| ENTER | yes, to the question on the display. It glows when the display has shown the question long enough to read it, and counts only then |
| MAIN | takes a question or a message away |

A bright button is on. One that glows does something when you press it now. A
dark one does nothing.

The Tracker's song goes on when you end PAD MODE, so you can choose and mute
tracks while it plays. The next PLAY only stops the song, and the display says so:
"PLAY stops the song". The PLAY after that runs the recorder. If the recorder
runs already, PLAY stops the recorder first.

The pads sound through the output under **Stereo out** on the TRACKER page.
Choose it once. If PAD MODE was on when you closed Isobront, that output opens
by itself at the next start, and the pads sound at once.

To record with it:

1. Hold REC, press the pads of the tracks, and let go. In SELECT the pads of
   armed tracks blink.
2. Press REC. The display names the armed tracks, as the recorder reports them.
3. Press ENTER. Any other button or pad starts nothing. The recorder is asked
   once more which tracks are armed. If someone armed another track meanwhile,
   nothing is recorded: the display names the tracks as they are now, and you
   answer again.

The window shows the same question, and you can answer it there, with the same
check. It is answered once: a yes for a question that was closed or replaced
meanwhile starts nothing. A Tracker pass that is cued in the window is asked
about with its name, and ENTER starts that pass. While something holds the pass
back, the question says what: other tracks are armed than those of the pass,
or the pass was changed after the question ("The Tracker pass changed. Ask
again."). Then ENTER is dark and the window offers no "Start recording". A
pass that changes after the yes closes the question. Stop, from anywhere,
before the recording has begun takes the yes back, and so does winding at the
recorder. A Mikro that is pulled out or switched off closes the question, in
the window too.

ENTER is dark for a moment right after the Mikro was plugged in, and after a
moment in which the computer was too busy to read it. The Mikro reports its
buttons only when one changes, so the program asks it which ones are down, and
until the answer counts nobody knows whether ENTER is held. That takes a few
hundredths of a second; with a Mikro that does not answer it lasts until a
button is touched. A press of ENTER in that time starts nothing. Press it
again.

If the window keeps saying "The Maschine Mikro stopped working" with a
protocol error, pull the Mikro's plug and put it in again.

While the recorder records, only PLAY, REC, the choice of a track and the knob
work, so that a finger beside the button changes nothing. MUTE, SOLO and F1 to
F3 change nothing then: the one that is on stays lit, the others are dark.
SELECT still makes the pads choose a track.

"Use it" on the SESSION page switches it off, for example to use it with another
program.

## 11. Files

| What | Where | Atari file |
|---|---|---|
| Songs | `~/.local/share/isobront/songs` | MIDI files of the Atari's sequencer |
| The kit of a saved song | `NAME.kit` beside `NAME.mid` | none |
| Songs as text | where you keep them. `isobront-tracker save FILE` puts one into the songs above | none |
| Routings | `~/.local/share/isobront/routing` | `ROUTE1.SYX` |
| Mixes | `~/.local/share/isobront/mixes` | `VSMIX.SYX` |
| Gamepad map | `~/.config/isobront/joymap.cfg` | `JOYMAP.CFG` |
| Ports of the channels, the keyboard and the MIDImix, the keyboard's channel, how the Mikro is used, the Tracker's sound output, its kit, and whether its song starts again at its end | `~/.config/isobront/settings.json` | none |

Each save keeps the file from before with the ending `.bak`. A kit note has no
such copy.

## 12. From a terminal

`isobrontctl` does most things without the window, and uses the window's connection
when it is open. Examples: `isobrontctl status`, `isobrontctl set t3 level 100`,
`isobrontctl mix save rough`, `isobrontctl recorder`. The full list is in `README.md`.

`isobront-tracker` checks, saves, exports and plays Tracker songs that are written as
text files, by you or by an agent. `isobront-tracker guide` tells how such a song is
written. `isobront-tracker kit` and `isobront-tracker report SONG` tell in numbers what a kit
and a song sound like: levels, notes, repeats, and lanes that clash. They measure.
They do not know whether a song is good. The commands are in [the Tracker's guide](../tracker/README.md#command-line-on-linux).

## Gaps / not covered

- Section 10 describes the Maschine Mikro as it is built. On a real one, with
  a model of the recorder, only the choice of a track with the pads and PLAY
  were tried by hand. PAD MODE, the PLAY after it, the song that starts again
  at its end and the kept sound output were tried with a model of the Mikro
  and with files in the place of outputs.

- Physical Tracker passes on the Mac Pro and VS-1680 still need a bench check.

- No song is deleted or renamed in the window. If you remove a song file by
  hand, its kit note stays as a small file.

- The **Kit** list was tried with small kits made for the tests, a model of
  the Mikro and files in the place of outputs. Nobody chose a kit there by ear.

- This guide was written from the program's tests and its README. Nobody has
  worked through it step by step at the recorder.
- `HARDWARE.md` lists what was tried on a real VS-1680. Ports of their own for
  synthesizers, the audio edits, recording and the window with a real gamepad
  were not.
- The guide does not cover `isobrontctl` in full, the control socket or running
  without a recorder: see `README.md`.
