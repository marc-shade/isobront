"""The page of a contest: the songs to listen to, and once the user has ranked
them the makers, all rankings and what each song took.

It is one file that needs nothing from the network. Every text of a contestant
goes through `html.escape`.

Gaps / not covered: before the ranking the page names no maker, but the folder
`work` beside it does. Who wants to know can look.
"""
import itertools
import json
import shlex
from dataclasses import asdict
from html import escape
from pathlib import Path

from brief import read_brief, read_contestants
from listen import library_name
from rounds import in_short

STYLE = """
:root { color-scheme: light dark; --page: light-dark(#f4f3f0, #14161a); --card: light-dark(#fff, #1d2026);
  --edge: light-dark(#dcd9d2, #343942); --quiet: light-dark(#626a73, #9ba5b0); --mark: light-dark(#a84b00, #ffb057); }
* { box-sizing: border-box; }
body { max-width: 64rem; margin: 0 auto; padding: 2rem 1rem 4rem; background: var(--page); font: 16px/1.5 system-ui, sans-serif; }
h1, h2, h3 { line-height: 1.25; text-wrap: balance; }
h2 { margin-top: 2.5rem; }
.quiet { color: var(--quiet); }
.brief { white-space: pre-wrap; border-left: 4px solid var(--mark); padding-left: 1rem; }
.song { display: grid; grid-template-columns: 4rem 1fr; gap: 0 1rem; background: var(--card); border: 1px solid var(--edge);
  border-radius: 10px; padding: 1rem; margin: 1rem 0; }
.song h3 { grid-row: span 9; margin: 0; font-size: 3rem; line-height: 1; color: var(--mark); }
.song > * { min-width: 0; }
.song p { margin: 0 0 .5rem; }
audio { width: 100%; height: 2.5rem; margin-bottom: .5rem; }
pre, code { font: 13px/1.45 ui-monospace, monospace; }
pre { overflow-x: auto; }
summary { cursor: pointer; }
.command { display: block; overflow-x: auto; background: var(--card); border: 1px solid var(--edge); border-radius: 6px; padding: .75rem; white-space: pre; }
.wide { overflow-x: auto; }
table { border-collapse: collapse; font-variant-numeric: tabular-nums; }
th, td { padding: .4rem .9rem .4rem 0; text-align: left; vertical-align: top; border-bottom: 1px solid var(--edge); }
"""


def home():
    """Where the contests are, unless another folder is named."""
    return Path("~/Music/Tracker-Contests").expanduser()


def rank_command(place):
    """The command that enters a ranking. Words stand in the place of the letters:
    who copies it as it is seals nothing."""
    letters = ["BEST", *["NEXT"] * (len(read_json(place / "sealed.json")) - 1)]
    folder = [] if place.parent == home() else ["--folder", str(place.parent)]
    return shlex.join([str(Path(__file__).resolve().with_name("contest.py")), "rank", place.name, *letters, *folder])


def agreement(one, other):
    """In how many pairs of songs both rankings have the same song in front."""
    pairs = list(itertools.combinations(one, 2))
    return sum(other.index(first) < other.index(second) for first, second in pairs), len(pairs)


def table(name, rows):
    """The first row names the columns. The cells are HTML."""
    tags = itertools.chain(["th"], itertools.repeat("td"))
    lines = ["<tr>" + "".join(f"<{tag}>{cell}</{tag}>" for cell in row) + "</tr>" for tag, row in zip(tags, rows)]
    return f"<div class=wide><table id={name}>{''.join(lines)}</table></div>"


def read_json(file):
    return json.loads(file.read_text(encoding="utf-8")) if file.exists() else None


