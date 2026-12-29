"""The rounds: each contestant writes a song, gets its report, and writes again.

What a contestant wrote is data. It goes to `isobront-tracker` as a file and into its
own next prompt as text, and nothing of it is ever run.

Each answer is kept in one step as soon as it is there (`2.1.json`), so a
contest that was stopped goes on with the first answer that is missing, and no
answer is paid twice.

Gaps / not covered: an answer that was given while the computer lost its power
is lost. Which prompt gets the best songs is not studied: all get this one.
"""
import json
import os
import re
import subprocess
import threading
from concurrent.futures import ThreadPoolExecutor

from brief import Faults
from closed import call, last_line, minutes, stop_all, stopping

# A song's first line, and the one from before the program had its name.
FIRST, EARLIER = "isobront-song 1", "vs-tracker-song 1"
# The built-in songs have about 90,000 and 120,000 letters. A judge reads all songs in one prompt.
LONGEST = 150_000
# Finished songs that isobront-tracker knows by these names, with the sounds of FACTORY.
BUILT_IN, FACTORY = ("jungle", "triphop"), "Factory kit"
# Seconds before each try of a call.
WAITS = (0, 60, 300)

TASK = """\
You take part in a contest. Several AI programs each write one song for the
same brief, with the same guide, the same sounds and the same number of rounds.
People and AI programs then rank the songs, and nobody is told who made which.

You write the song as text for a tracker program. You cannot hear it. In your
place a program measures what each sound of the kit is like, and from round 2 on
how your last song came out. Everything that you need stands below: work without
tools and without helpers.

Answer with the whole song and nothing else, from its first line
"isobront-song 1" to the last line below "order", in at most 150,000 letters.
The kit is chosen: a line "kit" in your text changes nothing. Your last song
without a fault is the one that counts.
"""
FIRST_TRY = "This is round {round} of {rounds}. Write the song."
NEXT_TRY = """\
This is round {round} of {rounds}. Make your last song better, or write a better
one. The report measures, and it does not know what is good: you decide."""
MEND = "This is round {round} of {rounds}. Your answer to this round has faults and does not count yet. Mend them all."


class Stopped(Exception):
    """The user stopped the contest."""


class Failed(Exception):
    """A program gave no answer in all its tries."""


def stop():
    stopping.set()
    stop_all()


def write(path, text):
    """In one step: a file that is there is whole. Only the user can read it."""
    new = path.with_name(path.name + ".new")
    with open(os.open(new, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600), "w", encoding="utf-8", newline="") as file:
        file.write(text)
        file.flush()
        os.fsync(file.fileno())
    new.replace(path)


def folder(path):
    """Makes a folder, and those above it, that only the user can read."""
    for part in [*reversed(path.parents), path]:
        if not part.exists():
            part.mkdir(mode=0o700, exist_ok=True)
    return path


class Tracker:
    """The commands of isobront-tracker, with the kit of the brief and one at a time."""

    def __init__(self, program, kit):
        self.program, self.kit, self.turn = program, kit, threading.Lock()

    def command(self, *words):
        return [self.program, *words, "--kit", self.kit]

    def run(self, place, *words):
        with self.turn:
            return subprocess.run(self.command(*words), cwd=place, stdin=subprocess.DEVNULL, capture_output=True,
                                  text=True, check=False)

    def told(self, place, *words):
        """What a command says that has to work."""
        done = self.run(place, *words)
        if done.returncode != 0:
            why = last_line(done.stderr) or last_line(done.stdout) or f"it ended with code {done.returncode}."
            raise Faults([why if why.startswith("isobront-tracker") else f"isobront-tracker {words[0]}: {why}"])
        return done.stdout

    def check(self, file):
        """The faults of a song, or its length, its tempo and the notes on it."""
        done = self.run(file.parent, "check", file.name)
        lines = [re.sub(rf"^{re.escape(file.name)}:(\d+): ", r"line \1: ", line) for line in done.stdout.splitlines()]
        valid = re.fullmatch(r"Valid\. (\d+) bars? at (\d+) BPM, .*", lines[0]) if lines else None
        if done.returncode == 0 and valid:
            return [], int(valid[1]), int(valid[2]), lines[1:]
        if done.returncode == 3 and lines:
            return lines, None, None, []
        raise Faults([last_line(done.stderr) or f"isobront-tracker check ended with code {done.returncode}."])


