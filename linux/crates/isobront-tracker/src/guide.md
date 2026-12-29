# Songs for the VS Studio Tracker

A song is one text file. `isobront-tracker check FILE` says whether it is valid, or
what is wrong in which line. `isobront-tracker save FILE` puts it into the song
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
any sound in any lane. `isobront-tracker kit` tells what they are like.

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
  No sound is repeated to fill a gate. A gate may reach into the next bar,
  whatever plays there.
- Another key plays the same sound faster or slower. 12 keys up it is twice as
  fast and half as long, 12 keys down half as fast and twice as long. So a high
  note may be over before its gate. A sound that is a chord stays the same chord
  on another key.
- The sound of Break is a drum loop in 16 equal slices. `S01` to `S16` play
  a slice forward, `R01` to `R16` play the same slices backwards. A slice has
  its own pitch and speed at every tempo. It ends with its gate or at its own
  end, whichever comes first.
- The velocity is the loudness: 64 is half as strong as 127.
- The mix adds the lanes at fixed levels and places, and a soft limiter
  presses down what is too loud together. There are no other effects.

## The text

UTF-8, with spaces or tabs between the words. Empty lines, and lines that
begin with `#`, mean nothing. A comment needs a line of its own. The parts of a
song, in this order:

1. The first line is `isobront-song 1`. Older songs begin with
   `vs-tracker-song 1` and work too.
2. Then come these lines and the patterns, in any order:
   - `title NAME`: the name in the library. At most 60 bytes, no `/`, no dot
     in front. It can be left out.
   - `tempo N`: the beats per minute, a whole number.
   - `kit NAME`: a kit by its name in the Kit list of the Tracker page, letter
     for letter, for example `My Set / 01-Dark`, or a folder that begins with
     `/`. `isobront-tracker kit --list` prints the names. Without this line the song
     has the built-in sounds, `Factory kit`.
   - `pattern NAME lanes LANE LANE ...`: one bar with these lanes as columns.
     `pattern NAME` alone has all eight, in the order of the table above. NAME
     has 1 to 24 letters, digits, `-` and `_`. Below it stand its 16 rows, all
     of them and in order: the number `01` to `16`, then one cell for each lane.
3. The last part is the line `order`. Each line below it is a bar `5`, or the
   first and the last of some bars `5-8`, and then the patterns that play
   there, with `+` between them (spaces beside it are allowed), or `.` for empty
   bars. The first line begins with bar 1 and each other line with the bar
   behind the line before. The last bar is the length of the song.

Of the patterns that play together, only one may have notes in a lane, also when
the notes would stand in different rows. So no pattern stands twice in a bar.

A cell is `.` for nothing (`---` is taken too), or a key and behind it what is
not as usual, without a space: `C4`, `F#3/90~11`, `S05+2`, `C4*3`.

| Piece | Meaning | Range | Left out |
|---|---|---|---|
| `C4` | the key. C4 is key 60. `F#3` and `Bb3` have a sharp and a flat | C-1 to G9 | |
| `S01` `R01` | a slice. It stands in place of a key, and only in Break | 01 to 16 | |
| `/N` | velocity | 1 to 127 | 104 |
| `~N` | gate in ticks. 6 fill a row, 24 a beat | 1 to 95 | 5 less the delay, at least 1 |
| `+N` | delay. The note begins so many ticks behind the row | 0 to 5 | 0 |
| `*N` | roll. So many strikes at equal distances in the row | 1 to 3 | 1 |

- A roll has no `~` and no `+`. `*2` is two strikes, 3 ticks apart, each with a
  gate of 2 ticks. `*3` is three strikes, 2 ticks apart, each with a gate of 1
  tick.
- A note of another key in the lane cuts a note that still sounds, so its gate
  may be longer. The same key must not begin again before the gate is over: with
  `C4` in the next row, `C4+2` and `C4~4+2` are right and `C4~5+2` is a fault.
- To hold a sound for a bar or more, strike it again.
- Every note ends before the last tick of the song is over. So in the last bar
  the gate is at most 95 in row 1, 89 in row 2 and so on, 6 less in each row, and
  5 in row 16. A delay takes its ticks off.

## The commands

| Command | What it does |
|---|---|
| `isobront-tracker check FILE` | says `Valid.` and the size of the song, or tells its faults |
| `isobront-tracker save FILE` | puts the song into the library under its title, with the name of its kit. `--name NAME` takes another name |
| `isobront-tracker build FILE OUT.MID` | makes a MIDI file that the Tracker opens |
| `isobront-tracker export SONG FOLDER` | makes a new folder with the sound: `Mix.wav`, one file for each lane and one for each two lanes |
| `isobront-tracker text SONG` | prints a song as text. A saved song keeps its kit |
| `isobront-tracker kit` | measures the sounds of a kit, as told below. `--list` prints the names of the kits |
| `isobront-tracker report SONG` | measures a song, as told below |
| `isobront-tracker guide` | prints this guide |

FILE is a song text. SONG is a song text, a MIDI file, or one of the built-in
songs `jungle` and `triphop`, whose texts have about 90,000 and 120,000 bytes.
`save` and `build` replace nothing without `--yes`. Use it only for what you
made yourself: `save --name NAME` puts your song beside the one that is there.
With `check`, `build`, `save`, `export` and `report`, `--kit KIT` takes another
kit than the text names.

| Exit code | Meaning |
|---|---|
| 0 | done |
| 1 | not done, or not all of it. The error output says why |
| 2 | the command line is not understood |
| 3 | the song text has faults |

## The sounds of a kit