class Calls:
    """The calls that are kept in this folder: `2.1.json` and `2.1-failed-1.json`
    for round 2, or for judge 2."""

    def __init__(self, place, number="[0-9]"):
        self.kept = [read_json(path) for path in sorted(place.glob(f"{number}.[0-9]*.json"))]
        self.answers = [call for call in self.kept if "why" not in call]
        self.failed = [call["why"] for call in self.kept if "why" in call]

    def time(self):
        minutes, seconds = divmod(round(sum(call["seconds"] for call in self.kept)), 60)
        return f"{minutes}:{seconds:02}"

    def tokens(self, which):
        known = [call["tokens"][which] for call in self.kept if call["tokens"]]
        return f"{sum(known):,}" if known else "-"

    def models(self):
        return ", ".join(sorted({call["model"] for call in self.kept if call["model"]}))


def model(who, calls):
    """As the program told it, or as the list of the contestants asks for it."""
    words = list(who.command)
    return calls.models() or (words[words.index("--model") + 1] if "--model" in words[:-1] else "not told")


class Page:
    def __init__(self, place):
        self.place = place
        self.brief = read_brief(self.text("brief.txt"))
        self.contestants = dict(enumerate(read_contestants(self.text("contestants.json")), 1))
        self.maker = read_json(place / "sealed.json")
        self.ranking = (read_json(place / "ranking.json") or {}).get("order")
        self.judged = {number: read_json(place / f"judges/{number}.json") for number in self.contestants}
        self.library = read_json(place / "library.json") or {}

    def text(self, name):
        return (self.place / name).read_text(encoding="utf-8")

    def name(self, number):
        return escape(self.contestants[number].name)

    def songs(self):
        for letter in self.ranking or sorted(self.maker):
            report = self.text(f"songs/{letter}-report.txt")
            maker = f"<p><strong>{self.name(self.maker[letter])}</strong></p>" if self.ranking else ""
            name, why = library_name(self.place.name, letter), self.library.get(letter)
            library = f"This song is not in VS Studio: {why}" if why else f'In VS Studio: Tracker page, song list, "{name}".'
            yield (f"<section class=song><h3>{letter}</h3>{maker}<p>{escape(report.splitlines()[0])}</p>"
                   f'<audio controls preload=metadata src="songs/{letter}.wav"></audio>'
                   f"{f'<p class=quiet>{escape(library)}</p>' if letter in self.library else ''}"
                   f"<details><summary>What its sounds measure</summary><pre>{escape(report)}</pre></details>"
                   f"<details><summary>Its notes</summary><pre>{escape(self.text(f'songs/{letter}.txt'))}</pre></details></section>")

    def the_brief(self):
        return f"<h2>The brief</h2><p class=quiet>{escape(in_short(self.brief))}</p><p class=brief>{escape(self.brief.style)}</p>"

    def how_to_rank(self):
        return ("<h2>Your ranking</h2><p>All songs on this page are equally loud. In VS Studio each plays as loud as "
                "it was written. Listen as often as you want. Then enter this command with the letters of the songs in the "
                "place of BEST and NEXT, the best song first:</p>"
                f"<code class=command>{escape(rank_command(self.place))}</code>"
                "<p>After that this page shows who made which song, and how the makers ranked all of them. "
                "So the ranking counts once and cannot be changed.</p>")

    def ranks(self):
        order = {number: judged["order"] for number, judged in self.judged.items() if judged and judged["order"]}
        rows = [["Song", "Maker", "You", *map(self.name, self.contestants), "Mean of the judges"]]
        for place, letter in enumerate(self.ranking, 1):
            places = {number: ranking.index(letter) + 1 for number, ranking in order.items()}
            mean = f"{sum(places.values()) / len(places):.1f}" if places else "-"
            rows.append([letter, self.name(self.maker[letter]), place,
                         *(places.get(number, "-") for number in self.contestants), mean])
        pairs = {number: "{} of {}".format(*agreement(self.ranking, ranking)) for number, ranking in order.items()}
        rows.append(["Pairs in your order", "", "", *(pairs.get(number, "-") for number in self.contestants), ""])
        letters = {number: letter for letter, number in self.maker.items()}
        own = {number: f"{ranking.index(letters[number]) + 1} of {len(ranking)}"
               for number, ranking in order.items() if number in letters}
        rows.append(["Place of its own song", "", "", *(own.get(number, "-") for number in self.contestants), ""])
        return table("ranks", rows) + (
            "<p class=quiet>Below a maker stands the place that it gave to each song as a judge. The mean is that of all judges, and "
            'each of them ranked its own song too. Two songs are a pair. "1 of 3" says that a judge put one of three pairs in the '
            "same order as you.</p>")

    def reasons(self):
        for letter in self.ranking:
            said = [f"<li>{self.name(number)}, place {judged['order'].index(letter) + 1}: "
                    f"{escape(judged['why'].get(letter) or 'no reason')}</li>"
                    for number, judged in self.judged.items() if judged and judged["order"]]
            if said:
                yield f"<h3>{letter}</h3><ul>{''.join(said)}</ul>"
        for number, judged in self.judged.items() if len(self.maker) > 1 else ():
            if judged and judged["order"]:
                continue
            failed = Calls(self.place / "judges", number).failed
            why = "none of its answers was one." if judged else failed[-1] if failed else "it has not answered yet."
            yield f"<p>{self.name(number)} gave no ranking: {escape(why)}</p>"

    def closed(self, who, calls):
        """Whether the program saw nothing but its prompt, as far as it is known."""
        if not all(call["closed"] for call in calls):
            return "no"
        same = json.loads(json.dumps(asdict(who)))
        for trial in read_json(self.place.parent / "trial.json") or []:
            if trial["who"] == same:
                return f"no, says the trial of {trial['day']}" if trial["found"] else f"yes, tried {trial['day']}"
        return "yes, not tried"

    def work(self):
        rows = [["Maker", "Model", "Song", "Rounds with a song", "Answers with faults", "Failed calls", "Time", "Tokens in", "Tokens out",
                 "Time as judge", "Closed", "Own tools"]]
        letters = {number: letter for letter, number in self.maker.items()}
        for number, who in self.contestants.items():
            work = self.place / "work" / str(number)
            calls, judge = Calls(work), Calls(self.place / "judges", number)
            faulty = sum(path.stat().st_size > 0 for path in work.glob("*-faults.txt"))
            why = calls.failed[-1] if calls.failed else "no answer was a valid song"
            rows.append([self.name(number), escape(model(who, calls)), letters.get(number) or f"none: {escape(why)}",
                         f"{len(list(work.glob('[0-9]-song.txt')))} of {self.brief.rounds}", f"{faulty} of {len(calls.answers)}",
                         len(calls.failed), calls.time(), calls.tokens("in"), calls.tokens("out"), judge.time(),
                         self.closed(who, calls.kept + judge.kept), escape(who.tools) or "not told"])
        return table("work", rows)

    def whole(self):
        title = escape(f"Contest {self.place.name}")
        listen = "<h2>The songs</h2>" + "".join(self.songs())
        if self.ranking:
            said = list(self.reasons())
            body = ["<h2>The result</h2>", self.ranks(), *(["<h2>What the judges say</h2>"] if said else []), *said, listen,
                    "<h2>How the songs were made</h2>", self.work(), self.the_brief(),
                    "<h2>What this page cannot tell</h2><p>One contest is one song of each maker: "
                    "another try can end in another order. The makers judged from notes and measured numbers, and heard nothing. "
                    "Closed means that a program got its prompt and saw none of your files. "
                    "The command \"contest.py trial\" tries whether that is so. "
                    "Own tools are what a program can use beside its model, and no switch turns those off. "
                    "It was asked to work without them.</p>"]
        else:
            body = [self.the_brief(), listen, self.how_to_rank()]
        return ("<!DOCTYPE html>\n<html lang=en><head><meta charset=utf-8><meta name=viewport content='width=device-width'>"
                "<meta http-equiv=Content-Security-Policy "
                "content=\"default-src 'none'; style-src 'unsafe-inline'; media-src 'self' file:\">"
                f"<title>{title}</title><style>{STYLE}</style></head>\n<body><h1>{title}</h1>\n" + "\n".join(body) + "\n</body></html>\n")


def page(place):
    return Page(place).whole()
