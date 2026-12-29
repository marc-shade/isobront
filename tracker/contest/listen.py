"""The last song of each contestant, without its maker, to listen to.

Each song gets a letter by lot. All get the same loudness, because the louder
of two songs seems the better one: the highest loudness at which no song goes
above -1 dB. A song is made louder or softer as a whole, and nothing else.

Gaps / not covered: the songs in the library of VS Studio play as loud as they
are. A style of writing notes can still tell a judge who wrote them.
"""
import json
import math
import os
import re
import shutil
import string
import sys
import time
import wave
from array import array
from pathlib import Path
from random import SystemRandom

from brief import Faults
from closed import expand, last_line
from rounds import FIRST, folder, last_song, write

LOUDEST = -1.0
FULL = 2 ** 31


def plain(song):
    """The same music without what can tell who wrote it: without title,
    comments and kit, with other names for the patterns, and all in one layout."""
    lines, names, block = [], {}, []

    def close():
        widths = [max(map(len, column)) for column in zip(*block)]
        lines.extend("  ".join(word.ljust(width) for word, width in zip(row, widths)).rstrip() for row in block)
        block.clear()

    is_order = False
    for line in song.split("\n")[1:]:
        words = re.split("[ \t]+", line.strip(" \t\r"))
        if not words[0] or words[0].startswith("#") or words[0] in ("title", "kit"):
            continue
        if words[0] == "tempo":
            # It can stand below a pattern too.
            lines[:0] = [FIRST, f"tempo {int(words[1])}"]
        elif words[0] == "pattern":
            close()
            names[words[1]] = f"p{len(names) + 1}"
            lines += ["", " ".join(["pattern", names[words[1]], *words[2:]])]
        elif words[0] == "order":
            close()
            lines += ["", "order"]
            is_order = True
        elif is_order:
            block.append([words[0], "+".join(names.get(name, name) for name in "".join(words[1:]).split("+"))])
        else:
            block.append([f"{int(words[0]):02}", *("." if cell == "---" else cell for cell in words[1:])])
    close()
    return "\n".join(lines) + "\n"


def letters(numbers):
    """A letter for each contestant, by lot."""
    numbers = list(numbers)
    SystemRandom().shuffle(numbers)
    return dict(zip(string.ascii_uppercase, numbers))


def read_wave(file):
    """The samples of a sound of 24 bits, each 256 times as large, and its rate."""
    with wave.open(str(file), "rb") as sound:
        if (sound.getnchannels(), sound.getsampwidth()) != (2, 3):
            raise Faults([f"{file} is no stereo sound of 24 bits."])
        raw, rate = sound.readframes(sound.getnframes()), sound.getframerate()
    wide = bytearray(len(raw) // 3 * 4)
    for byte in range(3):
        wide[byte + 1::4] = raw[byte::3]
    samples = array("i", bytes(wide))
    if sys.byteorder == "big":
        samples.byteswap()
    return samples, rate


def write_wave(file, samples, rate):
    if sys.byteorder == "big":
        samples = samples[:]
        samples.byteswap()
    wide = samples.tobytes()
    raw = bytearray(len(samples) * 3)
    for byte in range(3):
        raw[byte::3] = wide[byte + 1::4]
    with open(os.open(file, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600), "wb") as out, wave.open(out, "wb") as sound:
        sound.setnchannels(2)
        sound.setsampwidth(3)
        sound.setframerate(rate)
        sound.writeframes(raw)


def louder(samples, factor):
    return array("i", [int(sample * factor) for sample in samples])


def gains(songs):
    """The factor for each song, from its loudness and its highest sample. A
    song that cannot be heard has no loudness, and stays as it is."""
    room = [loudness + LOUDEST - 20 * math.log10(peak) for loudness, peak in songs.values() if loudness is not None]
    return {letter: 1.0 if loudness is None else 10 ** ((min(room) - loudness) / 20)
            for letter, (loudness, _) in songs.items()}


def drawn(place):
    """The letters of this contest. They are drawn once."""
    file = place / "sealed.json"
    if not file.exists():
        numbers = sorted(int(work.name) for work in (place / "work").iterdir() if last_song(work))
        if not numbers:
            raise Faults(["no contestant has a valid song."])
        write(file, json.dumps(letters(numbers)))
    return json.loads(file.read_text(encoding="utf-8"))


def make(place, tracker, say):
    """The folder `songs`, whole or not at all."""
    new, export = folder(place / "songs.new"), place / "export"
    measured = {}
    for letter, number in drawn(place).items():
        file = new / f"{letter}.txt"
        write(file, plain(last_song(place / "work" / str(number)).read_text(encoding="utf-8")))
        write(new / f"{letter}-report.txt", tracker.told(new, "report", file.name))
        loudness = json.loads(tracker.told(new, "report", file.name, "--json"))["whole"]["mix"]["loudness_lufs"]
        shutil.rmtree(export, ignore_errors=True)
        tracker.told(place, "export", str(file.relative_to(place)), export.name)
        samples, rate = read_wave(export / "Mix.wav")
        shutil.rmtree(export)
        write_wave(new / f"{letter}.wav", samples, rate)
        measured[letter] = loudness, max(max(samples), -min(samples)) / FULL
        say(f"song {letter}: its sound is there.")
    for letter, factor in gains(measured).items():
        samples, rate = read_wave(new / f"{letter}.wav")
        write_wave(new / f"{letter}.wav", louder(samples, factor), rate)
    now = time.time()
    for file in new.iterdir():
        os.utime(file, (now, now))
    new.replace(place / "songs")


def library_name(contest, letter):
    return f"Contest {contest} {letter}"


def data_folder():
    """Where isobront-tracker saves songs, by its own rule: `linux/crates/isobront-link/src/earlier.rs`
    has it, with the names from before the program had its name."""
    said = [os.environ.get(name, "") for name in ("ISOBRONT_DATA_DIR", "VS_STUDIO_DATA_DIR", "XDG_DATA_HOME")]
    *own, desktop = [Path(folder) if folder.startswith("/") else None for folder in said]
    base = desktop or Path(expand("~/.local/share"))
    now, earlier = base / "isobront", base / "vs-studio"
    return own[0] or own[1] or (earlier if earlier.is_dir() and not now.exists() else now)


def taken(contest, many):
    """The names of a contest with so many songs that other songs have in the
    library of VS Studio."""
    there = {path.stem for path in (data_folder() / "songs").glob("*.[mM][iI][dD]")}
    return [name for name in (library_name(contest, letter) for letter in string.ascii_uppercase[:many]) if name in there]


def save(place, tracker, say):
    """The songs in the library of VS Studio. What is there already stays."""
    file = place / "library.json"
    saved = json.loads(file.read_text(encoding="utf-8")) if file.exists() else {}
    for letter in sorted(drawn(place).keys() - saved.keys()):
        name = library_name(place.name, letter)
        done = tracker.run(place / "songs", "save", f"{letter}.txt", "--name", name)
        why = None if done.returncode == 0 else (last_line(done.stderr) or "no reason is told.").removeprefix("isobront-tracker: ")
        say(f"{name} is {'not ' if why else ''}in the song library of VS Studio{f': {why}' if why else '.'}")
        write(file, json.dumps(saved := {**saved, letter: why}))


def seal(place, tracker, say=print):
    if not (place / "songs").exists():
        make(place, tracker, say)
    save(place, tracker, say)
