"""Run the firmware's work on the card against a folder: mailbox, key file, guard."""
import os
from pathlib import Path
import secrets
import subprocess
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
HEADERS = ("ff.h", "network.h", "rtc.h", "tusb.h", "lwip/tcp.h", "mbedtls/ssl.h",
           "mbedtls/platform_util.h", "pico/stdlib.h")


class CardTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        work = Path(cls.enterClassContext(tempfile.TemporaryDirectory()))
        for name in HEADERS:
            (work/name).parent.mkdir(exist_ok=True)
            (work/name).write_text('#include "card_gate.h"\n')
        cls.gate = work/"card_gate"
        subprocess.run(["cc", "-std=gnu11", "-Wall", "-Wextra", "-Werror", "-ffunction-sections",
                        "-Wl,--gc-sections", "-DISO_CONTROL_WIFI", "-I", work, "-I", HERE,
                        *(HERE/name for name in ("card_gate.c", "pico_control.c", "bridge.c", "gem_bridge.c",
                                                 "diagnostics.c")), "-o", cls.gate], check=True)

    def setUp(self):
        self.card = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.drive = self.card/"hd"
        self.drive.mkdir()

    def run_gate(self, *arguments):
        return subprocess.run([self.gate, *arguments], cwd=self.card, check=True, capture_output=True,
                              text=True).stdout.rstrip("\n")

    def start(self, root="/hd"):
        """Return whether the mailbox is ready, and the key."""
        ready, key = self.run_gate("start", root).split(" ")
        return ready == "1", key

    def allowed(self, root, *paths):
        return dict(zip(paths, (digit == "1" for digit in self.run_gate("guard", root, *paths)), strict=True))

    def old_mailbox(self):
        old = self.drive/"VSCTRL"
        old.mkdir()
        (old/"READY.VS1").write_bytes(b"VS1\n")
        for name in ("REQUEST.JSN", "REPLY.JSN", "FRAME.BIN", "MINE.TXT"):
            (old/name).write_bytes(name.encode())
        return old

    def test_new_mailbox_on_a_new_card(self):
        self.assertTrue(self.start()[0])
        self.assertEqual((self.drive/"ISOCTRL/READY.IB1").read_bytes(), b"IB1\n")
        self.assertEqual(sorted(p.name for p in self.drive.iterdir()), ["ISOCTRL", "REMOTE"])
        self.assertEqual([p.name for p in (self.drive/"ISOCTRL").iterdir()], ["READY.IB1"])

    def test_old_mark_goes_and_nothing_else(self):
        old = self.old_mailbox()
        (old/"READY.VS1").chmod(0o400)  # A write protected file on the card.
        (self.drive/"ISOCTRL").mkdir()
        (self.drive/"ISOCTRL/REPLY.JSN").write_bytes(b"kept")
        for start in (1, 2):
            with self.subTest(start=start):
                self.assertTrue(self.start()[0])
                self.assertEqual({p.name: p.read_bytes() for p in old.iterdir()},
                                 {name: name.encode() for name in ("REQUEST.JSN", "REPLY.JSN", "FRAME.BIN", "MINE.TXT")})
                self.assertEqual((self.drive/"ISOCTRL/REPLY.JSN").read_bytes(), b"kept")
                self.assertEqual((self.drive/"ISOCTRL/READY.IB1").read_bytes(), b"IB1\n")

    def test_old_folder_with_nothing_but_the_mark_stays(self):
        (self.drive/"VSCTRL").mkdir()
        (self.drive/"VSCTRL/READY.VS1").write_bytes(b"VS1\n")
        self.assertTrue(self.start()[0])
        self.assertEqual(list((self.drive/"VSCTRL").iterdir()), [])

    def test_drive_that_is_the_whole_card(self):
        for name in ("VSCTRL", "OTHER"):
            (self.card/name).mkdir()
            (self.card/name/"READY.VS1").write_bytes(b"VS1\n")
        self.assertTrue(self.start("/")[0])
        self.assertFalse((self.card/"VSCTRL/READY.VS1").exists())
        self.assertTrue((self.card/"OTHER/READY.VS1").exists())
        self.assertTrue((self.card/"ISOCTRL/READY.IB1").exists())

    def test_old_mark_that_cannot_be_removed(self):
        old = self.old_mailbox()
        old.chmod(0o500)
        self.addCleanup(old.chmod, 0o700)
        self.assertTrue(self.start()[0], "the new mailbox works without the old mark's removal")
        self.assertTrue((old/"READY.VS1").exists())

    def test_old_mark_goes_also_without_a_new_mailbox(self):
        # Studio must not talk to a folder that nobody serves.
        old = self.old_mailbox()
        self.drive.chmod(0o500)  # Stands for a full card, which takes no new folder.
        self.addCleanup(self.drive.chmod, 0o700)
        self.assertFalse(self.start()[0])
        self.assertFalse((self.drive/"ISOCTRL").exists())
        self.assertFalse((old/"READY.VS1").exists())
        self.drive.chmod(0o700)
        (old/"READY.VS1").write_bytes(b"VS1\n")
        (self.drive/"ISOCTRL").write_bytes(b"a file stands in the way")
        self.assertFalse(self.start()[0])
        self.assertFalse((old/"READY.VS1").exists())

    def key_file(self, name, text, mode=0o600):
        path = self.card/name
        path.unlink(missing_ok=True)
        path.write_bytes(text)
        path.chmod(mode)

    def test_new_key_file_then_the_old_one(self):
        new, old = secrets.token_hex(32), secrets.token_hex(32)
        self.assertEqual(self.start()[1], "none")
        self.key_file("VSNET.KEY", old.encode())
        self.assertEqual(self.start()[1], old)
        self.key_file("ISONET.KEY", new.encode() + b"\r\n")
        self.assertEqual(self.start()[1], new)
        (self.card/"VSNET.KEY").unlink()
        self.assertEqual(self.start()[1], new)

    def test_damaged_new_key_file_never_brings_the_old_key_back(self):
        old = secrets.token_hex(32)
        self.key_file("VSNET.KEY", old.encode())
        for text in (b"", old[:-1].encode(), b"x" + old[1:].encode(), old.encode() + b"  ", old.encode() + b"\n\n\n"):
            self.key_file("ISONET.KEY", text)
            with self.subTest(length=len(text)):
                self.assertEqual(self.start(), (True, "none"))
        self.key_file("ISONET.KEY", old.encode(), 0)
        self.assertEqual(self.start(), (True, "none"), "a new file that cannot be read")

    def test_no_key_when_the_atari_drive_is_the_whole_card(self):
        self.key_file("ISONET.KEY", secrets.token_hex(32).encode())
        for root in ("/", "0:/", "/hd/..", "/hd."):
            with self.subTest(root=root):
                self.assertEqual(self.start(root)[1], "none")

    def test_guard_over_both_key_names(self):
        for name in ("ISONET.KEY", "VSNET.KEY"):
            mixed = name[0].lower() + name[1:3] + name[3:].lower()
            hidden = [name, name.lower(), mixed, name + ".", name + " ", name + " . .", "/" + name, "\\" + name,
                      "//" + name, ".\\" + name, "./" + name, "GAMES\\..\\" + name, "A\\B\\..\\..\\" + name,
                      name + "\\X", "GAMES\\.\\..\\" + name.lower() + ". "]
            # FatFs reads these bytes of code page 437 as E, E, Y and O.
            hidden += [os.fsdecode(name.encode().replace(*pair)) for pair in
                       ((b"ET", b"\x82T"), (b"KE", b"k\x8a"), (b"Y", b"\x98"), (b"SO", b"S\x93"), (b"NE", b"n\x89"))]
            free = ["GAMES\\" + name, "GAMES\\." + "\\" + name, name[:-1], name + "S", "X" + name, name[1:],
                    name.replace(".", ""), "GAMES", "\\", os.fsdecode(b"\x82" + name.encode()),
                    os.fsdecode(name[:-1].encode() + b"\x98S"), os.fsdecode(b"\x9aBUNG.KEY")]
            for root in ("/", "0:/", ""):
                with self.subTest(root=root, name=name):
                    self.assertEqual([p for p, ok in self.allowed(root, *hidden).items() if ok], [])
                    self.assertEqual([p for p, ok in self.allowed(root, *free).items() if not ok], [])
            # Beside a drive in its own folder the file is out of reach by "..".
            outside = ["..\\" + name, "GAMES\\..\\..\\" + name, "..", "\\..\\" + name, "../" + name]
            with self.subTest(root="/hd", name=name):
                self.assertEqual([p for p, ok in self.allowed("/hd", *outside).items() if ok], [])
                self.assertEqual([p for p, ok in self.allowed("/hd", *hidden).items() if not ok], [])

    def test_guard_agrees_with_the_length_of_each_name(self):
        # Each name has its own length. A shorter or longer one is another file.
        names = ["ISONET.KE", "ISONET", "VSNET.KE", "VSNET.KEYS", "ISONE.KEY", "SNET.KEY", "ISONET.KEYVSNET.KEY"]
        self.assertTrue(all(self.allowed("/", *names).values()))


if __name__ == "__main__":
    unittest.main()
