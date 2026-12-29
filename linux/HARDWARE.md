# Checks on the real VS-1680

Recorder: Device ID 17, software version bytes `00 00 02 02`, on a Roland UM-ONE.

## 2026-12-18, song "Tobias01", transport stopped

| Check | Result |
|---|---|
| `isobrontctl ports` | `UM-ONE MIDI 1` |
| `isobrontctl status` | song, position and all values of 26 strips, 0.33 s from start to exit without the position |
| `isobrontctl set t16 pan 126` | confirmed, exit 0; a separate `amidi` read returned 126 (`7E`) |
| `isobrontctl set t16 pan 127` | confirmed, exit 0; every strip value equal to the first reading |
| `isobrontctl set i1 pan 0` | refused, exit 1, nothing sent |
| `isobrontctl transport record` without `--yes` | refused, exit 1, nothing sent |

## 2026-12-18, the window, same song, transport stopped

The release build ran on a hidden screen; `isobrontctl` used its socket.

| Check | Result |
|---|---|
| Window finds the recorder by itself | yes, all 26 strips equal to the reading over `isobrontctl` alone |
| `isobrontctl meters on`, then `off`, through the window | both confirmed, exit 0; strip values unchanged afterwards |
| Meter messages | 16 strips reported once, then nothing while the song was silent; switched on a second time, 3 s brought no message at all. The recorder seems to send a meter only when it changes |

## 2026-12-18, after the second review (b25d6f2), same song, transport stopped

The window ran on a hidden screen for about 40 seconds; `isobrontctl` used its socket.

| Check | Result |
|---|---|
| `isobrontctl set t16 pan 126`, then `127` | both confirmed, exit 0; all strip values equal to the first reading |
| `isobrontctl --json watch` for 25 s | one line, the first: no value, link state or notice changed while everything was read again |
| CPU with the window idle | 0.5% of one core |

Reads that span several groups of registers, sent with `amidi`, nothing written:

| Asked | Answered |
|---|---|
| 26, 58, 122 and 250 bytes from `02 01 20` (EQ) | one message each, with the registers between the groups as 0 |
| 378 bytes from `02 03 20` (inserts) | 256 + 122 bytes |
| 474 bytes from `02 0B 20` (sends) | 256 + 218 bytes |
| 128 bytes from `04 00 00` (effect 1) | one message |

## 2026-12-18, routing, V-Tracks and effects, read only

`isobrontctl` a0fb93c and `amidi`, same song, transport stopped, nothing written.

| Check | Result |
|---|---|
| `isobrontctl status t1`, `routes save`, `--json status` | exit 0; all V-Tracks on 1; t1 to bus 1, t2 to bus 2, i1 to i8 to busses 1 to 8, i9 and i10 to busses 1 and 2 |
| Registers beside the routing of the inputs, `02 09 2A` to `2F` and so on | answered; six columns after input 10 hold switches too, which the manual does not name |
| 108 bytes from `04 00 00`, `04 01 00`, `04 02 00` and `04 03 00` | one message each: Reverb, Delay, Reverb, Delay; unused fields are 0 |
| Return levels, 67 bytes from `02 10 3F` | one message; 100 for all four units; the registers between them are not all 0 |
| Master inserts, 12 bytes from `02 11 16` | one message; all off, send and return at 7 (0 dB) |

## 2026-12-18, changes put back, same song, transport stopped

Each value was moved by one step with `isobrontctl`, read with a separate `amidi`
request or a new `isobrontctl`, put back, and read again. Afterwards all strips and
effect units were equal to the first reading.

| Check | Result |
|---|---|
| Track 15 low gain, input 3 FX4 send level, track 16 insert 4 send, track 16 to bus 16 | all confirmed |
| FX4 low EQ gain 0 to -1, return level, master insert send | all confirmed; -1 is `7F 7F` |
| Controllers 12 to 28 on tracks, 71 to 87 on inputs | work on tracks 1 to 9, 11, 13, 15 and inputs 1 to 9; no effect on tracks 10, 12, 14, 16 and input 10 |
| Channel Link, `02 0F 60` on | on for tracks 9 to 16 and inputs 9 and 10. The manual says that a linked pair takes controllers on its odd channel |
| The same settings as data, to the registers of an even strip | stored there, although the pair uses those of the odd strip. The port refuses this |
| Level and pan controllers | work on all 26 strips, linked or not |
| Middle EQ band, as controllers and as data | no effect: EQ Mode, `02 11 36`, is 0 for 2 bands |

