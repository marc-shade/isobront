"""One call of an AI program, closed in a box: it gets the prompt and sees
nothing else of the user's.

In the box (bubblewrap) the program has the system to read, an empty folder to
work in, and an empty home folder with only those paths that the list of the
contestants names. It keeps the network, because its model is there. A program
whose sign-in is in the keyring of the desktop gets a bus with this one entry.

Gaps / not covered: a program can tell its maker what it was sent, as always.
It keeps those tools of its own that its command does not turn off. The field
`tools` of the list names them, and nothing here counts whether it used one.
What it keeps beside its sign-in is as open to it as the sign-in itself, unless
the list covers it: `contest.py trial` looks for that.
"""
import contextlib
import json
import os
import shutil
import signal
import subprocess
import tempfile
import threading
import time
from dataclasses import dataclass

KEYRING, ROOT = "org.freedesktop.secrets", "/org/freedesktop/secrets"

running = set()
# The user stopped the contest: no program starts any more.
stopping = threading.Event()


@dataclass(frozen=True)
class Answer:
    """`text` is None when the call failed, and `why` tells the reason. `exit` is
    None when the program was late, and 127 when it could not be called."""
    text: str | None
    raw: str
    exit: int | None
    seconds: float
    tokens: dict | None = None
    model: str | None = None
    why: str | None = None


def expand(path):
    return os.path.expanduser(path)


def minutes(number):
    return f"{number:g} minute{'' if number == 1 else 's'}"


def covered(who):
    """What the box hides of the paths that it shows, also behind a link: the
    place in the box, and whether it is a folder."""
    for cover in who.covers:
        real = os.path.realpath(expand(cover))
        for path in map(expand, who.reads + who.keeps):
            base = os.path.realpath(path)
            if os.path.exists(real) and (real + os.sep).startswith(base + os.sep):
                yield path + real[len(base):], os.path.isdir(real)


def bus_of_the_user():
    return os.environ.get("DBUS_SESSION_BUS_ADDRESS") or f"unix:path=/run/user/{os.getuid()}/bus"


def entry_with(marks):
    """Where the open entry with these marks is in the keyring, or None."""
    words = [word for mark in marks.items() for word in mark]
    asked = subprocess.run(["busctl", f"--address={bus_of_the_user()}", "--json=short", "call", KEYRING, ROOT,
                            "org.freedesktop.Secret.Service", "SearchItems", "a{ss}", str(len(marks)), *words],
                           stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, check=False)
    return next(iter(json.loads(asked.stdout)["data"][0]), None) if asked.returncode == 0 else None


@contextlib.contextmanager
def bus_with(entry, path):
    """A bus at this path that has the keyring alone, and of it what a program
    needs to read and to renew this one entry."""
    shelf = entry.rpartition("/")[0]
    calls = [("DBus.Properties.Get", ROOT), ("Secret.Service.OpenSession", ROOT), ("Secret.Service.Unlock", ROOT),
             ("Secret.Session.Close", f"{ROOT}/session/*"), ("Secret.Collection.SearchItems", shelf),
             ("Secret.Collection.CreateItem", shelf), ("Secret.Item.GetSecret", entry)]
    rules = [f"--call={KEYRING}=org.freedesktop.{call}@{where}" for call, where in calls]
    ours, theirs = os.pipe()
    with subprocess.Popen(["xdg-dbus-proxy", f"--fd={theirs}", bus_of_the_user(), path, "--filter", *rules],
                          pass_fds=[theirs]):
        os.close(theirs)
        # It writes when it is ready, and ends when nobody holds the other end of the pipe.
        os.read(ours, 1)
        try:
            yield path
        finally:
            os.close(ours)


def box(who, work, empty, closed, bus):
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
    if bus:
        start += ["--bind", bus, "/run/bus"]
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


def at(told, *names):
    """What stands in an answer behind these names. None when it is not there, or
    when the program has changed its form."""
    for name in names:
        told = told.get(name) if isinstance(told, dict) else None
    return told


def counted(usage, *names):
    """The tokens of an answer, or None when they are not told as numbers."""
    numbers = [at(usage, name) or 0 for name in (*names, "output_tokens")]
    if not usage or not isinstance(usage, dict) or any(type(number) is not int for number in numbers):
        return None
    return {"in": sum(numbers[:-1]), "out": numbers[-1]}


