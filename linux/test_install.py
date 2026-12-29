"""Runs the installer for a made-up user. Nothing of the real user is touched.

A stand-in for cargo makes the three programs. Each run has process numbers of
its own (`unshare`), so a VS Studio that is really open does not count.

Gaps / not covered: the build itself, and what a desktop makes of the launcher.
"""
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
PROGRAMS = {"isobront", "isobrontctl", "isobront-tracker"}
EARLIER = {"vs-studio", "vsctl", "vs-tracker"}
DESKTOP = "applications/{}.desktop"
ICON = "icons/hicolor/scalable/apps/{}.svg"


@unittest.skipUnless(shutil.which("unshare"), "requires unshare of util-linux")
class Install(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory(prefix="isobront-install-")
        self.addCleanup(folder.cleanup)
        self.home = Path(folder.name, "home")
        self.tree = Path(folder.name, "tree")
        self.tools = Path(folder.name, "tools")
        self.bin, self.data, self.config = (self.home / place for place in (".local/bin", ".local/share", ".config"))
        for place in (self.tools, self.bin, self.data, self.config):
            place.mkdir(parents=True)
        (self.tree / "desktop").mkdir(parents=True)
        shutil.copy(HERE / "install.sh", self.tree)
        for name in ("isobront.desktop", "isobront.svg"):
            shutil.copy(HERE / "desktop" / name, self.tree / "desktop")
        shutil.copy(shutil.which("sleep"), self.tools / "vs-studio")
        self.cargo()

    def cargo(self, also=""):
        """The stand-in. `also` happens during the build."""
        tool = self.tools / "cargo"
        tool.write_text(f"""#!/bin/bash
[[ "$*" == "build --release --locked" ]] || exit 9
mkdir -p target/release
for name in {' '.join(sorted(PROGRAMS))}; do echo "the new $name" > target/release/$name; done
{also}
""")
        tool.chmod(0o755)

    def run_it(self, *words, before=""):
        env = {"HOME": str(self.home), "PATH": f"{self.tools}:/usr/bin:/bin"}
        script = f'{before}\nbash "$0" "$@"\n'
        return subprocess.run(["unshare", "--map-current-user", "--pid", "--fork", "--mount-proc", "bash", "-c", script,
                               self.tree / "install.sh", *words], env=env, capture_output=True, text=True, timeout=60)

    def installed(self, names=PROGRAMS, name="isobront"):
        return {f".local/bin/{program}" for program in names} | {f".local/share/{place.format(name)}" for place in (DESKTOP, ICON)}

    def there(self):
        return {str(path.relative_to(self.home)) for path in self.home.rglob("*") if not path.is_dir() or path.is_symlink()}

    def from_before(self):
        """What VS Studio leaves: its five files, a song, a mix and the settings."""
        for file in self.installed(EARLIER, "vs-studio"):
            (self.home / file).parent.mkdir(parents=True, exist_ok=True)
            (self.home / file).write_text("from before")
        files = {".local/share/{}/songs/Night Tram.mid": "a song", ".local/share/{}/mixes/one.json": "a mix",
                 ".config/{}/settings.json": "the settings"}
        for file, text in files.items():
            path = self.home / file.format("vs-studio")
            path.parent.mkdir(parents=True)
            path.write_text(text)
        return files

    def test_a_new_computer(self):
        done = self.run_it()
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertEqual(self.there(), self.installed())
        for name in PROGRAMS:
            self.assertEqual((self.bin / name).read_text(), f"the new {name}\n")
            self.assertTrue(os.access(self.bin / name, os.X_OK))
        starts = [line for line in (self.data / DESKTOP.format("isobront")).read_text().split("\n") if line.startswith("Exec=")]
        program = f'Exec="{self.bin}/isobront"'
        self.assertEqual(starts, [program, f"{program} --tracker", f"{program} --offline"])

    def test_what_vs_studio_left_is_taken_over(self):
        files = self.from_before()
        links = {".local/share/vs-studio", ".config/vs-studio"}
        for _ in range(2):  # the second time there is nothing left to do
            done = self.run_it()
            self.assertEqual(done.returncode, 0, done.stderr)
            self.assertEqual(self.there(), self.installed() | links | {file.format("isobront") for file in files})
            for file, text in files.items():
                for name in ("isobront", "vs-studio"):  # paths from before still lead to it
                    self.assertEqual((self.home / file.format(name)).read_text(), text)
            self.assertEqual({os.readlink(self.home / link) for link in links}, {"isobront"})

    def test_an_install_that_was_cut_off_is_finished_by_the_next(self):
        """A tool that fails once stands for a full disk or a computer that goes off."""
        for tool in ("ln", "mv"):
            for nth in (1, 2, 3, 4):
                with self.subTest(tool=tool, nth=nth):
                    shutil.rmtree(self.home)
                    for place in (self.bin, self.data, self.config):
                        place.mkdir(parents=True)
                    files = self.from_before()
                    count = self.tools / "count"
                    count.write_text("")
                    broken = self.tools / tool
                    broken.write_text(f"""#!/bin/bash
echo >> "{count}"
[[ $(wc -l < "{count}") == {nth} ]] && exit 1
exec {shutil.which(tool)} "$@"
""")
                    broken.chmod(0o755)
                    cut = self.run_it().returncode
                    calls = len(count.read_text())
                    broken.unlink()
                    self.assertEqual(cut, int(calls >= nth))
                    for file, text in files.items():  # nothing is lost at any moment
                        self.assertIn(text, [path.read_text() for path in map(self.home.joinpath, (file.format("vs-studio"), file.format("isobront"))) if path.exists()])
                    self.assertEqual(self.run_it().returncode, 0)
                    links = {".local/share/vs-studio", ".config/vs-studio"}
                    self.assertEqual(self.there(), self.installed() | links | {file.format("isobront") for file in files})
                    self.assertEqual({os.readlink(self.home / link) for link in links}, {"isobront"})

    def test_two_folders_are_not_mixed(self):
        files = self.from_before()
        own = self.data / "isobront/songs/New.mid"
        own.parent.mkdir(parents=True)
        own.write_text("a new song")
        done = self.run_it()
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertIn(f"There are files of VS Studio in {self.data}/vs-studio too.", done.stdout)
        self.assertEqual(own.read_text(), "a new song")
        song, mix, settings = files
        for file, name in ((song, "vs-studio"), (mix, "vs-studio"), (settings, "isobront")):
            self.assertEqual((self.home / file.format(name)).read_text(), files[file])
        self.assertFalse((self.data / "vs-studio").is_symlink())

    def test_a_link_to_another_place_stays(self):
        elsewhere = self.home / "another disk"
        elsewhere.mkdir()
        (self.data / "vs-studio").symlink_to(elsewhere)
        self.assertEqual(self.run_it().returncode, 0)
        self.assertEqual(os.readlink(self.data / "vs-studio"), str(elsewhere))
        self.assertFalse((self.data / "isobront").exists())

    def test_an_open_vs_studio_is_not_disturbed(self):
        self.from_before()
        before = self.there()
        window = f'"{self.tools}/vs-studio" 60 > /dev/null 2>&1 &'
        wait = "until pgrep -x vs-studio > /dev/null; do sleep 0.01; done"
        for when, during in ((f"{window}\n{wait}", ""), ("", f"{window}\n{wait}")):
            shutil.rmtree(self.tree / "target", ignore_errors=True)
            self.cargo(during)
            done = self.run_it(before=when)
            self.assertEqual((done.returncode, done.stderr), (1, "VS Studio is open. Save its song, close it, and install again.\n"))
            self.assertEqual(self.there(), before)
            self.assertEqual((self.tree / "target").exists(), bool(during), "it is told before the long build")

    def test_uninstall_leaves_only_what_the_user_made(self):
        files = self.from_before()
        done = self.run_it("--uninstall")
        self.assertEqual((done.returncode, done.stdout), (0, "Removed Isobront.\n"))
        self.assertEqual(self.there(), {file.format("vs-studio") for file in files})
        self.assertEqual(self.run_it().returncode, 0)
        self.assertEqual(self.run_it("--uninstall").returncode, 0)
        self.assertEqual(self.there(), {file.format("isobront") for file in files} | {".local/share/vs-studio", ".config/vs-studio"})


if __name__ == "__main__":
    unittest.main()