The Atari version sends EQ and send changes of an even linked strip and of the
middle band all the same, and shows the value that the recorder ignored.

Waveforms of the same song, whose only recorded tracks are 1 and 2:

| What | Result |
|---|---|
| Amplitude profile, command `0A` | answered at every resolution from 1 to 128 blocks, then `40`. About 4000 blocks a second, so 8192 blocks take 2.1 s |
| One request for 8 million blocks | 15 minutes without any other answer, and the Abort command did not end it. The port asks for 2048 blocks at a time |
| The points | 0 on both tracks from end to end. The raw audio, command `0B`, peaks at 20 of 32768 in the two places read, about -64 dB. Whether the profile is right for louder audio is not known |
| V-Track name, command `0C`, and event count, `10` | answered at once |

## 2026-12-18, after the review of the audio page and the sequencer (a2b146b), same song, transport stopped

Asked with `amidi`, nothing written:

| Asked | Answered |
|---|---|
| Position, command `04` | `42` with the position, then `40` |
| V-Track name, `0C`, of track 1 | `45` with "V.T 1- 1", then `40` |
| Event count, `10`, of track 1 | `48` with first 17, last 24, count 4, then `40` |

The real recorder closes each of these answers with `40`. The model of the
recorder (`virtual_audio.py`) closes only waveforms, so the engine learns for
each kind of answer whether it is closed.

With `isobrontctl` alone, then with the release build's window on a hidden screen
for 51 seconds and `isobrontctl` on its socket:

| Check | Result |
|---|---|
| `isobrontctl status`, `status t1` | song, position and strips, exit 0 |
| `isobrontctl audio show t1v1`, `t2v1` | "V.T 1- 1" and "V.T 2- 1", 4 pieces each, exit 0 |
| `isobrontctl audio wave t1v1 0 2 --points 8`, `0 4 --points 32`, `t2v1 0 30 --points 64` | all points read, all 0, exit 0. The 30 seconds were read in parts of 2048 blocks |
| `isobrontctl set t1 level 56`, then `55` | both confirmed, exit 0; `status t1` showed 56, then 55 again |
| `isobrontctl song`, `tempo`, `bars`, `add`, `notes`, `save`, `new`, `open`, `remove`, `undo`, `locate`, `keyboard` through the window | each exit 0, with songs in a scratch folder. Nothing of this goes to the recorder while the song does not play |
| `isobrontctl song` without the window | refused, exit 1, no MIDI port opened |
| `isobrontctl --json watch` for 15 s | one line: nothing changed |
| CPU of the window | 2.9% of one core over the 51 seconds, start and waveforms included |

## 2026-12-18, gamepad, without the recorder

No gamepad was at hand. A virtual one ("Isobront test pad": two sticks, two
triggers, a hat, two buttons) was made with the kernel's `uinput` and read
through `/dev/input/js0`, as a real one is, by
`cargo test -p isobront --lib -- --ignored a_real_gamepad --nocapture`.

| Check | Result |
|---|---|
| Plugged in 2 seconds after the reader started | found, named "Isobront test pad"; from the kernel's list of axes `3003f`: stick on axes 0 and 1, hat on axes 6 and 7 |
| What the kernel says about it | keys `3000000000000 0 0 0 0`, which has buttons of a gamepad; on opening, 2 button and 8 axis events marked as the state at the start (kinds `81` and `82`), the triggers at -32767: none of them counted as a press |
| First button; left stick to each side and back; hat left; hat down | Fire, Left, Right, Up, Down, Left, Down, each once |
| Second button, right stick, a trigger | nothing |
| Left stick to 16000 of 32767, then to -17000 | nothing, then Left |
| Unplugged while the reader ran | the reader went on to its end; the device was gone afterwards |

On 2026-12-19 the same was done again with the reader as it is at d36ffb3 (a
device is taken only when the kernel's list of its keys is a gamepad's, and a
stick is held from half of its way until a quarter): found as before, the
same seven presses, and

