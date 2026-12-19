"""Write the two original scores and a stereo check in the Atari SMF dialect."""

from pathlib import Path
from struct import pack

BAR = 96
ROOT = Path(__file__).resolve().parent


def vlq(value):
    buf = [value & 127]
    while value >= 128:
        value >>= 7
        buf.append(128 | (value & 127))
    return bytes(reversed(buf))


def score(jungle):
    """Each 16th has six ticks. All rolls are real strikes and releases."""
    events = []
    bpm = 172 if jungle else 84
    bars = 32 if jungle else 16
    for bar in range(bars):
        phrase = bar % 8
        section = bar // (8 if jungle else 4)
        root = (29, 29, 25, 27, 29, 32, 25, 24)[bar % 8]
        intro = section == 0 and phrase < (4 if jungle else 2)
        drop = section == 2 and phrase < (3 if jungle else 2)
        end = bar == bars - 1

        def note(ch, row, key, vel, gate=5, late=0, ratchet=1, *, downbeat=bar * BAR):
            base = row * 6 + late
            for j in range(ratchet):
                offset = base + j * (6 // ratchet)
                start = downbeat + offset
                length = min(gate if ratchet == 1 else 6 // ratchet - 1, BAR - 1 - offset)
                assert 0 <= offset <= row * 6 + 4 and length > 0
                events.append((start, 0x90 + ch, key, vel))
                events.append((start + length, 0x80 + ch, key, 0))

        def swing(row):
            return int(not jungle and row % 2)

        if not drop:
            kicks = (
                ((0, 10), (0, 7, 10), (0, 6, 10), (0, 9, 14))
                if jungle
                else ((0, 6, 10), (0, 3, 10, 15), (0, 7, 10), (0, 9, 13))
            )
            for n, row in enumerate(kicks[bar % 4]):
                if not end or row < 6:
                    note(0, row, 60, (118, 103, 91, 74)[n], late=swing(row))
            for row in (4, 12):
                if not end or row < 8:
                    note(1, row, 60, 112 - (row == 4) * 8, late=int(not jungle))
            if not intro and not end:
                ghost = (7, 11, 3, 15)[bar % 4]
                note(1, ghost, 63, 46 + phrase * 2, late=swing(ghost))
                if phrase == 7:
                    note(1, 14, 62, 72, ratchet=3)
        hats = range(0, 16, 2) if jungle or intro or drop else range(16)
        for row in hats:
            if (end and row > 5) or (row + 3 * bar) % 11 == 7:
                continue
            vel = (48, 29, 77, 42)[row % 4] + (row * 7 + bar * 11) % 13
            note(2, row, 64 if row == 14 else 60, vel, late=swing(row))
        if not intro and not end:
            line = (
                (0, -1, 2, 3, 4, 5, -1, 7, 8, 9, 10, -1, 12, 13, 14, 15),
                (8, 9, 2, -1, 4, 5, 6, 7, -1, 3, 10, 11, 12, 15, 13, 7),
                (0, 1, 2, 11, 4, -1, 6, 3, 8, 1, 2, 11, 12, 9, -1, 15),
                (8, 9, 10, -1, 4, 5, 6, 7, 12, 9, 14, 3, 4, 12, 4, 13),
            )[bar % 4]
            for row, part in enumerate(line):
                if part < 0 or (not jungle and row % 4 in (0, 2)) or (drop and row < 8):
                    continue
                roll = 2 if jungle and row == 14 and bar % 4 == 3 else 1
                reverse = bar % 4 == 3 and row == 15
                note(
                    3,
                    row,
                    60 + part + 16 * reverse,
                    61 + (part * 7 + bar) % 29,
                    late=swing(row),
                    ratchet=roll,
                )
        if not intro and not drop:
            bass = [(0, 0, 22), (6, 7, 10), (9, 0, 15), (13, 12 if bar % 2 else 3, 10)]
            if not jungle:
                bass = [(0, 0, 30), (7, 12, 8), (10, 7, 12), (14, 3, 8)]
            if end:
                bass = [(0, 0, 41)]
            for row, step, gate in bass:
                note(4, row, root + step, 102 if not row else 88, gate, swing(row))
            if not end:
                note(5, 2, root + 12, 86 if jungle else 56, 21)
                note(5, 10, root + 12 + (7 if bar % 2 else 0), 74, 27)
        elif drop:
            note(4, 0, root, 72, 65)
        note(
            6,
            0 if intro or end else 2,
            root + 24,
            80 if not jungle else 69,
            36 if not jungle or end else 16,
        )
        if not end and phrase % 2:
            note(6, 11, root + 31, 60, 12, swing(11))
        if not bar % 2 or drop or end:
            note(7, 0, root + 36, 79 if drop else 63, 86)

    return midi(events, bars, bpm)


def stereo_check():
    """Each pair plays one strike on the left, then two on the right."""
    events = []
    for bar in range(4):
        for lane, pitch in enumerate((60, 60, 60, 60, 29, 41, 53, 65)):
            for tick in (48, 60) if lane % 2 else (0,):
                at = bar * BAR + tick
                events.append((at, 0x90 + lane, pitch, 68))
                events.append((at + 4, 0x80 + lane, pitch, 0))
    return midi(events, 4, 120)


def midi(events, bars, bpm):
    data = bytearray(b"\x00\xff\x51\x03" + (60_000_000 // bpm).to_bytes(3, "big"))
    previous = 0
    held = set()
    for when, status, pitch, velocity in sorted(events):
        lane = status & 15
        if velocity:
            assert lane not in held
            held.add(lane)
        else:
            held.remove(lane)
        data += vlq(when - previous) + bytes((status, pitch, velocity))
        previous = when
    assert not held and len(events) <= 4096
    data += vlq(bars * BAR - previous) + b"\xff\x2f\x00"
    return b"MThd" + pack(">IHHH", 6, 0, 1, 24) + b"MTrk" + pack(">I", len(data)) + data


if __name__ == "__main__":
    for name, jungle in (("JUNGLE.MID", True), ("TRIPHOP.MID", False)):
        (ROOT / name).write_bytes(score(jungle))
    (ROOT / "CHECK.MID").write_bytes(stereo_check())
