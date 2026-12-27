"""Each contestant ranks all songs, without knowing who made which.

Gaps / not covered: a judge reads notes and numbers, and hears nothing. It is
not told that one of the songs is its own, and nobody knows whether it sees it.
"""
import json
import re

from rounds import Failed, all_at_once, ask, faults_of_order, folder, parts, wanted, write

# Behind the letter a mark begins the reason: "1. A is loud" ranks nothing. The words of a line have one space between them.
LINE = re.compile(r"[ *#>_-]*(\d{1,2}) ?[.):] ?\** ?(?:[Ss]ong )?([A-Z])[ *_]*"
                  r"(?:(?:[:.,)\u2013\u2014]|-(?= ))(.*))?")
REASON = 300
REPAIRS = 3

TASK = """\
Several composers each wrote one song for the same brief, with the same tracker
program and the same sounds. Rank the songs for a listener who gave this brief.

You cannot hear them. You read the notes of each song, and a report that
measures how it sounds. The guide tells how to read both. Play each song in your
mind from the first bar to the last: does it fit the brief, does the rhythm
carry, do bass, chords and melody belong together, does it grow and surprise,
would one want to hear it again? More notes or more bars are no merit by
themselves. Everything that you need stands below: work without tools and without
helpers.

Answer with one line for each song and nothing else, the best song first:

1. LETTER: the reason in one sentence
"""
NOW = "Rank the songs {letters}. The best comes first."
MEND = "Your ranking has faults and does not count yet. Answer with the whole ranking of the songs {letters}."


def read_ranking(text, letters):
    """The letters in their order and the reason for each, or None and what is
    wrong. Words around the ranking do not matter: its lines are the last ones."""
    lines = [found.groups("") for found in (LINE.fullmatch(" ".join(line.split())) for line in text.splitlines()) if found]
    if not lines:
        return None, {}, ['no line has the form "1. B: reason".']
    numbers, order, reasons = zip(*lines[-len(letters):])
    faults = faults_of_order(order, letters)
    wanted_numbers = [str(number) for number in range(1, len(order) + 1)]
    if list(numbers) != wanted_numbers:
        faults.append(f"the numbers are {' '.join(numbers)}, and they have to be {' '.join(wanted_numbers)} in this order.")
    if faults:
        return None, {}, faults
    return list(order), {letter: reason.strip(" *_")[:REASON] for letter, reason in zip(order, reasons)}, []


class Judge:
    def __init__(self, place, number, who, brief, letters, is_closed, say):
        self.place, self.number, self.who, self.brief = place, number, who, brief
        self.done = place / "judges" / f"{number}.json"
        # Each judge begins with another song.
        first = (number - 1) % len(letters)
        self.letters, self.shown = letters, letters[first:] + letters[:first]
        self.is_closed, self.say = is_closed, say

    def prompt(self, faulty):
        def text(name):
            return (self.place / name).read_text(encoding="utf-8")
        named = [("THE GUIDE", text("guide.txt")), ("THE SOUNDS", text("kit.txt")), ("THE BRIEF", wanted(self.brief))]
        for letter in self.shown:
            named += [(f"SONG {letter}", text(f"songs/{letter}.txt")),
                      (f"THE REPORT OF SONG {letter}", text(f"songs/{letter}-report.txt"))]
        if faulty:
            named += [("YOUR RANKING", faulty[0]), ("ITS FAULTS", faulty[1])]
        now = (MEND if faulty else NOW).format(letters=", ".join(self.shown))
        return TASK + "\n" + parts(*named, ("NOW", now))

    def rank(self):
        """None, or why its program gave no answer."""
        if self.done.exists():
            return None
        faulty, order, reasons = None, None, {}
        for attempt in range(1, REPAIRS + 2):
            try:
                text = ask(self.who, self.done.parent, f"{self.number}.{attempt}", self.prompt(faulty), self.is_closed,
                           lambda why: self.say(f"judge {self.number}: no answer: {why}"))
            except Failed as failed:
                return str(failed)
            order, reasons, faults = read_ranking(text, self.letters)
            if order:
                break
            self.say(f"judge {self.number}: the ranking has faults ({len(faults)}).")
            faulty = (text, "".join(fault + "\n" for fault in faults))
        write(self.done, json.dumps({"order": order, "why": reasons}))
        self.say(f"judge {self.number} has {'ranked the songs' if order else 'given no ranking'}.")
        return None


def judge(place, brief, contestants, is_closed=True, say=print):
    """All judges at the same time. Those whose program gave no answer come back
    with the reason."""
    letters = "".join(sorted(json.loads((place / "sealed.json").read_text(encoding="utf-8"))))
    if len(letters) < 2:
        return {}
    folder(place / "judges")
    at_work = [Judge(place, number, who, brief, letters, is_closed, say) for number, who in enumerate(contestants, 1)]
    if not all(one.done.exists() for one in at_work):
        say(f"The judges read the songs now, and that can take many minutes. You can listen meanwhile: {place / 'results.html'}")
    whys = all_at_once([one.rank for one in at_work])
    return {number: why for number, why in enumerate(whys, 1) if why is not None}