| Check | Result |
|---|---|
| Left stick to 16000, then to -17000 | nothing, then Left |
| Left stick to 17000, 16000, 17000, 9000, 17000 | Right once |
| Then to 8000, 17000 and back to 0 | Right once more |

The same test with a real gamepad prints its name, its axes and every press for
20 seconds.

A keyboard and a mouse of this computer (Logitech, wireless) have none of the
buttons of a joystick or gamepad in the kernel's list, so they would not be
read if they came as joystick devices; this was checked on their lists, not
with such a device.

## 2026-12-19, started by the `atari` mod, the recorder switched off

The installed window (`~/.local/bin/isobront`) was started on this computer's
desktop by the mod's worker (`scripts/vstudio.py linux start` of the mod's
branch `feat/vs-linux`, which is what `/atari vs linux start` runs) as the user
unit `atari-isobront-linux`, read, and stopped again with `systemctl --user
stop`. The VS-1680 did not answer that night.

| Check | Result |
|---|---|
| Start with no window open | unit active, one window; `isobrontctl --json status --now` through the window: link `connecting`, notice "Looking for the recorder." |
| Status 8 seconds later | link `silent`, notice "The recorder is not answering. On its MIDI menu set SysEx Rx and Tx to On, check Device ID, and check both MIDI cables." |
| Start again with the window open | no second window; the same report |
| `isobrontctl status --now` with the recorder silent | at once, exit 0; `isobrontctl status` without it waits 15 seconds and ends with 1 |
| The unit stopped | no window left, nothing in the unit's journal but start and stop |

Not seen: the window itself (no screenshot was taken), and any of this with the
recorder answering.

## 2026-12-19, the transport for the first time, song "Tobias01", sync generator Off

Marc agreed to reads and to playing a song with the transport, no recording
and no edits. The song was two notes on channel 1, sent to the recorder's port.
The traffic was watched with `aseqdump` on both of the window's ports.

| Check | Result |
|---|---|
| `isobrontctl recorder`, alone and through the window | VS-1680, song "Tobias01", 2 songs on the drive, Device ID 17, OUT/THRU Out, SysEx Rx On, Tx On, mixer control C.C., MMC Slave, sync generator Off; identity `41 0E 01`, version `00 00 02 02`; exit 0 |
| Position request `04` while it stands | `42` with the position, then `40`, within 15 ms |
| The same while it winds, forward and back | `42` with the position, then `40`: winding was shown and confirmed |
| The same while it plays | `41 01` ("busy") within 25 ms, no position, every time (3 of 3, later 52 of 52) |
| MMC play `06 03`, stop `06 01`, locate zero `06 44 06 01 ...` | obeyed. A song of 4 s left the recorder at 4.007 to 4.023 s, one of 16 s at 15.986 s |
| Other reads while it plays | answered as always |
| Build 231655c, `isobrontctl transport play` | DEFECT: the recorder played, but the program waited 1.5 s for each position that did not come, asked for the identity in between, never showed "playing" as confirmed, and `isobrontctl` ended with "Sent, but not confirmed" |
| The fix (this commit), 2 bars | confirmed after 0.09 s; time counted from 4.01 s on, 0.07 s behind the recorder's own position when it stopped |
| The fix, 8 bars (16 s) | online all the while; 52 position requests, 0.26 to 0.36 s apart, each answered "busy"; 57 other reads, each answered; no identity request; stop confirmed, the recorder's own position 15.986 s; back to zero |

Before the second check the recorder stood at 4.01 s and not at zero, where the
check before had left it. Nothing of these checks moved it there; it is what one
more play of the two-bar song from the window leaves.

## 2026-12-19, a real gamepad

"usb gamepad" at `/dev/input/js0`: 2 axes, 10 buttons, a d-pad that reports
on the two axes with -32767, 0 and 32767 only.

