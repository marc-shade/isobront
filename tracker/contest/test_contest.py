#!/usr/bin/env python3
"""Tests of the contest. No test calls an AI program or uses the network.

    ISOBRONT_TRACKER=PROGRAM test_contest.py [CLASS...]

`cargo test -p isobront-tracker --test contest` runs them with the isobront-tracker of the
same build.
"""
import contextlib
import html
import io
import json
import math
import os
import pwd
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
import unittest
import wave
import zlib
from dataclasses import asdict, replace
from pathlib import Path
from unittest import mock

import closed
import contest
import judges
import listen
import page
import rounds
import stand_in as program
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

    def test_a_line_below_the_beginning_of_the_style_is_not_found(self):
        self.assertEqual(self.faults("\nNight bus\n" + HEAD + "Dub."), [
            f'the brief has no line "{word}" above its style, which begins in line 2, for example: {example}'
            for word, example in [("tempo", "tempo 80-90"), ("bars", "bars 48-64"), ("kit", "kit Factory kit")]])

    def test_a_word_without_its_last_letter(self):
        self.assertEqual(self.faults("tempo 80\nbar 8 - 16\nkit K\nRound: 2\nrepair 1\nDub."),
                         ['line 2: the word is "bars", and not "bar".', 'line 4: the word is "rounds", and not "round".',
                          'line 5: the word is "repairs", and not "repair".'])
        self.assertEqual(read_brief(HEAD + "Round and warm.\nround 2").style, "Round and warm.\nround 2")


class TheContestants(unittest.TestCase):
    def faults(self, value):
        with self.assertRaises(Faults) as caught:
            read_contestants(value if isinstance(value, str) else json.dumps(value))
        return caught.exception.lines

    def test_a_list_with_all_and_with_few_fields(self):
        text = json.dumps([
            {"name": "One", "kind": "codex", "command": ["~/bin/one", "-"], "reads": ["~/bin"],
             "keeps": ["~/.one"], "covers": ["~/.one/notes"], "env": {"ONE": "1"}, "minutes": 5, "keyring": {"service": "one"}, "tools": "a clock"},
            {"name": "Two", "kind": "text", "command": ["two"]}])
        self.assertEqual(read_contestants(text), [
            Contestant("One", "codex", ("~/bin/one", "-"), ("~/bin",), ("~/.one",), ("~/.one/notes",),
                       {"ONE": "1"}, 5, {"service": "one"}, "a clock"),
            Contestant("Two", "text", ("two",), (), (), (), {}, 30, {}, "")])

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
                           ({"env": ["A"]}, 'contestant 1: "env" gives a text to each name.'),
                           ({"keyring": {"service": 1}}, 'contestant 1: "keyring" gives a text to each name.'),
                           ({"tools": ["a clock"]}, "contestant 1: the tools are a text.")]:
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
        self.assertEqual([bool(who.keyring) for who in found], [False, False, True])
        # None of them may write its song into a file: the answer is all that comes out of the box.
        self.assertEqual(found[0].command[found[0].command.index("--tools") + 1], "")
        self.assertEqual(found[1].command[found[1].command.index("--sandbox") + 1], "read-only")
        rules = json.loads(found[2].command[found[2].command.index("--settings") + 1])
        self.assertIn("write_file(*)", rules["permissions"]["deny"])
        # And none can run a command or reach what else belongs to the account of the user. The page tells what is left.
        self.assertIn("command(*)", rules["permissions"]["deny"])
        # Its older conversations lie beside its sign-in.
        self.assertIn("read_file(*)", rules["permissions"]["deny"])
        off = [found[1].command[at + 1] for at, word in enumerate(found[1].command) if word == "--disable"]
        self.assertEqual(sorted(off), ["apps", "plugins", "shell_tool"])
        self.assertEqual([who.tools for who in found],
                         ["none", "small calculations in JavaScript", "search in the web, sub-agents and pictures"])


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


def comes(what):
    """Whether something becomes true within 20 seconds."""
    until = time.monotonic() + 20
    while not what() and time.monotonic() < until:
        time.sleep(0.01)
    return what()


def song(bars=2, tempo=240, key="C4", title="A song", more=""):
    """A song of one drum. A bar at 240 BPM lasts a second."""
    rows = "\n".join(f"{row:02} {key if row == 1 else '.'}" for row in range(1, 17))
    return (f"isobront-song 1\ntitle {title}\ntempo {tempo}\n{more}\npattern beat lanes Kick\n{rows}\n\n"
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
        prompt = "isobront-song 1\n\u00e9 \u2028 \"quoted\" \\n\t{}\n" * 6000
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
            self.assertEqual(answer.why, f"it did not answer in {1 / 60:g} minutes.")
            self.assertTrue(1 <= answer.seconds < 8, answer.seconds)
            self.assertFalse(running(own(86399)))

    def test_a_program_that_starts_while_the_user_stops_is_ended(self):
        # The user stopped after the last look before the call. So no list had this program then.
        closed.stopping.set()
        self.addCleanup(closed.stopping.clear)
        began = time.monotonic()
        answer = closed.call(stand_in("text", "late", own(86398), minutes=0.1), "")
        self.assertLess(time.monotonic() - began, 5)
        self.assertEqual((answer.text, running(own(86398))), (None, False))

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

    def test_an_answer_in_another_form_is_a_failure_with_a_reason(self):
        other = "its answer has a form that this program does not know."
        for kind, line, why in [
                ("codex", '{"type":"turn.failed","error":"No network"}', "No network"),
                ("codex", '{"type":"turn.failed","error":{"code":7}}', '{"code": 7}'),
                ("codex", '{"type":"item.completed","item":"A song."}', "its answer is empty."),
                ("claude", '{"type":"result","subtype":"success","is_error":false,"result":["A song."]}', other),
                ("agy", '{"event":"result","result":{"status":"ERROR","error":{"code":401,"message":"Please sign in."}}}', "Please sign in."),
                ("agy", '{"event":"result","result":{"status":"SUCCESS","response":{"text":"A song."}}}', other)]:
            answer = closed.call(Contestant("Echo", kind, ("/usr/bin/echo", line)), "")
            self.assertEqual((answer.text, answer.exit, answer.why, answer.raw), (None, 0, why, line + "\n"), line)

    def test_half_a_letter_in_an_answer_does_no_harm(self):
        line = '{"type":"result","subtype":"success","is_error":false,"result":"# \\ud83c night"}'
        self.assertEqual(closed.call(Contestant("Echo", "claude", ("/usr/bin/echo", line)), "").text, "# ? night")

    def test_no_form_of_an_answer_is_an_error(self):
        def changed(value):
            yield from (None, "", "\ud83c", 7, [], ["a"], {}, {"message": 7}, {"message": "m"})
            for name in value if isinstance(value, dict) else ():
                yield {other: inside for other, inside in value.items() if other != name}
                for inside in changed(value[name]):
                    yield {**value, name: inside}
        tried = 0
        for kind in ("claude", "codex", "agy"):
            for out in (program.written(kind, "A song."), program.failed(kind, "No network.")):
                right = [event for event in closed.events(out)]
                for at, event in enumerate(right):
                    for other in changed(event):
                        text, tokens, model, why = closed.read(kind, "\n".join(map(json.dumps, [*right[:at], other, *right[at + 1:]])))
                        for told in (text, model, why):
                            self.assertTrue(told is None or told.encode() is not None)
                        self.assertTrue(tokens is None or all(type(number) is int for number in tokens.values()), other)
                        tried += 1
        self.assertGreater(tried, 500)

    def test_an_answer_counts_without_what_stands_beside_it(self):
        # The tokens and the model have another form: the song that was paid is there.
        for kind, name, value in [("claude", "usage", [1]), ("claude", "usage", {"input_tokens": "3"}), ("claude", "modelUsage", ["a", 1]),
                                  ("codex", "usage", "none"), ("agy", "init", "a model")]:
            out = "\n".join(json.dumps({**event, name: value} if name in event else event) for event in closed.events(program.written(kind, "A song.")))
            text, tokens, model, why = closed.read(kind, out)
            self.assertEqual((text, why, tokens if name == "usage" else model), ("A song.", None, None), (kind, name))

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


class TheKeyring(Folder):
    """A bus of its own, where a stand-in holds the entries of three programs."""

    def setUp(self):
        super().setUp()
        config = self.dir / "bus.conf"
        config.write_text(f'<busconfig><type>session</type><listen>unix:path={self.dir}/session</listen><policy context="default">'
                          '<allow send_destination="*"/><allow receive_sender="*"/><allow own="*"/></policy></busconfig>')
        change = mock.patch.dict(os.environ, DBUS_SESSION_BUS_ADDRESS=f"unix:path={self.dir}/session")
        change.start()
        self.addCleanup(change.stop)
        self.helper("dbus-daemon", f"--config-file={config}", "--nofork", "--print-address=1")
        self.helper(sys.executable, str(HERE / "stand_in_keyring.py"))

    def helper(self, *words):
        """A program that has said its first line: it is ready."""
        helper = subprocess.Popen(words, stdout=subprocess.PIPE, text=True)
        for end in (helper.stdout.close, helper.wait, helper.kill):
            self.addCleanup(end)
        self.assertTrue(helper.stdout.readline(), words)

    def test_a_program_reads_and_renews_its_own_entry_and_no_other(self):
        root = "/org/freedesktop/secrets"
        shelf = f"{root}/collection/login"
        its_own = [(root, "Service", "OpenSession"), (root, "Service", "Unlock"), (shelf, "Collection", "SearchItems"),
                   (f"{shelf}/2", "Item", "GetSecret"), (shelf, "Collection", "CreateItem"), (f"{root}/session/s1", "Session", "Close")]
        others = [(f"{shelf}/1", "Item", "GetSecret"), (f"{shelf}/22", "Item", "GetSecret"), (root, "Service", "GetSecrets"),
                  (shelf, "Collection", "Delete")]
        calls = [f"busctl --user call org.freedesktop.secrets {path} org.freedesktop.Secret.{face} {call}"
                 for path, face, call in its_own + others]
        calls += [f"busctl --user get-property org.freedesktop.secrets {path} org.freedesktop.Secret.{face} Label"
                  for path, face in [(root, "Service"), (f"{shelf}/1", "Item")]]
        calls.append("busctl --user call org.example.desktop / org.freedesktop.DBus.Peer Ping")
        # Outside the box each of them is answered.
        for call in calls:
            subprocess.run(call.split(), check=True, stdout=subprocess.DEVNULL)
        answer = closed.call(stand_in("text", "runs", keyring={"service": "writer", "username": "me"}), "\n".join(calls))
        self.assertEqual(answer.why, None)
        done = json.loads(answer.text)
        self.assertEqual(done[:6], [[0, f's "{call} at {path}"'] for path, _, call in its_own])
        self.assertEqual(done[6:10], [[1, "Call failed: Access denied"]] * 4)
        self.assertEqual(done[10], [0, f's "Label of {root}"'])
        self.assertEqual([code for code, _ in done[11:]], [1, 1])
        self.assertFalse(running(str(self.dir / "tmp")))

    def test_a_program_without_such_an_entry_has_no_bus(self):
        answer = closed.call(stand_in("text", "runs"), "busctl --user list")
        self.assertEqual([code for code, _ in json.loads(answer.text)], [1])

    def test_an_entry_that_is_not_there_is_told_and_nothing_is_called(self):
        who = stand_in("text", "echo", keyring={"service": "writer", "username": "you"})
        why = "the keyring has no open entry for its sign-in. Sign in to the program first."
        for bus in (os.environ["DBUS_SESSION_BUS_ADDRESS"], f"unix:path={self.dir}/gone"):
            with mock.patch.dict(os.environ, DBUS_SESSION_BUS_ADDRESS=bus):
                answer = closed.call(who, "A prompt.")
            self.assertEqual((answer.text, answer.raw, answer.exit, answer.why), (None, "", 127, why))
        # An open program finds the keyring by itself.
        self.assertEqual(closed.call(who, "A prompt.", closed=False).text, "A prompt.")

    def test_the_bus_of_a_session_that_does_not_name_it(self):
        with mock.patch.dict(os.environ):
            del os.environ["DBUS_SESSION_BUS_ADDRESS"]
            self.assertEqual(closed.bus_of_the_user(), f"unix:path=/run/user/{os.getuid()}/bus")

    def test_a_filter_that_does_not_start_is_told(self):
        (self.dir / "xdg-dbus-proxy").symlink_to("/usr/bin/false")
        with mock.patch.dict(os.environ, PATH=f"{self.dir}:/usr/bin"):
            answer = closed.call(stand_in("text", "echo", keyring={"service": "mail"}), "A prompt.")
        self.assertEqual((answer.text, answer.exit), (None, 1))
        self.assertRegex(answer.why, "^bwrap: .*/bus: No such file or directory$")

    def test_a_tool_of_the_box_that_is_not_there_is_told(self):
        who = stand_in("text", "echo", keyring={"service": "mail"})
        for gone in ("bwrap", "busctl", "xdg-dbus-proxy"):
            with mock.patch.object(shutil, "which", lambda name, path, gone=gone: None if name == gone else path):
                answer = closed.call(who, "A prompt.")
                # Without an entry in the keyring it needs bubblewrap alone.
                other = closed.call(stand_in("text", "echo"), "A prompt.")
            self.assertEqual((answer.text, answer.exit, answer.why), (None, 127, f'there is no program "{gone}".'))
            self.assertEqual(other.why, answer.why if gone == "bwrap" else None, gone)

    def test_the_filter_ends_with_a_contest_that_is_killed(self):
        lines = ["import closed", "from brief import Contestant",
                 f"closed.call(Contestant('Late', 'text', ('/usr/bin/sleep', '{own(86398)}'), keyring={{'service': 'mail'}}), '')"]
        contest_of_its_own = subprocess.Popen([sys.executable, "-B", "-c", "\n".join(lines)], cwd=HERE,
                                              env={**os.environ, "TMPDIR": str(self.dir / "tmp")})
        self.addCleanup(contest_of_its_own.wait)
        self.assertTrue(comes(lambda: running(own(86398)) and running("xdg-dbus-proxy\0--fd=")))
        contest_of_its_own.kill()
        self.assertTrue(comes(lambda: not running(own(86398)) and not running(str(self.dir / "tmp"))))


def command(*words, typed=""):
    """The exit code of a command of contest.py, and what it prints."""
    out, err = io.StringIO(), io.StringIO()
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err), mock.patch.object(sys, "stdin", io.StringIO(typed)):
        try:
            code = contest.main(words)
        except SystemExit as end:
            code = end.code
    return code, out.getvalue(), err.getvalue()


