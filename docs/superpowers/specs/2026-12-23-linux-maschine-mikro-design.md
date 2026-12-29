# Isobront for Linux: Maschine Mikro design

Status: approved by Marc on 2026-12-23.

## Intent

Marc has a Native Instruments Maschine Mikro (first generation) on the USB of the computer that runs Isobront, and wants it "fully integrated with Isobront". With it he can run the VS-1680, play and program the Tracker's sounds, and read the recorder's state from the Mikro's own display, without the mouse and without looking at the window.

Decided by Marc, 2026-12-23, in menus:

- Recorder control comes first: transport, choosing, muting and arming the 16 tracks, levels with the knob, and the display. The drum pads and the 16-step mode follow. Everything below gets built.
- REC asks on the Mikro. Its display names the armed tracks, ENTER starts the recording, any other button cancels. The window shows the same question.
- It starts in the mode that was used last.

## Goals

1. Everything in the control table works on the real Mikro with the real recorder.
2. The lamps and the display show what the window shows: what the recorder said or was sent, never what was only pressed.
3. It works while the window is hidden or another program has the keyboard, as the MIDImix does.
4. Plugging it in and out at any time needs no click, and it keeps no lamp lit after Isobront ends.
5. A drum pad is heard within 20 ms of the strike, plus the delay of the chosen output.

Non-goals: Maschine Mikro MK2 and MK3, the larger Maschines, Native Instruments' own software or sounds, a learnable map, the Mikro as a MIDI port for other programs, the Atari version. NOTE REPEAT, SAMPLING, BROWSE, GROUP, NAV, VIEW and DUPLICATE have no function and stay dark; each can get one later.

Anti-goals: a recording that starts with one press; a level that jumps; a lamp or a number that shows a guess; anything written to the Mikro's firmware interface.

## Control table

A button that does something now glows. One that is on is bright. A dark one does nothing.

| Control | Does |
|---|---|
| PLAY | Plays; when the recorder plays, winds or records: stops |
| REC | When it is let go: asks before it records. While it records: punches out |
| REC held + pads (SELECT, MUTE or SOLO mode) | Arms and disarms those tracks, and then asks nothing when REC is let go |
| RESTART | Returns to zero |
| Lower ◄ ► | Winds while it is held, then plays on if it played before |
| SELECT | Pads choose the track; the armed ones blink |
| MUTE, SOLO | Pads mute, or solo, the 16 tracks. In MUTE a pad is lit while its track sounds |
| Upper ◄ ► | The track before or after the chosen one |
| F1, F2, F3 | What the knob turns: level, pan, FX1 send. F3 again: FX2 send, and back |
| Knob | Moves that value of the chosen track. SHIFT: always single steps |
| ENTER | Yes, to a question on the display |
| MAIN | Leaves a question or a message |
| PAD MODE | Pads 1 to 8 play the Tracker's eight sounds, harder is louder. Pads 9 to 16, lit blue, play the last one struck on eight notes of a minor scale, or for the Break its slices 1 to 8. SHIFT: the octave above, or slices 9 to 16 |
| REC in PAD MODE | Strikes go into the song while it plays, on and off |
| GRID in PAD MODE | Bright: they go to the nearest sixteenth, as at the start. Off: where they were played |
| PATTERN | Pads are the 16 steps of a bar for one sound, lit where there is a hit, the one that plays brighter. A pad puts a hit there or takes it out |
| Upper ◄ ► in PATTERN | The sound before or after. With SHIFT: the bar before or after |
| ERASE held + pad | PAD MODE: takes that sound out of the bar that plays. PATTERN: takes the hit out |
| Knob in PATTERN | The strength of the hits that are put in. While a pad is held: of that hit |
| SCENE | Pads 1 to 8 go to the recorder's locators. SHIFT + pad stores the position there, after the question on the display |
| F1, F2 in SCENE | The knob picks a patch of FX1 or FX2 by its number, as on the EFFECTS page, and ENTER loads it |

**PLAY in PAD MODE and PATTERN** plays the Tracker's song on this computer and never runs the recorder; the display says `SONG` instead of `VS`. Pads sound whenever the output is free, so one can also start the recorder in another mode, change to PAD MODE and play along. Strikes sound on this computer only, not on a connected synthesizer.