| Check | Result |
|---|---|
| `a_real_gamepad_is_found_and_read`, 90 s | found, stick on axes 0 and 1, no hat; Marc pressed left, right, up, down, button 1, button 2: Left, Up, Right, Up, Down, Fire |
| The extra Up after Left | the pad's own: the raw events of a second run show axis 1 at -32767 twice (120 ms and 330 ms) while left was held, and nothing extra for right, up and down |
| "Button 2" | nothing: only the pad's button 0 was Fire then |
| After that | the reader counts one direction at a time; a test replays this pad's events and gets Left, Right, Up, Down |
| The pad again with that reader (94181c1) | Left, Right, Up, Down, one each |
| Its buttons, raw | the pad is one with A and B: B is button 0, A is button 1, SELECT 8, START 9. So B was Fire and A was nothing |
| After that | the first two buttons are Fire, so A and B both |

The window was not tried with it, and A not again after the last change.

## 2026-12-19, an Akai MIDImix and the recorder

Vendor 09E8, product 0031, port "MIDI Mix MIDI 1", everything on channel 1.
The window was open on song "Tobias01"; Marc moved the controls; a camera
took a picture of the mixer every second; the mixer's messages and the state
of Isobront were written down with their times.

| Check | Result |
|---|---|
| Numbers of the controls | columns 1 to 4: controllers 16 to 31, four each (three knobs from the top, fader); columns 5 to 8: 46 to 61; MASTER 62; MUTE notes 1, 4, 7 ... 22; REC ARM 3, 6 ... 24; BANK LEFT 25, BANK RIGHT 26, SOLO 27 |
| Lamps | a note with the button's own number, velocity 1 or 127, lights it and 0 puts it out. SOLO did not light |
| Port chosen with `isobrontctl surface "MIDI Mix MIDI 1"` | exit 0, the lamps left on by an earlier test went out, BANK LEFT lit |
| SEND ALL | 33 messages within 0.07 s, nothing moved on the recorder; the window showed where each control stood |
| Fader 1 from 74 to the top | nothing up to 85, the recorder's value; then it followed, first with 86. Marc saw the outline and the fader that followed |
| MUTE 1, and again | status 65 (play and muted) read back from the recorder after 0.32 s, then 1; the lamp lit and went out |
| REC ARM 2, and again | status 2 read back after 0.34 s, then 1; the lamp lit red and went out. While track 2 was armed the recorder reported tracks 15 and 16 as silent, and as playing after it |
| BANK RIGHT, fader 1 moved by 5, BANK LEFT | the lamps changed over; track 9 (100) kept its level, because the fader at 75 did not pass it |
| Pan knob of column 1 | from 96 to the left: nothing down to 64, then 63 and on to 1; to the right up to 127 |
| FX1 send knob of column 1 | from 97: nothing up to 100, then 101 to 127 |
| Window closed with its X | all lamps out |
| Its USB device switched off in the kernel, and on again | "MIDI Mix MIDI 1 is not plugged in."; the recorder stayed connected; back within 5 s with the lamps right and nothing known of where its controls stand |
| Afterwards | pan and FX1 send of track 1 put back with `isobrontctl`; all 1540 values of the 26 strips are those from before |

## 2026-12-23, a Maschine Mikro of the first generation

USB 17CC:1110. Interface 0 is HID and is used here. Interface 1 is for firmware
and was never opened. No description of its reports was found; these were read
from the device and tried on it, with a camera on its lamps and its display.

| Report | Content |
|---|---|
| 0x01 from it, 6 bytes with the number | four bytes with a bit for each of the 29 buttons, then two 4-bit numbers from the knob. Sent when something changes |
| 0x20 from it, 65 bytes | the 16 pads, twice: 16-bit words, low byte first, with the pad in the upper 4 bits and its pressure in the lower 12. About 750 a second, touched or not |
| 0x80 to it, 61 bytes | 60 lamps, each 0 to 31. Which one is where was found by lighting one after another; the numbers are in `isobront-link/src/mikro.rs` |
| 0xE0 to it, 265 bytes | a part of the picture: four 16-bit words with column, row of eight dots, columns (128) and rows (2), then 256 bytes. A byte is eight dots below each other, the lowest bit on top; a set bit is dark |
| 0xF8, a feature, 11 bytes | size of the display, then its light and its contrast, 0 to 100. The light is off until this is written |

