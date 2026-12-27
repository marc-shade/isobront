"""Write the two original scores and a stereo check in the Atari SMF dialect.

Each song opens with its first theme and goes on with it in other shapes.
The Atari loads at most 128 bars and 4096 events, and the Tracker takes no
note above that. So a song has at most 2048 notes, and these two leave room
for some of the user's own. A lane plays one note at a time, no note crosses
its bar line, and no two lanes sound a semitone apart.
"""

from pathlib import Path
from struct import pack

BAR = 96
# What the Atari loads at most.
BARS, EVENTS = 128, 4096
# Events that a song leaves free for the user's own notes.
ROOM = 200
ROOT = Path(__file__).resolve().parent
# F minor. The first theme, a second one, and one that changes every two bars.
FIRST = (29, 29, 25, 27, 29, 32, 25, 24)
SECOND = (29, 32, 27, 24, 29, 32, 34, 36)
SLOW = (25, 25, 32, 32, 27, 27, 24, 24)
RISE = (29, 29, 24, 24)
# What sounds when a key of a lane is struck, in semitones above the key: the
# Keys sample is a minor seventh chord and the Air sample a fifth.
SOUNDS = {4: (0,), 5: (0,), 6: (0, 3, 7, 10), 7: (0, 7)}
KICKS = (
    ((0, 6, 10), (0, 3, 10, 15), (0, 7, 10), (0, 9, 13)),
    ((0, 10), (0, 7, 10), (0, 6, 10), (0, 9, 14)),
)
EIGHTHS = tuple(range(0, 16, 2))
CUTS = (
    (0, -1, 2, 3, 4, 5, -1, 7, 8, 9, 10, -1, 12, 13, 14, 15),
    (8, 9, 2, -1, 4, 5, 6, 7, -1, 3, 10, 11, 12, 15, 13, 7),
    (0, 1, 2, 11, 4, -1, 6, 3, 8, 1, 2, 11, 12, 9, -1, 15),
    (8, 9, 10, -1, 4, 5, 6, 7, 12, 9, 14, 3, 4, 12, 4, 13),
)


def vlq(value):
    buf = [value & 127]
    while value >= 128:
        value >>= 7
        buf.append(128 | (value & 127))
    return bytes(reversed(buf))


