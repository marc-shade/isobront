#!/usr/bin/env python3
"""Tests of the contest. No test calls an AI program or uses the network.

    VS_TRACKER=PROGRAM test_contest.py [CLASS...]

`cargo test -p vs-tracker --test contest` runs them with the vs-tracker of the
same build.
"""
import json
import os
import pwd
import shutil
import tempfile
import threading
import time
import unittest
import wave
import zlib
from dataclasses import replace
from pathlib import Path
from unittest import mock

import closed
import rounds
from brief import KINDS, Brief, Contestant, Faults, read_brief, read_contestants

HERE = Path(__file__).resolve().parent
STAND_IN = str(HERE / "stand_in.py")
HEAD = "tempo 80-90\nbars 48-64\nkit Factory kit\n"


class TheBrief(unittest.TestCase):
    def faults(self, text):
        with self.assertRaises(Faults) as caught:
            read_brief(text)
        return caught.exception.lines

    def test_ranges_and_a_style_of_more_lines(self):
        self.assertEqual(
            read_brief(HEAD + "\nSlow and heavy,\n\nkit drums far away.\n"),
            Brief((80, 90), (48, 64), "Factory kit", 3, 3, "Slow and heavy,\n\nkit drums far away."))

    def test_single_numbers_in_any_order(self):
        self.assertEqual(
            read_brief("Rounds: 2\n\nkit Rain 2\nrepairs 0\nBARS 32\ntempo 172\nJungle.\n"),
            Brief((172, 172), (32, 32), "Rain 2", 2, 0, "Jungle."))

    def test_the_dash_of_a_word_processor(self):
        self.assertEqual(read_brief("tempo 80 \u2013 90\nbars 8\nkit K\nDub.").tempo, (80, 90))

    def test_each_fault_has_its_line(self):
        self.assertEqual(
            self.faults("tempo 20\nbars 8-200\nrounds 0\nrepairs ten\nkit\nDub."),
            ["line 1: the tempo is one number or a range such as 80-90, from 30 to 250.",
             "line 2: the length is one number or a range such as 48-64, from 1 to 128 bars.",
             "line 3: there are 1 to 9 rounds.",
             "line 4: there are 0 to 9 repairs in a round.",
             "line 5: the name of the kit is missing."])

    def test_a_range_that_goes_down(self):
        self.assertEqual(
            self.faults("tempo 90-80\nbars 8\nkit K\nDub."),
            ["line 1: the tempo is one number or a range such as 80-90, from 30 to 250."])

    def test_the_borders_of_the_numbers(self):
        def brief(line):
            others = ["tempo 80", "bars 8", "kit K"]
            return "\n".join([line, *(other for other in others if other.split()[0] != line.split()[0]), "Dub."])
        for line in ["tempo 30-250", "bars 1-128", "rounds 1", "rounds 9", "repairs 0", "repairs 9"]:
            read_brief(brief(line))
        for line in ["tempo 29", "tempo 251", "tempo 0100", "bars 0", "bars 129", "rounds 0", "rounds 11", "repairs 10", "repairs 11"]:
            faults = self.faults(brief(line))
            self.assertEqual([fault[:8] for fault in faults], ["line 1: "], line)

    def test_a_style_may_begin_with_a_longer_word(self):
        self.assertEqual(read_brief(HEAD + "Tempos change.").style, "Tempos change.")

    def test_a_line_that_is_there_twice(self):
        self.assertEqual(
            self.faults(HEAD + "bars 32\nDub."),
            ['line 4: the brief has a line "bars" already. The style begins with the first line that '
             "does not begin with tempo, bars, kit, rounds or repairs."])

    def test_what_is_missing(self):
        self.assertEqual(
            self.faults("rounds 2\n\n"),
            ['the brief has no line "tempo", for example: tempo 80-90',
             'the brief has no line "bars", for example: bars 48-64',
             'the brief has no line "kit", for example: kit Factory kit',
             "the brief has no style. Say in your own words what the song has to be like."])