def read_claude(out):
    for event in events(out):
        if event.get("type") == "result":
            usage = counted(event.get("usage"), "input_tokens", "cache_creation_input_tokens", "cache_read_input_tokens")
            models = event.get("modelUsage")
            models = ", ".join(models) if isinstance(models, dict) else None
            if event.get("is_error") or event.get("subtype") != "success":
                return None, usage, models, event.get("result") or event.get("subtype")
            return event.get("result"), usage, models, None
    return None, None, None, None


def read_codex(out):
    text = usage = why = None
    for event in events(out):
        if event.get("type") == "item.completed" and at(event, "item", "type") == "agent_message":
            text = at(event, "item", "text")
        elif event.get("type") == "turn.completed":
            usage = counted(event.get("usage"), "input_tokens")
        elif event.get("type") == "turn.failed":
            why = event.get("error") or "its turn failed."
    return None if why else text, usage, None, why


def read_agy(out):
    model = None
    for event in events(out):
        model = at(event, "init", "model") or model
        result = event.get("result")
        if event.get("event") == "result" and isinstance(result, dict):
            usage = counted(result.get("usage"), "input_tokens")
            if result.get("status") != "SUCCESS":
                return None, usage, model, result.get("error") or f'its turn ended with {result.get("status")}.'
            return result.get("response"), usage, model, None
    return None, None, model, None


READ = {"claude": read_claude, "codex": read_codex, "agy": read_agy, "text": lambda out: (out, None, None, None)}


def read(kind, out):
    """The text of an answer, its tokens, its model, and why it is none. A form
    that is not known is a reason too, and nothing here is an error."""
    text, tokens, model, why = READ[kind](out)
    if text and not isinstance(text, str):
        text, why = None, "its answer has a form that this program does not know."
    why = at(why, "message") or why

    def whole(told):
        # Half of a letter, such as half an emoji, cannot be written into a file.
        return (told if isinstance(told, str) else json.dumps(told)).encode(errors="replace").decode() if told else None
    return whole(text), tokens, whole(model), whole(why)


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


def search_path():
    return f"{expand('~')}/.local/bin:/usr/bin"


def hindrance(who, closed=True):
    """Why this program cannot be called on this computer, or None. To look costs
    nothing."""
    has_entry = closed and who.keyring
    for needed in [expand(who.command[0]), "bwrap", *(["busctl", "xdg-dbus-proxy"] if has_entry else [])]:
        if not shutil.which(needed, path=search_path()):
            return f'there is no program "{needed}".'
    if has_entry and not entry_with(who.keyring):
        return "the keyring has no open entry for its sign-in. Sign in to the program first."
    return None


def call(who, prompt, closed=True):
    why = hindrance(who, closed)
    if why:
        return Answer(None, "", 127, 0.0, why=why)
    env = {"HOME": expand("~"), "PATH": search_path(), "LANG": "C.UTF-8", "TERM": "dumb",
           **{name: expand(text) for name, text in who.env.items()}}
    entry = entry_with(who.keyring) if closed and who.keyring else None
    if entry:
        env["DBUS_SESSION_BUS_ADDRESS"] = "unix:path=/run/bus"
    with (tempfile.TemporaryDirectory(prefix="contest-") as folder,
          bus_with(entry, os.path.join(folder, "bus")) if entry else contextlib.nullcontext() as bus):
        work, empty = os.path.join(folder, "work"), os.path.join(folder, "empty")
        os.mkdir(work)
        open(empty, "w").close()
        command = [*box(who, work, empty, closed, bus), "--", expand(who.command[0]), *who.command[1:]]
        began = time.monotonic()
        with subprocess.Popen(command, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                              start_new_session=True) as process:
            running.add(process)
            # `stop_all` comes after the flag. So it finds the program, or the flag is found here.
            if stopping.is_set():
                stop(process)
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
    text, tokens, model, why = read(who.kind, out)
    raw = out + (f"\n--- error output\n{noise}" if noise.strip() else "")
    if code is None:
        why = f"it did not answer in {minutes(who.minutes)}."
    elif code != 0:
        why = why or last_line(noise) or last_line(out) or f"it ended with code {code}."
    elif why is None and not (text or "").strip():
        why = "its answer is empty."
    return Answer(None if why else text, raw, code, seconds, tokens, model, why)
