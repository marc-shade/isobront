# Isobront

Isobront includes [Tracker for Atari and Linux](tracker/README.md). Press **8** to edit the same eight lanes on either computer. The Linux player renders 24-bit WAV files and sends a mono mix, a stereo mix or eight individual lanes to a VS-1680. The disk of release 1.1.0 below has Tracker and its two songs.

Isobront turns an Atari ST into a mixer, transport controller and MIDI sequencer for the Roland VS-1680. It runs in ST Medium on an SC1224 color monitor. The Roland records the audio. The Atari controls the session and saves MIDI performances, mixer snapshots, routing templates and joystick assignments.

Until December 2026 the name was VS Studio. The files of release 1.0.0 have it, those of 1.1.0 have the new name. Older plans and records of tests use the new names too, for programs that had the old ones on that day. Isobront for Linux goes on with the songs and settings of VS Studio. [What the installer does with them](linux/README.md#coming-from-vs-studio)

![Isobront track mixer in Hatari](TRACKS-HATARI.png)

## Isobront for Linux

The same recorder control as a native Linux program, with the mixer, routing, V-Tracks, effects, waveform edits and the sequencer in one window, and `isobrontctl` for the command line. [Install and reference](linux/README.md) · [User guide](linux/GUIDE.md)

![Isobront for Linux: the mixer page, shown with the model of the recorder](linux/screenshots/mixer.png)

## Run the 1.1.0 release on an Atari

1. Download `ISOBRONT.ST` and `SHA256SUMS` from the [1.1.0 release](https://github.com/marc-shade/isobront/releases/tag/v1.1.0). On Linux, run `sha256sum -c SHA256SUMS` in the download folder.
2. Mount the 720 KiB image as drive A in SidecarTridge Drives Emulator, or write it to a double-density floppy. Select Medium in GEM and open `A:\ISOBRONT.PRG`. Keep `ISOBRONT.RSC` beside the program. [From VS Studio 1.0.0 on a hard disk](#from-vs-studio-on-a-hard-disk)
3. Connect Atari MIDI OUT to Roland MIDI IN and Roland MIDI OUT/THRU to Atari MIDI IN. On the VS set Device ID to 17, MIDI Thru to Out, SysEx receive and transmit to On, MMC to Slave and Mixer Control Type to C.C.
4. With an existing song on the recorder, click **Play** and **Stop**. In **Session**, enable **Meter TX** to display incoming playback levels on **Tracks**.

Arm and mute tracks, select V-Tracks, edit regions and parameters, or record fader moves with the mouse. Use **Session → Joystick** to assign transport, fader, pan and locator actions to the stick in port 1. The mixer reads physical fader moves back from the recorder. [Studio controls and recording guide](STUDIO.TXT) · [MIDI command reference](MIDI-COMMANDS.md)

New since 1.0.0: Tracker, a function-key Song menu, per-strip send modes, effect inserts, a recorder MIDI setup screen and C-drive autostart. Clicks and keys count in their order, also while a page is painted. MIDI input waits while Studio paints or saves, where bytes were lost before. A lost Start of the recorder after **Play** or **Record** in Studio no longer leaves the Atari standing. [Manual coverage and recording test](CONTROL-COVERAGE.md)

## Build on Linux

The build requires Python 3, GNU `m68k-linux-gnu` GCC and binutils, mtools and `cmp`. From the repository root run

```sh
python3 build_studio.py
```

The build creates `ISOBRONT.PRG` and a fresh `ISOBRONT.ST`. The disk includes the GUI, effects catalogue, text-mode remote, guides and GEM desktop configuration. The 68000 startup and packaging tools are vendored from the Atari 1040ST mod. The exact sources and their MIT license are in [atari-runtime](atari-runtime/).

### From VS Studio on a hard disk

Copy `ISOBRONT.PRG` and the other files of the new disk into the folder of `VSTUDIO.PRG`. Your `SONG1.MID` to `SONG9.MID`, `VSMIX.SYX`, `ROUTE1.SYX` to `ROUTE4.SYX` and `JOYMAP.CFG` are found there. If `C:\STARTGEM.INF` starts the program, correct its first line.

## Verification

Set `TOS_ROM` to the path of your own Atari TOS image. With Hatari, Xvfb, Tk, Pillow and Python Xlib installed, run the paired recorder tests or launch the two applications interactively.

```sh
python3 test_vs_edits.py
python3 test_virtual_vs.py --rom "$TOS_ROM" --sync Clock
python3 test_studio_hatari.py --rom "$TOS_ROM" --disk ISOBRONT.ST --transport-timing
python3 test_studio_hatari.py --rom "$TOS_ROM" --disk ISOBRONT.ST --soak-minutes 30
python3 virtual_vs.py --rom "$TOS_ROM"
```

The paired test boots GEM, opens the native program from drive A, clicks its controls, inspects both MIDI directions and reads back the recorded waveform and saved MIDI files. The virtual recorder accepts a 16-bit PCM WAV for signal and waveform tests. [Virtual recorder guide](VIRTUAL-VS.md)

These results on a physical 1040ST and VS-1680 are from release 1.0.0. The operator confirmed Play and Stop, mixer changes in both directions, playback meters rising and falling, and mouse and joystick control after a physical fader move. The program, effects resource and text remote of that disk were compared byte for byte with the hardware-tested copies.

With a build between 1.0.0 and 1.1.0, Session showed the physical recorder's MIDI model as VS-1680, reply ID 17, with a 25 ms identity round trip. To measure transport separately, stop the recorder, set Sync Gen to MIDIclk and open `VSREMOTE.TOS`. From its main menu press **L**, then **Y**. Leave the results visible to read the three Play and Stop measurements. [MIDI timing details](MIDI-COMMANDS.md#transport-return-timing)

Two uninterrupted 30-minute Hatari runs of release 1.1.0 with 1 MiB, one with TOS 1.00 and one with TOS 1.04, completed 34 Play/Stop cycles each, with 81,525 and 81,998 MIDI clocks. The meters of the virtual recorder moved all the time. Each run checked the Tracks, Arrange and Session pages, compared the 108-byte TOS exception record before and after, and observed a normal program exit.

## Gaps / not covered

Release 1.1.0 passed its tests in the emulator with TOS 1.00 and 1.04. Its hardware test is still open, and the physical results above refer to earlier builds. The Tracker disk, Mac Pro audio paths and synchronized Tracker passes need a new hardware test.

A full record, punch-out, save and reopen session on the physical VS-1680 and a sustained hardware stability run remain open. The virtual recorder models MIDI and PCM regions in memory. Factory effects DSP and VS8F-3 plug-in editing are outside its coverage. The Atari sequencer supports format 0 MIDI files with a single tempo, 4/4 time, 24 PPQN, up to 128 bars and 4,096 events.