class TheContestants(unittest.TestCase):
    def faults(self, value):
        with self.assertRaises(Faults) as caught:
            read_contestants(value if isinstance(value, str) else json.dumps(value))
        return caught.exception.lines

    def test_a_list_with_all_and_with_few_fields(self):
        text = json.dumps([
            {"name": "One", "kind": "codex", "command": ["~/bin/one", "-"], "reads": ["~/bin"],
             "keeps": ["~/.one"], "covers": ["~/.one/notes"], "env": {"ONE": "1"}, "minutes": 5},
            {"name": "Two", "kind": "text", "command": ["two"]}])
        self.assertEqual(read_contestants(text), [
            Contestant("One", "codex", ("~/bin/one", "-"), ("~/bin",), ("~/.one",), ("~/.one/notes",),
                       {"ONE": "1"}, 5),
            Contestant("Two", "text", ("two",), (), (), (), {}, 30)])

    def test_each_fault_names_its_contestant(self):
        self.assertEqual(self.faults([
            {"name": "One", "kind": "text", "command": ["one"]},
            {"name": "ONE", "kind": "gpt", "command": []},
            {"kind": "text", "command": "three", "reeds": [], "minutes": 0},
            {"name": "Four", "kind": "text", "command": ["four"], "keeps": ["notes"], "env": {"A": 1}},
            "five"]),
            ['contestant 2: the name "ONE" is there twice.',
             "contestant 2: the kind is claude, codex, agy or text.",
             "contestant 2: the command is a list of texts, and the first is the program.",
             'contestant 3: there is no field "reeds".',
             "contestant 3: the name is a text of 1 to 40 letters in one line.",
             "contestant 3: the command is a list of texts, and the first is the program.",
             "contestant 3: a call has 1 to 240 minutes.",
             'contestant 4: "keeps" is a list of paths that begin with / or ~/.',
             'contestant 4: "env" gives a text to each name.',
             "contestant 5: it is no object with fields."])

    def test_the_borders_of_the_fields(self):
        one = {"name": "One", "kind": "text", "command": ["one"]}
        for good in [{"name": "N" * 40}, {"reads": ["/opt/one"]}, {"minutes": 1}, {"minutes": 240}]:
            self.assertEqual(len(read_contestants(json.dumps([{**one, **good}]))), 1, good)
        name = "contestant 1: the name is a text of 1 to 40 letters in one line."
        minutes = "contestant 1: a call has 1 to 240 minutes."
        for wrong, why in [({"name": "N" * 41}, name), ({"name": " "}, name), ({"name": "One\nTwo"}, name),
                           ({"minutes": 241}, minutes), ({"minutes": True}, minutes),
                           ({"env": ["A"]}, 'contestant 1: "env" gives a text to each name.')]:
            self.assertEqual(self.faults([{**one, **wrong}]), [why])
        many = [{**one, "name": str(n)} for n in range(27)]
        self.assertEqual(len(read_contestants(json.dumps(many[:26]))), 26)
        self.assertEqual(self.faults(many), ["the file is a list of 1 to 26 contestants."])

    def test_a_file_that_is_no_list(self):
        self.assertEqual(self.faults("[\n  {]"), ["line 2: this is no JSON: Expecting property name enclosed in double quotes."])
        self.assertEqual(self.faults([]), ["the file is a list of 1 to 26 contestants."])
        self.assertEqual(self.faults({}), ["the file is a list of 1 to 26 contestants."])

    def test_the_list_of_this_repository(self):
        with open(HERE / "contestants.json", encoding="utf-8") as file:
            found = read_contestants(file.read())
        self.assertEqual([who.kind for who in found], ["claude", "codex", "agy"])
        for who in found:
            self.assertIn("--model", who.command, who.name)
            self.assertTrue(who.keeps and who.covers, who.name)
        self.assertIn("gemini", found[2].command[found[2].command.index("--model") + 1])


def stand_in(kind, *action, **fields):
    return Contestant("Stand-in", kind, ("/usr/bin/python3", STAND_IN, kind, *action), (STAND_IN,), **fields)


def own(word):
    """A word, or a time to wait, that no other process of this computer has."""
    return f"{word}.{os.getpid()}"


def running(words):
    """Whether a process of this computer has these words in its command line."""
    for line in Path("/proc").glob("[0-9]*/cmdline"):
        try:
            if words.encode() in line.read_bytes():
                return True
        except OSError:
            pass
    return False


