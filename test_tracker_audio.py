"""End-to-end software check of the Linux player and virtual VS-1680.

The ALSA file plug-in is the only destination. Each recorder model reads one
immutable PCM source. It remembers its takes as references to that source, so a
new instance is used for each pair. Nothing opens physical MIDI or audio.
"""

import argparse
import json
import os
import subprocess
import tempfile
import wave
from pathlib import Path

import numpy as np

from virtual_vs_midi import STATUS, TAKE, Recorder, address

ROOT = Path(__file__).resolve().parent
LANES = ["Kick", "Snare", "Hats", "Break", "Sub", "Reese", "Keys", "Air"]


def read24(path, channels, rate, count):
    with wave.open(str(path), "rb") as f:
        assert f.getnchannels() == channels and f.getsampwidth() == 3
        assert f.getframerate() == rate and f.getnframes() == count
        data = np.frombuffer(f.readframes(count), dtype="u1").reshape(-1, channels, 3)
        # Sign extend by aligning the 24-bit samples to the most significant bits.
        words = np.zeros((count, channels, 4), dtype="u1")
        words[:, :, 1:] = data
        return words.view("<i4").reshape(count, channels)


def record(folder, pair, stereo, rate, digital):
    first = pair * 2
    # The model's input file is 16-bit PCM. This reduction is for it alone.
    count = len(stereo)
    channels = 10 if digital else 2
    pcm = np.zeros((count, channels), dtype="<i2")
    pcm[:, -2:] = stereo >> 16
    source = folder / "in.wav"
    with wave.open(str(source), "wb") as f:
        f.setparams((channels, 2, rate, 0, "NONE", "not compressed"))
        f.writeframes(pcm.tobytes())

    now = 0.0
    output = []
    with wave.open(str(source), "rb") as f:
        vs = Recorder(output.append, sync="Clock", clock=lambda: now, meter_wav=f, preload=False)
        for side in range(2):
            bus = first + side
            vs.feed(vs.dt1(STATUS + bus, [2]))
            vs.feed(vs.dt1(TAKE + bus, [pair]))
            vs.feed(vs.dt1(address(2, 9, 32) + bus * 16 + channels - 2 + side, [1]))
        vs.feed(bytes.fromhex("f0 7f 10 06 06 f7"))
        assert vs.mode == "Recording" and output[-1] == b"\xfa"
        blocks = (count + 15) // 16
        now = (blocks * 16 + 1) / rate
        vs.feed(bytes.fromhex("f0 7f 10 06 01 f7"))
        assert vs.mode == "Stopped" and output[-1] == b"\xfc"
        assert sorted(vs.audio.tracks) == [(first + i) * 16 + pair for i in range(2)]
        for side in range(2):
            take = (first + side) * 16 + pair
            samples = np.asarray(vs.audio.read(take, 0, blocks))
            assert np.array_equal(samples[:count], pcm[:, channels - 2 + side])
            assert not samples[count:].any()


def exercise(binary, folder, name, rate, digital):
    prints = folder / f"{name}-{rate}"
    config = folder / "alsa.conf"
    out = folder / "stereo.raw"
    device = "iec958" if digital else "default"
    config.write_text(
        "pcm.null { type null }\n"
        f'pcm.{device} {{ type file slave.pcm "null" file "{out}" format "raw" }}\n'
    )
    env = dict(os.environ, ALSA_CONFIG_PATH=str(config))
    run = [binary, "--rate", str(rate)]
    subprocess.run([*run, "export", name, prints], check=True, env=env)
    meta = json.loads((prints / "session.json").read_text())
    assert meta["lanes"] == LANES and meta["bits"] == 24 and meta["rate_hz"] == rate
    assert (prints / "SONG1.MID").read_bytes() == (ROOT / "tracker" / f"{name.upper()}.MID").read_bytes()
    frames = round(rate * meta["bars"] * 240 / meta["bpm"]) + (rate * 3 // 4)
    assert frames == meta["frames"]
    mix = read24(prints / "Mix.wav", 2, rate, frames)
    assert np.any(mix[:, 0] != mix[:, 1])
    assert np.max(np.abs(mix.astype(np.int64))) < 2**31 - 256

    for pair in range(4):
        left = pair * 2 + 1
        stereo = read24(prints / f"Pair-{left:02}-{left + 1:02}.wav", 2, rate, frames)
        for side in range(2):
            track = left + side
            wav = prints / f"{track:02}-{LANES[track - 1]}.wav"
            mono = read24(wav, 1, rate, frames)[:, 0]
            assert mono.any() and np.array_equal(mono, stereo[:, side])
        args = [*run, "play", prints / "SONG1.MID", "--device", device, "--pair", str(pair + 1)]
        if digital:
            args.append("--spdif")
        subprocess.run(args, env=env, check=True)
        played = np.fromfile(out, dtype="=i4").reshape(-1, 2)
        assert np.array_equal(played, stereo)
        record(folder, pair, played, rate, digital)
        print(f"PASS {name} {device} {rate} Hz T{left}/T{left + 1}   {frames} frames per side", flush=True)
    invalid = subprocess.run(
        [*run, "play", name, "--device", "default", "--spdif"],
        check=False,
        capture_output=True,
        env=env,
    )
    assert invalid.returncode and b"digital output" in invalid.stderr


def check_stereo_file(binary, folder):
    """Check the exact monitoring aid before relying on it for channel ID."""
    check = ROOT / "tracker" / "CHECK.MID"
    rate = 44100
    output = folder / "check"
    subprocess.run([binary, "export", check, output], check=True)
    assert (output / "SONG1.MID").read_bytes() == check.read_bytes()
    frames = json.loads((output / "session.json").read_text())["frames"]
    for first in (1, 3, 5, 7):
        pair = read24(output / f"Pair-{first:02}-{first + 1:02}.wav", 2, rate, frames)
        for bar in range(4):
            left, right = pair[bar * 2 * rate : (bar + 1) * 2 * rate].T
            assert left[:rate].any() and not right[:rate].any()
            assert right[rate:].any() and not left[rate:].any()
            for at in (rate, rate + rate // 4):
                assert right[at : at + rate // 8].any()
        assert not pair[8 * rate :].any()
    print("PASS CHECK.MID alternates sides in all four stereo pairs with a silent tail", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=ROOT / "linux/target/release/isobront-tracker")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="tracker-audio-") as d:
        check_stereo_file(args.binary, Path(d))
        for name, rate, digital in (
            ("jungle", 44100, True),
            ("triphop", 48000, False),
            ("jungle", 32000, False),
            ("triphop", 44100, True),
        ):
            exercise(args.binary, Path(d), name, rate, digital)


if __name__ == "__main__":
    main()