`isobront-tracker kit --kit KIT` measures what the sampler plays of each sound alone:
one strike at its original pitch, with velocity 127. Without `--kit` it is the
built-in kit. `--json` prints the same numbers as one JSON value.

| Column | What it says |
|---|---|
| Length | the whole sound. A gate ends it earlier. Another key makes it shorter or longer |
| Rings | the time until it stays more than 20 dB below its loudest moment |
| Kind | `hit` rings less than half a second, `held` longer |
| Peak | its highest point in dB, where 0 is the most that a sound file can hold |
| Loud | the level of its loudest 50 ms in dB. The velocity and the mix come on top |
| `<60` to `>4k` | where its energy is, in percent: below 60 Hz, 60 to 250, 250 to 1000, 1000 to 4000, and above. Of two sounds that seem equally loud, the lower one has more energy |
| Notes | the keys that sound when it plays at its original pitch. Another key moves all of them by the same distance. An overtone colours the note below it. `no clear note`: a drum, noise, a short bass with a hard attack, more than five notes, or notes one after another. `not sure` tells why: take it as a guess |
| Notes of Break | the tempo at which its 16 slices fill one bar, one in each row. In a slower song a gap is behind each slice, in a faster one the next slice cuts it. `not sure`: too few slices begin with a hit, so its length may not be one bar |

Notes are told only when the whole sound has them: at least 40 % of its energy,
and no other key with more than 45 % of that of the strongest. A tone more
than 7 dB below the strongest is not told. One that is 19, 28, 31 or 34
semitones above another counts as its overtone, also when it is a real note. A
sound with several notes is a chord, and each key that a song strikes moves the
whole chord. A tune of single notes needs a sound with one note. In the built-in
kit these are Sub and Reese, also one or two octaves higher.

This is the built-in kit:

    Factory kit
    Lane   Sound         Length   Rings  Kind    Peak   Loud  <60  -250  -1k  -4k  >4k  Notes
    Kick   Studio Kick    0.68s   0.27s  hit     -1.5   -6.1   53    45    2    0    0  no clear note
    Snare  Studio Snare   0.53s   0.13s  hit     -2.5  -11.3    0    63    6    8   23  no clear note
    Hats   Studio Hats    0.27s   0.06s  hit    -14.4  -27.7    0     0    0    9   91  no clear note
    Break  Studio Break   1.50s   1.50s  break   -2.9   -6.7   10    61   14    5   11  160.0 BPM (10 of 16 slices begin with a hit)
    Sub    Studio Sub     5.00s   5.00s  held    -4.4   -7.1   97     3    0    0    0  F1
    Reese  Studio Reese   5.00s   5.00s  held    -4.9   -7.1    0    93    6    0    0  F2
    Keys   Studio Keys    4.00s   1.57s  held    -4.1  -12.0    0    46   52    2    0  F3 G#3 C4 D#4
    Air    Studio Air     5.00s   5.00s  held    -6.6  -13.9    0     7   92    0    0  F4 C5

## The report of a song

`isobront-tracker report SONG` measures what the sampler plays: first the whole song,
then each 8 bars from bar 1 on. `--json` prints the same as one JSON value. The
report measures. It does not know whether a song is good.

| Line | What it says |
|---|---|
| different bars, equal bars | bars with other notes. Another velocity or gate makes a bar different, and an empty bar is a bar |
| the map | `x` for each bar in which a note of the lane begins |
| `Keys F3 sounds` | the keys that are heard when this one is written |
| `Not judged for clashes` | lanes whose sound has no sure note. They may clash all the same |
| Peak, Level | of the lane before the mix, in dB. The mix takes all lanes equally loud, to half a dB, so the lane with the higher Level is the louder one in it. Level is the mean over all the time: a lane that plays seldom has a low one |
| `Mix` | both sides together, and where the energy is |
| `Loudness` | how loud it seems, in LUFS (ITU-R BS.1770). Low tones count less, and time that is silent or far softer does not count. 10 less seems about half as loud |
| `Limiter` | how often it takes 1 dB or more, and the most that it takes. It always bends a little |
| `Kick` | kicks that sound together with a note of Sub or Reese. In some styles that is wanted. In others the bass note ends before the kick or begins behind it |
| `Clash` | notes of two of the lanes Sub, Reese, Keys and Air that sound together, a semitone apart or a semitone and whole octaves. Those that sound longest come first. 16 rows are a bar |
| `Seventh` | the same with a major seventh between them, which many chords have on purpose |
| `Short` | keys of the lanes Sub, Reese, Keys and Air whose sound is over a row or more before the gate, and so leaves a gap |
| `Cut` | notes that still sound when the next note of their lane begins. A tune without gaps has them, and a chord that is struck again |

A note sounds from its start to its end, to the next strike of its lane, or until
its sound stays 40 dB below its loudest 10 ms, whichever comes first. The fade
after a gate is not counted. For clashes only the notes of a sound count: no
overtone, and no tone that `kit` does not tell. The text shows 8 clashes and
sevenths and 8 cut notes of a part, the JSON all.

What is usual? `isobront-tracker report jungle` and `isobront-tracker report triphop` tell the
same of two finished songs.

## Faults

A fault is told with its line and with what is allowed there:

    song.txt:7: Kick "H4": "H4" is no key. Keys are written like C4 or F#3, from C-1 to G9.

The faults of all lines are told together, at most 50. Notes that are too long
and a song with too many events are told when no line has another fault. A line
with `note:` behind its number is no fault, and likely a mistake: for example a
pattern that plays in no bar, or a key in Break that is no slice.

## An example

```
isobront-song 1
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