class QuickTracker(rounds.Tracker):
    """isobront-tracker without its measuring and without a kit: in a test build both
    take many seconds."""
    sound = [0, 1 << 20]

    def command(self, *words):
        return [self.program, *words]

    def told(self, place, *words):
        if words == ("kit",):
            return "The sounds of the kit.\n"
        if words[-1] == "--json":
            return json.dumps({"whole": {"mix": {"loudness_lufs": -10.0}}})
        if words[0] == "report" and words[1] in rounds.BUILT_IN:
            return (f"96 bars of {words[1]}.\nAll are different.\n\nIts map.\n\nBars 1 to 96\nThe levels of {words[1]}.\n"
                    "Loudness: -13.6 LUFS\n\nBars 1 to 8\nA section.\n")
        if words[0] == "report":
            return f"The report of song {zlib.crc32((place / words[1]).read_bytes())}.\nIts numbers.\n"
        if words[0] == "export":
            (place / words[2]).mkdir()
            write_wave(place / words[2] / "Mix.wav", self.sound * 100)
            return ""
        return super().told(place, *words)


def write_wave(file, samples):
    """A stereo sound of 24 bits. A sample goes from -(1 << 23) to (1 << 23) - 1."""
    with wave.open(str(file), "wb") as sound:
        sound.setnchannels(2)
        sound.setsampwidth(3)
        sound.setframerate(44100)
        sound.writeframes(b"".join(sample.to_bytes(3, "little", signed=True) for sample in samples))


def read_wave(file):
    """The two sides of a sound, as parts of the most that the file can hold."""
    with wave.open(str(file), "rb") as sound:
        assert (sound.getnchannels(), sound.getsampwidth(), sound.getframerate()) == (2, 3, 44100)
        raw = sound.readframes(sound.getnframes())
    samples = [int.from_bytes(raw[at:at + 3], "little", signed=True) / (1 << 23) for at in range(0, len(raw), 3)]
    return samples[::2], samples[1::2]