**An input chosen in the window** is named on the display, and the knob moves it, but not while the recorder records. On the Mikro itself only tracks can be chosen.

**While it records**, only PLAY (stop), REC (punch out), the choice of a track and the knob work. Everything else does nothing, and the display says so. This is the MIDImix rule, for the same reason: a finger beside the button must not change a take.

**The knob has no position of its own**, so nothing has to be picked up: each step moves the recorder's value by one, up to four when it is turned quickly. A value that is not known is read first and not moved. In a linked pair the sends move together and level and pan each by itself, as in the window.

## The question before recording

The rule stays as it is: `Record` is refused unless it names exactly the tracks that the recorder reports as armed. What changes is who may ask and answer.

- The open question moves from the window into the shared state. Whoever opened it, the window and the Mikro both show it, and one answer closes it in both. The answer names the question and the tracks it was given for, and counts once.
- What holds back REC in the window at this moment (local audio that plays, HDMI listening, the Tracker page without a cued pass) also holds it back on the Mikro, with the same sentence on the display.
- While it is open the tracks are read again every second. ENTER counts only for the tracks that were on the display when it was pressed; if they changed meanwhile, the new ones are shown and it has to be pressed again.
- ENTER does nothing until the recorder has said which tracks are armed.
- Added after the reviews: a yes, on the Mikro or in the window, counts only when the recorder has said once more, after the yes, that the same tracks are armed. Until then the question stays open and says that it waits. With other tracks nothing is recorded, and the question names them.
- Added after the reviews: while something holds a Tracker pass back, the question says what, and nobody can say yes.
- Any other button or pad, a lost recorder, and an unplugged Mikro cancel it. One that was asked on the Mikro also ends after 30 seconds without an answer.
- When a Tracker pass is cued in the window, the question names the pass and its tracks. ENTER is then the window's own "Start recording" for that pass, never a plain recording. The window checks the pass again before it starts. If it does not take the answer within a second, for example because it is hidden and not drawn, nothing is recorded and the display says that.

```
RECORD ON                 NO TRACK IS ARMED
TRACKS 1, 2               Hold REC and press
Replaces what is there    a pad to arm it.
ENTER start  other: no
```

## The display

128 x 64 dots, dark on light. The top line names what F1, F2 and F3 do, because they sit right above it; the one in use is reversed.

```
[LEVEL]  PAN    FX1
01:23:14.05
Jungle 172        PLAY
T5 Snare 2         ARM
##############----  100
```

Position in large figures; song and transport; the chosen track, its V-Track's name if the recorder told it, and its status; the value on the knob as a bar and a number, with its level meter under it. An unknown value is `--`. A refusal ("Not connected", "Recording") takes the whole display for two and a half seconds, because most of them are longer than a line; the next press takes it away and does its work. Without a recorder the first line says what is wrong, in the window's words. PATTERN shows the sound, the bar and the step; SCENE the locator that is stored or recalled.

It is redrawn at most 20 times a second, and only the quarters that changed are sent.

## Approaches

| Approach | Trade-off | Outcome |
|---|---|---|
| Device in `isobront-link`, meaning in `isobront-engine`, as the MIDImix | Works with the window hidden, one place decides about refusals, tested without a device. The offline window needs a small second connection to the device | Chosen |
| In the window, as the gamepad | Fewer parts, but it stops when the window is not in front, and the question would live in two places | Rejected |
| A separate program that turns the Mikro into MIDI | Useful for other programs too, but MIDI cannot carry the display, the names or the question | Rejected |

## Structure

```
isobront-link/src/mikro.rs  finds, opens and closes the device; one thread reads presses and
                            writes lamps and display; bytes <-> typed events
isobront-link/src/mikro/    the dot font and the drawing of a page into 1024 bytes
isobront-engine/src/engine/mikro.rs
                            mode, what a press does, the lamps' levels and the page's lines,
                            all from State. No I/O, no clock of its own
isobront-engine State       selected strip, the open question, the Mikro as it stands
isobront                    uses the shared selection and question; SESSION group; drum voices
isobrontctl                 `mikro`: the mode, the knob, the page as text; `mikro on|off`
```