def song(bars=2, tempo=240, key="C4", title="A song", more=""):
    """A song of one drum. A bar at 240 BPM lasts a second."""
    rows = "\n".join(f"{row:02} {key if row == 1 else '.'}" for row in range(1, 17))
    return (f"vs-tracker-song 1\ntitle {title}\ntempo {tempo}\n{more}\npattern beat lanes Kick\n{rows}\n\n"
            f"order\n1-{bars} beat\n")


class Folder(unittest.TestCase):
    """A test with a folder of its own, where its home and all other folders are."""

    def setUp(self):
        self.dir = Path(tempfile.mkdtemp(prefix="contest-test-"))
        self.addCleanup(shutil.rmtree, self.dir)
        self.home = self.dir / "home"
        self.home.mkdir()
        (self.dir / "tmp").mkdir()
        for change in [mock.patch.dict(os.environ, HOME=str(self.home)),
                       mock.patch.object(tempfile, "tempdir", str(self.dir / "tmp"))]:
            change.start()
            self.addCleanup(change.stop)


class OneCall(Folder):
    def test_the_prompt_and_the_answer_are_whole_in_each_kind(self):
        prompt = "vs-tracker-song 1\n\u00e9 \u2028 \"quoted\" \\n\t{}\n" * 6000
        self.assertGreater(len(prompt.encode()), 200_000)
        for kind in KINDS:
            answer = closed.call(stand_in(kind, "echo"), prompt)
            self.assertEqual((answer.exit, answer.why), (0, None), kind)
            self.assertEqual(answer.text, prompt, kind)
            known = None if kind == "text" else {"in": 113, "out": 7}
            self.assertEqual(answer.tokens, known, kind)
            self.assertEqual(answer.model, {"claude": "stand-in-claude", "agy": "stand-in-agy"}.get(kind), kind)
            self.assertTrue(0 <= answer.seconds < 20, kind)
            self.assertIn("run_command" if kind == "agy" else "quoted", answer.raw)

    def test_the_prompt_stands_in_no_command_line(self):
        call = threading.Thread(target=closed.call, args=(stand_in("text", "late", own(1)), own("secret")))
        call.start()
        until = time.monotonic() + 20
        while not running(own(1)) and time.monotonic() < until:
            time.sleep(0.01)
        self.assertTrue(running(own(1)))
        self.assertFalse(running(own("secret")))
        call.join()

    def test_a_late_program_is_ended_with_its_child(self):
        for is_closed in (True, False):
            answer = closed.call(replace(stand_in("text", "late", own(86399)), minutes=1 / 60), "", is_closed)
            self.assertEqual((answer.text, answer.exit), (None, None))
            self.assertEqual(answer.why, "it did not answer in time.")
            self.assertTrue(1 <= answer.seconds < 8, answer.seconds)
            self.assertFalse(running(own(86399)))

    def test_a_program_that_is_not_there(self):
        answer = closed.call(Contestant("Gone", "text", ("~/bin/gone",)), "")
        self.assertEqual((answer.text, answer.exit), (None, 127))
        self.assertEqual(answer.why, f'there is no program "{self.home}/bin/gone".')

    def test_a_program_that_fails_tells_its_reason(self):
        for kind in KINDS:
            answer = closed.call(stand_in(kind, "fails", "3", "You have reached your limit."), "")
            self.assertEqual((answer.text, answer.exit, answer.why), (None, 3, "You have reached your limit."), kind)
            self.assertIn("another line", answer.raw, kind)

    def test_a_failure_that_ends_with_code_0_is_a_failure(self):
        for kind in ("claude", "codex", "agy"):
            answer = closed.call(stand_in(kind, "fails", "0", "Sign in first."), "")
            self.assertEqual((answer.text, answer.why), (None, "Sign in first."), kind)

    def test_an_answer_without_a_word_is_none(self):
        for kind in KINDS:
            answer = closed.call(stand_in(kind, "echo"), " \n")
            self.assertEqual((answer.text, answer.why), (None, "its answer is empty."), kind)

    def test_what_a_closed_program_sees(self):
        files = {name: self.home / name for name in ["diary", "sign-in/key", "sign-in/me.md", "sign-in/old/talk", "tools/lib"]}
        for name, path in files.items():
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(name)
        beside = self.dir / "tmp" / "beside"
        beside.write_text("beside")
        (self.home / "sign-in/link.md").symlink_to(files["sign-in/me.md"])
        old = self.home / "sign-in/old"
        paths = [str(path) for path in [self.home, files["diary"], files["sign-in/key"], files["sign-in/me.md"], old, old / "talk",
                                        files["tools/lib"], beside, HERE / "brief.py"]]
        user = pwd.getpwuid(os.getuid()).pw_dir
        who = stand_in("text", "looks", *paths, user, keeps=("~/sign-in", "~/gone"), env={"FOLDER": "~/sign-in"},
                       covers=("~/sign-in/link.md", "~/sign-in/old", "~/sign-in/none", "~/diary"))
        who = replace(who, reads=(*who.reads, "~/tools"))
        answer = closed.call(who, "")
        self.assertEqual(answer.why, None)
        told = json.loads(answer.text)
        self.assertEqual(told["folder"][1], [])
        home = str(self.home)
        self.assertEqual(told["env"], {"HOME": home, "PATH": f"{home}/.local/bin:/usr/bin", "LANG": "C.UTF-8", "TERM": "dumb",
                                       "PWD": told["folder"][0], "FOLDER": f"{home}/sign-in"})
        # The home folder of the one who runs this has only the way to the stand-in.
        there = told["paths"].pop(user)[0] or []
        self.assertEqual([name for name in there if not STAND_IN.startswith(f"{user}/{name}/")], [])
        # What can be changed and is not the sign-in is gone with the box.
        self.assertEqual(told["paths"], dict(zip(paths, [
            [["sign-in", "tools"], True], [None, True], ["sign-in/key", True], ["", False], [[], True], [None, True],
            ["tools/lib", False], [None, False], [None, True]])))
        self.assertEqual(files["sign-in/key"].read_text(), "sign-in/keychanged")
        self.assertEqual([files[name].read_text() for name in ["diary", "sign-in/me.md", "sign-in/old/talk", "tools/lib"]],
                         ["diary", "sign-in/me.md", "sign-in/old/talk", "tools/lib"])
        self.assertEqual(os.listdir(old), ["talk"])
        self.assertEqual(sorted(os.listdir(self.home / "sign-in")), ["key", "link.md", "me.md", "old"])
        self.assertEqual(os.listdir(self.dir / "tmp"), ["beside"])

    def test_an_open_program_sees_the_files_of_the_user(self):
        (self.home / "diary").write_text("dear")
        answer = closed.call(stand_in("text", "looks", str(self.home / "diary")), "", closed=False)
        told = json.loads(answer.text)
        self.assertEqual(list(told["paths"].values()), [["dear", True]])
        self.assertEqual(told["folder"][1], [])
        self.assertEqual(os.listdir(self.dir / "tmp"), [])