| Check | Result |
|---|---|
| All 52 lamps of buttons and pads | each one lit alone. All pads have a warm light, pads 9 to 16 a blue one too |
| Time of a write | a quarter of the picture 5.0 ms (at most 8.7), all lamps 1.0 ms (at most 3.8) |
| Reports the kernel keeps for a reader that does not look | 64 (`hidraw`), which is 85 ms of the pads' reports. Later ones are dropped, so a button's release can be lost. The program therefore keeps count of how much time of reports can wait there: the time between two looks adds to it while a report was already waiting, and each pad report that is read takes 1.25 ms off. After a look that came more than 60 ms late, or when more than 60 ms of them wait, it takes nothing as held, tells nothing of the up to 64 reports that were kept (a press among them can have lost its release), and takes the first report after them as what is down. ENTER that is found down in that report is told as old as the loss, so it is no yes; the same holds for the first report after the device was opened. When fewer than 63 reports waited, the kernel had room for all of them, and the last one with the buttons says truly whether ENTER is up |
| The same, counted on 2026-12-24 with a reader that did not look for a set time | 15 reports waited after 20 ms, 30 after 40 ms, 45 after 60 ms, 61 after 80 ms, and 63 after 100 ms, after 300 ms and after 1 s. So the kernel stores 63 at most. Read without a pause for 2 s, the pads sent 750 reports a second |
| Asking it for a report (`GET_REPORT`) | 0x01 answers with the six bytes of the buttons and the knob, `01 00 00 00 00 0f`, in 0.09 to 0.40 ms, with no button held. 0x20 answers with 11 bytes that begin with F8, not with the pads. With a button held this was tried a day later: see below |
| Isobront with it and the virtual VS-1680 | "connected"; it stayed so while the recorder played and stopped, and the window's end left no error |

What the program makes of these: a report 0x01 that is not 6 bytes long or a
report 0x20 that is not 65 is an error and closes the device, because a part
of one says nothing that can be believed. A real one that sends nothing for a
second is closed too: its pads send all the time. A write that the kernel took
only a part of is an error. All of it is tried with a model of the device.

## 2026-12-24, the Mikro's buttons, knob and pads

The display asked for one button after another, then for the knob, each pad
and a pad struck softly, as one plays and hard. Every report was kept.

| Bits of the four bytes, lowest first | Button |
|---|---|
| 0 to 7 | SHIFT, ERASE, REC, PLAY, GRID, the low arrow to the right, the low arrow to the left, RESTART |
| 8 to 10 | none |
| 11 to 15 | the knob pressed, NOTE REPEAT, GROUP, SAMPLING, BROWSE |
| 16 to 23 | ENTER, the arrow to the right by NAV, the arrow to the left by NAV, NAV, MAIN, F3, F2, F1 |
| 24 to 31 | MUTE, SOLO, SELECT, DUPLICATE, VIEW, PAD MODE, PATTERN, SCENE |