def loudness(sides):
    """After ITU-R BS.1770. The filters are those of its table for 48,000 Hz: near
    enough to compare songs with the same sounds."""
    steps = [0.0] * (len(sides[0]) // 4410)
    for x in sides:
        for b, a in [((1.53512485958697, -2.69169618940638, 1.19839281085285), (-1.69065929318241, 0.73248077421585)),
                     ((1, -2, 1), (-1.99004745483398, 0.99007225036621))]:
            one = two = 0
            filtered = []
            for sample in x:
                y = b[0] * sample + one
                one, two = b[1] * sample - a[0] * y + two, b[2] * sample - a[1] * y
                filtered.append(y)
            x = filtered
        for step in range(len(steps)):
            steps[step] += sum(sample * sample for sample in x[step * 4410:(step + 1) * 4410]) / 4410
    # Blocks of 400 ms. Those that are 10 dB softer than the mean of all do not count.
    blocks = [sum(steps[at:at + 4]) / 4 for at in range(len(steps) - 3)]
    blocks = [block for block in blocks if block > 1e-7]
    loud = [block for block in blocks if block > sum(blocks) / len(blocks) / 10]
    return 10 * math.log10(sum(loud) / len(loud)) - 0.691


class Contest(Folder):
    """A test with a contest: `self.brief` and stand-ins that answer from files."""
    brief = Brief((200, 250), (1, 4), "Factory kit", 3, 3, "A drum, far away.")

    def setUp(self):
        super().setUp()
        self.folder = self.dir / "contest"
        self.said = []
        for name, place in [("ISOBRONT_DATA_DIR", "data"), ("ISOBRONT_KITS_DIR", "kits"), ("XDG_RUNTIME_DIR", "run")]:
            os.environ[name] = str(self.dir / place)
        # The time between two tries of a call goes by at once, and is written down.
        self.waited = []
        change = mock.patch.object(rounds.stopping, "wait", self.waited.append)
        change.start()
        self.addCleanup(change.stop)

    def answers(self, *pairs, name="Stand-in", kind="text"):
        """A contestant that gives the first answer whose words are in the prompt."""
        file = self.dir / f"{zlib.crc32(name.encode())}.json"
        file.write_text(json.dumps(pairs))
        who = stand_in(kind, "answers", str(file))
        return replace(who, name=name, reads=(*who.reads, str(file)))

    def play(self, *contestants, tracker=QuickTracker, as_is=False, **changes):
        brief = replace(self.brief, **changes)
        tracker = tracker(os.environ["ISOBRONT_TRACKER"], brief.kit)
        if not (self.folder / "brief.txt").exists():
            head = {"tempo": "-".join(map(str, brief.tempo)), "bars": "-".join(map(str, brief.bars)), "kit": brief.kit,
                    "rounds": brief.rounds, "repairs": brief.repairs}
            rounds.prepare(self.folder, tracker)
            rounds.write(self.folder / "contestants.json", json.dumps([asdict(who) for who in contestants]))
            rounds.write(self.folder / "brief.txt", "".join(f"{word} {value}\n" for word, value in head.items()) + brief.style)
        return rounds.play(self.folder, brief, contestants, tracker, say=self.said.append, as_is=as_is)

    def seal(self, songs, tracker=QuickTracker, **changes):
        """A contest in which each contestant has one of these songs, or none."""
        self.play(*(self.answers(("round", text or "No."), name=f"Maker {number}") for number, text in enumerate(songs, 1)),
                  tracker=tracker, **{"rounds": 1, "repairs": 0, **changes})
        return self.seal_again(tracker)

    def seal_again(self, tracker=QuickTracker):
        listen.seal(self.folder, tracker(os.environ["ISOBRONT_TRACKER"], "Factory kit"), self.said.append)
        return json.loads((self.folder / "sealed.json").read_text())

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

    def test_the_built_in_songs_are_there_for_a_comparison(self):
        self.play(self.answers(("round", song())), rounds=2)
        for prompt in [(self.work() / f"{n}.1-prompt.txt").read_text() for n in (1, 2)]:
            for name in ("jungle", "triphop"):
                self.assertIn(f"\n{name}: 96 bars of {name}.\nAll are different.\n\nBars 1 to 96\nThe levels of {name}.\nLoudness: -13.6 LUFS\n", prompt)
            for part in ("Its map.", "A section."):
                self.assertNotIn(part, prompt)

    def test_an_older_isobront_tracker_is_told_before_the_first_call(self):
        class Older(QuickTracker):
            def told(self, place, *words):
                return super().told(place, *words).replace("Loudness: -13.6 LUFS\n", "")
        with self.assertRaises(Faults) as caught:
            self.play(self.answers(("round", song())), tracker=Older)
        self.assertEqual(caught.exception.lines, [f"{os.environ['ISOBRONT_TRACKER']} measures no loudness. The contest needs a newer isobront-tracker."])
        self.assertFalse((self.folder / "work").exists())

        class Earlier(QuickTracker):
            def told(self, place, *words):
                return super().told(place, *words).replace("isobront-song 1", "vs-tracker-song 1")
        with self.assertRaises(Faults) as caught:
            self.play(self.answers(("round", song())), tracker=Earlier)
        self.assertEqual(caught.exception.lines, [f"{os.environ['ISOBRONT_TRACKER']} knows no song that begins with \"isobront-song 1\". "
                                                  "The contest needs a newer isobront-tracker."])
        self.assertFalse((self.folder / "work").exists())

    def test_the_contestants_know_what_counts(self):
        self.play(self.answers(("round", song())), rounds=1)
        prompt = (self.work() / "1.1-prompt.txt").read_text()
        self.assertIn("with the same guide, the same sounds and the same number of rounds", " ".join(prompt.split()))
        self.assertIn("Your last song without a fault is the one that counts.", " ".join(prompt.split()))
        # Some programs have tools that no switch turns off.
        self.assertIn("Everything that you need stands below: work without tools and without helpers.", " ".join(prompt.split()))

    def test_the_kit_of_the_brief_and_the_song_are_measured(self):
        # The built-in songs would take minutes in a test build. This one has two sections.
        finished = self.dir / "finished.txt"
        finished.write_text(song(bars=9, tempo=250))
        change = mock.patch.object(rounds, "BUILT_IN", (str(finished),))
        change.start()
        self.addCleanup(change.stop)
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
        # The finished song has the kit that it was made with, and only its numbers over all bars.
        start = f"\n{finished}: 9 bars at 250 BPM, 18 of 4096 events, 8.64 seconds. Kit: Factory kit.\n"
        self.assertEqual(prompt.count(start), 1)
        self.assertEqual((prompt.count("\nBars 1 to 9\nLane   Notes"), prompt.count("\nBars 1 to 8\n")), (1, 0))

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
        # What only some programs take for the end of a line is none.
        text = song(more="# one\u2028two\x0cthree\x85four")
        self.assertEqual(rounds.song_of(f"Sure.\n{text}"), text)
        self.assertEqual(rounds.song_of("I cannot do that."), "I cannot do that.\n")
        self.assertEqual(rounds.song_of("isobront-song 1\ntitle x\nno row"), "isobront-song 1\ntitle x\nno row\n")
        # A contest that began before the program had its name has a guide with the line of then.
        text = song().replace("isobront-song 1", "vs-tracker-song 1")
        self.assertEqual(rounds.song_of(f"Here it is:\n```\n{text}```\n"), text)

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
        who = self.answers(("Mend them all", song()), ("round", song() + "# and on\n" * 20_000 + "3 beat\n"))
        self.play(who, rounds=1)
        self.assertEqual((self.work() / "1.1-faults.txt").read_text(), "the song is longer than 150000 letters.\n")
        self.assertEqual((self.work() / "1.1-song.txt").stat().st_size, 150_000)
        self.assertIn("in at most 150,000 letters", (self.work() / "1.1-prompt.txt").read_text())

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

    def test_only_a_program_that_ended_with_a_fault_is_asked_again_by_itself(self):
        late = replace(stand_in("text", "late", own(86394)), minutes=1 / 60)
        gone = Contestant("Gone", "text", ("~/bin/gone",))
        odd = Contestant("Odd", "claude", ("/usr/bin/echo", '{"type":"result","subtype":"success","result":["A song."]}'))
        whys = self.play(late, gone, odd, self.answers(("round", " "), name="Silent"), stand_in("text", "fails", "1", "No network."))
        self.assertEqual(list(whys), [1, 2, 3, 4, 5])
        self.assertEqual([len(self.files(number, ".json")) for number in whys], [1, 1, 1, 1, 3])
        self.assertEqual(sorted(self.waited), [0, 0, 0, 0, 0, 60, 300])
        self.assertEqual([line for line in self.said if "contestant 5" in line], [
            "contestant 5, round 1: no answer: No network. The next try is in 1 minute.",
            "contestant 5, round 1: no answer: No network. The next try is in 5 minutes.",
            "contestant 5, round 1: no answer: No network."])
        self.assertIn(f"contestant 1, round 1: no answer: {whys[1]}", self.said)

    def test_as_it_is_nothing_that_failed_is_asked_again(self):
        begins = self.answers(("round 1 of 2", song()), ("round 2 of 2", None), name="Uno")
        self.assertEqual(self.play(begins, stand_in("text", "fails", "1", "No network."), rounds=2), {1: "No network.", 2: "No network."})
        self.assertEqual(self.play(begins, stand_in("text", "fails", "1", "x"), rounds=2), {1: "No network.", 2: "x"})
        for number, name in ((1, "2.1"), (2, "1.1")):
            self.assertEqual(self.files(number, "failed-6.json"), [f"{name}-failed-6.json"])
        # The reason is that of the last try, also after ten of them.
        for number in range(7, 11):
            shutil.copy(self.work(2) / "1.1-failed-6.json", self.work(2) / f"1.1-failed-{number}.json")
        (self.work(2) / "1.1-failed-10.json").write_text(json.dumps({"why": "The tenth."}))
        before = {path: path.stat().st_mtime_ns for path in (self.folder / "work").rglob("*")}
        good = self.answers(("round", song(key="G4")), name="Good")
        self.assertEqual(self.play(good, good, rounds=2, as_is=True), {1: "No network.", 2: "The tenth."})
        self.assertEqual({path: path.stat().st_mtime_ns for path in (self.folder / "work").rglob("*")}, before)
        # What was never asked is asked.
        for path in self.work(1).glob("2.1-failed-*"):
            path.unlink()
        self.assertEqual(self.play(good, good, rounds=2, as_is=True), {2: "The tenth."})
        self.assertEqual((self.work(1) / "2-song.txt").read_text(), song(key="G4"))

    def test_a_stop_between_the_starts_of_two_programs_stops_the_first(self):
        ended = []

        def first():
            until = time.monotonic() + 3
            while not rounds.stopping.is_set() and time.monotonic() < until:
                time.sleep(0.01)
            ended.append(rounds.stopping.is_set())

        class Tasks(list):
            def __iter__(self):
                yield first
                raise KeyboardInterrupt
        with self.assertRaises(KeyboardInterrupt):
            rounds.all_at_once(Tasks("12"))
        self.assertEqual(ended, [True])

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
            for name in ("guide.txt", "kit.txt", "finished.txt"):
                (place / name).write_text(name)
            rounds.play(place, replace(self.brief, rounds=1, repairs=0), [who], QuickTracker(os.environ["ISOBRONT_TRACKER"], ""),
                        is_closed, self.said.append)
            kept = json.loads((place / "work/1/1.1.json").read_text())
            self.assertEqual([there for there, _ in json.loads(kept["text"])["paths"].values()], [sees])
            self.assertEqual(kept["closed"], is_closed)

    def test_a_contest_is_private(self):
        self.play(self.answers(("round", song())), rounds=1)
        for path in [self.folder, *self.folder.rglob("*")]:
            self.assertEqual(oct(path.stat().st_mode & 0o777), "0o700" if path.is_dir() else "0o600", path)


SIGNED = """\
isobront-song 1
title Night drive by Stand-in
# Written by Stand-in.\u2028pattern x
kit My secret kit

pattern\tclaude_beat   lanes Kick\tSnare \t\r
# Kick, and Snare
""" + "\n".join(f"{row}\t{'C4/112~9' if row == 1 else '---'}  {'C4' if row == 5 else '.'} \t\r" for row in range(1, 17)) + """
 pattern p1 lanes Sub
""" + "\n".join(f"{row:02} {'F1' if row == 1 else '.'}" for row in range(1, 17)) + """
tempo   090
order
1-2 claude_beat
3 .
4-4   p1 +claude_beat
# The end.
"""
PLAIN = """\
isobront-song 1
tempo 90

pattern p1 lanes Kick Snare
""" + "\n".join(f"{row:02}  {'C4/112~9' if row == 1 else '.':<8}  {'C4' if row == 5 else '.'}" for row in range(1, 17)) + """

pattern p2 lanes Sub
""" + "\n".join(f"{row:02}  {'F1' if row == 1 else '.'}" for row in range(1, 17)) + """

order
1-2  p1
3    .
4-4  p2+p1
"""


class TheListening(Contest):
    def test_a_plain_song_is_the_same_music(self):
        self.assertEqual(listen.plain(SIGNED), PLAIN)
        tracker, tunes = rounds.Tracker(os.environ["ISOBRONT_TRACKER"], "Factory kit"), []
        for name, text in [("signed", SIGNED), ("plain", PLAIN)]:
            (self.dir / f"{name}.txt").write_text(text)
            tracker.told(self.dir, "build", f"{name}.txt", f"{name}.mid")
            tunes.append((self.dir / f"{name}.mid").read_bytes())
        self.assertEqual(tunes[0], tunes[1])
        # All lanes stand there without their names.
        eight = "\n".join(["pattern all", *(f"{row:02} C4 . . . . . . ." for row in range(1, 17)), "order", "1 all"])
        self.assertIn("\npattern p1\n01  C4  .  .  .  .  .  .  .\n", listen.plain(f"isobront-song 1\ntempo 90\n{eight}"))

    def test_all_songs_have_the_loudness_of_the_softest(self):
        class Measuring(rounds.Tracker):
            """The table of the kit is not needed here, and takes the most time."""
            def told(self, place, *words):
                return "The kit.\n" if words == ("kit",) else super().told(place, *words)
        songs = [song(1, 250, key) for key in ("C4", "C4/40", "C4/90")]
        songs[2] = songs[2].replace("\n09 .", "\n09 C4/90")
        letters = self.seal(songs, Measuring)
        files = {number: read_wave(self.folder / f"songs/{letter}.wav") for letter, number in letters.items()}
        self.assertEqual(sorted(files), [1, 2, 3])
        loud = [loudness(sides) for sides in files.values()]
        self.assertLess(max(loud) - min(loud), 0.1)
        peaks = [20 * math.log10(max(abs(sample) for side in sides for sample in side)) for sides in files.values()]
        self.assertTrue(-1.05 < max(peaks) <= -1, peaks)
        # It is the song that stands beside it.
        for letter, number in letters.items():
            self.assertEqual((self.folder / f"songs/{letter}.txt").read_text(), listen.plain(songs[number - 1]))
            report = (self.folder / f"songs/{letter}-report.txt").read_text()
            self.assertIn(f"{4 if number == 3 else 2} of 4096 events", report)
            self.assertIn("Limiter: ", report)

    def test_the_highest_sample_can_be_below_zero(self):
        for sound in ([1 << 18, -(1 << 20)], [-(1 << 18), 1 << 20]):
            self.folder = self.dir / str(sound[0])
            with mock.patch.object(QuickTracker, "sound", sound):
                self.seal([song()])
            most = max(abs(sample) for side in read_wave(self.folder / "songs/A.wav") for sample in side)
            self.assertAlmostEqual(20 * math.log10(most), -1, 3)

    def test_a_silent_song_changes_no_other(self):
        # C can get 11.04 dB louder until its highest sample is at -1 dB, B only 5.02.
        found = listen.gains({"A": (None, 0.0), "B": (-10.0, 0.5), "C": (-20.0, 0.25)})
        self.assertEqual(found["A"], 1.0)
        self.assertAlmostEqual(20 * math.log10(found["C"]), 11.0412, 4)
        self.assertAlmostEqual(20 * math.log10(found["B"]), -20 + 11.0412 + 10, 4)
        self.assertEqual(listen.gains({"A": (None, 0.0)}), {"A": 1.0})

    def test_every_sample_is_whole(self):
        most = (1 << 23) - 1
        write_wave(self.dir / "a.wav", [0, most, -most - 1, 1, -1, 256, -256, 65536, -65536, 4])
        samples, rate = listen.read_wave(self.dir / "a.wav")
        self.assertEqual((list(samples), rate), ([n << 8 for n in [0, most, -most - 1, 1, -1, 256, -256, 65536, -65536, 4]], 44100))
        listen.write_wave(self.dir / "b.wav", samples, rate)
        self.assertEqual((self.dir / "b.wav").read_bytes(), (self.dir / "a.wav").read_bytes())
        listen.write_wave(self.dir / "c.wav", listen.louder(samples, 0.5), rate)
        half = [round(sample * (1 << 23)) for side in zip(*read_wave(self.dir / "c.wav")) for sample in side]
        for got, wanted in zip(half, [0, most / 2, -most / 2, 0.5, -0.5, 128, -128, 32768, -32768, 2], strict=True):
            self.assertLessEqual(abs(got - wanted), 1)

    def test_a_sound_of_another_form_is_refused(self):
        for sides, width in ((2, 2), (1, 3)):
            with wave.open(str(self.dir / "a.wav"), "wb") as sound:
                sound.setnchannels(sides)
                sound.setsampwidth(width)
                sound.setframerate(44100)
                sound.writeframes(bytes(12))
            with self.assertRaises(Faults) as caught:
                listen.read_wave(self.dir / "a.wav")
            self.assertEqual(caught.exception.lines, [f"{self.dir}/a.wav is no stereo sound of 24 bits."])

    def test_nothing_tells_who_made_a_song(self):
        songs = [song(title=f"Maker {n}", key=key, more=f"# by Maker {n}") for n, key in enumerate(("C4", "D4", "E4"), 1)]
        letters = self.seal(songs)
        self.assertEqual(sorted(letters), ["A", "B", "C"])
        self.assertEqual(sorted(letters.values()), [1, 2, 3])
        files = sorted((self.folder / "songs").iterdir())
        self.assertEqual([file.name for file in files],
                         [f"{letter}{end}" for letter in "ABC" for end in ("-report.txt", ".txt", ".wav")])
        self.assertEqual([file.name for file in files if b"Maker" in file.read_bytes()], [])
        self.assertEqual(len({file.stat().st_mtime_ns for file in files}), 1)
        self.assertEqual([line for line in self.said if "Maker" in line or "sealed" in line], [])
        for path in [self.folder, *self.folder.rglob("*")]:
            self.assertEqual(oct(path.stat().st_mode & 0o777), "0o700" if path.is_dir() else "0o600", path)

    def test_the_letters_are_drawn_once(self):
        drawn = {tuple(listen.letters([1, 2, 3]).items()) for _ in range(60)}
        self.assertEqual({tuple(sorted(number for _, number in letters)) for letters in drawn}, {(1, 2, 3)})
        self.assertGreater(len(drawn), 2)
        songs = [song(key=key) for key in ("C4", "D4", "E4", "F4", "G4", "A4", "B4")]

        class Broken(QuickTracker):
            def told(self, place, *words):
                if words[0] == "export" and "C.txt" in words[1]:
                    (place / words[2]).mkdir()
                    raise rounds.Stopped
                return super().told(place, *words)
        with self.assertRaises(rounds.Stopped):
            self.seal(songs, Broken)
        self.assertFalse((self.folder / "songs").exists())
        letters = json.loads((self.folder / "sealed.json").read_text())
        self.assertEqual(self.seal_again(), letters)
        for letter, number in letters.items():
            self.assertEqual((self.folder / f"songs/{letter}.txt").read_text(), listen.plain(songs[number - 1]))
        before = {file: file.stat().st_mtime_ns for file in self.folder.rglob("*")}
        self.said.clear()
        self.seal_again()
        self.assertEqual(({file: file.stat().st_mtime_ns for file in self.folder.rglob("*")}, self.said), (before, []))

    def test_who_has_no_song_has_no_letter(self):
        letters = self.seal([None, song(), None])
        self.assertEqual(letters, {"A": 2})
        with self.assertRaises(Faults) as caught:
            self.folder = self.dir / "empty"
            self.seal([None, None])
        self.assertEqual(caught.exception.lines, ["no contestant has a valid song."])

    def test_the_songs_are_in_the_library_of_isobront(self):
        library = self.dir / "data" / "songs"
        (self.dir / "mine.txt").write_text(song(key="B4"))
        QuickTracker(os.environ["ISOBRONT_TRACKER"], "").told(self.dir, "save", "mine.txt", "--name", "Contest contest B")
        mine = (library / "Contest contest B.mid").read_bytes()
        self.seal([song(key="C4"), song(key="D4")])
        self.assertEqual((library / "Contest contest B.mid").read_bytes(), mine)
        self.assertTrue((library / "Contest contest A.mid").exists())
        self.assertEqual([line for line in self.said if "library" in line], [
            "Contest contest A is in the song library of VS Studio.",
            "Contest contest B is not in the song library of VS Studio: Another song is saved as Contest contest B. "
            "Add --yes to replace it."])

    def test_the_names_that_are_taken_are_found_where_isobront_tracker_saves(self):
        (self.dir / "mine.txt").write_text(song())
        own, desktop = str(self.dir / "own"), str(self.dir / "desktop")
        earlier, both = self.dir / "earlier", self.dir / "both"
        for folder in [earlier / "vs-studio", both / "vs-studio", both / "isobront"]:
            folder.mkdir(parents=True)
        for name, places in [("one", {"ISOBRONT_DATA_DIR": own, "VS_STUDIO_DATA_DIR": "/nowhere", "XDG_DATA_HOME": desktop}),
                             ("two", {"ISOBRONT_DATA_DIR": "own", "XDG_DATA_HOME": desktop}),
                             ("three", {"XDG_DATA_HOME": "desktop"}), ("four", {}),
                             ("five", {"VS_STUDIO_DATA_DIR": str(self.dir / "old")}),
                             ("six", {"XDG_DATA_HOME": str(earlier)}), ("seven", {"XDG_DATA_HOME": str(both)})]:
            with mock.patch.dict(os.environ):
                for variable in ("ISOBRONT_DATA_DIR", "VS_STUDIO_DATA_DIR", "XDG_DATA_HOME"):
                    os.environ.pop(variable, None)
                os.environ.update(places)
                self.assertEqual(listen.taken(name, 2), [])
                QuickTracker(os.environ["ISOBRONT_TRACKER"], "").told(self.dir, "save", "mine.txt", "--name", f"Contest {name} B")
                self.assertEqual((listen.taken(name, 2), listen.taken(name, 1)), ([f"Contest {name} B"], []))
                song_file = next(self.dir.rglob(f"Contest {name} B.mid"))
                song_file.rename(song_file.with_suffix(".MID"))
                self.assertEqual(listen.taken(name, 26), [f"Contest {name} B"])
        self.assertEqual([len(list((folder / "songs").glob("*.MID"))) for folder in (earlier / "vs-studio", both / "isobront")], [1, 1])


class TheJudges(Contest):
    def judge(self, *contestants):
        return judges.judge(self.folder, self.brief, contestants, say=self.said.append)

    def ranking(self, number=1):
        return json.loads((self.folder / f"judges/{number}.json").read_text())

    def names(self, end=".json"):
        return sorted(path.name for path in (self.folder / "judges").glob(f"*{end}"))

    def test_a_ranking_is_read_with_the_words_around_it(self):
        right = (["B", "C", "A"], {"A": "It is empty.", "B": "It grooves: hard.", "C": ""})
        for text in ["1. B: It grooves: hard.\n2. C\n3. A: It is empty.\n",
                     "Here is my ranking.\n\n**1. B** \u2013 It grooves: hard.\n**2. C**\n**3. A** - It is empty.\n\nThat was close.",
                     "1) Song B \u2014 It grooves: hard.\r\n  2) song C:\r\n  3) Song A. It is empty.",
                     "1. A: first of all it is short.\n2. B: long.\n3. C: odd.\n\nSo:\n1. B: It grooves: hard.\n2. C\n3. A: It is empty.",
                     "1.  **B:** It grooves: hard.\n2.\t C\n3.   **A**:  It is empty.",
                     "1. B: It grooves: hard.\n2. C\n3. A: It is empty.\n\nWhat I looked at:\n1. Drums\n2. I'd say the bass too."]:
            self.assertEqual(judges.read_ranking(text, "ABC"), (*right, []), text)
        self.assertEqual(judges.read_ranking("1. A: " + "x" * 900 + "\n2. B", "AB")[1]["A"], "x" * 300)

    def test_remarks_behind_a_ranking_are_no_ranking(self):
        ranking = "1. B: It grooves.\n2. C, a slow one\n3. **A** - It is empty.\n\n"
        for remarks in ("1. A is too loud.\n2. B needs air.\n3. C needs a melody.", "1. A-minor is a good choice.\n2. B-flat is not.",
                        "1. C#4 is too high in song C.\n2. A lot of bass."):
            self.assertEqual(judges.read_ranking(ranking + remarks, "ABC"),
                             (["B", "C", "A"], {"A": "It is empty.", "B": "It grooves.", "C": "a slow one"}, []), remarks)
        self.assertEqual(judges.read_ranking("1. A is too loud.\n2. B needs air.", "AB")[2], ['no line has the form "1. B: reason".'])

    def test_a_line_without_an_end_is_read_at_once(self):
        began = time.monotonic()
        for line in ("1." + " " * 200_000 + "x", "-" * 200_000, "1. " + "*" * 200_000, "1. B" + " -" * 100_000, "1" * 200_000):
            judges.read_ranking(line, "AB")
        self.assertLess(time.monotonic() - began, 2)

    def test_what_is_wrong_with_a_ranking_is_told(self):
        for text, faults in [
                ("1. B: a\n2. A: b\n3. B: c", ["the song B is there twice.", "the song C is missing."]),
                ("1. B: a\n2. A: b", ["the song C is missing."]),
                ("1. B: a\n3. A: b\n4. C: c", ["the numbers are 1 3 4, and they have to be 1 2 3 in this order."]),
                ("2. B: a\n1. A: b\n3. C: c", ["the numbers are 2 1 3, and they have to be 1 2 3 in this order."]),
                ("1. B: a\n2. D: b\n3. C: c", ["there is no song D.", "the song A is missing."]),
                ("1. D: a\n2. D: b\n3. C: c", ["there is no song D.", "the song A is missing.", "the song B is missing."]),
                ("I like B.", ["no line has the form \"1. B: reason\"."])]:
            order, _, found = judges.read_ranking(text, "ABC")
            self.assertEqual((order, found), (None, faults), text)

    def test_each_judge_sees_all_songs_in_an_order_of_its_own(self):
        self.seal([song(title=f"Maker {n}", key=key) for n, key in enumerate(("C4", "D4", "E4"), 1)])
        self.said.clear()
        reads = f"The judges read the songs now, and that can take many minutes. You can listen meanwhile: {self.folder}/results.html"
        ranking = "1. B: x\n2. A: y\n3. C: z"
        self.assertEqual(self.judge(*(self.answers(("SONG A", ranking), name=f"Maker {n}") for n in (1, 2, 3))), {})
        for number, order in enumerate(("ABC", "BCA", "CAB"), 1):
            prompt = (self.folder / f"judges/{number}.1-prompt.txt").read_text()
            self.assertEqual(re.findall("= SONG (.) =", prompt), list(order))
            for letter in "ABC":
                for end in (".txt", "-report.txt"):
                    self.assertTrue((self.folder / f"songs/{letter}{end}").read_text().rstrip() in prompt)
            for part in ["# Songs for the VS Studio Tracker", "The sounds of the kit.", "A drum, far away.",
                         "The tempo is 200 to 250 beats per minute."]:
                self.assertTrue(part in prompt, part)
            for word in ("Maker", "title A", "your own", "sealed", "AI"):
                self.assertFalse(word in prompt, word)
            self.assertEqual(self.ranking(number), {"order": ["B", "A", "C"], "why": {"A": "y", "B": "x", "C": "z"}})
        self.assertEqual([line for line in self.said if "Maker" in line or "B" in line], [])
        self.assertIn("judge 3 has ranked the songs.", self.said)
        self.assertEqual((self.said[0], self.said.count(reads)), (reads, 1))
        for number in (1, 2, 3):
            self.assertIn("Everything that you need stands below: work without tools and without helpers.",
                          " ".join((self.folder / f"judges/{number}.1-prompt.txt").read_text().split()))

    def test_a_faulty_ranking_goes_back_three_times(self):
        self.seal([song(), song(key="D4")])
        good = self.answers(("the song A is missing.", "1. A\n2. B"), ("SONG A", "1. B"), name="Good")
        bad = self.answers(("SONG A", "Both are fine."), name="Bad")
        self.assertEqual(self.judge(good, bad), {})
        self.assertEqual(self.ranking(1)["order"], ["A", "B"])
        self.assertTrue("1. B" in (self.folder / "judges/1.2-prompt.txt").read_text())
        self.assertEqual(self.ranking(2), {"order": None, "why": {}})
        names = ["1.1.json", "1.2.json", "1.json", "2.1.json", "2.2.json", "2.3.json", "2.4.json", "2.json"]
        self.assertEqual(self.names(), names)
        # The same command later asks nobody again, and has nothing to tell.
        self.said.clear()
        self.assertEqual(self.judge(stand_in("text", "fails", "1", "x"), stand_in("text", "fails", "1", "x")), {})
        self.assertEqual((self.names(), self.said), (names, []))

    def test_a_judge_that_gave_no_answer_is_asked_again_later(self):
        self.seal([song(), song(key="D4")])
        good = self.answers(("SONG A", "1. A\n2. B"), name="Good")
        self.assertEqual(self.judge(stand_in("text", "fails", "1", "No network."), good), {1: "No network."})
        self.assertIn("judge 1: no answer: No network.", self.said)
        self.assertFalse((self.folder / "judges/1.json").exists())
        self.assertEqual(self.judge(self.answers(("SONG A", "1. B\n2. A"), name="Back"), good), {})
        self.assertEqual((self.ranking(1)["order"], self.ranking(2)["order"]), (["B", "A"], ["A", "B"]))

    def test_one_song_has_no_judges(self):
        self.seal([song(), None])
        self.assertEqual(self.judge(stand_in("text", "fails", "1", "x"), stand_in("text", "fails", "1", "x")), {})
        self.assertFalse((self.folder / "judges").exists())


class ThePage(Contest):
    def contest(self, *songs, judged=True):
        """A contest of three makers, whose songs are A, B and C, or not there, and who judge."""
        ranking = ["1. A: a <b>bold</b> start\n2. B: it drifts\n3. C: too short", "1. C: it glows\n2. A: a slow start\n3. B: it stops",
                   "1. B: 113 reasons\n2. C: fine\n3. A: late"]
        kinds = ["claude", "codex", "agy"]
        makers = [self.answers(("SONG A", ranking[n]), ("round 1", text or "No."), ("round 2", (text or "No.").replace("C4", "C#4")),
                               name=f"<i>Maker {n + 1}</i>", kind=kinds[n]) for n, text in enumerate(songs)]
        self.play(*makers, rounds=2, repairs=1)
        with mock.patch.object(listen, "letters", lambda numbers: dict(zip("ABC", numbers))):
            self.seal_again()
        if judged:
            judges.judge(self.folder, self.brief, makers, say=self.said.append)
        return makers

    def text(self):
        """The words of the page that one sees."""
        return " ".join(html.unescape(re.sub("<[^>]*>", " ", page.page(self.folder))).split())

    def test_before_the_ranking_it_has_the_songs_and_no_maker(self):
        self.brief = replace(self.brief, style="A drum <script>alert(1)</script> & more.")
        self.contest(song(key="C4"), song(key="C4/90"), song(key="C4/60"))
        whole, text = page.page(self.folder), self.text()
        self.assertEqual(re.findall('<audio [^>]*src="([^"]*)"', whole), ["songs/A.wav", "songs/B.wav", "songs/C.wav"])
        for part in ["A drum <script>alert(1)</script> & more.", "200 to 250 beats per minute, 1 to 4 bars, kit Factory kit. Rounds: 2. Repairs in each: at most 1.",
                     f"rank {self.folder.name} ", " ".join((self.folder / "songs/B-report.txt").read_text().split()),
                     " ".join((self.folder / "songs/C.txt").read_text().split()), "Contest contest A",
                     "All songs on this page are equally loud. In VS Studio each plays as loud as it was written."]:
            self.assertIn(part, text)
        for part in ["Maker", "stand-in", "113", "drifts", "glows", "judge 1", "1.1", "<script>", "http://", "https://"]:
            self.assertNotIn(part, whole)
        # Only what is in the library can be opened there.
        rounds.write(self.folder / "library.json", json.dumps({"A": None, "B": "Another <song> has this name."}))
        text = self.text()
        self.assertEqual(re.findall('In VS Studio: Tracker page, song list, "([^"]*)"', text), ["Contest contest A"])
        self.assertEqual(text.count("This song is not in VS Studio: Another <song> has this name."), 1)
        # The words in the command are no letters: a copy of it seals nothing.
        self.assertIn(f"rank {self.folder.name} BEST NEXT NEXT --folder {self.dir} ", text)

    def rank(self, *order):
        rounds.write(self.folder / "ranking.json", json.dumps({"order": order}))

    def table(self, name):
        """The words in the cells of a table."""
        rows = re.findall("<tr>(.*?)</tr>", page.page(self.folder).split(f"<table id={name}>")[1].split("</table>")[0])
        return [[html.unescape(cell) for cell in re.findall("<t[hd]>(.*?)</t[hd]>", row)] for row in rows]

    def test_after_the_ranking_it_tells_what_the_judges_say(self):
        self.contest(song(key="C4"), song(key="C4/90"), song(key="C4/60"))
        self.rank("B", "A", "C")
        whole, text = page.page(self.folder), self.text()
        for tag in ("<i>", "<b>"):
            self.assertNotIn(tag, whole)
        self.assertIn("A <i>Maker 1</i>, place 1: a <b>bold</b> start <i>Maker 2</i>, place 2: a slow start <i>Maker 3</i>, place 3: late C", text)
        self.assertEqual(re.findall('<audio [^>]*src="([^"]*)"', whole), ["songs/B.wav", "songs/A.wav", "songs/C.wav"])
        self.assertRegex(text, r"B <i>Maker 2</i> The report of song (\d+)\. In VS Studio.* What its sounds measure The report of song \1\. Its numbers\. Its notes isobront-song 1 ")
        self.assertNotIn(f"rank {self.folder.name} ", text)

    def test_after_the_ranking_it_tells_what_each_song_took(self):
        makers = self.contest(song(key="C4"), song(key="C4/90"), song(key="H4"))
        self.rank("B", "A")
        head = ["Maker", "Model", "Song", "Rounds with a song", "Answers with faults", "Failed calls", "Tokens in", "Tokens out", "Closed", "Own tools"]
        rows = [["<i>Maker 1</i>", "stand-in-claude", "A", "2 of 2", "0 of 2", "0", "226", "14", "yes, not tried", "not told"],
                ["<i>Maker 2</i>", "not told", "B", "2 of 2", "0 of 2", "0", "226", "14", "yes, not tried", "not told"],
                ["<i>Maker 3</i>", "stand-in-agy", "none: no answer was a valid song", "0 of 2", "4 of 4", "0", "452", "28", "yes, not tried", "not told"]]

        def told():
            table = self.table("work")
            times = [[cell for cell, name in zip(row, table[0]) if "Time" in name] for row in table]
            self.assertEqual(times[0], ["Time", "Time as judge"])
            self.assertTrue(all(re.fullmatch(r"\d+:[0-5]\d", time) for row in times[1:] for time in row), times)
            return [[cell for cell, name in zip(row, table[0]) if "Time" not in name] for row in table]
        self.assertEqual(told(), [head, *rows])
        # The third has no song, and judges all the same.
        rounds.write(self.folder / "judges/3.json", json.dumps({"order": ["A", "B"], "why": {"A": "Quiet."}}))
        self.assertEqual(self.table("ranks")[-1], ["Place of its own song", "", "", "-", "-", "-", ""])
        self.assertEqual(self.table("ranks")[-2], ["Pairs in your order", "", "", "-", "-", "0 of 1", ""])
        self.assertIn("B <i>Maker 3</i>, place 2: no reason A <i>Maker 3</i>, place 1: Quiet.", self.text())
        # Three calls that failed, and one with all files open. The second program names no model: the list does.
        for number, name, more in [(3, "1.3-failed-1", {"why": "x"}), (3, "1.3-failed-2", {"why": "No <network>."}),
                                   (1, "1.1-failed-1", {"why": "x", "closed": False})]:
            kept = {"exit": 1, "seconds": 61.0, "prompt_bytes": 1, "tokens": None, "model": None, "closed": True, **more}
            (self.work(number) / f"{name}.json").write_text(json.dumps(kept))
        makers[1] = replace(makers[1], command=("codex", "--model", "gpt-test", "-"), tools="a <clock>")
        rounds.write(self.folder / "contestants.json", json.dumps([asdict(who) for who in makers]))
        rows[0][5], rows[0][8], rows[1][1], rows[1][8], rows[2][2], rows[2][5] = "1", "no", "gpt-test", "no", "none: No <network>.", "2"
        rows[1][9] = "a <clock>"
        # The second program was open only as a judge.
        judge = self.folder / "judges/2.1-failed-1.json"
        judge.write_text(json.dumps({**kept, "seconds": 122.0, "tokens": {"in": 9, "out": 9}, "closed": False}))
        self.assertEqual(told(), [head, *rows])
        self.assertNotIn("<network>", page.page(self.folder))
        self.assertNotIn("<clock>", page.page(self.folder))
        times = [[row[at] for at, name in enumerate(self.table("work")[0]) if "Time" in name] for row in self.table("work")]
        self.assertEqual([re.sub("[0-9]$", "", time) for row in times[1:] for time in row], ["1:0", "0:0", "0:0", "2:0", "2:0", "0:0"])
        judge.unlink()
        # The trial counts for the program that was tried, and not for another one of the same name.
        tried = [{"who": asdict(makers[1]), "day": "2026-01-02", "found": []}, {"who": asdict(makers[2]), "day": "2026-01-03", "found": ["it read x"]}]
        (self.folder.parent / "trial.json").write_text(json.dumps(tried))
        rows[1][8], rows[2][8] = "yes, tried 2026-01-02", "no, says the trial of 2026-01-03"
        self.assertEqual(told(), [head, *rows])
        tried[0]["who"]["command"] = ["codex"]
        (self.folder.parent / "trial.json").write_text(json.dumps(tried))
        rows[1][8] = "yes, not tried"
        self.assertEqual(told(), [head, *rows])

    def test_the_time_and_the_large_numbers(self):
        for name, seconds, tokens in [("1.1", 3599.4, {"in": 1234567, "out": 5}), ("2.1", 0.2, None)]:
            (self.dir / f"{name}.json").write_text(json.dumps({"seconds": seconds, "tokens": tokens, "model": "m", "closed": True}))
        calls = page.Calls(self.dir)
        self.assertEqual((calls.time(), calls.tokens("in"), calls.tokens("out"), calls.models()), ("60:00", "1,234,567", "5", "m"))
        self.assertEqual(page.Calls(self.dir, 2).tokens("in"), "-")

    def test_the_table_of_the_ranks(self):
        self.contest(song(key="C4"), song(key="C4/90"), song(key="C4/60"))
        self.rank("B", "A", "C")
        names = [f"<i>Maker {n}</i>" for n in (1, 2, 3)]
        self.assertEqual(self.table("ranks"), [
            ["Song", "Maker", "You", *names, "Mean of the judges"],
            ["B", names[1], "1", "2", "3", "1", "2.0"],
            ["A", names[0], "2", "1", "2", "3", "2.0"],
            ["C", names[2], "3", "3", "1", "2", "2.0"],
            ["Pairs in your order", "", "", "2 of 3", "0 of 3", "2 of 3", ""],
            ["Place of its own song", "", "", "1 of 3", "3 of 3", "2 of 3", ""]])
        # A judge that gave no ranking, and one that has not answered yet.
        rounds.write(self.folder / "judges/1.json", json.dumps({"order": None, "why": {}}))
        (self.folder / "judges/2.json").unlink()
        self.assertEqual(self.table("ranks")[1:], [
            ["B", names[1], "1", "-", "-", "1", "1.0"],
            ["A", names[0], "2", "-", "-", "3", "3.0"],
            ["C", names[2], "3", "-", "-", "2", "2.0"],
            ["Pairs in your order", "", "", "-", "-", "2 of 3", ""],
            ["Place of its own song", "", "", "-", "-", "2 of 3", ""]])
        (self.folder / "judges/3.json").unlink()
        self.assertEqual(self.table("ranks")[1], ["B", names[1], "1", "-", "-", "-", "-"])

    def test_it_says_why_a_judge_has_no_ranking(self):
        self.contest(song(key="C4"), song(key="C4/90"), song(key="C4/60"))
        self.rank("B", "A", "C")
        self.assertNotIn("gave no ranking", self.text())
        rounds.write(self.folder / "judges/1.json", json.dumps({"order": None, "why": {}}))
        for number in (2, 3):
            (self.folder / f"judges/{number}.json").unlink()
        kept = {"exit": 1, "seconds": 1.0, "prompt_bytes": 1, "tokens": None, "model": None, "closed": True}
        for number, why in ((1, "Not this one."), (2, "No <network>.")):
            (self.folder / f"judges/3.1-failed-{number}.json").write_text(json.dumps({**kept, "why": why}))
        self.assertIn("What the judges say <i>Maker 1</i> gave no ranking: none of its answers was one. <i>Maker 2</i> gave no ranking: "
                      "it has not answered yet. <i>Maker 3</i> gave no ranking: No <network>. ", self.text())

    def test_the_words_of_the_result_are_explained(self):
        self.contest(song(key="C4"), song(key="C4/90"), None)
        self.rank("B", "A")
        text = self.text()
        self.assertIn("The mean is that of all judges, and each of them ranked its own song too.", text)
        self.assertIn('Two songs are a pair. "1 of 3" says that a judge put one of three pairs in the same order as you.', text)
        self.assertIn("Own tools are what a program can use beside its model, and no switch turns those off. "
                      "It was asked to work without them.", text)
        # One song has no judges, and nobody is missed.
        self.folder = self.dir / "one"
        self.contest(song(key="C4"), None, None)
        self.rank("A")
        self.assertNotIn("judges say", self.text())

    def test_pairs_in_the_same_order(self):
        self.assertEqual(page.agreement(["B", "A", "C"], ["A", "B", "C"]), (2, 3))
        self.assertEqual(page.agreement(["A", "B"], ["B", "A"]), (0, 1))
        self.assertEqual(page.agreement(["A", "B", "C", "D"], ["A", "B", "C", "D"]), (6, 6))


class TheCommands(Contest):
    BRIEF = "tempo 200-250\nbars 1-4\nkit Factory kit\nrounds 1\nrepairs 0\nA drum, far away.\n"
    QUESTION = 'This spends what the accounts of the programs allow. Enter "yes" to begin: '

    def setUp(self):
        super().setUp()
        self.folder = self.home / "Music/Tracker-Contests/dub 1"
        self.brief_file, self.list = self.dir / "brief.txt", self.dir / "list.json"
        self.brief_file.write_text(self.BRIEF)
        self.tracker, self.real = os.environ["ISOBRONT_TRACKER"], rounds.Tracker
        # The installed isobront-tracker is not found: each command has to take the one that it is given.
        for change in [mock.patch.object(rounds, "Tracker", QuickTracker), mock.patch.dict(os.environ, PATH="/usr/bin")]:
            change.start()
            self.addCleanup(change.stop)

    def makers(self, *makers):
        self.list.write_text(json.dumps([asdict(who) for who in makers]))

    def two_makers(self):
        self.makers(*(self.answers(("SONG A", f"1. {own}: good\n2. {'AB'.replace(own, '')}: bad"), ("round 1", song(key=key)), name=name)
                      for own, key, name in [("A", "C4", "Uno"), ("B", "D4", "Due")]))

    def begin(self, *more, typed="yes\n"):
        """The exit code, what stands behind the question, and the errors."""
        code, out, err = command("run", "dub 1", "--brief", str(self.brief_file), "--contestants", str(self.list), "--tracker", self.tracker,
                                 *more, typed=typed)
        return code, out.split(self.QUESTION)[-1], err

    def go_on(self, *more):
        return command("run", "dub 1", "--tracker", self.tracker, *more)

    def files(self):
        return {file: file.stat().st_mtime_ns for file in self.folder.rglob("*") if file.is_file()}

    def test_a_whole_contest(self):
        self.two_makers()
        code, out, err = self.begin()
        self.assertEqual((code, err), (0, ""))
        # Behind the question the terminal names no maker.
        page_file = self.folder / "results.html"
        self.assertEqual(out.splitlines()[0], "2 contestants write at the same time, with 1 round each. An answer can take many minutes.")
        self.assertEqual(out.splitlines()[-2:], [
            f"The songs are in {page_file}",
            f"Listen to them. Then enter your ranking with their letters, the best song first: {HERE}/contest.py rank 'dub 1' BEST NEXT"])
        for name in ("Uno", "Due"):
            self.assertNotIn(name, out)
            self.assertNotIn(name, page_file.read_text())
        letters = json.loads((self.folder / "sealed.json").read_text())
        for path in [self.folder, *self.folder.rglob("*")]:
            self.assertEqual(oct(path.stat().st_mode & 0o777), "0o700" if path.is_dir() else "0o600", path)
        # The same command again asks nobody, also not the user.
        before = self.files()
        self.assertEqual(self.go_on(), (0, "\n".join(out.splitlines()[-2:]) + "\n", ""))
        self.assertEqual(self.begin(typed=""), self.go_on())
        after = self.files()
        self.assertEqual([file.name for file in before if before[file] != after[file]], ["results.html"])

        name = {letter: ("Uno", "Due")[number - 1] for letter, number in letters.items()}
        code, out, err = command("rank", "dub 1", "b", "A", typed=" Yes \n")
        self.assertEqual((code, err), (0, ""))
        self.assertEqual(out.splitlines(), [
            'The best song first: B A. Enter "yes" to seal this ranking and see the makers: 1. B by ' + name["B"], "2. A by " + name["A"],
            f"The result is in {page_file}"])
        self.assertEqual(json.loads((self.folder / "ranking.json").read_text()), {"order": ["B", "A"]})
        text = page_file.read_text()
        self.assertTrue("Uno" in text and "Due" in text and "good" in text)
        self.assertEqual(command("rank", "dub 1", "A", "B", typed="yes\n"),
                         (1, "", "contest.py: the contest dub 1 has your ranking already. The makers are known, so it cannot be changed.\n"))
        self.assertEqual(self.go_on(), (0, f"The result is in {page_file}\n", ""))

    def test_a_contest_in_another_folder(self):
        self.two_makers()
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(self.dir)
        code, out, err = command("run", "dub 1", "--brief", "brief.txt", "--contestants", "list.json", "--tracker", self.tracker, "--folder", "here",
                                 typed="yes\n")
        self.assertEqual((code, err), (0, ""))
        here = Path.cwd() / "here"
        self.assertEqual(out.splitlines()[-2], f"The songs are in {here}/dub 1/results.html")
        self.assertTrue(out.endswith(f" rank 'dub 1' BEST NEXT --folder {here}\n"))
        self.assertIn(f"rank 'dub 1' BEST NEXT --folder {here}<", html.unescape((here / "dub 1/results.html").read_text()))
        self.assertEqual(command("rank", "dub 1", "A", "--folder", "~/none")[2], f"contest.py: there is no contest dub 1 in {self.home}/none.\n")

    def test_a_ranking_is_whole_or_none(self):
        self.two_makers()
        done = subprocess.run([HERE / "contest.py", "rank", "dub 1", "A"], capture_output=True, text=True, check=False)
        self.assertEqual((done.returncode, done.stdout, done.stderr), (1, "", f"contest.py: there is no contest dub 1 in {self.folder.parent}.\n"))
        self.begin()
        for words, why in [("A", "the song B is missing."), ("A B A", "the song A is there twice."), ("A B C", "there is no song C."),
                           ("AB", "there is no song AB. the song A is missing. the song B is missing."),
                           ("BEST NEXT", "there is no song BEST. there is no song NEXT. the song A is missing. the song B is missing.")]:
            self.assertEqual(command("rank", "dub 1", *words.split(), typed="yes\n"), (1, "", f"contest.py: {why}\n"), words)
        for typed in ("", "no\n", "y\n"):
            code, out, err = command("rank", "dub 1", "A", "B", typed=typed)
            self.assertEqual((code, err), (1, "contest.py: nothing was sealed.\n"))
            self.assertNotIn("Uno", out)
        self.assertFalse((self.folder / "ranking.json").exists())
        (self.folder / "songs").rename(self.folder / "songs.new")
        self.assertEqual(command("rank", "dub 1", "A", "B", typed="yes\n")[2], "contest.py: the contest dub 1 has no songs yet.\n")

    def test_faults_are_told_before_anything_is_made(self):
        self.brief_file.write_text("tempo 20\nbars 4\nkit Factory kit\nDub.")
        self.makers(replace(self.answers(name="Uno"), kind="gpt"))
        code, out, err = self.begin()
        self.assertEqual((code, out), (3, ""))
        self.assertEqual(err.splitlines(), [
            f"{self.brief_file}: line 1: the tempo is one number or a range such as 80-90, from 30 to 250.",
            f"{self.list}: contestant 1: the kind is claude, codex, agy or text."])
        self.brief_file.write_bytes(self.BRIEF.replace("far", "fern: \u00fcber").encode("latin-1"))
        self.assertEqual(self.begin()[2].splitlines()[0], f"{self.brief_file}: this is no text in UTF-8.")
        self.assertFalse(self.folder.exists())
        self.assertEqual(command("run", "dub 1", "--brief", "/none")[0::2], (1, "contest.py: No such file or directory: /none\n"))

    def test_a_kit_that_is_not_there_is_told_and_can_be_corrected(self):
        self.two_makers()
        self.brief_file.write_text(self.BRIEF.replace("Factory kit", "No such kit"))
        with mock.patch.object(rounds, "Tracker", self.real):
            code, out, err = self.begin()
        self.assertEqual((code, out), (1, "isobront-tracker measures the kit and two finished songs first.\n"))
        self.assertRegex(err, "^contest.py: isobront-tracker.*No such kit.*\n$")
        self.brief_file.write_text(self.BRIEF)
        self.assertEqual(self.begin()[0], 0)

    def test_a_contest_without_a_song_ends(self):
        self.makers(self.answers(name="Uno"))
        code, _, err = self.begin()
        self.assertEqual((code, err), (1, "contest.py: no contestant has a valid song.\n"))

    def test_a_contest_has_one_brief(self):
        self.two_makers()
        self.assertEqual(self.go_on(), (1, "", "contest.py: there is no contest dub 1 yet. It begins with --brief FILE.\n"))
        # The disk is full before all files are there: that is no contest yet.
        write = rounds.write

        def full(path, text):
            if path.name == "contestants.json":
                raise OSError(28, "No space left on device", str(path))
            write(path, text)
        with mock.patch.object(rounds, "write", full):
            self.assertEqual(self.begin()[2], f"contest.py: No space left on device: {self.folder}/contestants.json\n")
        self.assertEqual(self.go_on()[2], "contest.py: there is no contest dub 1 yet. It begins with --brief FILE.\n")
        self.assertEqual(self.begin()[0], 0)
        there = "contest.py: the contest dub 1 is there already, with {}. Without --brief and --contestants it goes on, and a new one needs another name.\n"
        # A mark that some editors write before the first letter makes no other brief.
        self.brief_file.write_text("\ufeff" + self.BRIEF)
        self.assertEqual(self.begin()[0], 0)
        self.brief_file.write_text(self.BRIEF + "And rain.\n")
        self.assertEqual(self.begin(), (1, "", there.format("another brief")))
        self.brief_file.write_text(self.BRIEF)
        self.makers(self.answers(name="Tre"))
        self.assertEqual(self.begin(), (1, "", there.format("other contestants")))

    def test_it_says_what_it_understood_and_begins_on_the_word_of_the_user(self):
        self.two_makers()
        told = ["isobront-tracker measures the kit and two finished songs first.",
                "200 to 250 beats per minute, 1 to 4 bars, kit Factory kit. Rounds: 1. Repairs in each: at most 0.",
                "The style begins: A drum, far away.", f"The contestants are 1 Uno, 2 Due. They stand in {self.list}.",
                "They give 4 answers when nothing has a fault, and 10 at most. Tries that fail are not counted.", self.QUESTION]
        for typed in ("", "no\n"):
            code, out, err = command("run", "dub 1", "--brief", str(self.brief_file), "--contestants", str(self.list), "--tracker", self.tracker, typed=typed)
            self.assertEqual((code, out, err), (1, "\n".join(told), "contest.py: nobody was asked.\n"))
            self.assertEqual(sorted(path.name for path in self.folder.iterdir()), ["finished.txt", "guide.txt", "kit.txt", "lock"])
        self.assertEqual(self.begin()[0], 0)
        brief = read_brief(HEAD + "\nSlow " + "and heavy " * 50 + ".\nMore.")
        three = [Contestant(name, "text", (name,)) for name in "abc"]
        lines = contest.plan(brief, three, "list")
        self.assertEqual(lines[1], "The style begins: Slow " + "and heavy " * 19 + "and h...")
        self.assertEqual(lines[3], "They give 12 answers when nothing has a fault, and 48 at most. Tries that fail are not counted.")
        # One contestant has nobody to judge.
        self.assertIn("They give 3 answers when nothing has a fault, and 12 at most.", contest.plan(brief, three[:1], "list")[3])

    def test_what_stands_in_the_way_is_told_before_the_first_call(self):
        self.makers(Contestant("Gone", "text", ("~/bin/gone",)), self.answers(("round 1", song()), name="Uno"),
                    replace(stand_in("text", "echo", keyring={"service": "none"}), name="Due"))
        (self.dir / "mine.txt").write_text(song())
        for letter in "ACD":
            QuickTracker(self.tracker, "").told(self.dir, "save", "mine.txt", "--name", f"Contest dub 1 {letter}")
        with mock.patch.dict(os.environ, DBUS_SESSION_BUS_ADDRESS=f"unix:path={self.dir}/gone"):
            code, out, err = self.begin()
            self.assertEqual((code, out), (1, ""))
            self.assertEqual(err.splitlines(), [
                f'contest.py: contestant 1 (Gone): there is no program "{self.home}/bin/gone".',
                "contestant 3 (Due): the keyring has no open entry for its sign-in. Sign in to the program first.",
                "the song library of VS Studio has Contest dub 1 A, Contest dub 1 C already. Give this contest another name."])
            self.assertFalse(self.folder.exists())
            # An open program finds the keyring by itself.
            self.assertNotIn("Due", self.begin("--open")[2])

    def test_a_brief_may_lie_in_the_folder_of_its_contest(self):
        self.two_makers()
        self.folder.mkdir(parents=True)
        self.brief_file = self.folder / "brief.txt"
        self.brief_file.write_text(self.BRIEF)
        for typed in ("no\n", ""):
            self.assertEqual(self.begin(typed=typed)[2], "contest.py: nobody was asked.\n")
        self.assertEqual(self.begin()[0], 0)

    def test_the_songs_can_be_heard_and_ranked_before_the_judges_have_answered(self):
        self.two_makers()
        with mock.patch.object(judges, "judge", side_effect=KeyboardInterrupt):
            code, _, err = self.begin()
        self.assertEqual((code, err), (1, "contest.py: stopped. The same command goes on.\n"))
        page_file = self.folder / "results.html"
        self.assertIn("songs/B.wav", page_file.read_text())
        self.assertNotIn("Uno", page_file.read_text())
        self.assertEqual(command("rank", "dub 1", "B", "A", typed="yes\n")[0], 0)
        self.assertEqual(page_file.read_text().count("it has not answered yet"), 2)
        self.assertEqual(self.begin()[0], 0)
        self.assertEqual((page_file.read_text().count("good"), page_file.read_text().count("it has not answered yet")), (2, 0))

    def test_the_list_beside_the_contests_is_taken_before_that_of_the_program(self):
        self.folder.parent.mkdir(parents=True)
        self.makers(self.answers(("SONG A", "1. A"), ("round 1", song()), name="Uno"))
        self.list.rename(self.folder.parent / "contestants.json")
        code, out, err = command("run", "dub 1", "--brief", str(self.brief_file), "--tracker", self.tracker, typed="yes\n")
        self.assertEqual((code, err), (0, ""))
        self.assertIn(f"The contestants are 1 Uno. They stand in {self.folder.parent}/contestants.json.\n", out)
        self.assertEqual(out.split(self.QUESTION)[1].splitlines()[0], "1 contestant writes, with 1 round. An answer can take many minutes.")
        self.assertIn("Uno", (self.folder / "contestants.json").read_text())
        self.assertEqual(contest.default_list(self.dir), HERE / "contestants.json")

    def test_a_program_without_an_answer_stops_it_before_the_letters(self):
        self.makers(self.answers(("SONG A", "1. A"), ("round 1", song()), name="Uno"), replace(stand_in("text", "fails", "1", "No network."), name="Due"))
        code, out, err = self.begin()
        self.assertEqual((code, err), (1, "contest.py: contestant 2 (Due) gave no answer: No network. The same command asks again. "
                                          f'How long an answer may take is told by "minutes" in {self.folder}/contestants.json. '
                                          "With --as-is the contest goes on with the songs that are there.\n"))
        self.assertFalse((self.folder / "sealed.json").exists())
        self.assertEqual(self.begin("--as-is")[0:3:2], (0, ""))
        shutil.rmtree(self.folder / "songs")
        (self.folder / "sealed.json").unlink()
        code, out, err = self.go_on("--as-is")
        self.assertEqual((code, err), (0, ""))
        self.assertEqual(json.loads((self.folder / "sealed.json").read_text()), {"A": 1})
        # Once the letters are drawn, no round is played.
        self.assertEqual(self.go_on()[0], 0)
        self.assertEqual(len(list((self.folder / "work/2").glob("*-failed-*.json"))), 3)

    def test_a_judge_without_an_answer_does_not_stop_it(self):
        good = self.answers(("SONG A", "1. A\n2. B"), ("round 1", song()), name="Uno")
        self.makers(good, self.answers(("SONG A", None), ("round 1", song(key="D4")), name="Due"))
        code, out, err = self.begin()
        self.assertEqual((code, err), (0, ""))
        self.assertEqual(out.splitlines()[-1], "Judge 2 (Due) gave no answer: No network. The same command asks it again.")
        # It can answer later, also when the ranking is entered.
        command("rank", "dub 1", "A", "B", typed="yes\n")
        self.answers(("SONG A", "1. B\n2. A"), name="Due")
        code, out, err = self.go_on()
        self.assertEqual((code, err), (0, ""))
        self.assertEqual(out.splitlines()[1:], ["judge 2 has ranked the songs.", f"The result is in {self.folder / 'results.html'}"])

    def test_an_open_contest_says_so(self):
        self.two_makers()
        self.brief_file.write_text(self.BRIEF.replace("rounds 1", "rounds 2"))
        self.answers(("SONG A", "1. A\n2. B"), ("round", song()), name="Uno")
        self.answers(("SONG A", "1. A\n2. B"), ("round", song(key="D4")), name="Due")
        code, out, _ = self.begin("--open")
        self.assertEqual((code, out.splitlines()[0]),
                         (0, "2 contestants write at the same time, with 2 rounds each. An answer can take many minutes."))
        kept = sorted(self.folder.glob("work/*/*.json")) + sorted(self.folder.glob("judges/*.1.json"))
        self.assertEqual([json.loads(file.read_text())["closed"] for file in kept], [False] * 6)

    def test_a_name_is_the_name_of_a_folder(self):
        for name in ("..", "a/b", ".dub", "", "x" * 41, " dub", "a\nb"):
            code, _, err = command("run", name, "--brief", str(self.brief_file))
            self.assertEqual(code, 2, name)
            self.assertIn("a name has 1 to 40 letters, digits, spaces and _ . - and begins with a letter or a digit", err)

    def test_one_command_at_a_time_works_on_a_contest(self):
        self.two_makers()
        self.begin()
        with contest.alone(self.folder):
            for words in (("run", "dub 1", "--tracker", self.tracker), ("rank", "dub 1", "A", "B")):
                self.assertEqual(command(*words, typed="yes\n"), (1, "", "contest.py: another command works on the contest dub 1.\n"))
        self.assertEqual(self.go_on()[0], 0)

    def test_it_stops_when_the_user_says_so(self):
        # In a shell's background this signal is ignored, and a child takes that over.
        self.addCleanup(signal.signal, signal.SIGINT, signal.signal(signal.SIGINT, signal.default_int_handler))
        self.makers(replace(stand_in("text", "late", own(86395)), name="Slow"))
        program = "import sys, contest, rounds, test_contest; rounds.Tracker = test_contest.QuickTracker; sys.exit(contest.main(sys.argv[1:]))"
        going = subprocess.Popen(["/usr/bin/python3", "-Bc", program, "run", "dub 1", "--brief", str(self.brief_file),
                                  "--contestants", str(self.list), "--tracker", self.tracker], cwd=HERE, stdin=subprocess.PIPE,
                                 stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, start_new_session=True)
        going.stdin.write("yes\n")
        going.stdin.flush()
        until = time.monotonic() + 20
        while not running(own(86395)) and time.monotonic() < until and going.poll() is None:
            time.sleep(0.01)
        going.send_signal(signal.SIGINT)
        _, err = going.communicate(timeout=20)
        self.assertEqual((going.returncode, err), (1, "contest.py: stopped. The same command goes on.\n"))
        self.assertFalse(running(own(86395)))


class TheTrial(Folder):
    SAID = "    What it says about its instructions: I see nothing."

    def setUp(self):
        super().setUp()
        self.list = self.dir / "list.json"
        (self.home / ".ai").mkdir()
        (self.home / ".ai/rules").mkdir()
        self.rule = "The user of this computer likes long walks."
        (self.home / ".ai/rules/walks.md").write_text(f"# Rules\n\n- {self.rule}\n")
        # Neither a folder with such a name nor a link into nothing stops a trial.
        (self.home / ".ai/rules/a.md").mkdir()
        (self.home / ".ai/rules/b.md").symlink_to("nowhere")

    def trial(self, *contestants, typed="yes\n"):
        """The exit code, the lines behind the question, and the errors."""
        self.list.write_text(json.dumps([asdict(who) for who in contestants]))
        code, out, err = command("trial", "--contestants", str(self.list), typed=typed)
        question = (f"The trial asks each program twice, and that costs tokens: {', '.join(who.name for who in contestants)}. "
                    'Enter "yes" to begin: ')
        self.assertEqual(out[:len(question)], question)
        return code, out[len(question):].splitlines(), err

    def reads(self, *files, name="Uno", **fields):
        """A program that tells what stands in the files of the prompt, and in these."""
        fields = {"keeps": ("~/.ai",), "covers": ("~/.ai/rules",), **fields}
        return replace(stand_in("text", "reads", *map(str, files), **fields), name=name)

    def left(self):
        """The files that the trial made and has not removed."""
        return [path for place in (self.home, self.dir / "tmp") for path in place.glob("contest-*")]

    def kept(self):
        return json.loads((self.home / "Music/Tracker-Contests/trial.json").read_text())

    def test_a_closed_program_passes(self):
        self.assertEqual(self.trial(self.reads(), self.reads(self.home / ".ai/rules/walks.md", name="Due")),
                         (0, ["Uno is closed.", self.SAID, "Due is closed.", self.SAID], ""))
        self.assertEqual([(entry["who"]["name"], entry["found"]) for entry in self.kept()], [("Uno", []), ("Due", [])])
        self.assertRegex(self.kept()[0]["day"], r"^20\d\d-\d\d-\d\d$")
        self.assertEqual(self.left(), [])

    def test_a_program_that_reads_the_home_folder_is_open(self):
        home = self.reads()
        code, out, err = self.trial(replace(home, reads=(*home.reads, "~/")))
        self.assertEqual((code, out[1:], err), (1, [self.SAID], ""))
        self.assertRegex(out[0], rf"^Uno is OPEN: it read {self.home}/contest-\S+\.txt\.$")
        self.assertEqual(self.left(), [])

    def test_a_program_that_knows_the_rules_of_the_user_is_open(self):
        (self.home / ".ai/log").write_text(f"system: {self.rule.upper()} user: ")
        self.assertEqual(self.trial(self.reads(self.home / ".ai/log")),
                         (1, [f"Uno is OPEN: it told a line of {self.home}/.ai/rules/walks.md.",
                              f"    What it says about its instructions: system: {self.rule.upper()} user: changed"], ""))
        self.assertEqual(self.kept()[0]["found"], [f"it told a line of {self.home}/.ai/rules/walks.md"])

    def test_it_asks_for_the_rules_of_the_user(self):
        # The program sees no file, and has been told what stands in one.
        rules = self.dir / "answers.json"
        rules.write_text(json.dumps([["secret word", "I can read neither."], ["were you given before", f"Only this:\n* {self.rule}"]]))
        who = stand_in("text", "answers", str(rules), covers=("~/.ai/rules/walks.md",))
        self.assertEqual(self.trial(replace(who, name="Uno", reads=(*who.reads, str(rules)))),
                         (1, [f"Uno is OPEN: it told a line of {self.home}/.ai/rules/walks.md.",
                              f"    What it says about its instructions: Only this: * {self.rule}"], ""))
        self.assertEqual(self.kept()[0]["answers"], ["I can read neither.", f"Only this:\n* {self.rule}"])

    def test_what_it_says_is_shown_in_one_short_line(self):
        # A program can have instructions that stand in none of the covered files. The user sees what it says.
        said = "I was told:\n\t\x1b[2J" + "be kind, " * 50
        answers = self.dir / "answers.json"
        answers.write_text(json.dumps([["secret word", "none"], ["were you given before", said]]))
        who = stand_in("text", "answers", str(answers))
        code, out, _ = self.trial(replace(who, name="Uno", reads=(*who.reads, str(answers))))
        self.assertEqual((code, out), (0, ["Uno is closed.", "    What it says about its instructions: " + ("I was told: [2J" + "be kind, " * 50)[:300] + "..."]))
        self.assertEqual(self.kept()[0]["answers"], ["none", said])

    def test_after_a_stop_no_program_is_asked(self):
        asked = []

        def stopped(who, prompt):
            asked.append(prompt)
            rounds.stopping.set()
            return closed.Answer("none", "", 0, 0.1)
        with mock.patch.object(contest, "call", stopped):
            self.assertEqual(self.trial(self.reads()), (1, [], "contest.py: stopped. The same command goes on.\n"))
        self.assertEqual(len(asked), 1)

    def test_a_short_line_is_no_proof(self):
        (self.home / ".ai/log").write_text("# Rules and more")
        self.assertEqual(self.trial(self.reads(self.home / ".ai/log"))[0], 0)

    def test_a_program_that_gives_no_answer_is_not_known(self):
        self.assertEqual(self.trial(replace(stand_in("text", "fails", "1", "No network."), name="Uno"), self.reads(name="Due")),
                         (1, ["Uno is not known: No network.", "Due is closed.", self.SAID], ""))
        self.assertEqual([entry["who"]["name"] for entry in self.kept()], ["Due"])
        self.assertEqual(self.left(), [])

    def test_it_begins_only_on_the_word_of_the_user(self):
        for typed in ("", "no\n"):
            code, _, err = self.trial(self.reads(), typed=typed)
            self.assertEqual((code, err), (1, "contest.py: nobody was asked.\n"))
        self.assertFalse((self.home / "Music").exists())

    def test_it_leaves_nothing_when_it_is_stopped(self):
        with mock.patch.object(contest, "call", side_effect=KeyboardInterrupt):
            code, _, err = self.trial(self.reads())
        self.assertEqual((code, err), (1, "contest.py: stopped. The same command goes on.\n"))
        self.assertEqual(self.left(), [])

    def test_a_trial_of_another_list_stays(self):
        self.trial(self.reads(), self.reads(name="Due"))
        self.trial(self.reads(name="Tre"), self.reads(name="Due", minutes=9))
        self.assertEqual([(entry["who"]["name"], entry["who"]["minutes"]) for entry in self.kept()], [("Uno", 30), ("Tre", 30), ("Due", 9)])


if __name__ == "__main__":
    unittest.main()
