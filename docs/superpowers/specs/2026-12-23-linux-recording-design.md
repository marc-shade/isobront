# Recording sound on Linux in Isobront: design

Status: approved by Marc on 2026-12-23: approach A, first use "bring VS-1680 tracks over", with a digital S/PDIF input on the studio computer.

## Intent

Marc asked whether Isobront can record tracks directly on the Linux computer. It cannot: the VS-1680 records, and Isobront controls it. Tracker sends sound from Linux to the recorder, and nothing brings sound back. Marc is now setting up a Linux computer for the music studio, so the question has a use.

Two uses, in this order (the order is Marc's choice):

1. **Bring VS-1680 tracks onto the computer**, for backup and for mixing in another program. The songs are on the recorder's own old hard disk.
2. **Record an instrument or microphone straight to the computer**, alone or while the VS-1680 plays.

## Goals

1. Choose an audio input, arm its channels, press Record, and get one 24-bit WAV file per channel.
2. A take made while the VS-1680 plays starts at a known place in its song, so that files from several passes line up with each other.
3. The beginning is never lost: sound from just before the start is kept.
4. No take ever replaces or changes another file.
5. A gap in the sound is always reported and never hidden.
6. The files open in Ardour, Reaper and similar programs at the right place in time.

**Non-goals:** editing, fades, plug-ins and a multitrack mixer on Linux. Programs that do this exist, and goal 6 leads there. Also not included: sending what you play through the computer to your headphones while you record (the VS-1680 or a mixer does this without delay), and reading the recorder's own disk or backup format.

**Anti-goals:** a second program that must be learned for a simple recording; any new way to make the VS-1680 record; a take that looks good and has a hole in it.

## Approaches

| Approach | For | Against |
|---|---|---|
| **A. A Record page in Isobront (recommended)** | One window. Knows the recorder's song, position and rate, so it can name and place files by itself. Uses the audio code that Tracker brought. | New code to maintain. Records only: mixing is done elsewhere. |
| B. Ardour does the recording, Isobront only starts it | A complete recording program at once, almost no new code. | Two programs and two setups. The recorder must send MTC, but Tracker needs it to send MIDI clock, so the setting changes back and forth. Each transfer is set up by hand. |
| C. A command, `isobrontctl capture`, with no page | Small. Good for scripts and for Claude or Codex. | No meters to look at while you set levels. |

A includes C: the page and the command use the same code, and the command is built first because it can be tested without a window.

If the main use turns out to be long multitrack sessions with many microphones, B is the better answer and this design should be dropped.

## How it works for the user

```
 RECORD (9)   Input: Scarlett 18i8, 8 channels     48000 Hz  24 bit    room for 41 h
 [x] 1 Kick     |||||||||......|  -12 dB           Start with:  (o) VS-1680 plays
 [x] 2 Snare    ||||||.........|  -18 dB                        ( ) at once
 [ ] 3          |..............|                   Song "Tobias01"   take 4
 [ ] 4          |..............|                   [ Ready ]  [ Stop ]
 Takes:  Tobias01 take 3   2 files   3:41   from 0:00.000   no gaps      [Listen] [Folder]
         Tobias01 take 2   2 files   1:02   from 0:00.000   1 gap at 0:47.310
```

1. Choose the input. Its channels appear with meters, and names can be typed.
2. Tick the channels to record.
3. **Start with VS-1680 plays:** press Ready, then Play. The take starts where the recorder starts. **At once:** the take starts when Record is pressed.
4. Stop ends the take. The page shows its length, its place in the song and any gap.

For use 1 there is a guided transfer. The recorder has a function for this, **Direct Out**: it sends tracks 1 to 8, or 9 to 16, each to its own one of the eight analog output jacks (MASTER, AUX A, AUX B and MONITOR, left and right). See the [Roland User's Guide, page 75](https://static.roland.com/assets/media/pdf/VS-1680_UG.pdf#page=75).

| Inputs of the audio interface | 16 tracks take | How |
|---|---|---|
| 8 or more line inputs | 2 passes | Direct Out 1-8, then 9-16 |
| 2 line inputs | 8 passes | Direct Out, moving two cables between passes |
| 1 stereo digital input | 8 passes | The two tracks of the pass panned left and right on the master bus, all others muted. The sound stays digital all the way |

The page shows for each pass what to set on the recorder and which jack feeds which input. For the digital way it sets mutes and pans only after a question, and puts them back at the end. MASTER and MONITOR carry single tracks during Direct Out, so speakers on them play those; the page reminds you to turn it off afterwards.

## How it works inside

- **Where:** a new module `capture` in the `isobront-tracker` crate, beside `output`, so both share the device list and sample formats. It needs Tracker merged first.
- **Audio input:** ALSA, as for Tracker's output, asked for its own channel count, with no conversion of the rate. When the desktop's sound server holds the device, the page says so and offers that server's input instead.
- **Two threads:** one only reads the device into a ring of memory blocks. The other writes files. A slow disk can then not stop the reading. The ring holds 10 seconds.
- **The beginning:** from Ready on, sound is read into the ring. When the recorder's MIDI Start arrives, the take begins at the frame that was at the input at that moment, minus the 100 ms before it.
- **Place in the song:** the recorder's position before Play is read over MIDI and stored in samples in each file (the `bext` chunk of the Broadcast Wave format, which recording programs read). The format cannot say "before zero", and a take begins 100 ms before its start, so song zero is written as 1 second in every file. Its accuracy is measured, see Verification.
- **Rate:** the true rate is measured during each take. When the interface follows the recorder and the song has another rate than the program was told, the measured rate is off by more than 0.1 percent, and the take says so. An interface that keeps its own clock cannot be found this way, because it runs at the rate it was told. It drops or repeats a sample now and then, and only a comparison of two takes of the same passage shows that.
- **Clock:** with a digital cable the interface follows the recorder's clock, and the files keep pace with the song exactly. With an analog cable the two clocks differ slightly: at 50 parts per million a 5-minute song ends 15 ms off. The page says which of the two applies. It does not stretch the sound.
- **Gaps:** when the device reports lost sound, the take continues, silence of the lost length keeps the timing, and the gap's place and length are stored and shown.
- **Files:** `~/.local/share/isobront/recordings/SONG/take-004/01-Kick.wav`, and a `take.json` with device, rate, start, length and gaps. The file headers are brought up to date every second, so a crash loses at most the last second, and a power cut at most the last two. A folder that exists is never written to again.
- **Room:** Ready is refused with less than 10 minutes of space, and a take is closed properly when 1 GB is left.
- **The VS-1680:** this feature sends it nothing new. Play is the existing command. Recording on the recorder keeps its own rule and question.

## Verification

| What | How |
|---|---|
| Every sample arrives | ALSA's loopback device plays a counted signal; the file is compared sample by sample at 44.1 and 48 kHz with 2, 8 and 18 channels |
| Gaps are told | The test stops the reading thread for a set time; the take must show that gap at that place |
| A crash keeps the take | The program is killed during a take; the files must open and hold all but the last second |
| A slow or full disk | A test disk that is slow, then full: no gap in the first case, a properly closed take in the second |
| Place in the song | On the real recorder: Tracker's `CHECK.MID` is recorded on the VS-1680, brought back in three passes, and the passes are compared with each other. Target: within 5 ms with an analog cable. The result is written in `linux/HARDWARE.md`, whatever it is |
| Other programs | The files are opened in Ardour and checked for their place |

Each new test is also run against code broken on purpose, as for the rest of the program.

## Order of work

1. `isobrontctl capture`: devices, take files, gaps, crash safety, all tested on the loopback device.
2. Start with the recorder, and the accuracy measurement on the real one.
3. The Record page with meters and the list of takes.
4. The guided transfer from the VS-1680.

Each step can be used by itself.

## Decided by me, change it if you disagree

- 24-bit WAV, one mono file per channel.
- The page is key 9, after Tracker's 8.
- No sound is sent to your headphones by this page.
- Takes are never deleted by the program.

## Decided by Marc (2026-12-23)

1. **First use:** bring the VS-1680's tracks over, for backup and for mixing.
2. **Audio interface:** a digital S/PDIF input. So a pass brings two tracks and 16 tracks take 8 passes. The interface has to follow the recorder's clock ("external" or "S/PDIF" clock on the interface), and the recorder keeps its own (`MasterClk INT`).
3. **The computer:** a Mac Pro 5,1.

## The Mac Pro's own optical input

Apple's specifications for both 5,1 models (Mid 2010, Mid 2012) list optical digital audio input and output. The VS-1680 has an optical digital output, DIGITAL OUT 2 (User's Guide, page 75). So one optical (TOSLINK) cable may be all that is needed. **It is not known to work on Linux:**

- The only report found is from 2017 on the ALSA developers' list. On a Mac Pro 2,1 with a Realtek ALC889A sound chip, recording from this input gave "nothing useful". The thread ends without a cause or a fix. It does not say whether the signal's clock was right.
- The 5,1 is believed to have the same chip; the kernel's settings for it are named after the ALC889. The machine itself will say (`/proc/asound/card0/codec#0`).
- Linux 7.3 has an entry for "Mac Pro 4,1/5,1", which sets up the headphone jack and nothing for the digital input.
- The chip's datasheet gives the input 44.1 and 48 kHz at up to 24 bits. The input shares pin 47 with an amplifier switch, and the pin is an input only when the chip's settings call it connected. That is the first thing to look at if the input stays silent.

**So test it before buying an interface:** connect the cable, play a song, and run `isobrontctl capture`. It has to show sound, the recorder's own rate, and no gaps. Then record the same passage twice: with no effects, both takes must hold the same samples. A difference means that samples are dropped or repeated on the way. If the test fails, a USB 2.0 interface with an S/PDIF input that needs no driver is the way on; this Mac has USB 2.0.

## Gaps / not covered

- No audio interface has been tried. On ai-lab the only inputs are the onboard one and a camera's microphone.
- How exactly the recorder's MIDI Start matches its sound has not been measured. If it varies by more than 5 ms from pass to pass, lining up needs a click at the start of the song, which would be added to step 2.
- Direct Out is taken from the manual and has not been tried on this recorder. Whether faders and effects change its signal, and whether it can be set over MIDI, is not known; the design expects you to set it on the recorder.
- Whether the digital output carries a track's samples unchanged when its fader, EQ and pan are neutral is not known.
- The clock figure of 50 parts per million is an assumed typical value, not measured on this recorder.
- The Ardour and Reaper claims about `bext` are from general knowledge and are checked in step 1.
