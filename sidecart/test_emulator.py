"""The emulator side of the mailbox, and the place of a folder in a GEM window."""
from pathlib import Path
import tempfile
import unittest

from . import emulator
from .linux.network_cycle import folder_offset, key_file


class MailboxTest(unittest.TestCase):
    def setUp(self):
        self.folder = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.drive = self.folder/"C"

    def test_new_mailbox_unless_the_old_one_is_asked_for(self):
        emulator.prepare(self.folder)
        self.assertEqual((self.drive/"ISOCTRL/READY.IB1").read_bytes(), b"IB1\n")
        self.assertFalse((self.drive/"VSCTRL").exists())
        self.assertEqual(emulator.mailbox(self.drive), self.drive/"ISOCTRL")

    def test_old_mailbox_wins_over_the_new_one(self):
        emulator.prepare(self.folder, "VSCTRL")
        self.assertEqual((self.drive/"VSCTRL/READY.VS1").read_bytes(), b"VS1\n")
        self.assertFalse((self.drive/"ISOCTRL").exists())
        (self.drive/"ISOCTRL").mkdir()
        (self.drive/"ISOCTRL/READY.IB1").write_bytes(b"IB1\n")
        self.assertEqual(emulator.mailbox(self.drive), self.drive/"VSCTRL")
        # New firmware takes the old mark away and leaves the folder.
        (self.drive/"VSCTRL/READY.VS1").unlink()
        self.assertEqual(emulator.mailbox(self.drive), self.drive/"ISOCTRL")
        (self.drive/"ISOCTRL/READY.IB1").unlink()
        self.assertIsNone(emulator.mailbox(self.drive))

    def test_key_file_that_the_plugin_reads(self):
        (self.folder/"build").mkdir()
        for names, wanted in (((b"0:/VSNET.KEY",), "VSNET.KEY"), ((b"ISONET.KEY", b"VSNET.KEY"), "ISONET.KEY")):
            (self.folder/"build/drives-emulator.mdfw").write_bytes(b"\x7fELF\0" + b"\0".join(names) + b"\0")
            self.assertEqual(key_file(self.folder/"sd", self.folder), self.folder/"sd"/wanted)


class FolderPlaceTest(unittest.TestCase):
    def test_place_follows_the_folders_on_the_drive(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        for name in ("AUTO", "REMOTE", "STUDIO2", "VSCTRL", "VSSTUDIO"):
            (root/name).mkdir()
        (root/"DESKTOP.INF").touch()
        # The recorded drive: the fifth folder, four columns after the first.
        self.assertEqual(folder_offset(root), (288, 0))
        (root/"isoctrl").mkdir()
        self.assertEqual(folder_offset(root), (360, 0))
        (root/"VSCTRL").rmdir()
        self.assertEqual(folder_offset(root), (288, 0))
        for name in ("B", "C", "D", "E"):
            (root/name).mkdir()
        self.assertEqual(folder_offset(root), (0, 40))
        with self.assertRaises(ValueError):
            folder_offset(root, "NONE")


if __name__ == "__main__":
    unittest.main()
