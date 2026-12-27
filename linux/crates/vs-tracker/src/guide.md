# Songs for the VS Studio Tracker

A song is one text file. `vs-tracker check FILE` says whether it is valid, or
what is wrong in which line. `vs-tracker save FILE` puts it into the song
library of VS Studio, where the Tracker page opens it with its kit.

## A song

- The time is 4/4. A bar has 16 rows, 4 to a beat. A row has 6 ticks, a beat
  24 and a bar 96.
- A song has one tempo, from 30 to 250 beats per minute. A bar lasts
  240 / tempo seconds, a tick 2.5 / tempo seconds.
- It has at most 128 bars and at most 4096 events. Each strike is two events.
- It ends with its last bar. VS Studio can go on with bar 1 without a gap.

## The eight lanes

Each lane plays one sound of a kit. The sounds are files, and a kit can have
any sound in any lane.

| Lane | Key of the original pitch | Fades after the gate in | Place in the mix |
|---|---|---|---|
| Kick | C4 | 77 ms | middle |
| Snare | C4 | 59 ms | middle |
| Hats | C4 | 18 ms | left |
| Break | S01 | 6 ms | right |
| Sub | F1 | 28 ms | middle |
| Reese | F2 | 71 ms | middle |
| Keys | F3 | 250 ms | left |
| Air | F4 | 500 ms | right |

- A lane plays one note at a time. A new note cuts the one before at once,
  whatever its key is.
- The gate is the length of a note. When it is over the sound fades, in the
  time of the table. A sound that is shorter than its gate ends by itself.
  No sound is repeated to fill a gate.
- Another key plays the same sound faster or slower. 12 keys up it is twice as
  fast and half as long, 12 keys down half as fast and twice as long. A sound
  that is a chord stays the same chord on another key.
- The sound of Break is a drum loop in 16 equal slices. `S01` to `S16` play
  a slice forward, `R01` to `R16` play the same slices backwards. A slice has
  its own pitch and speed at every tempo. It ends with its gate or at its own
  end, whichever comes first.
- The velocity is the loudness: 64 is half as strong as 127.
- The mix adds the lanes at fixed levels and places, and a soft limiter
  presses down what is too loud together. There are no other effects.

## The text

UTF-8, with spaces or tabs between the words. Empty lines, and lines that
begin with `#`, mean nothing. The parts of a song, in this order:

1. The first line is `vs-tracker-song 1`.
2. Then come these lines and the patterns, in any order:
   - `title NAME`: the name in the library. At most 60 bytes, no `/`, no dot
     in front. It can be left out.
   - `tempo N`: a whole number from 30 to 250.
   - `kit NAME`: a kit by its name in the Kit list of the Tracker page, or
     a folder that begins with `/`. Without this line the song has the built-in
     sounds, `Factory kit`.
   - `pattern NAME lanes LANE LANE ...`: one bar with these lanes as columns.
     `pattern NAME` alone has all eight, in the order of the table above. NAME
     has 1 to 24 letters, digits, `-` and `_`. Below it stand its 16 rows, all
     of them and in order: the number `01` to `16`, then one cell for each lane.
3. The last part is the line `order`. Each line below it is a bar `5`, or the
   first and the last of some bars `5-8`, and then the patterns that play
   there, with `+` between them, or `.` for empty bars. The first line begins
   with bar 1 and each other line with the bar behind the line before. The last
   bar is the length of the song.

Patterns that play together must not both have a note in the same lane.

A cell is `.` for nothing, or a key and behind it what is not as usual,
without a space: `C4`, `F#3/90~11`, `S05+2`, `C4*3`.