class QuickTracker(rounds.Tracker):
    """vs-tracker without its measuring and without a kit: in a test build both
    take many seconds."""

    def command(self, *words):
        return [self.program, *words]

    def told(self, place, *words):
        if words == ("kit",):
            return "The sounds of the kit.\n"
        if words[0] == "report":
            return f"The report of song {zlib.crc32((place / words[1]).read_bytes())}.\n"
        return super().told(place, *words)


class Contest(Folder):
    """A test with a contest: `self.brief` and stand-ins that answer from files."""
    brief = Brief((200, 250), (1, 4), "Factory kit", 3, 3, "A drum, far away.")

    def setUp(self):
        super().setUp()
        self.folder = self.dir / "contest"
        self.said = []
        for name, place in [("VS_STUDIO_DATA_DIR", "data"), ("VS_STUDIO_KITS_DIR", "kits"), ("XDG_RUNTIME_DIR", "run")]:
            os.environ[name] = str(self.dir / place)
        # The time between two tries of a call goes by at once, and is written down.
        self.waited = []
        change = mock.patch.object(rounds.stopping, "wait", self.waited.append)
        change.start()
        self.addCleanup(change.stop)

    def answers(self, *pairs, name="Stand-in"):
        """A contestant that gives the first answer whose words are in the prompt."""
        file = self.dir / f"{name}.json"
        file.write_text(json.dumps(pairs))
        who = stand_in("text", "answers", str(file))
        return replace(who, name=name, reads=(*who.reads, str(file)))

    def play(self, *contestants, tracker=QuickTracker, **changes):
        brief = replace(self.brief, **changes)
        tracker = tracker(os.environ["VS_TRACKER"], brief.kit)
        rounds.begin(self.folder, brief, tracker)
        return rounds.play(self.folder, brief, contestants, tracker, say=self.said.append)

    def stop_in_calls(self, *numbers):
        """Plays with contestants who wait so long, and stops when all of them wait."""
        caught = []

        def play():
            try:
                self.play(*(stand_in("text", "late", own(number)) for number in numbers))
            except rounds.Stopped as stopped:
                caught.append(stopped)
        playing = threading.Thread(target=play)
        playing.start()
        until = time.monotonic() + 20
        while not all(running(own(number)) for number in numbers) and time.monotonic() < until:
            time.sleep(0.01)
        at_once = [running(own(number)) for number in numbers]
        rounds.stop()
        playing.join(20)
        self.assertEqual((at_once, len(caught)), ([True] * len(numbers), 1))
        self.assertEqual([running(own(number)) for number in numbers], [False] * len(numbers))

    def work(self, number=1):
        return self.folder / "work" / str(number)

    def files(self, number=1, end=""):
        return sorted(path.name for path in self.work(number).glob(f"*{end}"))


