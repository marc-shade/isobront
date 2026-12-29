"""Test the common score in a private Hatari disk with no physical MIDI ports."""

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
from contextlib import ExitStack
from pathlib import Path

from Xlib import display

from test_studio_hatari import Bench, stop, until
from tracker.scores import jungle, trip_hop

ROOT = Path(__file__).resolve().parent


def exercise(b, tty=None):
    b.point_at_program()
    b.control("hatari-event doubleclick")
    until(
        lambda: re.search(r'Pexec\(0, "(?:A:\\)?ISOBRONT\.PRG"', b.trace()), "GEM did not launch Isobront"
    )
    # Wait for the complete MIDI read before switching to wall-clock speed.
    until(
        lambda: bytes.fromhex("f0 41 10 00 0e 11 02 11 01 00 00 01 6b f7") in b.sent(),
        "Studio did not finish the mixer read",
        60,
    )
    b.control("hatari-option --fast-forward off")
    for point in ((4, 4), (634, 195), (0, 0)):
        b.move(*point)
    b.track_gem_pointer()

    def wait_score(name):
        def closed():
            tail = b.trace().partition(f'Fopen("{name}.MID"')[2]
            return "Fread(" in tail and "Fclose(" in tail

        until(closed, f"read {name}", 25)
        time.sleep(1.0)

    def save(slot):
        b.click(227, 40)
        until(lambda: f'Frename("SONG{slot}.TMP", "SONG{slot}.MID")' in b.trace(), f"save slot {slot}", 30)
        time.sleep(1.2)

    def remote(*args, status=0):
        command = [sys.executable, ROOT / "sidecart/control.py", "--tty", tty, *args]
        proc = subprocess.run(command, check=False, text=True, capture_output=True, timeout=32)
        assert proc.returncode == status, (args, proc.stdout, proc.stderr)
        return json.loads(proc.stdout)

    start = len(b.sent())
    if tty:
        assert remote("page", "tracker")["page"] == "Tracker"
        assert remote("key", "j")["prompt"] == "load-jungle"
        assert remote("confirm", "yes", "load-triphop", status=2)["prompt"] == "load-jungle"
        assert remote("confirm", "yes", "load-jungle")["prompt"] == "none"
    else:
        b.key("0x09")  # 8
        b.key("j")
        b.key("y")
    wait_score("JUNGLE")
    b.screenshot("jungle")
    b.key("0x05")  # Session
    save(1)
    if tty:
        assert remote("page", "tracker")["page"] == "Tracker"
        assert remote("click", "233", "54")["page"] == "Tracker"
        remote("key", "x")
        assert "written" in remote("key", "enter")["notice"]
        assert remote("desk", "tracks-1-8")["page"] == "Tracks"
        assert remote("page", "tracker")["page"] == "Tracker"
    else:
        b.key("0x09")
        b.click(233, 54)  # Hats row 2, initially empty
        b.key("x")
        b.key("0x1c")
    time.sleep(0.8)
    b.screenshot("edited")
    b.key("0x05")
    b.click(170, 40)
    save(2)
    if tty:
        assert remote("page", "tracker")["page"] == "Tracker"
        assert remote("key", "h")["prompt"] == "load-triphop"
        remote("confirm", "yes", "load-triphop")
        print("PASS SidecarTridge serial bridge, tracker page and prompt-specific score confirmations")
    else:
        b.key("0x09")
        b.key("h")
        b.key("y")
    wait_score("TRIPHOP")
    b.screenshot("hop")
    b.key("0x05")
    b.click(170, 40)
    save(3)
    b.expect("editing sends no transport", b"\xf0\x7f\x10\x06" not in b.sent()[start:])
    b.key("0x09")
    b.key("p")
    until(lambda: b"\x90\x3c\x76" in b.sent()[start:], "first kick", 8)
    b.key("s")
    until(lambda: b"\xf0\x7f\x10\x06\x01\xf7" in b.sent()[start:], "MIDI stop", 10)
    sent = b.sent()[start:]
    b.expect("native Play sends the kick to MIDI channel 1", b"\x90\x3c\x76" in sent)
    b.expect("transport stops", b"\xf0\x7f\x10\x06\x01\xf7" in sent)
    b.key("q")
    until(lambda: "Pterm(0)" in b.trace(), "Studio did not exit")
    b.control("hatari-shortcut quit")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sidecart-control", action="store_true")
    args = parser.parse_args()
    folder = Path(tempfile.mkdtemp(prefix="isobront-tracker-hatari-"))
    print("Evidence", folder, flush=True)
    disk = folder / "studio.st"
    shutil.copyfile(ROOT / ("ISOCTRL.ST" if args.sidecart_control else "ISOBRONT.ST"), disk)
    os.mkfifo(folder / "midiin")
    with ExitStack() as stack:
        midi = os.open(folder / "midiin", os.O_RDWR | os.O_NONBLOCK)
        stack.callback(os.close, midi)
        number = stack.enter_context((folder / "display").open("w"))
        log = stack.enter_context((folder / "hatari.log").open("w"))
        server = subprocess.Popen(
            [
                "Xvfb",
                "-displayfd",
                str(number.fileno()),
                "-screen",
                "0",
                "900x700x24",
                "-nolisten",
                "tcp",
                "-noreset",
            ],
            pass_fds=(number.fileno(),),
            stdout=log,
            stderr=log,
        )
        stack.callback(stop, server)
        until(lambda: (folder / "display").read_text().strip(), "Xvfb did not start")
        name = ":" + (folder / "display").read_text().strip()
        env = dict(os.environ, DISPLAY=name, SDL_VIDEODRIVER="x11", SDL_AUDIODRIVER="dummy")
        options = []
        tty = None
        if args.sidecart_control:
            from sidecart import emulator as bridge

            options = bridge.prepare(folder)
            tty = bridge.attach(folder, stack)
        emulator = subprocess.Popen(
            [
                "hatari",
                "--machine",
                "st",
                "--memsize",
                "1",
                "--monitor",
                "rgb",
                "--tos",
                str(Path(os.environ["TOS_ROM"]).resolve()),
                "--disk-a",
                str(disk),
                "--joy1",
                "keys",
                "--borders",
                "off",
                "--zoom",
                "1",
                "--statusbar",
                "off",
                "--cmd-fifo",
                "control",
                "--midi-out",
                str(folder / "out.bin"),
                "--midi-in",
                str(folder / "midiin"),
                "--sound",
                "off",
                "--confirm-quit",
                "off",
                "--fast-forward",
                "on",
                "--trace",
                "gemdos,midi",
                "--trace-file",
                "trace.log",
                *options,
            ],
            cwd=folder,
            env=env,
            stdout=log,
            stderr=log,
        )
        stack.callback(stop, emulator)
        until(lambda: (folder / "control").exists(), "Hatari did not start")

        # The command FIFO appears before TOS opens the desktop. Do not
        # send pointer movement until GEM starts listing files from drive A.
        def desktop():
            trace = folder / "trace.log"
            return trace.is_file() and "Fsnext()" in trace.read_text().partition(r'Fsfirst("A:\*.*"')[2]

        until(desktop, "GEM did not open drive A")
        time.sleep(2)
        conn = display.Display(name)
        stack.callback(conn.close)
        exercise(Bench(folder, conn, midi), tty)
        assert emulator.wait(timeout=12) == 0
    for n in (1, 2, 3):
        data = subprocess.check_output(["mtype", "-i", disk, f"::SONG{n}.MID"])
        (folder / f"SONG{n}.MID").write_bytes(data)
        if n == 2:
            assert len(data) == len(jungle()) + 16
            assert b"\x92\x3c\x68\x02\x82\x3c\x00" in data
        else:
            assert data == (jungle() if n == 1 else trip_hop()), f"slot {n} changed"
    print("PASS both scores survive TOS save, new 2x hat roll persisted in slot 2")


if __name__ == "__main__":
    main()