| Piece | Meaning | Range | Left out |
|---|---|---|---|
| `C4` | the key. C4 is key 60. `F#3` and `Bb3` have a sharp and a flat | C-1 to G9 | |
| `S01` `R01` | a slice. It stands in place of a key, and only in Break | 01 to 16 | |
| `/N` | velocity | 1 to 127 | 104 |
| `~N` | gate in ticks. 6 fill a row, 24 a beat | 1 to 95 | 5 |
| `+N` | delay. The note begins so many ticks behind the row | 0 to 5 | 0 |
| `*N` | roll. So many strikes at equal distances in the row | 1 to 3 | 1 |

- A roll has no `~` and no `+`. `*2` strikes every 3 ticks for 2 ticks, `*3`
  every 2 ticks for 1 tick.
- A note may last until its key begins again in the lane, and not longer. A
  note of another key cuts it, so it needs no shorter gate.
- Every note ends before the last tick of the song is over. In the last bar the
  gate in row 1 is at most 95, in row 16 at most 5.

## The commands

| Command | What it does |
|---|---|
| `vs-tracker check FILE` | says `Valid.` and the size of the song, or tells its faults |
| `vs-tracker save FILE` | puts the song into the library under its title, with the name of its kit. `--name NAME` takes another name |
| `vs-tracker build FILE OUT.MID` | makes a MIDI file that the Tracker opens |
| `vs-tracker export SONG FOLDER` | makes a new folder with the sound: `Mix.wav`, one file for each lane and one for each two lanes |
| `vs-tracker text SONG` | prints a song as text |
| `vs-tracker guide` | prints this guide |

FILE is a song text. SONG is a song text, a MIDI file, or one of the built-in
songs `jungle` and `triphop`, whose texts have about 80,000 bytes each. `save`
and `build` replace nothing without `--yes`. `--kit KIT` takes another kit than
the text names.

| Exit code | Meaning |
|---|---|
| 0 | done |
| 1 | not done. The error output says why |
| 2 | the command line is not understood |
| 3 | the song text has faults |

## Faults

A fault is told with its line and with what is allowed there:

    song.txt:7: Kick "H4": "H4" is no key. Keys are written like C4 or F#3, from C-1 to G9.

The faults of all lines are told together, at most 50. Whether notes are too
long and whether there are too many is looked at when every line is
understood. A line with `note:` behind its number is no fault, and likely a
mistake.

## An example

```
vs-tracker-song 1
title Guide example
tempo 100
kit Factory kit

# The hats between the beats are quiet and a little late.
pattern drums lanes Kick Snare Hats
#   Kick      Snare    Hats
01  C4/112~9  .        C4/80
02  .         .        C4/40+1
03  .         .        C4/70
04  .         C4/30    C4/36+1
05  .         C4~10    C4/84
06  .         .        C4/40+1
07  C4/88~9   .        C4/70
08  .         C4/26+2  C4/36+1
09  .         .        C4/80
10  C4/70~6   .        C4/40+1
11  C4~9      .        C4/70
12  .         C4/30    .
13  .         C4~10    C4/84
14  .         .        C4/40+1
15  .         .        C4/70
16  .         C4/34    C4/44*3

pattern bass lanes Sub
01  F1~14
02  .
03  .
04  F1/80
05  .
06  .
07  F1/90~16
08  .
09  .
10  .
11  G#1~10
12  .
13  A#1/90~11
14  .
15  C2/84~10
16  .

pattern chops lanes Break
01  S01~6
02  S02/70~6
03  S03~6
04  .
05  S05~6
06  R05/80~6
07  S07~6
08  S08/70~6
09  S09~6
10  .
11  S11~6
12  S04/60+3
13  S13~6
14  .
15  S15/90~6
16  S16*2

pattern chords lanes Keys Air
#   Keys       Air
01  F3/84~60   .
02  .          .
03  .          .
04  .          .
05  .          C5/60~70
06  .          .
07  .          .
08  .          .
09  .          .
10  .          .
11  .          .
12  .          .
13  D#3/76~22  .
14  .          .
15  .          .
16  .          .

order
1-2   chords
3-4   chords+drums
5-6   drums+bass+chops
7     .
8-11  drums+bass+chords
12    chords+bass
```
