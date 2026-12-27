"""What a contest asks for, and who takes part.

Gaps / not covered: whether a kit of this name is there, and whether a program
starts, is known only when the contest runs.
"""
import json
import re
from dataclasses import dataclass, field

KINDS = ("claude", "codex", "agy", "text")
RANGES = {
    "tempo": (30, 250, "the tempo is one number or a range such as 80-90, from 30 to 250."),
    "bars": (1, 128, "the length is one number or a range such as 48-64, from 1 to 128 bars."),
}
COUNTS = {
    "rounds": (1, "there are 1 to 9 rounds."),
    "repairs": (0, "there are 0 to 9 repairs in a round."),
}
EXAMPLES = {"tempo": "tempo 80-90", "bars": "bars 48-64", "kit": "kit Factory kit"}
HEAD = re.compile(r"(tempo|bars|kit|rounds|repairs)\b:?(.*)", re.IGNORECASE)
NEARLY = re.compile(r"(bar|round|repair)\b:?\s*\d[\d\s\u2013-]*", re.IGNORECASE)


class Faults(Exception):
    """Why a text was not taken, one line for each reason."""

    def __init__(self, lines):
        super().__init__("\n".join(lines))
        self.lines = list(lines)


@dataclass(frozen=True)
class Brief:
    tempo: tuple[int, int]
    bars: tuple[int, int]
    kit: str
    rounds: int
    repairs: int
    style: str


@dataclass(frozen=True)
class Contestant:
    """An AI program: its command, and what of the home folder it may read, may
    change (its sign-in) and finds empty (the user's own instructions). A sign-in
    in the keyring of the desktop is the one entry with the marks of `keyring`.
    `tools` says for the page what the program can use beside its model."""
    name: str
    kind: str
    command: tuple[str, ...]
    reads: tuple[str, ...] = ()
    keeps: tuple[str, ...] = ()
    covers: tuple[str, ...] = ()
    env: dict[str, str] = field(default_factory=dict)
    minutes: int = 30
    keyring: dict[str, str] = field(default_factory=dict)
    tools: str = ""


def number_or_range(text, least, most):
    found = re.fullmatch(r"(\d{1,3})(?:\s*[-\u2013]\s*(\d{1,3}))?", text)
    if found:
        low, high = int(found[1]), int(found[2] or found[1])
        if least <= low <= high <= most:
            return low, high
    return None


def value_of(word, text):
    """What stands behind a word of the head, or the reason why it cannot be."""
    if word == "kit":
        return (text, None) if text else (None, "the name of the kit is missing.")
    if word in RANGES:
        least, most, why = RANGES[word]
        return number_or_range(text, least, most), why
    least, why = COUNTS[word]
    return (int(text), None) if re.fullmatch(f"[{least}-9]", text) else (None, why)


def read_brief(text):
    lines, found, faults = text.splitlines(), {}, []
    style = len(lines)
    for at, line in enumerate(lines):
        nearly = NEARLY.fullmatch(line.strip())
        if nearly:
            word = nearly[1].lower()
            faults.append(f'line {at + 1}: the word is "{word}s", and not "{word}".')
            found[f"{word}s"] = None
            continue
        head = HEAD.fullmatch(line.strip())
        if not head and line.strip():
            style = at
            break
        if not head:
            continue
        word = head[1].lower()
        value, why = value_of(word, head[2].strip())
        if word in found:
            faults.append(f'line {at + 1}: the brief has a line "{word}" already. The style begins with the '
                          "first line that does not begin with tempo, bars, kit, rounds or repairs.")
        elif value is None:
            faults.append(f"line {at + 1}: {why}")
        found.setdefault(word, value)
    where = f" above its style, which begins in line {style + 1}" if style < len(lines) else ""
    faults += [f'the brief has no line "{word}"{where}, for example: {example}'
               for word, example in EXAMPLES.items() if word not in found]
    style = "\n".join(lines[style:]).strip()
    if not style:
        faults.append("the brief has no style. Say in your own words what the song has to be like.")
    if faults:
        raise Faults(faults)
    return Brief(**{"rounds": 3, "repairs": 3, **found}, style=style)


def is_texts(value):
    return isinstance(value, list) and all(isinstance(text, str) for text in value)


def faults_of(entry, names):
    """What is wrong with one entry of the list. `names` are those before it."""
    if not isinstance(entry, dict):
        yield "it is no object with fields."
        return
    for name in entry:
        if name not in Contestant.__dataclass_fields__:
            yield f'there is no field "{name}".'
    name = entry.get("name")
    if not (isinstance(name, str) and name.strip() and name.isprintable() and len(name) <= 40):
        yield "the name is a text of 1 to 40 letters in one line."
    elif name.casefold() in names:
        yield f'the name "{name}" is there twice.'
    if entry.get("kind") not in KINDS:
        yield "the kind is claude, codex, agy or text."
    command = entry.get("command")
    if not (is_texts(command) and command and command[0]):
        yield "the command is a list of texts, and the first is the program."
    for paths in ("reads", "keeps", "covers"):
        value = entry.get(paths, [])
        if not (is_texts(value) and all(path.startswith(("/", "~/")) for path in value)):
            yield f'"{paths}" is a list of paths that begin with / or ~/.'
    for names_and_texts in ("env", "keyring"):
        value = entry.get(names_and_texts, {})
        if not (isinstance(value, dict) and is_texts(list(value.values()))):
            yield f'"{names_and_texts}" gives a text to each name.'
    if not isinstance(entry.get("tools", ""), str):
        yield "the tools are a text."
    minutes = entry.get("minutes", 30)
    if type(minutes) is not int or not 1 <= minutes <= 240:
        yield "a call has 1 to 240 minutes."


def read_contestants(text):
    try:
        entries = json.loads(text)
    except json.JSONDecodeError as why:
        raise Faults([f"line {why.lineno}: this is no JSON: {why.msg}."]) from why
    if not (isinstance(entries, list) and 1 <= len(entries) <= 26):
        raise Faults(["the file is a list of 1 to 26 contestants."])
    faults, names = [], set()
    for number, entry in enumerate(entries, 1):
        faults += [f"contestant {number}: {why}" for why in faults_of(entry, names)]
        if isinstance(entry, dict) and isinstance(entry.get("name"), str):
            names.add(entry["name"].casefold())
    if faults:
        raise Faults(faults)
    return [Contestant(**{name: tuple(value) if isinstance(value, list) else value for name, value in entry.items()})
            for entry in entries]