class Score:
    """Each 16th has six ticks. All rolls are real strikes and releases."""

    def __init__(self, jungle):
        self.jungle = jungle
        self.events = []
        # Bars that the next notes are moved to the right.
        self.moved = 0

    def note(self, bar, ch, row, key, vel, gate=5, late=0, ratchet=1):
        base = row * 6 + late
        for j in range(ratchet):
            offset = base + j * (6 // ratchet)
            start = (bar + self.moved) * BAR + offset
            length = min(gate if ratchet == 1 else 6 // ratchet - 1, BAR - 1 - offset)
            assert 0 <= offset <= row * 6 + 4 and length > 0
            assert 0 < vel < 128 and 0 <= key < 128
            self.events.append((start, 0x90 + ch, key, vel))
            self.events.append((start + length, 0x80 + ch, key, 0))

    def swing(self, row):
        return int(not self.jungle and row % 2)

    # The eight lanes of the first theme.

    def kick(self, bar, end=False):
        for n, row in enumerate(KICKS[self.jungle][bar % 4]):
            if not end or row < 6:
                self.note(bar, 0, row, 60, (118, 103, 91, 74)[n], late=self.swing(row))

    def snare(self, bar, ghost=True, end=False):
        for row in (4, 12):
            if not end or row < 8:
                self.note(bar, 1, row, 60, 112 - (row == 4) * 8, late=int(not self.jungle))
        if ghost:
            row = (7, 11, 3, 15)[bar % 4]
            self.note(bar, 1, row, 63, 46 + bar % 8 * 2, late=self.swing(row))
            if bar % 8 == 7:
                self.note(bar, 1, 14, 62, 72, ratchet=3)

    def hats(self, bar, rows, end=False):
        for row in rows:
            if (end and row > 5) or (row + 3 * bar) % 11 == 7:
                continue
            vel = (48, 29, 77, 42)[row % 4] + (row * 7 + bar * 11) % 13
            self.note(bar, 2, row, 64 if row == 14 else 60, vel, late=self.swing(row))

    def chops(self, bar, first=0):
        for row, part in enumerate(CUTS[bar % 4]):
            if part < 0 or (not self.jungle and row % 4 in (0, 2)) or row < first:
                continue
            roll = 2 if self.jungle and row == 14 and bar % 4 == 3 else 1
            reverse = bar % 4 == 3 and row == 15
            vel = 61 + (part * 7 + bar) % 29
            self.note(bar, 3, row, 60 + part + 16 * reverse, vel, late=self.swing(row), ratchet=roll)

    def bass(self, bar, root, end=False):
        line = [(0, 0, 22), (6, 7, 10), (9, 0, 15), (13, 12 if bar % 2 else 3, 10)]
        if not self.jungle:
            line = [(0, 0, 30), (7, 12, 8), (10, 7, 12), (14, 3, 8)]
        if end:
            line = [(0, 0, 41)]
        for row, step, gate in line:
            self.note(bar, 4, row, root + step, 102 if not row else 88, gate, self.swing(row))

    def reese(self, bar, root):
        self.note(bar, 5, 2, root + 12, 86 if self.jungle else 56, 21)
        self.note(bar, 5, 10, root + 12 + (7 if bar % 2 else 0), 74, 27)

    def keys(self, bar, root, early=False, end=False):
        long = not self.jungle or end
        self.note(bar, 6, 0 if early else 2, root + 24, 69 if self.jungle else 80, 36 if long else 16)
        if not end and bar % 2:
            self.note(bar, 6, 11, root + 31, 60, 12, self.swing(11))

    def air(self, bar, root, vel=63):
        self.note(bar, 7, 0, root + 36, vel, 86)

    def theme(self, bar, intro=False, drop=False, end=False):
        """One bar of the first theme, as the short songs had it."""
        root = FIRST[bar % 8]
        if not drop:
            self.kick(bar, end)
            self.snare(bar, not intro and not end, end)
        self.hats(bar, range(0, 16, 2) if self.jungle or intro or drop else range(16), end)
        if not intro and not end:
            self.chops(bar, 8 if drop else 0)
        if not intro and not drop:
            self.bass(bar, root, end)
            if not end:
                self.reese(bar, root)
        elif drop:
            self.note(bar, 4, 0, root, 72, 65)
        self.keys(bar, root, intro or end, end)
        if not bar % 2 or drop or end:
            self.air(bar, root, 79 if drop else 63)

    # What the long songs add.

    def tone(self, root, degree):
        """A note of the minor chord above the root, which the first theme has
        on every root. 0 is the root, 3 its third, 5 its fifth and 7 its
        seventh. 8 more is the octave above."""
        octave, degree = divmod(degree, 8)
        return root + 12 * octave + {0: 0, 3: 3, 5: 7, 7: 10}[degree]

    def chord(self, root, degree):
        """A key of the Keys lane on the root (0), its fifth (5) or its octave
        (8), as in the first theme. The sample is a minor seventh chord: on
        another step one of its notes is a semitone from the bass."""
        key = root + 24 + {0: 0, 5: 7, 8: 12}[degree]
        # Not far above the keys of the first theme, where the sample turns thin.
        return key - 12 * (key > 68)

    def lead(self, bar, root, lines, vel=74, most=3, turn=0):
        """A line of the keys: row, step, gate. `turn` takes the line of a later bar."""
        for n, (row, degree, gate) in enumerate(lines[(bar + turn) % len(lines)][:most]):
            self.note(bar, 6, row, self.chord(root, degree), vel - 5 * (n % 3), gate, self.swing(row))

    def still(self, bar, root, arp, bell=True):
        """No drums: a long low note, air, a slow figure of the keys."""
        odd = bar % 2
        self.note(bar, 4, 0, root, 70, 90)
        self.note(bar, 7, 0, root + 36, 58 + 6 * odd, 90)
        steps = (0, 5, 8, 5)[: len(arp)]
        for n, row in enumerate(arp):
            self.note(bar, 6, row, self.chord(root, steps[::-1][n] if odd else steps[n]), 64 - 4 * n, 20)
        if bell:
            # The hats far above and far below their own pitch.
            self.note(bar, 2, 4, 72, 36)
            self.note(bar, 2, 12, 67 if odd else 43, 30 + 14 * (not odd), 5 if odd else 40)

    def rise(self, first, drum, grid, others, gap=False):
        """Four bars that climb to the next part. One drum, kick 0 or snare 1,
        rolls faster and higher, and the other one plays `others`. With a gap
        nothing sounds in the last quarter of the last bar."""
        for i, bar in enumerate(range(first, first + 4)):
            root = RISE[i]
            rows = grid[i]
            for j, row in enumerate(rows):
                key = (55, 57, 58 + j // 2, 60 + j * 8 // len(rows))[i]
                self.note(bar, drum, row, key, min(54 + 12 * i + j * 30 // len(rows), 124), 4)
            for row in others[i]:
                self.note(bar, 1 - drum, row, 60, 104)
            if i < 3:
                self.note(bar, 4, 0, root, 96, 90)
            hold = 66 if gap and i == 3 else 90
            self.note(bar, 7, 0, root + 36 + (0, 3, 7, 12)[i], 60 + 6 * i, hold)
            self.note(bar, 5, 0, root + 12 + (0, 3, 7, 12)[i], 52 + 10 * i, hold)

    def run(self, bar, vel, rows=EIGHTHS):
        """The break in eighths: each cut is heard whole, at its place in the bar.
        The cuts on the four beats stay where they are. Between the beats every
        second bar takes the cut that follows."""
        for row in rows:
            cut = row + (1 if bar % 2 and row % 4 else 0)
            self.note(bar, 3, row, 60 + cut, vel - 6 * (row % 4 == 2) + (row + bar) % 5, 11)

    def swell(self, bar, rows, vel=58):
        """Cuts of the break played backwards, each louder than the one before.
        Only cuts with a stroke in them: the two snares and two ghost strokes."""
        for n, row in enumerate(rows):
            cut = (12, 7, 4, 15)[(bar // 2 + n) % 4]
            self.note(bar, 3, row, 76 + cut, min(vel + 12 * n, 118), 5, self.swing(row))

    def midi(self, bars):
        assert len(self.events) <= EVENTS - ROOM, len(self.events)
        return midi(self.events, bars, 172 if self.jungle else 84)


OFFBEATS = (2, 6, 10, 14)
# Lines of the keys: row, step (root 0, fifth 5, octave 8), gate.
STABS = (((3, 8, 8), (10, 5, 8)), ((6, 8, 8),), ((3, 5, 8), (10, 8, 8)), ((6, 0, 8), (12, 8, 8)))
SONG = (
    ((2, 8, 10), (6, 5, 8), (9, 0, 8)),
    ((2, 0, 10), (5, 5, 8), (8, 8, 14)),
    ((2, 8, 10), (6, 0, 8), (9, 5, 8)),
    ((2, 5, 14), (8, 8, 10), (11, 0, 8)),
)
ECHO = (((4, 8, 10), (7, 5, 8), (10, 0, 8)), (), ((4, 0, 10), (7, 8, 8), (10, 5, 8)), ())


def jungle():
    s = Score(True)
    for bar in range(31):
        s.theme(bar, intro=bar < 4, drop=16 <= bar < 19)
    # Bar 32 was the ending. Here it leaves the theme as bars 17 to 19 do:
    # no kick, no snare, the break in its second half.
    s.theme(31, drop=True)

    # Bars 33 to 40: the drums stop. The kick an octave down is one long blow.
    s.note(32, 0, 0, 48, 120, 40)
    for bar in range(32, 40):
        s.still(bar, SLOW[bar % 8], (0, 6, 12), bell=bar % 2 == 0)
    s.note(36, 1, 8, 48, 72, 30)
    s.note(38, 5, 0, SLOW[6] + 12, 52, 90)
    s.note(39, 5, 0, SLOW[7] + 19, 64, 44)
    s.note(39, 5, 8, SLOW[7] + 24, 78, 44)
    s.swell(39, (12, 13, 14, 15))

    # Bars 41 to 44: the snare climbs.
    grid = ((0, 8), (0, 4, 8, 12), EIGHTHS, range(16))
    s.rise(40, 1, grid, ((0,), (0,), (), ()))
    s.swell(43, (9, 11, 13, 15), 64)

    # Bars 45 to 60: the second theme. The break runs as it was played, in
    # quarters first, then with one push, then in eighths with an open hat.
    for bar in range(44, 60):
        root = SECOND[bar % 8]
        late = bar >= 52
        far = bar % 8 >= 4
        s.kick(bar)
        s.snare(bar, ghost=False)
        fill = bar % 4 == 3
        if late:
            rest = (6, 14, 10, 2, 14, 10, 2, 6)[bar % 8]
            rows = [row for row in EIGHTHS if row != rest]
            s.note(bar, 2, 14 if rest != 14 else 6, 64, 62 + bar % 4 * 5)
        else:
            rows = (0, 4, 8, 12) if bar < 46 else (0, 4, 8, (10, 6, 14, 2)[bar % 4], 12)
        s.run(bar, 76, [row for row in sorted(rows) if row < 12 or not fill])
        if fill:
            s.chops(bar, 12)
        if bar % 2:
            line = ((0, 0, 16), (3, 8, 8), (8, 0, 10), (11, 5, 16))
        elif far:
            line = ((0, 0, 22), (7, 8, 8), (10, 5, 10))
        else:
            line = ((0, 0, 22), (6, 5, 10), (10, 8, 10))
        for row, degree, gate in line:
            s.note(bar, 4, row, s.tone(root, degree), 102 if not row else 88, gate)
        if bar % 2:
            s.note(bar, 5, 2, root + 24, 66, 8)
            s.note(bar, 5, 10, root + 12, 74, 27)
        else:
            s.note(bar, 5, 0, root + 12, 80, 60)
        if late:
            s.lead(bar, root, STABS, 70)
        if not bar % 2:
            s.air(bar, root)

    # Bars 61 to 68: half the speed. The snare falls a fourth, the Reese an
    # octave. The second four bars answer the first four.
    for bar in range(60, 68):
        root = FIRST[bar % 8]
        odd = bar % 2
        far = bar >= 64
        s.note(bar, 0, 0, 60, 118)
        if odd:
            s.note(bar, 0, 10, 60, 90)
            s.swell(bar, (15,), 84)
        s.note(bar, 1, 8, 55, 112, 20)
        s.note(bar, 2, 14, 52 if odd else 64, 66, 12)
        if far:
            s.note(bar, 2, 6, 72, 44)
        s.note(bar, 4, 0, root, 94, 40)
        s.note(bar, 4, 11, s.tone(root, 8 if far else 5), 80, 14)
        s.note(bar, 5, 0, root + 7 * odd, 58, 90)
        s.lead(bar, root, ECHO, 72, turn=2 * far)
        if not odd:
            s.air(bar, root)
    s.note(67, 1, 13, 55, 64, ratchet=2)

    # Bars 69 to 72: the kick climbs, then a gap.
    grid = ((0, 8), (0, 4, 8, 12), EIGHTHS, range(12))
    s.rise(68, 0, grid, ((4, 12), (4, 12), (4, 12), ()), gap=True)

    # Bars 73 to 88: the first theme again, and the keys sing above it. The last
    # four bars have no kick, no snare and no Reese, and the break in the second
    # half of the bar only.
    for bar in range(72, 88):
        root = FIRST[bar % 8]
        drums = bar < 84
        if drums:
            s.kick(bar)
            s.snare(bar, ghost=bar >= 80)
            s.reese(bar, root)
        s.chops(bar, 0 if drums else 8)
        s.bass(bar, root)
        s.lead(bar, root, SONG, most=3 if 80 <= bar < 84 else 2, turn=2 * (bar % 8 >= 4))
        if not bar % 2:
            s.air(bar, root, 70)

    # Bars 89 to 95: the break and one kick a bar go on, thinner and softer
    # from bar to bar. Then low notes, air and keys only.
    for bar in range(88, 95):
        root = FIRST[bar % 8]
        left = 95 - bar
        if left > 3:
            s.run(bar, 38 + 5 * left, ((0, 4, 8, 12), (0, 4, 10, 12), (0, 8, 12), (0, 12))[7 - left])
            s.note(bar, 0, 0, 60, 80 + 4 * left)
        s.note(bar, 4, 0, root, 60 + 4 * left, 90)
        s.note(bar, 7, 0, root + 36, 56, 90)
        if left <= 3:
            s.lead(bar, root, ECHO[:1], 40 + 8 * left)
    # The last bar of the short song, note for note, is the last bar here.
    s.moved = 64
    s.theme(31, end=True)
    return s.midi(96)


def trip_hop():
    s = Score(False)
    for bar in range(16):
        s.theme(bar, intro=bar < 2, drop=8 <= bar < 10)

    # Bars 17 to 24: the first theme with a line of the keys.
    for bar in range(16, 24):
        root = FIRST[bar % 8]
        s.kick(bar)
        s.snare(bar)
        s.hats(bar, EIGHTHS)
        if bar >= 20:
            s.chops(bar)
        s.bass(bar, root)
        s.reese(bar, root)
        s.lead(bar, root, SONG[:2], 70, 2 if bar < 20 else 3)
        if not bar % 2:
            s.air(bar, root)

    # Bars 25 to 32: the drums stop. The Reese comes in an octave below its pitch.
    for bar in range(24, 32):
        root = SLOW[bar % 8]
        s.still(bar, root, (0, 6, 12) if bar < 28 else (0, 4, 8, 12), bell=bar % 2 == 0)
        if bar % 2:
            s.swell(bar, (15,), 70)
        if bar >= 28:
            s.note(bar, 5, 0, root, 44 + 8 * (bar - 28), 90)
    s.note(27, 1, 12, 48, 80, 30)
    s.note(31, 1, 12, 48, 92, 30)

    # Bars 33 to 48: half the speed and heavy. Kick and snare fall a fourth and
    # a fifth, and a cut of the break runs backwards into every snare.
    for bar in range(32, 48):
        root = SECOND[bar % 8]
        odd = bar % 2
        low = bar >= 40
        s.note(bar, 0, 0, 55, 124, 20)
        if odd:
            s.note(bar, 0, 7, 55, 84, 10, 1)
        if bar % 4 == 3:
            s.note(bar, 0, 10, 55, 96, 10)
            s.note(bar, 1, 15, 58, 44, ratchet=3)
        s.swell(bar, (7,), 62 + bar % 3 * 6)
        s.note(bar, 1, 8, 53, 120, 30)
        s.hats(bar, OFFBEATS if low else (6, 14))
        if bar % 4 == 1:
            for row, key in ((12, 67), (13, 64)):
                s.note(bar, 2, row, key, 50 - (row - 12) * 8, late=s.swing(row))
        s.note(bar, 4, 0, root, 104, 44)
        s.note(bar, 4, 9, root + (12 if low else 0), 88, 20, 1)
        if odd:
            s.note(bar, 4, 14, root + 7, 84, 8)
            s.note(bar, 5, 0, root + (0 if low else 12), 70, 44)
            s.note(bar, 5, 8, root + (7 if low else 19), 66, 44)
            s.note(bar, 6, 11, s.chord(root, 5), 52, 14, 1)
        else:
            s.note(bar, 5, 0, root + (0 if low else 12), 72, 94)
            s.note(bar, 6, 4, s.chord(root, 8), 60, 20)
        s.note(bar, 7, 0, root + 36, 62, 90)

    # Bars 49 to 52: the snare climbs.
    grid = ((0, 8), (0, 4, 8, 12), EIGHTHS, range(16))
    s.rise(48, 1, grid, ((0,), (0,), (0,), ()))
    s.swell(51, (9, 11, 13, 15), 64)

    # Bars 53 to 68: the first theme and the keys above it. It comes back with
    # few hats and half the break, and is whole in its second half.
    for bar in range(52, 68):
        root = FIRST[bar % 8]
        late = bar >= 60
        s.kick(bar)
        s.snare(bar, ghost=late)
        s.hats(bar, range(16) if late else OFFBEATS)
        s.chops(bar, 0 if late else 8)
        s.bass(bar, root)
        s.reese(bar, root)
        s.lead(bar, root, SONG if late else STABS, 76, turn=2 * (bar % 8 >= 4))
        if not bar % 2:
            s.air(bar, root, 70)

    # Bars 69 to 76: little is left. The snare an octave up is a rim. The
    # second four bars answer the first four, and the Reese comes up under them.
    for bar in range(68, 76):
        root = SLOW[bar % 8]
        odd = bar % 2
        far = bar >= 72
        s.note(bar, 0, 0, 60, 110)
        if odd:
            s.note(bar, 0, 10, 60, 84)
            s.swell(bar, (15,), 70)
        for row in (4, 10) if far and not odd else (4, 12):
            s.note(bar, 1, row, 72, 64 + row // 2, 3, 1)
        s.note(bar, 2, 6 if odd else 14, 60 if odd else 64, 52)
        if far:
            s.note(bar, 2, 2 if odd else 9, 72, 38, late=s.swing(9 * (not odd)))
            s.note(bar, 5, 8, root + 12, 40 + 8 * (bar - 72), 44)
        s.note(bar, 4, 0, root, 96, 44)
        s.note(bar, 4, 10, s.tone(root, 8 if far else 5), 80, 14)
        s.lead(bar, root, ECHO, 70, turn=2 * far)
        s.note(bar, 7, 0, root + 36, 60, 90)

    # Bars 77 to 92: the second theme at full speed.
    for bar in range(76, 92):
        root = SECOND[bar % 8]
        late = bar >= 84
        s.kick(bar)
        s.snare(bar, ghost=late)
        s.hats(bar, EIGHTHS if late else OFFBEATS)
        if late:
            s.chops(bar, 8)
        line = ((0, 0, 30), (7, 8, 8), (10, 5, 12), (14, 3, 8)) if bar % 2 else ((0, 0, 30), (6, 5, 10), (11, 8, 14))
        for row, degree, gate in line:
            s.note(bar, 4, row, s.tone(root, degree), 102 if not row else 88, gate, s.swing(row))
        if bar % 2:
            s.note(bar, 5, 2, root + 24, 60, 8)
            s.note(bar, 5, 10, root + 12, 74, 27)
        else:
            s.note(bar, 5, 0, root + 12, 76, 60)
        s.lead(bar, root, SONG[:2] if late else STABS, 72, 2)
        if not bar % 2:
            s.air(bar, root, 68)

    # Bars 93 to 95: low notes, air and keys.
    for bar in range(92, 95):
        root = FIRST[bar % 8]
        s.note(bar, 4, 0, root, 84 - 8 * (bar - 92), 90)
        s.note(bar, 7, 0, root + 36, 60, 90)
        s.lead(bar, root, ECHO[:1], 66 - 8 * (bar - 92))
    # The last bar of the short song, note for note, is the last bar here.
    s.moved = 80
    s.theme(15, end=True)
    return s.midi(96)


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


def clashes(events):
    """Bars in which two lanes sound a semitone apart at the same time."""
    held, bars = {}, set()
    for when, status, pitch, velocity in sorted(events):
        lane = status & 15
        if lane not in SOUNDS:
            continue
        if not velocity:
            del held[lane]
            continue
        mine = {(pitch + step) % 12 for step in SOUNDS[lane]}
        if any((a - b) % 12 in (1, 11) for theirs in held.values() for a in mine for b in theirs):
            bars.add(when // BAR + 1)
        held[lane] = mine
    return sorted(bars)


def midi(events, bars, bpm):
    data = bytearray(b"\x00\xff\x51\x03" + (60_000_000 // bpm).to_bytes(3, "big"))
    previous = 0
    held = set()
    assert bars <= BARS and len(events) <= EVENTS, (bars, len(events))
    assert not clashes(events), clashes(events)
    for when, status, pitch, velocity in sorted(events):
        lane = status & 15
        if velocity:
            assert lane not in held, (when // BAR, lane)
            held.add(lane)
        else:
            held.remove(lane)
        data += vlq(when - previous) + bytes((status, pitch, velocity))
        previous = when
    assert not held
    data += vlq(bars * BAR - previous) + b"\xff\x2f\x00"
    return b"MThd" + pack(">IHHH", 6, 0, 1, 24) + b"MTrk" + pack(">I", len(data)) + data


if __name__ == "__main__":
    (ROOT / "JUNGLE.MID").write_bytes(jungle())
    (ROOT / "TRIPHOP.MID").write_bytes(trip_hop())
    (ROOT / "CHECK.MID").write_bytes(stereo_check())
