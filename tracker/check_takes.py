"""Check the connected UI test's captured ALSA audio and VS readbacks.

A virtual recorder references its input WAV for the life of each region.
Replay each pass into a separate instance so its source remains immutable.
The Rust test separately checks the PCM before the model's 16-bit reduction.
"""

import io
import json
import sys
import wave
from array import array
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from virtual_vs_midi import STATUS, TAKE, Recorder, address  # noqa: E402


def check(audio, snapshot, expected, digital):
    count = snapshot["frames"]
    audio.seek(8 * snapshot["offset"])
    raw = array("i")
    raw.fromfile(audio, 2 * count)
    stereo = array("h", (sample >> 16 for sample in raw))
    channels = 10 if digital else 2
    data = array("h", [0]) * (count * channels)
    for side in (0, 1):
        data[channels - 2 + side :: channels] = stereo[side::2]

    rate = snapshot["rate"]
    source = io.BytesIO()
    with wave.open(source, "wb") as wav:
        wav.setparams((channels, 2, rate, 0, "NONE", "not compressed"))
        wav.writeframes(data.tobytes())
    source.seek(0)
    now = 0.0
    output = []
    with wave.open(source, "rb") as wav:
        vs = Recorder(output.append, sync="Clock", clock=lambda: now, meter_wav=wav, preload=False)
        for track, row in enumerate(snapshot["routes"]):
            vs.feed(vs.dt1(STATUS + track, [snapshot["status"][track]]))
            vs.feed(vs.dt1(TAKE + track, [snapshot["takes"][track]]))
            for i in range(10):
                vs.feed(vs.dt1(address(2, 9, 32) + track * 16 + i, [(row >> (16 + i)) & 1]))
            if snapshot["status"][track] in (2, 0x22):
                assert row & 0xffff == 0, "Track mixer also feeds a recording destination"

        vs.feed(bytes.fromhex("f0 7f 10 06 06 f7"))
        assert vs.mode == "Recording" and output[-1] == b"\xfa"
        blocks = (count + 15) // 16
        now = (blocks * 16 + 1) / rate
        vs.feed(bytes.fromhex("f0 7f 10 06 01 f7"))
        assert vs.mode == "Stopped" and output[-1] == b"\xfc"
        assert sorted(vs.audio.tracks) == sorted(expected)
        for take, side in expected.items():
            stored = vs.audio.read(take, 0, blocks)
            assert any(stored) and not any(stored[count:])
            assert stored[:count] == stereo[side::2], f"Wrong PCM on T{take // 16 + 1} V{take % 16 + 1}"


def main(folder, layout):
    # Independent of PrintPlan. The UI chose T5 V3, T7/8 and T9 through T16.
    expected = [
        {4 * 16 + 2: 0},
        {6 * 16: 0, 7 * 16: 1},
        *[{i * 16: 0, (i + 1) * 16: 1} for i in (8, 10, 12, 14)],
    ]
    if layout == "sparse":
        expected = [{1 * 16: 1}, {6 * 16: 0}]
    passes = json.loads((folder / "passes.json").read_text())
    with (folder / "audio.raw").open("rb") as audio:
        for snapshot, takes in zip(passes, expected, strict=True):
            check(audio, snapshot, takes, folder.name == "digital")
    targets = "T2 and T7 only" if layout == "sparse" else "T5 V3, T7/8 and all eight lanes on T9-16"
    print(f"PASS {folder.name} virtual VS-1680 stored {targets}")


if __name__ == "__main__":
    main(Path(sys.argv[1]), sys.argv[2])