def comparison(place, tracker):
    """What the report tells of the finished songs over all their bars, each with
    the kit that it was made for."""
    tracker, songs = type(tracker)(tracker.program, FACTORY), []
    for name in BUILT_IN:
        head, *blocks = tracker.told(place, "report", name).split("\n\n")
        whole = next(block for block in blocks if block.startswith("Bars 1 to "))
        if "\nLoudness: " not in whole:
            raise Faults([f"{tracker.program} measures no loudness. The contest needs a newer isobront-tracker."])
        songs.append(f"{name}: {head}\n\n{whole}\n")
    return "\n".join(songs)


def prepare(place, tracker):
    """Keeps what every contestant gets, the same for all rounds."""
    folder(place)
    guide = tracker.told(place, "guide")
    if FIRST not in guide:
        raise Faults([f'{tracker.program} knows no song that begins with "{FIRST}". The contest needs a newer isobront-tracker.'])
    for name, text in [("guide.txt", guide), ("kit.txt", tracker.told(place, "kit")),
                       ("finished.txt", comparison(place, tracker))]:
        write(place / name, text)


def between(low_high):
    low, high = low_high
    return str(low) if low == high else f"{low} to {high}"


def in_short(brief):
    return (f"{between(brief.tempo)} beats per minute, {between(brief.bars)} bars, kit {brief.kit}. "
            f"Rounds: {brief.rounds}. Repairs in each: at most {brief.repairs}.")


def song_of(answer):
    """The song in an answer: from its first line to a line that ends a code
    block, or to the last line that begins with a number."""
    lines = answer.replace("\r\n", "\n").removesuffix("\n").split("\n")
    at = next((at for at, line in enumerate(lines) if line.strip() in (FIRST, EARLIER)), None)
    if at is not None:
        lines = [lines[at].strip(), *lines[at + 1:]]
        end = next((at for at, line in enumerate(lines) if line.lstrip().startswith("```")), len(lines))
        lines = lines[:end]
        last = max((at for at, line in enumerate(lines) if re.match(r"\s*\d", line)), default=len(lines) - 1)
        lines = lines[:last + 1]
    return "\n".join(lines) + "\n"


def outside(brief, bars, tempo):
    """What the brief binds and the song has not."""
    faults = []
    if not brief.bars[0] <= bars <= brief.bars[1]:
        faults.append(f"the song has {bars} bar{'s' if bars > 1 else ''}, and the brief wants {between(brief.bars)}.")
    if not brief.tempo[0] <= tempo <= brief.tempo[1]:
        faults.append(f"the tempo is {tempo}, and the brief wants {between(brief.tempo)}.")
    return faults


def wanted(brief):
    """The brief in the words of a prompt."""
    return f"The tempo is {between(brief.tempo)} beats per minute.\nThe song has {between(brief.bars)} bars.\n\n{brief.style}\n"


def parts(*named):
    return "\n".join(f"======== {name} ========\n\n{text.rstrip()}\n" for name, text in named)


def faults_of_order(order, letters):
    """What is wrong with a ranking of the songs with these letters."""
    faults = [f"there is no song {letter}." for letter in dict.fromkeys(order) if letter not in letters]
    faults += [f"the song {letter} is there twice." for letter in letters if order.count(letter) > 1]
    return faults + [f"the song {letter} is missing." for letter in letters if letter not in order]


def last_song(work):
    """The last valid song of a contestant, or None."""
    return max(work.glob("[0-9]-song.txt"), default=None)


def ask(who, place, name, prompt, is_closed, tell, as_is=False):
    """The answer with this name in this folder: the one that is there, or a new
    one. `tell` gets the reason of each try that failed. Only a program that ended
    with a fault gets the next try by itself: one that was late, or whose answer is
    of no use, has cost as much as a song. With `as_is` nothing is asked that
    failed before."""
    record = place / f"{name}.json"
    if record.exists():
        return json.loads(record.read_text(encoding="utf-8"))["text"]
    failed = sorted(place.glob(f"{name}-failed-*.json"), key=lambda path: (len(path.name), path.name))
    if as_is and failed:
        raise Failed(json.loads(failed[-1].read_text(encoding="utf-8"))["why"])
    write(place / f"{name}-prompt.txt", prompt)
    for number, (wait, after) in enumerate(zip(WAITS, (*WAITS[1:], None)), len(failed) + 1):
        if stopping.wait(wait):
            raise Stopped
        answer = call(who, prompt, is_closed)
        if stopping.is_set():
            raise Stopped
        kept = {"exit": answer.exit, "seconds": answer.seconds, "prompt_bytes": len(prompt.encode()),
                "tokens": answer.tokens, "model": answer.model, "closed": is_closed}
        if answer.text is not None:
            write(place / f"{name}-raw.txt", answer.raw)
            write(record, json.dumps({**kept, "text": answer.text}, indent=1))
            return answer.text
        write(place / f"{name}-failed-{number}.json", json.dumps({**kept, "why": answer.why, "raw": answer.raw}, indent=1))
        if after is None or answer.exit in (None, 0, 127):
            break
        tell(f"{answer.why} The next try is in {minutes(after / 60)}.")
    tell(answer.why)
    raise Failed(answer.why)