class TheRounds(Contest):
    def test_each_round_is_one_call_and_shows_the_song_before_it(self):
        songs = [song(key=key) for key in ("C4", "D4", "E4")]
        who = self.answers(*((f"round {n} of 3", text) for n, text in enumerate(songs, 1)))
        self.assertEqual(self.play(who), {})
        self.assertEqual(self.files(end=".json"), ["1.1.json", "2.1.json", "3.1.json"])
        prompts = [(self.work() / f"{n}.1-prompt.txt").read_text() for n in (1, 2, 3)]
        reports = [(self.work() / f"{n}-report.txt").read_text() for n in (1, 2, 3)]
        for n, prompt in enumerate(prompts):
            self.assertEqual([text in prompt for text in songs], [at == n - 1 for at in range(3)])
            self.assertEqual([text in prompt for text in reports], [at == n - 1 for at in range(3)])
            for part in ["# Songs for the VS Studio Tracker", "The sounds of the kit.", "A drum, far away.",
                         "The tempo is 200 to 250 beats per minute.", "The song has 1 to 4 bars."]:
                self.assertTrue(part in prompt, part)
        self.assertEqual(["Write the song." in prompt for prompt in prompts], [True, False, False])
        self.assertEqual((self.work() / "3-song.txt").read_text(), songs[2])
        self.assertEqual(rounds.last_song(self.work()), self.work() / "3-song.txt")
        record = json.loads((self.work() / "2.1.json").read_text())
        self.assertEqual((record["exit"], record["text"], record["tokens"], record["prompt_bytes"]),
                         (0, songs[1], None, len(prompts[1].encode())))

    def test_the_kit_of_the_brief_and_the_song_are_measured(self):
        kit = self.dir / "Eight clicks"
        kit.mkdir()
        for number in range(1, 9):
            with wave.open(str(kit / f"0{number}.wav"), "wb") as file:
                file.setnchannels(1)
                file.setsampwidth(2)
                file.setframerate(44100)
                file.writeframes(b"\0\x40\0\xc0" * 441)  # 20 ms
        who = self.answers(("round", song(bars=1, tempo=250, more="kit Factory kit")))
        self.play(who, tracker=rounds.Tracker, rounds=2, kit=str(kit))
        prompt = (self.work() / "2.1-prompt.txt").read_text()
        for part in ["Eight clicks\nLane", "Kick   01.wav", "1 bar at 250 BPM, 2 of 4096 events, 0.96 seconds. Kit: Eight clicks.",
                     "Limiter: "]:
            self.assertTrue(part in prompt, part)

    def test_a_kit_that_is_not_there_is_told_before_the_first_call(self):
        who = self.answers(("round", song()))
        with self.assertRaises(Faults) as caught:
            self.play(who, tracker=rounds.Tracker, kit="Nowhere")
        self.assertEqual(len(caught.exception.lines), 1)
        self.assertIn('The kit "Nowhere" is not in', caught.exception.lines[0])
        self.assertFalse((self.folder / "work").exists())

    def test_words_around_a_song_are_no_fault(self):
        text = song()
        for answer in [text, f"Here it is:\n\n```text\n{text}```\nI hope you like it.\n", f"Sure.\n{text}\nEnjoy it!\n\n",
                       f"```\n  {text}\n  ```\n2 things are new:\n```\n1 more\n```", text.replace("\n", "\r\n")]:
            self.assertEqual(rounds.song_of(answer), text, answer)
        self.assertEqual(rounds.song_of("I cannot do that."), "I cannot do that.\n")
        self.assertEqual(rounds.song_of("vs-tracker-song 1\ntitle x\nno row"), "vs-tracker-song 1\ntitle x\nno row\n")

    def test_a_faulty_song_comes_back_with_its_faults(self):
        wrong = song(key="H4")
        who = self.answers(("Mend them all", "Mended:\n" + song()), ("round 1 of 1", wrong))
        self.assertEqual(self.play(who, rounds=1), {})
        fault = 'line 6: Kick "H4": "H4" is no key. Keys are written like C4 or F#3, from C-1 to G9.\n'
        self.assertEqual((self.work() / "1.1-faults.txt").read_text(), fault)
        prompt = (self.work() / "1.2-prompt.txt").read_text()
        self.assertTrue(wrong in prompt and fault in prompt)
        self.assertEqual(self.files(end=".json"), ["1.1.json", "1.2.json"])
        self.assertEqual((self.work() / "1-song.txt").read_text(), song())
        self.assertEqual((self.work() / "1.2-faults.txt").read_text(), "")

    def test_the_last_repair_ends_the_round_with_the_song_before(self):
        who = self.answers(("round 1 of 2", song()), ("round 2 of 2", "No song today."))
        self.assertEqual(self.play(who, rounds=2, repairs=2), {})
        self.assertEqual(self.files(end=".json"), ["1.1.json", "2.1.json", "2.2.json", "2.3.json"])
        self.assertEqual(rounds.last_song(self.work()), self.work() / "1-song.txt")
        self.assertFalse((self.work() / "2-song.txt").exists())
        # The same command again pays no answer twice.
        self.assertEqual(self.play(self.answers(("round", song(key="G4"))), rounds=2, repairs=2), {})
        self.assertEqual(rounds.last_song(self.work()), self.work() / "1-song.txt")
        self.assertEqual((self.work() / "1-song.txt").read_text(), song())

    def test_without_a_song_in_round_1_round_2_begins_anew(self):
        who = self.answers(("round 1 of 2", "No song today."), ("round 2 of 2", song()))
        self.assertEqual(self.play(who, rounds=2, repairs=0), {})
        prompt = (self.work() / "2.1-prompt.txt").read_text()
        self.assertNotIn("No song today.", prompt)
        self.assertEqual(rounds.last_song(self.work()), self.work() / "2-song.txt")

    def test_a_song_outside_the_brief_is_faulty(self):
        who = self.answers(("Mend them all", song(bars=1, tempo=250)), ("round", song(bars=3, tempo=100)))
        self.play(who, rounds=1, bars=(1, 2))
        self.assertEqual((self.work() / "1.1-faults.txt").read_text(),
                         "the song has 3 bars, and the brief wants 1 to 2.\n"
                         "the tempo is 100, and the brief wants 200 to 250.\n")
        self.assertTrue((self.work() / "1-song.txt").exists())
        self.assertEqual(rounds.outside(replace(self.brief, bars=(2, 2), tempo=(80, 80)), 1, 80),
                         ["the song has 1 bar, and the brief wants 2."])
        self.assertEqual(rounds.outside(self.brief, 4, 250), [])
        self.assertEqual(rounds.outside(self.brief, 1, 251), ["the tempo is 251, and the brief wants 200 to 250."])

    def test_an_answer_without_an_end_is_faulty(self):
        who = self.answers(("Mend them all", song()), ("round", song() + "# and on\n" * 120_000 + "3 beat\n"))
        self.play(who, rounds=1)
        self.assertEqual((self.work() / "1.1-faults.txt").read_text(), "the song is longer than 1000000 letters.\n")
        self.assertEqual((self.work() / "1.1-song.txt").stat().st_size, 1_000_000)

    def test_a_note_of_check_comes_back_with_the_report(self):
        text = song(more="pattern never lanes Sub\n" + "\n".join(f"{row:02} ." for row in range(1, 17)) + "\n")
        self.play(self.answers(("round", text)), rounds=2)
        self.assertRegex((self.work() / "2.1-prompt.txt").read_text(), r"line \d+: note: .*never")

    def test_a_program_that_fails_is_told_and_the_others_go_on(self):
        good = self.answers(("round", song()), name="Good")
        self.assertEqual(self.play(stand_in("text", "fails", "1", "No network."), good, rounds=2), {1: "No network."})
        self.assertEqual(self.files(1, ".json"), ["1.1-failed-1.json", "1.1-failed-2.json", "1.1-failed-3.json"])
        # Contestant 1 waits before its second and its third try, contestant 2 never.
        self.assertEqual(sorted(self.waited), [0, 0, 0, 60, 300])
        self.assertEqual(self.files(2, ".json"), ["1.1.json", "2.1.json"])
        self.assertIsNone(rounds.last_song(self.work(1)))
        # The same command later: only what has no answer is asked again.
        before = {path: path.stat().st_mtime_ns for path in self.work(2).iterdir()}
        other = self.answers(("round", song(key="G4")), name="Good")
        self.assertEqual(self.play(self.answers(("round", song(key="A4")), name="Back"), other, rounds=2), {})
        self.assertEqual({path: path.stat().st_mtime_ns for path in self.work(2).iterdir()}, before)
        self.assertEqual((self.work(1) / "2-song.txt").read_text(), song(key="A4"))

    def test_a_contest_that_is_stopped_in_a_call_goes_on_there(self):
        self.play(self.answers(("round", song(key="C4"))), rounds=1)
        self.stop_in_calls(86398)
        self.assertEqual(self.files(end=".json"), ["1.1.json"])
        (self.folder / "guide.txt").write_text("The guide as it was.")
        self.play(self.answers(("round 1", song(key="G4")), ("The guide as it was.", song(key="A4"))))
        keys = [(self.work() / f"{n}-song.txt").read_text().split("01 ")[1][:2] for n in (1, 2, 3)]
        self.assertEqual(keys, ["C4", "A4", "A4"])

    def test_no_prompt_shows_another_contestant(self):
        contestants = [self.answers(("round", song(title=title)), name=title) for title in ("Uno", "Due", "Tre")]
        self.play(*contestants, rounds=2)
        for number, own in enumerate(("Uno", "Due", "Tre"), 1):
            text = "".join((self.work(number) / name).read_text() for name in self.files(number, "-prompt.txt"))
            self.assertEqual([title in text for title in ("Uno", "Due", "Tre")], [title == own for title in ("Uno", "Due", "Tre")])
        self.assertEqual([line for line in self.said if "Uno" in line or "Due" in line or "C4" in line], [])
        self.assertIn("contestant 2, round 1: the song is valid.", self.said)

    def test_the_contestants_work_at_the_same_time(self):
        self.stop_in_calls(86396, 86397)

    def test_an_open_contest_calls_open_programs(self):
        (self.home / "diary").write_text("dear")
        for is_closed, sees in ((True, None), (False, "dear")):
            who = stand_in("text", "looks", str(self.home / "diary"))
            place = rounds.folder(self.dir / str(is_closed))
            for name in ("guide.txt", "kit.txt"):
                (place / name).write_text(name)
            rounds.play(place, replace(self.brief, rounds=1, repairs=0), [who], QuickTracker(os.environ["VS_TRACKER"], ""),
                        is_closed, self.said.append)
            told = json.loads(json.loads((place / "work/1/1.1.json").read_text())["text"])
            self.assertEqual([there for there, _ in told["paths"].values()], [sees])

    def test_a_contest_is_private(self):
        self.play(self.answers(("round", song())), rounds=1)
        for path in [self.folder, *self.folder.rglob("*")]:
            self.assertEqual(oct(path.stat().st_mode & 0o777), "0o700" if path.is_dir() else "0o600", path)


if __name__ == "__main__":
    unittest.main()
