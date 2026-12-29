"""Attach the production control dispatcher to a private Hatari GEMDOS drive."""
from pathlib import Path
import os
import pty
import subprocess
import tty

HERE = Path(__file__).resolve().parent
# In the order in which Studio looks for them. Old firmware makes the first
# one, new firmware makes the second one and takes the first mark away.
MAILBOXES = {"VSCTRL": ("READY.VS1", b"VS1\n"), "ISOCTRL": ("READY.IB1", b"IB1\n")}


def mailbox(drive):
    """The mailbox folder that Studio uses on this drive, or None without a mark."""
    for name, (mark, _) in MAILBOXES.items():
        if (drive / name / mark).is_file():
            return drive / name
    return None


def prepare(folder, name="ISOCTRL"):
    """Make drive C with one mailbox. VSCTRL is the one that old firmware makes."""
    drive = folder / "C"
    mark, content = MAILBOXES[name]
    (drive / name).mkdir(parents=True)
    (drive / "REMOTE").mkdir()
    (drive / name / mark).write_bytes(content)
    (drive / "DESKTOP.INF").write_bytes((HERE.parent / "DESKTOP.INF").read_bytes())
    subprocess.run(["cc", "-std=c11", "-Wall", "-Wextra", "-Werror",
                    HERE / "diagnostics.c", HERE / "bridge.c", HERE / "gem_bridge.c", HERE / "bench_bridge.c", "-o", folder / "bridge"], check=True)
    return ["--harddrive", str(drive), "--gemdos-drive", "C", "--alert-level", "fatal"]


def attach(folder, stack):
    master, slave = pty.openpty()
    stack.callback(os.close, master)
    stack.callback(os.close, slave)
    tty.setraw(slave)
    device = os.ttyname(slave)
    bridge = subprocess.Popen([folder / "bridge"], cwd=mailbox(folder / "C"), stdin=master, stdout=master)
    def finish():
        bridge.terminate()
        bridge.wait(timeout=3)
    stack.callback(finish)
    return device
