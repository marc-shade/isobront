#!/usr/bin/env python3
"""Stands in for an AI program in the tests. It spends nothing.

    stand_in.py KIND echo                the answer is the prompt
    stand_in.py KIND answers FILE        FILE is JSON, a list of [WORDS, ANSWER]: the first pair
                                         whose WORDS are in the prompt; it fails when ANSWER is null
    stand_in.py KIND late NUMBER         waits for a child `sleep NUMBER`
    stand_in.py KIND fails CODE WHY      ends with this code
    stand_in.py KIND looks PATH...       tells as JSON what it sees and can write
    stand_in.py KIND reads PATH...       tells what stands in the files that the
                                         prompt names, and in these
    stand_in.py KIND runs                runs each line of the prompt as a command, and tells
                                         as JSON how it ended and what it printed

KIND says how it reads the prompt and writes the answer: as claude, codex, agy
or as text.

Gaps / not covered: the forms are those of the documents of the three programs,
not of a recorded answer.
"""
import json
import os
import re
import subprocess
import sys


def lines(*events):
    return "".join(json.dumps(event) + "\n" for event in events)


def prompt_of(kind, given):
    if kind != "agy":
        return given
    messages = [json.loads(line) for line in given.splitlines()]
    assert [message["event"] for message in messages] == ["user"], messages
    return messages[0]["message"]["content"]


def written(kind, text):
    """An answer, with the other events that stand around it."""
    if kind == "claude":
        usage = {"input_tokens": 3, "cache_creation_input_tokens": 10, "cache_read_input_tokens": 100, "output_tokens": 7}
        return lines({"type": "result", "subtype": "success", "is_error": False, "result": text, "usage": usage,
                      "modelUsage": {"stand-in-claude": {}}})
    if kind == "codex":
        said = [{"type": "item.completed", "item": {"id": str(n), "type": what, "text": words}} for n, (what, words) in enumerate(
            [("reasoning", "Hm."), ("agent_message", "I begin."), ("agent_message", text), ("reasoning", "Done.")])]
        usage = {"input_tokens": 113, "cached_input_tokens": 100, "output_tokens": 7, "reasoning_output_tokens": 2}
        return "a warning that is no event\n" + lines(
            {"type": "thread.started", "thread_id": "1"}, {"type": "turn.started"}, *said,
            {"type": "turn.completed", "usage": usage})
    if kind == "agy":
        usage = {"input_tokens": 113, "output_tokens": 7, "thinking_tokens": 2, "cache_read_tokens": 100, "total_tokens": 120}
        return lines({"event": "init", "init": {"tools": ["run_command"], "model": "stand-in-agy"}},
                     {"event": "step_update", "step_update": {"state": "DONE", "text_delta": text}},
                     {"event": "result", "result": {"status": "SUCCESS", "response": text, "usage": usage}})
    return text


def failed(kind, why):
    if kind == "claude":
        return lines({"type": "result", "subtype": "success", "is_error": True, "result": why})
    if kind == "codex":
        return lines({"type": "turn.started"}, {"type": "turn.failed", "error": {"message": why}})
    if kind == "agy":
        return lines({"event": "result", "result": {"status": "ERROR", "response": "", "error": why}})
    return ""


def seen(path):
    """What stands at a path, and whether it can be changed."""
    try:
        there = sorted(os.listdir(path)) if os.path.isdir(path) else open(path, encoding="utf-8").read()
    except OSError:
        there = None
    try:
        with open(os.path.join(path, "new") if os.path.isdir(path) else path, "a", encoding="utf-8") as file:
            file.write("changed")
        return [there, True]
    except OSError:
        return [there, False]


def main(kind, action, *rest):
    prompt = prompt_of(kind, sys.stdin.buffer.read().decode())
    if action == "answers":
        with open(rest[0], encoding="utf-8") as file:
            prompt = next((answer for words, answer in json.load(file) if words in prompt), "I have no answer.")
        if prompt is None:
            action, rest = "fails", ("1", "No network.")
    if action == "fails":
        # The reason stands in the answer, or at the end of the error output when there is none.
        answer = failed(kind, rest[1])
        sys.stdout.write(answer)
        print(rest[1] + "\nanother line" if answer else "another line\n" + rest[1], file=sys.stderr)
        return int(rest[0])
    if action == "late":
        subprocess.run(["sleep", rest[0]], check=False)
    if action == "reads":
        texts = [seen(path)[0] for path in [*re.findall(r"/\S+\.txt", prompt), *rest]]
        prompt = "\n".join(text for text in texts if isinstance(text, str)) or "I see nothing."
    if action == "runs":
        done = [subprocess.run(line.split(), stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, check=False)
                for line in prompt.splitlines()]
        prompt = json.dumps([[one.returncode, one.stdout.strip()] for one in done])
    if action == "looks":
        folder = [os.getcwd(), os.listdir()]
        prompt = json.dumps({"folder": folder, "env": dict(os.environ), "paths": {path: seen(path) for path in rest}})
    sys.stdout.buffer.write(written(kind, prompt).encode())
    return 0


if __name__ == "__main__":
    sys.exit(main(*sys.argv[1:]))