| Check | Result |
|---|---|
| A button alone | PLAY sent `01 08 00 00 00 0f`, REC `01 04 00 00 00 0f`, SHIFT `01 01 00 00 00 0f`, the knob pressed `01 00 08 00 00 0f`, ENTER `01 00 00 01 00 0f`, F1 `01 00 00 80 00 0f`, MUTE `01 00 00 00 01 0f`. Letting go sent `01 00 00 00 00 0f`. Each of the 29 buttons has a bit of its own |
| The knob | the lower 4 bits of the last byte count up to the right and down to the left, round and round: `0f`, `00`, `01` to `09`, and back `08` to `00`, `0f`, `0e`. The upper 4 bits stayed 0. That every click gives exactly one count was not counted |
| The order of the pads | the Mikro numbers them from the upper left, row by row. Its numbers 12 to 15 are pads 1 to 4, the lowest row; 8 to 11 are pads 5 to 8; 4 to 7 are pads 9 to 12; 0 to 3 are pads 13 to 16 |
| A pad at rest | pressure 0 |
| Each pad struck once | highest pressures 2186 to 3232 |
| Pad 6 struck softly, four times | highest pressures 2210, 2074, 1861 and 1807. The first began at 1881. The other three were slow presses: their first seven values stayed between 186 and 300, and the highest came after 182 to 258 values. A pad gives 1500 values a second |
| Pad 6 struck as one plays, four times | 1834, 1442, 1837 and 1588, each as the fifth or sixth value |
| Pad 6 struck hard, four times | 2968, 3457, 3270 and 2770, each within the first five values. None reached 4095 |
| Asking for report 0x01 (`GET_REPORT`) with PLAY held | `01 08 00 00 00 0e`, ten times of ten, in 0.08 to 0.63 ms. The Mikro sent nothing by itself meanwhile. After PLAY was let go: `01 00 00 00 00 0e` |
| The same with REC held while the device was closed and opened again | the first answer was `01 04 00 00 00 0e`. The Mikro sent nothing by itself after it was opened. The answer holds the knob's place too: after three clicks it was `0f`, `00` and `01`, as the reports that were sent |
| The same through the program's own code (`hidapi`), with nothing held and Isobront reading the Mikro beside it | 20 answers of 20, each with no button down and each in less than 30 ms (the test `the_real_one_answers_which_buttons_are_down`, which runs only when it is asked for) |
| Asking it for a report that it does not have (report 0x20 by `GET_REPORT`) | with room for 65 bytes it answered with 11 bytes, its screen setting (`f8 80 00 40 00 01 00 01 50 2a 00`), and went on as before. With room for 6 bytes the answer did not fit (`EOVERFLOW`), the next request waited 5.3 s and failed, and every request after that failed at once with a protocol error (`EPROTO`), also the plain request for its description. Its pad reports went on, 751 in a second. A reset of its USB port brought the requests back, both times that this was done. Pulling the plug was not tried; it takes the Mikro's power away and its port is reset when the plug goes in again. Asked for report 0x01 with room for 65 bytes it answered the same 6 bytes, five times of five |
| Isobront with it and the virtual VS-1680, by hand | pads 2, 3, 4, 3 and 2 chose those tracks. PLAY started the recorder and PLAY again stopped it at 00:00:07.5 |
| The same, seen with a camera | the display showed `00:00:07.5`, the lamps of pad 2, SELECT and F1 were lit, and PLAY glowed. After Play was sent from a terminal the display counted on (`00:00:09.8` in one picture) and PLAY was lit; after Stop it glowed again |

What the program makes of these: the tables of the buttons and the pads in
`isobront-link/src/mikro.rs` are these, and two tests there read the reports above.
A strike's loudness comes from its pressure (`isobront-engine/src/engine/pads.rs`):
200 and less is the softest, 3400 and more the loudest.

The program asks for report 0x01 when the device is opened, and after lost
reports once all that the kernel kept is read (`Wire::ask`). A button that
was up before the loss and is down in the answer is told as found
(`Touch::Found`): it is pressed once and held. A button that was down before
the loss stays unknown until a report shows it. ENTER that the answer shows up
counts from then on; ENTER that is found down is no yes. The answer and the
reports come on two ways, so the answer counts only when no report of the
buttons comes for 25 ms after it and nothing waits in the kernel: such a
report can be older than the answer or newer, and it says all of it by
itself. The 25 ms are a guess from the 1.3 ms between two reports of the
pads; how long a report really comes behind an answer was not measured. An
answer that took more than 30 ms keeps the thread from reading, so that Mikro
is not asked again while it is open.

The program asks with room for 65 bytes and takes only an answer of 6 bytes
(`asked`). The row above is why: an answer that is longer than the room for
it ends all of the Mikro's answers until its port is reset. A test of this
program had asked the real one that way, with room for 6 bytes, and the next
start of Isobront said "The Maschine Mikro stopped working" with a protocol
error until the port was reset. With the larger room the same test request
fails as a test should and the Mikro goes on answering.

## 2026-12-27, a keyboard with MIDI sockets and a Roland D-20

An Alesis PhotonX25 on USB (13B2:000A), a Roland D-20 on its two MIDI sockets.
The recorder was on another cable. Notes and requests were sent with `amidi`,
and `Tx bytes` in `/proc/asound/cardN/midi0` told what had left the computer.

