"""One call of an AI program, closed in a box: it gets the prompt and sees
nothing else of the user's.

In the box (bubblewrap) the program has the system to read, an empty folder to
work in, and an empty home folder with only those paths that the list of the
contestants names. It keeps the network, because its model is there.

Gaps / not covered: a program can tell its maker what it was sent, as always.
What it keeps beside its sign-in is as open to it as the sign-in itself, unless
the list covers it: `contest.py trial` looks for that.
"""
import json
import os
import shutil
import signal
import subprocess
import tempfile
import time
from dataclasses import dataclass

running = set()


@dataclass(frozen=True)
class Answer:
    """`text` is None when the call failed, and `why` tells the reason."""
    text: str | None
    raw: str
    exit: int | None
    seconds: float
    tokens: dict | None = None
    model: str | None = None
    why: str | None = None


def expand(path):
    return os.path.expanduser(path)


def covered(who):
    """What the box hides of the paths that it shows, also behind a link: the
    place in the box, and whether it is a folder."""
    for cover in who.covers:
        real = os.path.realpath(expand(cover))
        for path in map(expand, who.reads + who.keeps):
            base = os.path.realpath(path)
            if os.path.exists(real) and (real + os.sep).startswith(base + os.sep):
                yield path + real[len(base):], os.path.isdir(real)


def box(who, work, empty, closed):
    """The command that starts what follows it in the box."""
    start = ["bwrap", "--die-with-parent", "--new-session", "--unshare-pid"]
    if not closed:
        return [*start, "--dev-bind", "/", "/", "--proc", "/proc", "--chdir", work]
    start += ["--unshare-ipc", "--unshare-uts", "--ro-bind", "/usr", "/usr", "--ro-bind", "/etc", "/etc"]
    for name in ("/bin", "/sbin", "/lib", "/lib64"):
        if os.path.islink(name):
            start += ["--symlink", os.readlink(name), name]
        else:
            start += ["--ro-bind-try", name, name]
    start += ["--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp", "--tmpfs", "/run", "--tmpfs", "/home"]
    # /etc/resolv.conf can be a link into this folder.
    start += ["--ro-bind-try", "/run/systemd/resolve", "/run/systemd/resolve", "--dir", expand("~")]
    for option, paths in (("--ro-bind-try", who.reads), ("--bind-try", who.keeps)):
        for path in map(expand, paths):
            start += [option, path, path]
    for path, is_folder in covered(who):
        start += ["--tmpfs", path] if is_folder else ["--ro-bind", empty, path]
    return [*start, "--bind", work, "/work", "--chdir", "/work"]


def events(text):
    """The lines that are JSON objects. A program may write warnings between them."""
    for line in text.splitlines():
        try:
            event = json.loads(line)
        except ValueError:
            continue
        if isinstance(event, dict):
            yield event


def counted(usage, *names):
    if not usage:
        return None
    return {"in": sum(usage.get(name) or 0 for name in names), "out": usage.get("output_tokens") or 0}


def read_claude(out):
    for event in events(out):
        if event.get("type") == "result":
            usage = counted(event.get("usage"), "input_tokens", "cache_creation_input_tokens", "cache_read_input_tokens")
            models = ", ".join(event.get("modelUsage") or {}) or None
            if event.get("is_error") or event.get("subtype") != "success":
                return None, usage, models, event.get("result") or event.get("subtype")
            return event.get("result"), usage, models, None
    return None, None, None, None


def read_codex(out):
    text = usage = why = None
    for event in events(out):
        item = event.get("item") or {}
        if event.get("type") == "item.completed" and item.get("type") == "agent_message":
            text = item.get("text")
        elif event.get("type") == "turn.completed":
            usage = counted(event.get("usage"), "input_tokens")
        elif event.get("type") == "turn.failed":
            why = (event.get("error") or {}).get("message") or "its turn failed."
    return None if why else text, usage, None, why


def read_agy(out):
    model = None
    for event in events(out):
        model = (event.get("init") or {}).get("model") or model
        result = event.get("result")
        if event.get("event") == "result" and isinstance(result, dict):
            usage = counted(result.get("usage"), "input_tokens")
            if result.get("status") != "SUCCESS":
                return None, usage, model, result.get("error") or f'its turn ended with {result.get("status")}.'
            return result.get("response"), usage, model, None
    return None, None, model, None


READ = {"claude": read_claude, "codex": read_codex, "agy": read_agy, "text": lambda out: (out, None, None, None)}


def written(kind, prompt):
    """The prompt as the program takes it on its standard input."""
    if kind == "agy":
        return json.dumps({"event": "user", "message": {"content": prompt}}) + "\n"
    return prompt


def stop(process):
    try:
        os.killpg(process.pid, signal.SIGKILL)
    except ProcessLookupError:
        pass


def stop_all():
    for process in list(running):
        stop(process)


def last_line(text):
    return next((line.strip() for line in reversed(text.splitlines()) if line.strip()), None)


def call(who, prompt, closed=True):
    home = expand("~")
    path = f"{home}/.local/bin:/usr/bin"
    program = expand(who.command[0])
    if not shutil.which(program, path=path):
        return Answer(None, "", 127, 0.0, why=f'there is no program "{program}".')
    env = {"HOME": home, "PATH": path, "LANG": "C.UTF-8", "TERM": "dumb", **{name: expand(text) for name, text in who.env.items()}}
    with tempfile.TemporaryDirectory(prefix="contest-") as folder:
        work, empty = os.path.join(folder, "work"), os.path.join(folder, "empty")
        os.mkdir(work)
        open(empty, "w").close()
        command = [*box(who, work, empty, closed), "--", program, *who.command[1:]]
        began = time.monotonic()
        with subprocess.Popen(command, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                              start_new_session=True) as process:
            running.add(process)
            try:
                out, noise = process.communicate(written(who.kind, prompt).encode(), who.minutes * 60)
                code = process.returncode
            except subprocess.TimeoutExpired:
                stop(process)
                out, noise = process.communicate()
                code = None
            finally:
                running.discard(process)
        seconds = round(time.monotonic() - began, 1)
    out, noise = out.decode(errors="replace"), noise.decode(errors="replace")
    text, tokens, model, why = READ[who.kind](out)
    raw = out + (f"\n--- error output\n{noise}" if noise.strip() else "")
    if code is None:
        why = "it did not answer in time."
    elif code != 0:
        why = why or last_line(noise) or last_line(out) or f"it ended with code {code}."
    elif why is None and not (text or "").strip():
        why = "its answer is empty."
    return Answer(None if why else text, raw, code, seconds, tokens, model, why)