def all_at_once(tasks):
    """What each task gives, in their order. They run at the same time, and when
    one is stopped all are."""
    stopping.clear()
    with ThreadPoolExecutor(len(tasks)) as pool:
        try:
            ends = [pool.submit(task) for task in tasks]
            return [end.result() for end in ends]
        except BaseException:
            stop()
            raise


class Contestant:
    """One contestant at work, in its folder `work/N`."""

    def __init__(self, place, number, who, brief, tracker, is_closed, say, as_is):
        self.place, self.number, self.who, self.brief = place, number, who, brief
        self.tracker, self.is_closed, self.say, self.as_is = tracker, is_closed, say, as_is
        self.work = folder(place / "work" / str(number))

    def prompt(self, round_, faulty):
        """The parts that stay the same come first: a program can keep them."""
        named = [(title, (self.place / file).read_text(encoding="utf-8")) for title, file in [
            ("THE GUIDE", "guide.txt"), ("THE KIT", "kit.txt"),
            ("TWO FINISHED SONGS, FOR A COMPARISON OF THE NUMBERS", "finished.txt")]]
        named.append(("THE BRIEF", wanted(self.brief)))
        last = last_song(self.work)
        if last:
            report = last.with_name(last.name.replace("-song", "-report"))
            named += [("YOUR LAST SONG", last.read_text(encoding="utf-8")),
                      ("THE REPORT OF YOUR LAST SONG", report.read_text(encoding="utf-8"))]
        if faulty:
            named += [("YOUR ANSWER TO THIS ROUND", faulty[0]), ("ITS FAULTS", faulty[1])]
        now = MEND if faulty else NEXT_TRY if last else FIRST_TRY
        return TASK + "\n" + parts(*named, ("NOW", now.format(round=round_, rounds=self.brief.rounds)))

    def faults(self, name, text):
        """What is wrong with an answer, kept as `N.M-faults.txt`. A song without
        a fault becomes the song of its round, with its report."""
        file = self.work / f"{name}-song.txt"
        write(file, text[:LONGEST])
        if len(text) > LONGEST:
            faults = [f"the song is longer than {LONGEST} letters."]
        else:
            faults, bars, tempo, notes = self.tracker.check(file)
            faults = faults or outside(self.brief, bars, tempo)
        if not faults:
            write(self.work / f"{name[0]}-report.txt", "".join(note + "\n" for note in notes)
                  + self.tracker.told(self.work, "report", file.name))
            write(self.work / f"{name[0]}-song.txt", text)
        faults = "".join(fault + "\n" for fault in faults)
        write(self.work / f"{name}-faults.txt", faults)
        return faults

    def round(self, round_):
        say = f"contestant {self.number}, round {round_}: "
        if (self.work / f"{round_}-song.txt").exists():
            return
        faulty = None
        for attempt in range(1, self.brief.repairs + 2):
            name = f"{round_}.{attempt}"
            text = song_of(ask(self.who, self.work, name, self.prompt(round_, faulty), self.is_closed,
                               lambda why: self.say(say + f"no answer: {why}"), self.as_is))
            faults = self.faults(name, text)
            if not faults:
                self.say(say + "the song is valid.")
                return
            self.say(say + f"the song has faults ({len(faults.splitlines())}).")
            faulty = (text, faults)
        self.say(say + "it ends without a valid song.")

    def play(self):
        """None, or why its program gave no answer."""
        try:
            for round_ in range(1, self.brief.rounds + 1):
                self.round(round_)
        except Failed as failed:
            return str(failed)
        return None


def play(place, brief, contestants, tracker, is_closed=True, say=print, as_is=False):
    """All rounds of all contestants, at the same time. Those whose program gave
    no answer come back with the reason."""
    at_work = [Contestant(place, number, who, brief, tracker, is_closed, say, as_is) for number, who in enumerate(contestants, 1)]
    whys = all_at_once([one.play for one in at_work])
    return {number: why for number, why in enumerate(whys, 1) if why is not None}