| Check | Result |
|---|---|
| Ports of the PhotonX25 | two inputs, one output: the first input is its keys, the second its MIDI IN socket, the output its MIDI OUT socket |
| Its sockets at first | half speed: the D-20's clock byte F8 arrived as FE, its FE as FF, and the D-20 answered nothing |
| After a reset of its USB port | right, each time that it was checked |
| After its USB port was switched off and on by software | right, twice of twice, without a reset. So what brings the half speed is not known. A start of the computer and a pulled plug were not tried |
| Notes on channel 1 | heard on the D-20, which was in its Performance mode |
| Requests for its memory (unit 17) | answered. In the Performance mode it sends the patch in use, and it did not give its MIDI channels |
| Bars 17 to 28 of a Tracker song, bass and keys on channel 1 | 56 notes, 339 bytes left the computer |
| The D-20 in its Multi Timbral mode, a melody on channel 1, a chord on each of 2 to 8, and drums on 10 | all heard |
| Four tracks of a Tracker song there, sent by a script: drums on 10, the others on channels of their own | heard as a band |
| Seven tracks of a song of 56 bars there, on **Instrument** in the window: drums on 10, the others on 5 to 8 | the whole song was heard, with the output of the computer silent |
| Kicks for 12 seconds and hats for 12 on **Both**, on the D-20 and on the line output of the computer | each beat was heard as one hit |
| The window is killed (`SIGKILL`) one second into a long organ note there | the note ended by itself. With the version before the sign of life it sounded on until a release was sent by hand 5 seconds later |
| The window after a reset of the PhotonX25 | the keyboard was silent and the window did not notice, because the USB number stays the same. The number of the sound card in the kernel changes, and the window looks at that one now |

The notes of a track on **Both** were measured without an instrument: the window
played kicks at 48000 Hz into an output of PipeWire that was recorded, and
`aseqdump` listened on a port of the ALSA sequencer.

| Check | Result |
|---|---|
| Note against sound, three runs of 33 strikes | the note came 2.5 ms before the sound (middle of each run), at most 4.7 ms. A recording in blocks of 128 frames can itself make the sound up to 2.7 ms late |
| The same with a program that leaves out the delay of the output | 27.6 ms before the sound, from 3.3 to 30.3 ms |
| The listener was ended while a key was held, and started again 3 seconds later | the first thing that it got was the release of that key, and the next note came on its beat |
| The window plays for 16 seconds, 33 long notes | the listener got something at least every 101 ms. The D-20 goes silent after 300 ms without anything (its manual, active sensing) |
| The program is killed (`SIGKILL`) while a key is held | nothing more came, no release either. So an instrument ends the note only if it knows the sign of life |

## Gaps / not covered

Of the Mikro: MUTE, SOLO, the knob, arming a track and a recording were not
tried by hand on the real one, only with a model of it. A button that goes
down while reports are lost was tried with the model only: on the real one
only the answer itself was read, with nothing held, and how long a report of
the buttons can come behind an answer is not known. That a request with too
little room ends the Mikro's answers was seen with one request (report 0x20,
6 bytes), twice; whether another program's requests, or anything else, can
do the same was not tried, and the program cannot reset the port by itself.
That pulling the plug brings the answers back was not tried either: only a
reset of the port was. How many counts one
click of the knob gives, what the pads beside a struck one show, and how a
strike sounds for its pressure. The look of the pages other than the first.
That a read which returns at once had a report waiting in the kernel, that the
pads send 750 reports a second on every unit, and how long the kernel lets a
write wait. All of it was measured on one unit. The real VS-1680 was not used
with it.

Of the MIDImix on the real recorder: the columns 2 to 8 except REC ARM 2, the
middle knobs, a control that moved something on tracks 9 to 16, and moves
taken into a song. Tests cover these with the recorder model. The plug itself
was not pulled: see the row above.

Not tried at all: the window with a gamepad on the real kernel device (the
window was tried with a file in its place, the reader with a real gamepad).

Not tried on the real recorder: audio edits and renames, the recorder's MIDI
clock, ports of their own for the Juno-60 and a keyboard, loading an
algorithm or a patch, changing a V-Track, restoring a routing, the 3-band EQ,
locators, recording (and what the recorder answers to a position
request then), meters with signal, MTC, unplugging the interface, play started
on the recorder's own panel, and a play of more than 16 seconds. A waveform
was not seen with anything but zeros. Nobody listened: the checks compare
registers and positions. The window was not looked at during these checks.