- **Finding it.** By USB number 17CC:1110 in `/sys/class/hidraw`, once a second as for the MIDI ports, never by device number. Fedora gives the person at the desk access by itself; if not, the SESSION page says what is missing. It is used when it is there, and can be switched off on the SESSION page. Setting and last mode are kept in `settings.json`.
- **One user at a time.** An offline window and a connected one can run side by side. A lock file decides: the first one has the Mikro, the other says so on its SESSION page and takes over when it is free.
- **The thread.** The Mikro sends 750 pad reports a second, touched or not. The thread turns them into strikes and releases and passes on only those, so the engine is not woken for nothing.
- **Selected strip.** It moves from the window into the state, so the window, the Mikro and `isobrontctl` have one. The window behaves as before.
- **Drums (part 2).** A strike goes from the device's thread straight to the thread that makes the sound, not through the engine and not through a drawing of the window. Today a preview takes no strikes, ends when the song ends, refuses an empty song and stops when a note changes. It learns four things: to take strikes while it plays, to wait open with silence, to play an empty bar, and to take over a changed song without stopping. So what goes into the song is heard the next time around, also when it is edited in the window. A strike goes in at the place that was heard when it was struck, as one step of undo each time REC is switched on. The offline window has this part too. A cued pass takes no strikes and no changes.
- **Steps (part 3)** are made with the Tracker's own edit function, so its rule about cells it cannot show also holds here: such a step blinks and is not changed.

## What was measured on the real one

USB 17cc:1110, interface 0 (HID). Interface 1 is for firmware and is never opened.

| Report | Content |
|---|---|
| 0x01 in, 6 bytes | 29 button bits, then two 4-bit numbers from the knob. Sent when something changes |
| 0x20 in, 65 bytes | 16 pads, twice: 4 bits pad number, 12 bits pressure. About 750 a second |
| 0x80 out, 61 bytes | 60 lamps, brightness 0 to 31. Each button and pad found by camera |
| 0xE0 out, 265 bytes | A quarter of the picture: 128 columns by 16 rows, one byte for 8 dots, the lowest bit on top, a set bit is dark |
| 0xF8 feature, 11 bytes | Size of the display, its brightness and contrast (0 to 100). The light comes on only after it is written |

All pads have a warm light. Only pads 9 to 16 have a blue one, which is why these are the ones that play notes.

The lamp numbers are known. The button bits, the direction of the knob, the order of the pads and the pressure of soft and hard strikes come from a guided run in which Marc presses every control once; they go into one table in the code and into `linux/HARDWARE.md`.

## Order of the work

Each part is usable by itself, gets its own plan, its tests, and a check on the real Mikro and recorder.

1. **Recorder control and display:** the table down to MAIN, the question, the shared selection, SESSION and `isobrontctl`.
2. **Drum pads:** PAD MODE and capture.
3. **Steps:** PATTERN.
4. **Locators and effects:** SCENE.

The branch is `feat/maschine-mikro`, from the Tracker's 06a35b0. It is merged after the Tracker.

## How it is tested

- The meaning of every row of the table, in the engine, without a device: from a recorder state and a press to the commands, the lamps and the lines.
- The device's thread against a stand-in with recorded reports of the real one, including unplugging in the middle of a press, half a report, and a device that takes no more bytes.
- Pages against pictures of 128 x 64 dots.
- A press on the stand-in to the virtual VS-1680 and back to the lamp, through the real worker.
- Each new test is seen to fail once with the code broken on purpose.
- On the real one: lamps and display by camera, presses by Marc. A test recording needs a song that Marc names.

## Left to the builder

The font; brightness levels and blink rates; when quick turns count for more; how a strike is told from a rest; the crate for the display's settings (no `unsafe` in our code, from Cargo, with a licence that fits); names of types and commands.

## Gaps / not covered

- No public description of this protocol was found. It is measured on one device; another firmware can differ.
- The effect of the last byte of report 0xF8 is not known. It is written back as it was read.
- A quarter of the picture takes 5.0 ms to send (at most 8.7 of 160), all lamps 1.0 ms. The thread sends one of them between two looks at the pads, so the display delays a strike by up to 9 ms. The rest of goal 5, from the strike to the sound, is not measured.
- Whether the recorder answers now on the UM-ONE was not checked for this design.
