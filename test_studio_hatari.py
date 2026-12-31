"""Exercise Isobront through GEM, emulated DIN MIDI, mouse and joystick port 1.

Use --rom with a TOS 1.00 ROM and --xvfb when Xvfb is outside PATH.
All disk writes go to a private copy. Print its location for inspecting the
screenshots, MIDI bytes, resulting session files and GEMDOS trace.
"""
import argparse
import json
import os
import re
import shutil
import signal
import struct
import subprocess
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from threading import Event
from contextlib import ExitStack
from pathlib import Path

from PIL import Image
from Xlib import X, XK, display
from Xlib.ext import xtest

def until(predicate, message, seconds=12):
    deadline = time.monotonic() + seconds
    while not predicate():
        if time.monotonic() >= deadline:
            raise RuntimeError(message)
        time.sleep(0.05)

def stop(process):
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(3)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()

def roland_data(offset, values, block=2, bank=6):
    body = bytes((block, bank, offset, *values))
    return bytes.fromhex("f0 41 10 00 0e 12") + body + bytes(((-sum(body)) & 127, 247))

class Bench:
    def __init__(self, folder, connection, midi, emulator=None):
        self.folder = folder
        self.emulator = emulator
        self.display = connection
        self.root = connection.screen().root
        self.window = next(w for w in self.root.query_tree().children
                           if w.get_attributes().map_state == X.IsViewable
                           and w.get_geometry().width == 640)
        self.window.set_input_focus(X.RevertToParent, X.CurrentTime)
        self.display.sync()
        self.midi = midi

    def control(self, line):
        with (self.folder / "control").open("w") as fifo:
            fifo.write(line + "\n")
        time.sleep(.06)

    def key(self, char):
        self.control("hatari-event keypress " + char)
        time.sleep(.35)

    def move(self, x, y):
        point = self.root.translate_coords(self.window, x, y * 2)
        xtest.fake_input(self.display, X.MotionNotify, root=self.root, x=point.x, y=point.y)
        self.display.sync()
        time.sleep(.22)

    def button(self, down, number=1):
        xtest.fake_input(self.display, X.ButtonPress if down else X.ButtonRelease, number)
        self.display.sync()
        time.sleep(.3)

    def walk_mouse(self, x, y):
        # An ST mouse sends relative motion. Walk the host pointer to its target
        # so a single desktop warp cannot saturate an IKBD displacement.
        pointer = self.window.query_pointer()
        start_x, start_y = pointer.win_x, pointer.win_y // 2
        steps = max(1, (max(abs(x - start_x), abs(y - start_y) * 2) + 79) // 80)
        for step in range(1, steps + 1):
            self.move(
                start_x + (x - start_x) * step // steps,
                start_y + (y - start_y) * step // steps,
            )

    def point(self, x, y):
        # A prior correction can leave the host pointer offset from the GEM
        # arrow. For consecutive presses on the same control, keep it there.
        if getattr(self, "last_target", None) != (x, y):
            self.walk_mouse(x, y)
        # The host pointer and the emulated mouse can diverge after a large
        # relative motion. Verify where GEM puts the arrow before pressing.
        for attempt in range(5):
            # A screenshot or floppy trap can leave old coordinates in AES
            # intout. Observe a fresh graf_mkstate even if those old words
            # already match the target.
            self.track_gem_pointer()
            gx, gy = self.gem_pointer()
            with (self.folder / "mouse.jsonl").open("a") as log:
                log.write(
                    json.dumps(dict(target=[x, y], guest=[gx, gy], attempt=attempt))
                    + "\n"
                )
            if abs(gx - x) <= 1 and abs(gy - y) <= 1:
                break
            pointer = self.window.query_pointer()
            dest_x = pointer.win_x + x - gx
            dest_y = pointer.win_y // 2 + y - gy
            # SDL stops delivering motion when the host pointer leaves the
            # window. Reconcile an offset at the opposite edge, where the
            # guest cursor also clamps, then measure its position again.
            if not (0 <= dest_x <= 639 and 0 <= dest_y <= 199):
                self.walk_mouse(639 if dest_x < 0 else 0 if dest_x > 639 else pointer.win_x,
                                199 if dest_y < 0 else 0 if dest_y > 199 else pointer.win_y // 2)
            else:
                self.walk_mouse(dest_x, dest_y)
        else:
            raise AssertionError(f"GEM pointer at {(gx, gy)} before click on {(x, y)}")

    def click(self, x, y):
        self.point(x, y)
        self.button(True)
        self.button(False)
        self.last_target = (x, y)

    def joystick(self, key):
        code = self.display.keysym_to_keycode(XK.string_to_keysym(key))
        xtest.fake_input(self.display, X.KeyPress, code)
        self.display.sync()
        time.sleep(.2)
        xtest.fake_input(self.display, X.KeyRelease, code)
        self.display.sync()
        time.sleep(.5)

    def sent(self):
        return (self.folder / "out.bin").read_bytes()

    def trace(self):
        return (self.folder / "trace.log").read_text()

    def next_loop(self):
        # Studio calls graf_mkstate once in every pass of its loop, and not
        # while it paints. The answer tells whether it did so since this call.
        commands = self.folder / "get-aes.ini"
        commands.write_text("savebin aes-parameters.bin d1 #24\n")
        pb = self.folder / "aes-parameters.bin"
        previous = pb.stat().st_mtime_ns if pb.exists() else None
        self.control("hatari-debug b AesOpcode = #79 :once :trace :file " + str(commands))
        return lambda: pb.exists() and pb.stat().st_mtime_ns != previous and pb.stat().st_size == 24

    def track_gem_pointer(self):
        # Read the address of AES intout at graf_mkstate's trap. Both that call
        # and evnt_multi return the guest pointer coordinates in words 1 and 2.
        until(self.next_loop(), "Missing GEM mouse parameter block")
        pb = self.folder / "aes-parameters.bin"
        self.mouse_output = struct.unpack_from(">I", pb.read_bytes(), 12)[0] + 2

    def memory(self, address, name, size=4):
        path = self.folder / (name + ".bin")
        previous = path.stat().st_mtime_ns if path.exists() else None
        self.control(f"hatari-debug savebin {name}.bin 0x{address:x} #{size}")
        until(lambda: path.exists() and path.stat().st_mtime_ns != previous
              and path.stat().st_size == size, "No memory dump: " + name)
        return path.read_bytes()

    def gem_pointer(self):
        return struct.unpack(">HH", self.memory(self.mouse_output, "mouse-position"))

    def screenshot(self, name):
        path = self.folder / (name + ".png")
        previous = path.stat().st_mtime_ns if path.exists() else None
        self.control("hatari-debug screenshot " + name + ".png")

        def frame_written():
            if not path.exists() or path.stat().st_mtime_ns == previous:
                return False
            # Hatari creates the file before libpng writes the last chunk.
            return path.read_bytes().endswith(bytes.fromhex("00000000 49454e44 ae426082"))

        until(frame_written, name)
        with Image.open(path) as frame:
            return frame.convert("RGB")

    def expect(self, name, condition):
        if not condition:
            self.control("hatari-debug screenshot failed.png")
            raise AssertionError(name)
        print("PASS", name, flush=True)

    def exchange(self, name, action, expected):
        offset = len(self.sent())
        action()
        self.expect(name, self.sent()[offset:] == expected)

    def receive(self, packet):
        os.write(self.midi, packet)
        time.sleep(.45)

    def point_at_program(self, program="ISOBRONT.PRG"):
        # The bench DESKTOP.INF opens A: in an eight-column icon window.
        # GEM lists directories first, then files by name.
        listing = subprocess.check_output(
            ["mdir", "-b", "-i", self.folder / "studio.st", "::*"], text=True
        ).splitlines()
        icons = sorted(listing, key=lambda name: (not name.endswith("/"), name.upper()))
        row, column = divmod(icons.index("::/" + program), 8)
        # Of the last icon only a strip is left of the scrollbar, on TOS 1.00
        # too narrow for the steps of the arrow keys. Aim at its name.
        x, y = (584, 76) if column == 7 else (104 + 72 * column, 52)
        horizontal = (x - 320) // 8
        vertical = (y + 40 * row - 100) // 8
        self.control("hatari-event keydown 0x38")
        for scan, distance in (("0x4d" if horizontal >= 0 else "0x4b", horizontal),
                               ("0x50" if vertical >= 0 else "0x48", vertical)):
            for _ in range(abs(distance)):
                self.control("hatari-event keypress " + scan)
        self.control("hatari-event keyup 0x38")

    def launch(self):
        self.point_at_program()
        self.control("hatari-event doubleclick")
        until(lambda: re.search(r'Pexec\(0, "(?:A:\\)?ISOBRONT\.PRG"', self.trace()),
              "GEM did not launch the PRG")
        time.sleep(1.3)
        self.control("hatari-option --fast-forward off")
        until(lambda: bytes.fromhex("f0 41 10 00 0e 11 02 11 01 00 00 01 6b f7") in self.sent(),
              "Application did not finish initial mixer read", 20)
        for point in ((4, 4), (634, 195), (0, 0)):
            self.move(*point)
        self.track_gem_pointer()

    def leave(self):
        # Studio has its own routine in the vector for disk errors. If it
        # stayed there, the next error would jump into memory that is free.
        def handler():
            return int.from_bytes(self.memory(0x404, "critic"), "big")

        rom, running, offset = 0xe00000, handler(), len(self.trace())
        self.key("q")
        until(lambda: "Pterm(0)" in self.trace()[offset:], "Studio did not end")
        time.sleep(1)
        self.expect("leaving Studio gives the disk errors back to TOS", running < rom <= handler())
        # The same for the buffer of the MIDI input: TOS has 128 bytes of its own
        # in its variables, with marks at 32 and 96. Its two places are at the start.
        low = self.memory(0, "low", 0x2000)
        self.expect("leaving Studio gives TOS its MIDI buffer back",
                    any(int.from_bytes(low[at:at+4], "big") < 0x2000 and
                        low[at+4:at+14] == bytes.fromhex("0080 0000 0000 0020 0060")
                        for at in range(0, 0x1ff2, 2)))

    def exercise_missed_start(self):
        # TOS loses a MIDI byte that it does not fetch within 320 microseconds,
        # and a key or the mouse can hold it up that long. The recorder sends
        # F2 and its place, FA or FB, and then its clock. The song holds the
        # editor's note at its start, for five clocks. The captured one ends in
        # the first or the second bar. VS MIDI is the clock.
        play, note, release, captured_end = (bytes.fromhex(h) for h in (
            "f0 7f 10 06 03 f7", "90 3c 60", "80 3c 00", "82 43 00"))
        zero, clock, begin, end = b"\xf2\0\0", b"\xf8", b"\xfa", b"\xfc"

        def answer(name, packets, wanted):
            # What Studio sends after Play, for each packet of the recorder.
            self.exchange(name + ": Play", lambda: self.key("p"), play)
            for packet, right in zip(packets, wanted):
                offset = len(self.sent())
                self.receive(packet)
                self.expect(f"{name}: {packet[:4].hex(' ')} ...", right(self.sent()[offset:]))
            self.receive(end)

        def nothing(sent):
            return sent == b""

        def plays(sent):
            return sent.count(note) == 1 and release in sent and b"\xf0\x7f" not in sent

        # Five clocks reach the end of the note only if none of them is lost.
        answer("the recorder's clock starts the song when its Start is lost", [zero + clock * 5], [plays])
        answer("a lost Continue starts the song at the recorder's place", [b"\xf2\1\0" + clock * 186],
               [lambda sent: captured_end in sent and note not in sent])
        answer("the place alone starts nothing", [zero, begin + clock * 12], [nothing, plays])
        # The clock of the last run can still be on its way when Play is pressed.
        self.receive(zero)
        answer("clocks before the place start nothing", [clock * 6 + end, zero + begin + clock * 12], [nothing, plays])
        # A recorder whose clock never rests: only its Start tells that it runs.
        self.receive(clock * 6)
        answer("a clock that also ran before Play starts nothing", [zero + clock * 12, begin + clock * 12], [nothing, plays])
        # Its Stop ends that again.
        answer("after a Stop the clock counts again", [zero + clock * 12], [plays])
        self.exchange("Play before Stop", lambda: self.key("p"), play)
        self.exchange("Stop while Studio waits for the recorder", lambda: self.key("s"), bytes.fromhex("f0 7f 10 06 01 f7"))
        self.exchange("a late place and clock start nothing after Stop", lambda: self.receive(zero + clock * 12), b"")
        self.receive(end)

    def exercise_midi_buffer(self):
        # TOS keeps 128 bytes of MIDI input, and Studio fetches none while it
        # paints a page. The recorder sends its meters and its clock then too.
        # What is lost there makes the song fall behind the recorder.
        meters = b"".join(bytes((175, i, 0)) for i in range(26))

        def bar_after(clocks, page=None):
            # The bar number on the screen after a run of the recorder.
            self.exchange("Play for a run of %d clocks" % clocks, lambda: self.key("p"),
                          bytes.fromhex("f0 7f 10 06 03 f7"))
            self.receive(b"\xf2\0\0\xfa")
            stream = b"".join(b"\xf8" * 8 + meters for _ in range(clocks // 8)) + b"\xf8" * (clocks % 8)
            if page:
                self.control("hatari-event keypress " + page)
                os.write(self.midi, stream)
                time.sleep(2)
            else:
                for at in range(0, len(stream), 60):
                    os.write(self.midi, stream[at:at+60])
                    time.sleep(.1)
                time.sleep(.5)
            shown = self.screenshot("bar").crop((404, 24, 500, 44)).tobytes()
            self.receive(b"\xfc")
            return shown

        first, second = bar_after(95), bar_after(97)
        self.expect("the second bar begins after 96 clocks", first != second)
        self.expect("no clock of the recorder is lost while a page is painted", bar_after(97, "3") == second)
        self.expect("nor while the next one is painted", bar_after(97, "4") == second)

    def exercise_moving_input(self):
        # While music plays, the meters of the recorder move, and its automatic
        # mix moves controls. Studio must not paint so often that its input waits
        # longer and longer: then it stops, starts and answers seconds late.
        note, stop = bytes.fromhex("90 3c 60"), b"\xfc"
        change = [0]

        def meters():
            return b"\xaf" + b"".join(bytes((i, 20 + (change[0] * 7 + i * 5) % 30)) for i in range(26))

        def controls():
            # Seventeen changes of a control that no fader shows: as many bytes.
            return b"".join(bytes((176 + i % 16, 16 + i // 16, (change[0] * 7 + i) % 128)) for i in range(17))

        def late(page, block, seconds=10):
            """Seconds from a Start of the recorder to the first note."""
            self.key(page)
            time.sleep(1.5)
            self.receive(b"\xf2\0\0\xfa")
            began = time.monotonic()
            due = 0
            while time.monotonic() - began < seconds:
                # 48 clocks and 12 blocks in a second, 684 bytes with the meters.
                os.write(self.midi, b"\xf8" * 4 + block())
                change[0] += 1
                due += 1 / 12
                time.sleep(max(0, began + due - time.monotonic()))
            offset = len(self.sent())
            os.write(self.midi, stop + b"\xf2\0\0\xfa" + b"\xf8" * 12)
            asked = time.monotonic()
            until(lambda: note in self.sent()[offset:], "no note after the recorder's Start", 60)
            waited = time.monotonic() - asked
            self.receive(stop)
            print(f"page {page}, {block.__name__}: the note came after {waited:.1f} s", flush=True)
            return waited

        self.receive(roland_data(0x55, [1], block=0, bank=6)) # the recorder says that it sends meters
        for page, name in zip("123468", ("Tracks", "Arrange", "Editor", "Session", "Audio", "Tracker")):
            self.expect(name + " follows the recorder at once while its meters move", late(page, meters) < 2)
        for page, name in zip("36", ("Editor", "Audio")):
            self.expect(name + " follows the recorder at once while its controls move", late(page, controls) < 2)

        def shown(tab):
            return self.screenshot("moving").getpixel((tab, 2)) == (0, 170, 136)

        def while_sending(data, pause, action):
            ended = Event()

            def send():
                while not ended.wait(pause):
                    os.write(self.midi, data())
                    change[0] += 1

            with ThreadPoolExecutor(max_workers=1) as pool:
                source = pool.submit(send)
                try:
                    return action()
                finally:
                    ended.set()
                    source.result()

        # Input without any pause does not hold the screen back for good.
        def open_session():
            time.sleep(1)
            self.key("4")
            until(lambda: shown(351), "Session is not painted while MIDI data comes", 20)
            return True

        self.expect("a page is painted while MIDI data comes without a pause",
                    while_sending(controls, .016, open_session))

        # The page that a click opens is painted at once. Until then the second
        # half of a double click would change a note of the Editor.
        def grids():
            seen = []
            for halves in (1, 2, 2, 2, 2):
                self.key("2")
                until(lambda: shown(181), "Arrange page did not open")
                self.point(209, 92)
                for _ in range(halves):
                    self.button(True)
                    self.button(False)
                    time.sleep(.1)
                until(lambda: shown(266), "a click on a bar did not open the Editor")
                time.sleep(1.5)
                frame = self.screenshot("moving")
                seen.append([frame.getpixel((52 + 36 * column, 2 * (64 + 9 * row)))
                             for column in range(16) for row in range(12)])
            return seen

        seen = while_sending(meters, 1 / 12, grids)
        print("  double clicks that changed a note:", sum(after != seen[0] for after in seen[1:]), "of", len(seen) - 1, flush=True)
        self.expect("a double click on a bar changes no note while the meters move", seen.count(seen[0]) == len(seen))
        self.receive(roland_data(0x55, [0], block=0, bank=6))
        time.sleep(3)

    def exercise_repaint_clicks(self):
        # Painting a page takes about 0.7 s, longer than a click. A click in
        # that time counts once, at the place where the button went down. The
        # second half of a double click, and a click on an alert of TOS, are
        # not meant for the page that the operator sees next.
        arrange, editor, session = 220, 305, 390

        def painted(tab, message):
            until(lambda: self.screenshot("click").getpixel((tab - 39, 2)) == (0, 170, 136), message)
            self.track_gem_pointer()
            self.track_gem_pointer()

        def press(down):
            xtest.fake_input(self.display, X.ButtonPress if down else X.ButtonRelease, 1)
            self.display.sync()
            time.sleep(.04)

        def slide(x, y):
            point = self.root.translate_coords(self.window, x, y * 2)
            xtest.fake_input(self.display, X.MotionNotify, root=self.root, x=point.x, y=point.y)
            self.display.sync()
            time.sleep(.02)

        def notes():
            # Four notes of the Editor: where the button goes down, where it
            # comes up, and the two that share a line or a column with both.
            frame = self.screenshot("click")
            return [frame.getpixel((52 + 36 * column, 2 * (64 + 9 * row)))
                    for column, row in ((4, 3), (6, 5), (6, 3), (4, 5))]

        def alert(name, start, answer):
            # A disk error during start() brings up an alert of TOS.
            def middle():
                return self.screenshot("alert").crop((180, 150, 440, 230)).tobytes()

            page, offset = middle(), len(self.sent())
            start()
            until(lambda: middle() != page, "no alert of TOS: " + name, 25)
            time.sleep(.5)
            answer()
            until(lambda: middle() == page, "the alert of TOS stays: " + name, 25)
            self.track_gem_pointer()
            self.track_gem_pointer()
            time.sleep(1)
            return self.sent()[offset:]

        def cancel(dx, dy):
            # Cancel lies over locator 4 of the page, with TOS 1.00 and 1.04.
            pointer = self.window.query_pointer()
            self.walk_mouse(pointer.win_x + dx, pointer.win_y // 2 + dy)
            press(True)
            press(False)

        def twice(dx, dy):
            # As in a slow double click: the alert is gone before the second one.
            cancel(dx, dy)
            time.sleep(.25)
            press(True)
            press(False)

        def saved(offset):
            return 'Frename("SONG1.TMP", "SONG1.MID")' in self.trace()[offset:]

        self.click(session, 5)
        painted(session, "Session page did not open")
        self.control("hatari-option --protect-floppy on")
        sent = alert("Save on a protected disk", lambda: self.click(230, 40), lambda: cancel(37, 86))
        x, y = self.gem_pointer()
        self.expect("a click on an alert of TOS sends nothing to the recorder",
                    sent == b"" and 241 <= x <= 279 and 119 <= y <= 129)

        sent = alert("Save on a protected disk again", lambda: self.click(230, 40), lambda: twice(37, 86))
        self.expect("a second click on Cancel of an alert sends nothing to the recorder", sent == b"")

        # Retry lies over locator 6. The save goes on for some seconds then, and
        # a click on Stop in that time is no click on the alert.
        def retry_twice():
            self.control("hatari-option --protect-floppy off")
            twice(120, 86)
            pointer = self.window.query_pointer()
            self.walk_mouse(pointer.win_x - 100, pointer.win_y // 2 - 109)
            press(True)
            press(False)

        offset = len(self.trace())
        sent = alert("Save on a protected disk, then Retry", lambda: self.click(230, 40), retry_twice)
        until(lambda: saved(offset), "MIDI save timed out after Retry", 25)
        self.expect("after a second click on Retry of an alert only the click on Stop counts",
                    sent == bytes((240, 127, 16, 6, 1, 247)))
        self.control("hatari-option --protect-floppy on")

        # More clicks on Save while it saves after Retry are impatience.
        def retry_and_save():
            self.control("hatari-option --protect-floppy off")
            cancel(120, 86)
            time.sleep(.25)  # TOS reads where the arrow is after the click
            pointer = self.window.query_pointer()
            self.walk_mouse(pointer.win_x - 120, pointer.win_y // 2 - 86)
            for _ in range(2):
                press(True)
                press(False)

        offset = len(self.trace())
        alert("Save on a protected disk, Retry and Save again", lambda: self.click(230, 40), retry_and_save)
        until(lambda: saved(offset), "MIDI save timed out after Retry and more clicks", 25)
        time.sleep(6)
        self.expect("clicks on Save while it saves after Retry do not save again",
                    self.trace()[offset:].count('Frename("SONG1.TMP", "SONG1.MID")') == 1)
        self.control("hatari-option --protect-floppy on")

        # A key that the alert took is not one that the page still waits for.
        def key_and_twice():
            self.control("hatari-event keypress 0x1f")
            time.sleep(.3)
            twice(37, 86)

        sent = alert("Save on a protected disk, a key and Cancel", lambda: self.click(230, 40), key_and_twice)
        self.expect("a second click on Cancel after a key in the alert sends nothing to the recorder", sent == b"")

        # A key that is held repeats, also between the two clicks and after the alert.
        def held_and_twice(dx):
            self.control("hatari-event keydown 0x4e")
            time.sleep(.8)
            twice(dx, 86)
            self.control("hatari-event keyup 0x4e")

        sent = alert("Save on a protected disk, a held key and Cancel", lambda: self.click(230, 40),
                     lambda: held_and_twice(37))
        self.expect("a second click on Cancel while a key is held sends nothing to the recorder", sent == b"")

        def disk_and_held():
            self.control("hatari-option --protect-floppy off")
            held_and_twice(120)

        offset = len(self.trace())
        sent = alert("Save on a protected disk, a held key and Retry", lambda: self.click(230, 40), disk_and_held)
        until(lambda: saved(offset), "MIDI save timed out after Retry with a held key", 25)
        self.expect("a second click on Retry while a key is held sends nothing to the recorder", sent == b"")
        self.control("hatari-option --protect-floppy on")

        # A captured mix is saved when the recorder has answered. No click and no
        # key brings up that alert.
        asked = len(self.sent())
        self.click(234, 149)
        reads = ((bytes.fromhex("f0 41 10 00 0e 11 02 06 20 00 00 10 48 f7"), roland_data(32, range(16))),
                 (bytes.fromhex("f0 41 10 00 0e 11 02 06 60 00 00 10 08 f7"), roland_data(96, range(46, 62))))
        until(lambda: reads[0][0] in self.sent()[asked:], "a captured mix does not read the recorder")
        self.receive(reads[0][1])
        until(lambda: reads[1][0] in self.sent()[asked:], "a captured mix does not read the pans")
        self.point(230, 40)
        sent = alert("Capture mix on a protected disk", lambda: os.write(self.midi, reads[1][1]), lambda: twice(37, 86))
        self.expect("a second click on Cancel of an alert that nobody asked for sends nothing to the recorder", sent == b"")

        def return_and(dx, dy):
            # Two clicks while it saves after Return.
            self.control("hatari-option --protect-floppy off")
            self.control("hatari-event keypress 0x1c")
            pointer = self.window.query_pointer()
            self.walk_mouse(pointer.win_x + dx, pointer.win_y // 2 + dy)
            for _ in range(2):
                press(True)
                press(False)

        offset = len(self.trace())
        alert("Save on a protected disk, Return and Save again", lambda: self.click(230, 40), lambda: return_and(0, 0))
        until(lambda: saved(offset), "MIDI save timed out after Return and more clicks", 25)
        time.sleep(6)
        self.expect("clicks on Save while it saves after Return do not save again",
                    self.trace()[offset:].count('Frename("SONG1.TMP", "SONG1.MID")') == 1)
        self.control("hatari-option --protect-floppy on")

        # A click on Stop beside the open alert does nothing. After Return the
        # next one at the same place is a new click.
        stop = bytes((240, 127, 16, 6, 1, 247))

        def beside_then_again():
            pointer = self.window.query_pointer()
            self.walk_mouse(pointer.win_x + 20, pointer.win_y // 2 - 23)
            press(True)
            press(False)
            time.sleep(.5)
            return_and(0, 0)

        offset = len(self.trace())
        sent = alert("Save on a protected disk, Stop beside the alert", lambda: self.click(230, 40), beside_then_again)
        until(lambda: saved(offset), "MIDI save timed out after a click beside the alert", 25)
        self.expect("a click on Stop beside an alert of TOS does not hold the next ones back", sent == stop * 2)
        self.control("hatari-option --protect-floppy on")

        # A click just before the alert opens is forgotten. The same click after
        # Return is a new one. VS recall 8 lies below the alert. The arrow has to
        # be there first: a press in the middle of its way counts at that place.
        mouse_state = self.find_mouse_state()

        def arrow():
            return struct.unpack(">HH", self.memory(mouse_state, "mouse-state"))

        def save_and_recall():
            self.click(230, 40)
            pointer, start = self.window.query_pointer(), arrow()
            slide(pointer.win_x + 210, pointer.win_y // 2 + 84)
            until(lambda: abs(arrow()[0] - start[0] - 210) <= 2 and abs(arrow()[1] - start[1] - 84) <= 2,
                  "the arrow does not reach VS recall 8")
            press(True)
            press(False)
            early.append(self.screenshot("alert").crop((180, 150, 440, 230)).tobytes() == plain)

        for attempt in range(5):
            early, plain = [], self.screenshot("alert").crop((180, 150, 440, 230)).tobytes()
            offset = len(self.trace())
            sent = alert("Save on a protected disk after a click", save_and_recall, lambda: return_and(0, 0))
            until(lambda: saved(offset), "MIDI save timed out after a click before the alert", 25)
            self.control("hatari-option --protect-floppy on")
            if early[0]:
                break
        else:
            raise AssertionError("no click fell before the alert")
        self.expect("a click before an alert of TOS does not hold the same one after it back",
                    sent == bytes((240, 127, 16, 6, 68, 2, 0, 15, 247)) * 2)

        # After Return in an alert, TOS 1.00 holds every click back until it
        # knows whether a second one follows.
        def retry():
            self.control("hatari-option --protect-floppy off")
            self.control("hatari-event keypress 0x1c")

        offset = len(self.trace())
        alert("Save on a protected disk, then Return", lambda: self.click(230, 40), retry)
        self.expect("Return in an alert of TOS tries again and saves", saved(offset))

        self.click(editor, 5)
        painted(editor, "Editor page did not open")
        # The first click falls into the start of a repaint, and the pointer
        # slips before the button comes up. The second one falls into the last
        # 0.2 s, less than that wait of TOS 1.00.
        for name, delay in (("early", .12), ("late", .55)):
            for attempt in range(8):
                self.point(209, 92)
                before = notes()
                self.control("hatari-event keypress 0x05")
                painted(session, "Session page before the click")
                self.control("hatari-event keypress 0x04")
                time.sleep(max(0, delay - .12))  # each control() takes 0.06 s
                back = self.next_loop()
                pointer = self.window.query_pointer()
                began = time.monotonic()
                press(True)
                if name == "early":
                    slide(pointer.win_x + 72, pointer.win_y // 2 + 18)
                press(False)
                inside = not back()
                until(back, "Studio does not end the repaint")
                left = time.monotonic() - began
                painted(editor, "Editor page after the click")
                after = notes()
                if inside and (name == "early" or left < .2):
                    break
                # Outside means too soon for the early click, too late for the late one.
                delay += left - .15 if inside else .05 if name == "early" else -.05
            else:
                raise AssertionError(f"no {name} click fell into its part of a repaint")
            self.expect(f"a click in the {name} part of a repaint counts once, where the button went down",
                        after[0] != before[0] and after[1:] == before[1:])

        # A double click on a bar opens the Editor. Its second half falls into
        # the repaint, and there is a note of the Editor under the pointer.
        for name in ("single", "double"):
            for attempt in range(5):
                self.key("0x03")
                painted(arrange, "Arrange page did not open")
                self.point(209, 92)
                press(True)
                press(False)
                inside = True
                if name == "double":
                    back = self.next_loop()
                    press(True)
                    press(False)
                    inside = not back()
                    until(back, "Studio does not end the repaint")
                painted(editor, f"a {name} click on a bar did not open the Editor")
                after = notes()
                if name == "single":
                    before = after
                if inside:
                    break
                before = after
            else:
                raise AssertionError("no second click fell into the repaint")
        self.expect("the second half of a double click on a bar changes no note", after == before)

        # A second press that is still down when the repaint of the first click
        # ends is a click of its own, at its own place. It waits for the arrow: a
        # movement and a press in one mouse packet are a press at the old place.
        def moved():
            x, y = arrow()
            return abs(x - 281) <= 2 and abs(y - 110) <= 2

        for attempt in range(5):
            self.last_target = None
            self.point(209, 92)
            before = notes()
            press(True)
            press(False)
            back = self.next_loop()
            pointer = self.window.query_pointer()
            slide(pointer.win_x + 72, pointer.win_y // 2 + 18)
            until(moved, "TOS does not get the movement of the mouse")
            press(True)
            inside = not back()
            until(back, "Studio does not end the repaint")
            time.sleep(.2)
            press(False)
            painted(editor, "Editor page after the second click")
            after = notes()
            if inside:
                break
        else:
            raise AssertionError("no second press fell into the repaint")
        self.expect("a second click that is held until after the repaint counts once, at its place",
                    after[0] != before[0] and after[1] != before[1] and after[2:] == before[2:])

        # The same again with a file call that a key began, so that no button
        # is down for Studio when the alert closes.
        self.click(session, 5)
        painted(session, "Session page did not open again")
        self.control("hatari-option --disk-a none")
        self.click(307, 40)  # Load, which asks first because of the edits
        sent = alert("Load without a disk", lambda: self.control("hatari-event keypress y"), lambda: cancel(-40, 86))
        x, y = self.gem_pointer()
        self.expect("a click on an alert that a key brought up sends nothing to the recorder",
                    sent == b"" and 241 <= x <= 279 and 119 <= y <= 129)
        self.click(307, 40)
        sent = alert("Load without a disk again", lambda: self.control("hatari-event keypress y"), lambda: twice(-40, 86))
        self.expect("a second click on an alert that a key brought up sends nothing to the recorder", sent == b"")
        self.click(307, 40)

        def disk_and_twice():
            self.control("hatari-option --disk-a " + str(self.folder / "studio.st"))
            time.sleep(1)
            twice(43, 86)

        sent = alert("Load without a disk, then Retry", lambda: self.control("hatari-event keypress y"), disk_and_twice)
        time.sleep(3)
        self.expect("a second click on Retry of an alert that a key brought up sends nothing to the recorder",
                    sent == b"")
        self.control("hatari-option --disk-a " + str(self.folder / "studio.st"))
        time.sleep(1)
        offset = len(self.trace())
        self.click(230, 40)
        until(lambda: saved(offset), "MIDI save timed out after the disk came back", 25)
        time.sleep(2)

    def find_mouse_state(self):
        # Line-A GCURX, GCURY, M_HID_CT and MOUSE_BT change with every mouse
        # packet, also while Studio paints. Their address depends on the TOS:
        # it is the first place in memory that follows the arrow.
        places = None
        for place in ((300, 90), (23, 132), (410, 57)):
            self.point(*place)
            arrow = struct.pack(">HH", *self.gem_pointer())
            memory = self.memory(0, "low-memory", 0x8000)
            here = {at for at in range(0, len(memory) - 8, 2) if memory[at:at+4] == arrow}
            places = here if places is None else places & here
        return min(places)

    def mouse_reader(self):
        # Gives a function that reads the arrow and the buttons (1 left, 2 right).
        # The buttons are those of the last mouse packet that TOS took. MOUSE_BT
        # does not do: TOS 1.00 misses about 2 of 100 changes of a button there
        # while a key is held, also without Studio's own mouse routine. The place
        # of the packet is the first one in memory that follows the left button.
        # A click on the time code does nothing.
        arrow, places = self.find_mouse_state(), None
        self.point(560, 17)
        for down in (False, True) * 3 + (False,):
            xtest.fake_input(self.display, X.ButtonPress if down else X.ButtonRelease, 1)
            self.display.sync()
            time.sleep(.3)
            memory = self.memory(0, "low-memory", 0x8000)
            here = {at for at, byte in enumerate(memory) if byte == (0xfa if down else 0xf8)}
            places = here if places is None else places & here
        packet = min(places)
        first = min(arrow, packet)
        size = max(arrow + 4, packet + 1) - first

        def read():
            memory = self.memory(first, "mouse-state", size)
            x, y = struct.unpack_from(">HH", memory, arrow - first)
            header = memory[packet - first]
            return x, y, header >> 1 & 1 | (header & 1) << 1

        return read

    def exercise_drag_ends(self):
        # Every new value of a fader or a pan starts a repaint, so the button
        # often comes up during one. The place where it came up decides, not
        # the place where the pointer is when Studio looks again. No value
        # lies beyond it: the recorder would follow, and jump back.
        tracks, arrange, editor, session = 135, 220, 305, 390
        fader, pan = bytes.fromhex("b0 07"), bytes.fromhex("b0 0a")
        mouse = self.mouse_reader()

        def painted(tab, message):
            until(lambda: self.screenshot("drag").getpixel((tab - 39, 2)) == (0, 170, 136), message)
            self.track_gem_pointer()
            self.track_gem_pointer()

        def arrived(ready, message):
            # The next step waits for this one. Two that come in one packet have no order.
            def look():
                x, y, buttons = mouse()
                return ready(x, y, buttons & 1)

            until(look, message)

        def button(down):
            xtest.fake_input(self.display, X.ButtonPress if down else X.ButtonRelease, 1)
            self.display.sync()

        def press(down):
            button(down)
            arrived(lambda x, y, left: left == down, "TOS does not get the mouse button")

        def together(*steps):
            # The emulator finds these steps at once. A movement and the button
            # after it get one mouse packet, a movement after the button gets the next.
            self.emulator.send_signal(signal.SIGSTOP)
            for step in steps:
                step()
            self.emulator.send_signal(signal.SIGCONT)

        def grab(x, y):
            # The host pointer can stand beside the GEM arrow. What this gives
            # takes places on the screen of the ST.
            self.last_target = None
            self.point(x, y)
            pointer = self.window.query_pointer()
            at_x, at_y = self.gem_pointer()
            dx, dy = pointer.win_x - at_x, pointer.win_y // 2 - at_y

            def to(x, y, wait=True):
                point = self.root.translate_coords(self.window, x + dx, (y + dy) * 2)
                xtest.fake_input(self.display, X.MotionNotify, root=self.root, x=point.x, y=point.y)
                self.display.sync()
                if wait:
                    arrived(lambda at_x, at_y, left: abs(at_x - x) <= 1 and abs(at_y - y) <= 1,
                            "TOS does not get the movement of the mouse")

            return to

        def values(offset, control):
            sent = self.sent()[offset:]
            return [sent[i + 2] for i in range(len(sent) - 2) if sent[i:i+2] == control]

        def near(value, wanted):
            return abs(value - wanted) <= 4  # two pixels

        def ends(sent, wanted):
            return near(sent[-1], wanted) and max(sent) <= wanted + 4

        # A whole drag inside the repaint of the page, without and with a key
        # after it: for the next page, or F5 for tracks 1 to 8. The emulator runs
        # slower for that long, or the waits would last longer than the repaint.
        on_fader, on_pan = ((23, 132), (23, 102), (23, 72)), ((10, 160), (40, 160), (70, 160))
        for name, desk, key, tab, control, places, first, last in (
                ("a fader let go in a repaint keeps the value of that place",
                 50, None, tracks, fader, on_fader, 2, 62),
                ("a key for another page in the same repaint does not change that",
                 50, "0x03", arrange, fader, on_fader, 2, 62),
                ("a key for other tracks in the same repaint does not change a pan",
                 160, "0x3f", tracks, bytes.fromhex("b8 0a"), on_pan, 11, 66)):
            start, end, away = places
            for attempt in range(5):
                self.click(desk, 181)
                painted(tracks, "Tracks page did not open")
                to = grab(*start)
                self.control("hatari-event keypress 0x05")
                painted(session, "Session page before the drag")
                offset = len(self.sent())
                self.control("hatari-option --slowdown 4")
                self.control("hatari-event keypress 0x02")
                time.sleep(.2)  # the emulator takes the key, and Studio leaves its loop
                back = self.next_loop()
                press(True)
                to(*end)
                press(False)
                to(*away)
                if key:
                    self.control("hatari-event keypress " + key)
                inside = not back()
                self.control("hatari-option --slowdown 1")
                until(back, "Studio does not end the repaint")
                painted(tab, "no page after the drag")
                if inside:
                    break
            else:
                raise AssertionError("no drag fell into a repaint")
            sent = values(offset, control)
            self.expect(name, len(sent) >= 2 and near(sent[0], first) and ends(sent, last))

        # A click high on a fader, and then the button goes down low on it and
        # stays down, both in one repaint. The fader follows the held button.
        for attempt in range(5):
            self.key("0x02")
            painted(tracks, "Tracks page did not open")
            to = grab(23, 72)
            self.control("hatari-event keypress 0x05")
            painted(session, "Session page before the click")
            offset = len(self.sent())
            self.control("hatari-option --slowdown 4")
            self.control("hatari-event keypress 0x02")
            time.sleep(.2)
            back = self.next_loop()
            press(True)
            press(False)
            to(23, 132)
            press(True)
            inside = not back()
            self.control("hatari-option --slowdown 1")
            until(back, "Studio does not end the repaint")
            until(lambda: values(offset, fader), "no value at the start of the drag")
            to(23, 102)
            press(False)
            self.track_gem_pointer()
            self.track_gem_pointer()
            time.sleep(.2)
            if inside:
                break
        else:
            raise AssertionError("no click fell into a repaint")
        sent = values(offset, fader)
        self.expect("a fader held after another click in the same repaint follows the mouse",
                    near(sent[0], 2) and ends(sent, 62))

        # A click on a tab is held until the repaint that it begins. In that
        # repaint come a key for the next page and a click where the first page
        # has a pan and the next one a bar, which opens in the editor.
        for attempt in range(5):
            self.key("0x05")
            painted(session, "Session page before the click")
            to = grab(tracks, 5)
            offset = len(self.sent())
            self.control("hatari-option --slowdown 4")
            press(True)
            back = self.next_loop()
            press(False)
            self.control("hatari-event keypress 0x03")
            to(90, 160)
            press(True)
            inside = not back()
            self.control("hatari-option --slowdown 1")
            until(back, "Studio does not end the repaint")
            press(False)
            painted(editor, "a click after a key in the same repaint does nothing")
            if inside:
                break
        else:
            raise AssertionError("no click fell into a repaint")
        self.expect("a key between two clicks acts before the second one",
                    not values(offset, bytes.fromhex("b1 0a")))
        self.key("0x02")
        painted(tracks, "Tracks page did not open")

        # Another page opens while a fader is held.
        to = grab(23, 132)
        offset = len(self.sent())
        press(True)
        until(lambda: values(offset, fader), "no value at the start of the drag")
        self.control("hatari-event keypress 0x03")
        painted(arrange, "Arrange page did not open")
        to(23, 102)
        press(False)
        self.track_gem_pointer()
        self.track_gem_pointer()
        self.expect("a fader held while another page opens keeps its value",
                    all(near(value, 2) for value in values(offset, fader)))
        self.key("0x02")
        painted(tracks, "Tracks page did not open")

        # Drags at the usual speed. The arrow goes on at once after the button
        # came up. The keyboard processor can also put a movement and a button
        # into one packet. Down, that is a drag from the place before the
        # movement. Up, the arrow stands where the movement leads.
        for name, control, places, away, first, last in (
                ("fader", fader, ((23, 132), (23, 117), (23, 102)), (23, 72), 2, 62),
                ("pan", pan, ((10, 160), (25, 160), (40, 160)), (70, 160), 11, 66)):
            start, middle, end = places
            for how, times in (("in the middle of a movement", 5), ("in the packet of a movement", 3)):
                drags = []
                for _ in range(times):
                    to = grab(*start)
                    offset = len(self.sent())
                    if how.startswith("in the packet"):
                        together(lambda: to(*middle, wait=False), lambda: button(True))
                        arrived(lambda x, y, left: left, "TOS does not get the mouse button")
                        until(lambda: values(offset, control), "no value at the start of the drag")
                        together(lambda: to(*end, wait=False), lambda: button(False))
                        arrived(lambda x, y, left: not left, "TOS does not get the mouse button")
                    else:
                        press(True)
                        until(lambda: values(offset, control), "no value at the start of the drag")
                        to(*end)
                        together(lambda: button(False), lambda: to(*away, wait=False))
                    to(*away)
                    self.track_gem_pointer()
                    self.track_gem_pointer()
                    time.sleep(.2)
                    drags.append(values(offset, control))
                self.expect(f"a {name} let go {how} stops there",
                            all(near(sent[0], first) and ends(sent, last) for sent in drags))

        # A drag is over when the button came up. The button goes down again beside
        # the fader, on the meter, and the mouse moves while it is held.
        to = grab(23, 132)
        offset = len(self.sent())
        press(True)
        until(lambda: values(offset, fader), "no value at the start of the drag")
        to(23, 102)
        press(False)
        self.track_gem_pointer()
        self.track_gem_pointer()
        time.sleep(.2)
        before = values(offset, fader)
        to(60, 102)
        press(True)
        to(60, 72)
        self.track_gem_pointer()
        self.track_gem_pointer()
        press(False)
        self.track_gem_pointer()
        self.track_gem_pointer()
        time.sleep(.2)
        self.expect("a button held beside a fader after a drag moves no fader",
                    ends(before, 62) and values(offset, fader) == before)

        # A disk message comes up while a fader is held: a captured mix is
        # saved when the recorder has answered twice. The operator lets go of
        # the fader first. The button is down again, beside the message, when
        # Return (Retry) closes it, and comes up when it is back. Then Cancel.
        reads = {bytes.fromhex("f0 41 10 00 0e 11 02 06 20 00 00 10 48 f7"): roland_data(32, range(16)),
                 bytes.fromhex("f0 41 10 00 0e 11 02 06 60 00 00 10 08 f7"): roland_data(96, range(46, 62))}
        self.click(session, 5)
        painted(session, "Session page did not open")
        self.control("hatari-option --protect-floppy on")
        asked = len(self.sent())
        self.click(234, 149)
        for request, answer in reads.items():
            until(lambda: request in self.sent()[asked:], "a captured mix does not read the recorder")
            if answer[7] == 6 and answer[8] == 32:
                self.receive(answer)
        self.key("0x02")
        painted(tracks, "Tracks page did not open again")
        to = grab(23, 132)

        def middle():
            return self.screenshot("drag").crop((180, 150, 440, 230)).tobytes()

        page = middle()
        offset = len(self.sent())
        press(True)
        to(23, 102)
        until(lambda: values(offset, fader) and near(values(offset, fader)[-1], 62), "the fader does not follow")
        self.receive(answer)
        until(lambda: middle() != page, "no alert of TOS for the captured mix", 25)
        time.sleep(.5)
        press(False)
        to(84, 108)
        press(True)
        commands = self.folder / "message.ini"
        commands.write_text("savebin message.bin 0x404 #4\n")
        self.control("hatari-debug b pc = ($404).l :once :trace :file " + str(commands))
        self.control("hatari-event keypress 0x1c")
        until((self.folder / "message.bin").exists, "Return does not close the alert of TOS")
        until(lambda: middle() != page, "the alert of TOS does not come back", 25)
        press(False)
        for step in (2, 3, 4):
            to(23 + 61 * step, 102 + 6 * step)  # to Cancel at (267, 126)
        press(True)
        press(False)
        until(lambda: middle() == page, "the alert of TOS stays", 25)
        self.track_gem_pointer()
        self.track_gem_pointer()
        time.sleep(1)
        x, y = self.gem_pointer()
        sent = values(offset, fader)
        there = [near(value, 62) for value in sent]
        self.expect("a fader held while a disk message comes up stops where it was let go",
                    all(there[there.index(True):]) and max(sent) <= 66
                    and 241 <= x <= 279 and 119 <= y <= 129)
        self.control("hatari-option --protect-floppy off")

    def exercise_event_order(self):
        # A page takes about 0.7 s to paint. What the operator does with both
        # mouse buttons and with keys in that time counts in its order, and
        # nothing gets lost. Only one press is not meant for the page that is
        # painted: the second half of a double click that opened it.
        tracks, arrange, editor, session = 135, 220, 305, 390
        fader, pan_2 = bytes.fromhex("b0 07"), bytes.fromhex("b1 0a")
        mouse = self.mouse_reader()

        def painted(tab, message):
            until(lambda: self.screenshot("order").getpixel((tab - 39, 2)) == (0, 170, 136), message)
            self.track_gem_pointer()
            self.track_gem_pointer()

        def button(down, number=1):
            xtest.fake_input(self.display, X.ButtonPress if down else X.ButtonRelease, number)
            self.display.sync()

        def arrived(ready, message):
            until(lambda: ready(*mouse()), message)

        def press(down, number=1):
            button(down, number)
            bit = 1 if number == 1 else 2
            arrived(lambda x, y, buttons: bool(buttons & bit) == down, "TOS does not get the mouse button")

        def grab(x, y):
            # Moves the arrow there. What this gives takes places on the screen of the ST.
            self.last_target = None
            self.point(x, y)
            pointer = self.window.query_pointer()
            at_x, at_y = self.gem_pointer()
            dx, dy = pointer.win_x - at_x, pointer.win_y // 2 - at_y

            def to(x, y):
                point = self.root.translate_coords(self.window, x + dx, (y + dy) * 2)
                xtest.fake_input(self.display, X.MotionNotify, root=self.root, x=point.x, y=point.y)
                self.display.sync()
                arrived(lambda at_x, at_y, _: abs(at_x - x) <= 1 and abs(at_y - y) <= 1,
                        "TOS does not get the movement of the mouse")

            return to

        def tap(number=1):
            press(True, number)
            press(False, number)

        def values(offset, control):
            sent = self.sent()[offset:]
            return [sent[i + 2] for i in range(len(sent) - 2) if sent[i:i+2] == control]

        def in_repaint(before, start, begin, steps, slowdown=4):
            # begin() starts a repaint and steps() have to end before it does.
            # The emulator runs slower for that long.
            for attempt in range(8):
                before()
                to = grab(*start)
                offset = len(self.sent())
                self.control(f"hatari-option --slowdown {slowdown}")
                begin()
                time.sleep(.2)  # the emulator takes it, and Studio leaves its loop
                back = self.next_loop()
                steps(to)
                inside = not back()
                self.control("hatari-option --slowdown 1")
                until(back, "Studio does not end the repaint")
                if inside:
                    return offset
                time.sleep(3)
            raise AssertionError("the steps did not fall into a repaint")

        def settled(offset):
            # Every click can begin a repaint of its own.
            def quiet():
                before = len(self.sent())
                for _ in range(3):
                    self.track_gem_pointer()
                time.sleep(.3)
                return len(self.sent()) == before

            until(quiet, "Studio does not come to rest")
            return self.sent()[offset:]

        def page(key, tab):
            def opened():
                self.key(key)
                painted(tab, "the page did not open: " + key)

            return opened

        def key(scan):
            return lambda: self.control("hatari-event keypress " + scan)

        def locate(slot):
            return bytes((240, 127, 16, 6, 68, 2, 0, 8 + slot, 247))

        def recall(slot):
            return 125 + 45 * slot, 124

        play, end = (bytes((240, 127, 16, 6, command, 247)) for command in (3, 1))

        # Session has eight buttons beside each other that send one message each.
        def clicks(*slots):
            def steps(to):
                for slot in slots:
                    to(*recall(slot))
                    tap()
            return steps

        offset = in_repaint(page("0x02", tracks), recall(0), key("0x05"), clicks(0, 1, 3))
        self.expect("every click in a repaint counts, in its order",
                    settled(offset) == locate(0) + locate(1) + locate(3))

        def again(to):
            press(False)
            tap()
            to(*recall(4))
            tap()

        offset = in_repaint(page("0x05", session), recall(2), lambda: press(True), again)
        self.expect("every click in the repaint that a click began counts",
                    settled(offset) == locate(2) * 2 + locate(4))

        # The right button is the joystick's Fire: Play, and Stop the next time.
        offset = in_repaint(page("0x02", tracks), recall(0), key("0x05"), lambda to: tap(3))
        self.expect("a short press of the right button in a repaint counts", settled(offset) == play)
        self.exchange("Stop after that", lambda: self.key("s"), end)

        def mixed(to):
            tap(3)
            clicks(5)(to)
            tap(3)

        offset = in_repaint(page("0x02", tracks), recall(0), key("0x05"), mixed)
        self.expect("both buttons act in their order", settled(offset) == play + locate(5) + end)

        # A key for the next page and then a click where the first page has a
        # pan and the next one a bar, which opens in the editor.
        def key_first(to):
            self.control("hatari-event keypress 0x03")
            to(90, 160)
            tap()

        offset = in_repaint(page("0x05", session), (120, 150), key("0x02"), key_first)
        settled(offset)
        painted(editor, "a click after a key in the same repaint does not open the bar")
        self.expect("a key before a click in the same repaint acts first", not values(offset, pan_2))

        def between(to):
            tap()
            self.control("hatari-event keypress 0x03")
            to(100, 130)
            to(90, 160)
            tap()

        offset = in_repaint(page("0x05", session), (90, 160), key("0x02"), between)
        settled(offset)
        painted(editor, "the click after the key does not open the bar")
        self.expect("a click before a key and one after it act on their pages", len(values(offset, pan_2)) == 1)

        # The second half of a slow double click on a bar: down in the repaint
        # that the first half began, and up after it.
        def notes():
            frame = self.screenshot("order")
            return [frame.getpixel((52 + 36 * column, 2 * (64 + 9 * row))) for column in range(16) for row in range(12)]

        for name in ("single", "double"):
            offset = in_repaint(page("0x03", arrange), (209, 92), tap,
                                lambda to: press(True) if name == "double" else None)
            time.sleep(.5)
            if name == "double":
                press(False)
            settled(offset)
            painted(editor, f"a {name} click on a bar did not open the Editor")
            if name == "single":
                before = notes()
        self.expect("the second half of a slow double click on a bar changes no note", notes() == before)

        # A key brings other tracks while a fader or a pan is held. Their
        # controls stay as they are, and so does the one that is held. Inputs
        # shows IN 1-8 or IN 9-10, as it was left.
        for name, desk, control, start, end_at, scan in (
                ("a pan held while other tracks come up keeps its value", 160, ("b8 0a",), (40, 160), (60, 160), "0x3f"),
                ("a fader held while the effects come up keeps its value", 50, ("b0 07",), (23, 132), (23, 102), "0x41"),
                ("an input fader held while tracks come up moves no track", 265, ("b1 44", "b9 44"), (103, 132), (103, 102), "0x3f")):
            self.key("0x02")
            painted(tracks, "Tracks page did not open")
            self.click(50, 181)
            self.click(desk, 181)
            to = grab(*start)
            offset = len(self.sent())
            press(True)
            until(lambda: any(values(offset, bytes.fromhex(one)) for one in control), "no value at the start of the drag")
            self.control("hatari-event keypress " + scan)
            time.sleep(1.5)
            to(*end_at)
            time.sleep(.5)
            press(False)
            sent = settled(offset)
            controls = [sent[i:i+3] for i in range(len(sent) - 2) if 0xb0 <= sent[i] < 0xc0]
            self.expect(name, len(controls) == 1 and controls[0][:2].hex(" ") in control)
        self.key("0x3f")
        time.sleep(1)

        # The operator holds a key, lets go and clicks Stop. TOS repeats the key
        # faster than Studio paints. All repeats count, before the click, and
        # Stop does not wait until each of them was painted.
        def low_fader():
            page("0x02", tracks)()
            self.click(50, 181)
            self.click(23, 130)

        def held(name, open_page, scan, steps):
            open_page()
            grab(250, 17)
            offset = len(self.sent())
            self.control("hatari-event keydown " + scan)
            time.sleep(2)
            self.control("hatari-event keyup " + scan)
            tap()
            began = time.monotonic()
            until(lambda: end in self.sent()[offset:], "no Stop after a held key: " + name, 40)
            waited = time.monotonic() - began
            sent = settled(offset)
            print(f"Stop {waited:.2f} s after the click: {name}", flush=True)
            self.expect(f"Stop does not wait for the repaints of a held key: {name}", waited < 1.5)
            went = values(offset, fader)
            self.expect(f"Stop goes out once after a held key: {name}", sent.endswith(end) and sent.count(end) == 1)
            if steps:
                self.expect(f"every repeat of a held key acts before the click on Stop: {name}",
                            len(went) >= 30 and all(b - a == 1 for a, b in zip(went, went[1:])))

        held("Arrange", page("0x03", arrange), "0x03", False)
        held("Tracks", low_fader, "0x4e", True)

        # A held key alone. Every repeat counts, and Studio is not busy with
        # them for long after the key is let go. F10 is Stop on every page.
        def repeated(name, open_page, scan, steps):
            open_page()
            offset = len(self.sent())
            self.control("hatari-event keydown " + scan)
            time.sleep(2)
            self.control("hatari-event keyup " + scan)
            self.control("hatari-event keypress 0x44")
            began = time.monotonic()
            until(lambda: end in self.sent()[offset:], "no Stop by key after a held key: " + name, 60)
            waited = time.monotonic() - began
            sent = settled(offset)
            went = values(offset, fader)
            print(f"Stop {waited:.2f} s after its key: {name}, {len(went)} steps of the fader", flush=True)
            self.expect(f"Stop by key does not wait for the repaints of a held key: {name}", waited < 1)
            self.expect(f"every repeat of a held key counts, before Stop: {name}",
                        sent.endswith(end) and sent.count(end) == 1 and
                        (not steps or (len(went) >= 30 and all(b - a == 1 for a, b in zip(went, went[1:])))))

        repeated("Arrange", page("0x03", arrange), "0x03", False)
        repeated("Tracks", low_fader, "0x4e", True)

        # A full stream of MIDI data for another device takes most of the time
        # of the ST, and the repeats of a key wait. The screen still shows the
        # fader on its way.
        def followed():
            low_fader()
            offset = len(self.sent())
            os.write(self.midi, (bytes((0xf0, 0x7d)) + bytes(range(28)) + b"\xf7") * 800)  # 8 s
            time.sleep(.5)
            self.control("hatari-event keydown 0x4e")
            began, shown = time.monotonic(), []
            for at in (1.5, 3, 4.5):
                time.sleep(max(0, began + at - time.monotonic()))
                shown.append(self.screenshot("order").crop((0, 138, 80, 270)).tobytes())
            self.control("hatari-event keyup 0x4e")
            self.control("hatari-event keypress 0x44")
            until(lambda: end in self.sent()[offset:], "no Stop by key after a held key under a full stream", 60)
            time.sleep(4)
            settled(offset)
            return len(set(shown))

        self.expect("the screen follows a held key while a full stream of MIDI data comes in", followed() == 3)

        # More keys can wait than the ring of TOS holds, because the AES keeps
        # some too. A click after them still comes after all of them. On the
        # Tracker keypad + changes the brush, on Tracks it moves the fader.
        def overfull():
            low_fader()
            self.key("0x09")
            time.sleep(1.5)
            grab(135, 5)
            offset = len(self.sent())
            os.write(self.midi, (bytes((0xf0, 0x7d)) + bytes(range(28)) + b"\xf7") * 1200)  # 12 s
            time.sleep(.5)
            self.control("hatari-event keydown 0x4e")
            time.sleep(8)
            self.control("hatari-event keyup 0x4e")
            tap()
            until(lambda: self.screenshot("order").getpixel((tracks - 39, 2)) == (0, 170, 136),
                  "the click on Tracks after a long held key is lost", 60)
            time.sleep(5)
            settled(offset)
            return values(offset, fader)

        self.expect("a click after more keys than TOS keeps comes after all of them", overfull() == [])

        # The same with a click on Stop, on the page that takes longest to paint.
        # Until Stop is sent Studio paints nothing. The time is the one of the ST.
        def behind_many(open_page, scan, seconds):
            open_page()
            grab(250, 17)
            offset = len(self.sent())
            stream = bytes((0xf0, 0x7d)) + bytes(range(28)) + b"\xf7"  # 100 of them take a second
            os.write(self.midi, stream * (100 * (2 * seconds + 2)))
            time.sleep(.5)
            self.control("hatari-event keydown " + scan)
            time.sleep(seconds)
            self.control("hatari-event keyup " + scan)

            def ticks():
                return struct.unpack(">L", self.memory(0x4ba, "ticks"))[0]

            tap()
            began = ticks()
            until(lambda: end in self.sent()[offset:], "no Stop behind many keys", 60)
            waited = (ticks() - began) / 200
            time.sleep(3)
            sent = settled(offset)
            went = values(offset, fader)
            print(f"Stop {waited:.2f} s after the click behind many keys, {len(went)} steps of the fader", flush=True)
            return waited, went, sent.endswith(end) and sent.count(end) == 1

        waited, _, last = behind_many(page("0x03", arrange), "0x03", 6)
        self.expect("Stop does not wait for repaints while many keys are carried out before it", last and waited < 7)
        # About 70 repeats in 3 s, and most of them still wait when the click comes.
        _, went, last = behind_many(low_fader, "0x4e", 3)
        self.expect("a click on Stop throws no key away that waits before it",
                    last and len(went) >= 60 and all(b - a == 1 for a, b in zip(went, went[1:])))

        # Three bus switches one after the other. The recorder wants 30 ms
        # between two writes, and it gets every one of them.
        self.click(580, 181)
        self.click(400, 30)
        asked = self.sent()[-14:]
        self.expect("Read asks for the bus switches", asked[:6] == bytes.fromhex("f0 41 10 00 0e 11"))
        bank, start = asked[7], asked[8]
        self.receive(roland_data(start, [0] * 16, bank=bank))

        def switches(to):
            for place in (105, 183):
                to(place, 77)
                tap()

        sent = settled(in_repaint(lambda: None, (27, 77), tap, switches, 10))
        self.expect("every bus switch clicked in a repaint reaches the recorder",
                    [at for at in range(16) if roland_data(start + at, [1], bank=bank) in sent] == [0, 1, 2])

        # A click on the tab of the inputs also changes between its two halves.
        def inputs():
            time.sleep(1)
            return self.screenshot("order").crop((170, 100, 640, 340)).tobytes()

        self.click(50, 181)
        self.click(265, 181)
        before = inputs()
        for attempt in range(2):  # it stays at one half when each one shows the same
            offset = in_repaint(lambda: self.click(50, 181), (265, 181), tap, lambda to: tap(), 10)
            self.expect("a double click on the tab of the inputs keeps their half", inputs() == before)
        in_repaint(lambda: None, (265, 181), tap, lambda to: tap(), 10)
        self.expect("a double click on the open tab of the inputs shows their other half", inputs() != before)
        self.click(265, 181)
        self.expect("one more click shows the first half again", inputs() == before)
        self.click(50, 181)

        # Clicks on Save while it saves are impatience. A click elsewhere counts.
        self.key("0x05")
        painted(session, "Session page did not open")
        offset, traced = len(self.sent()), len(self.trace())
        to = grab(230, 40)
        tap()
        for _ in range(3):
            tap()
        to(*recall(6))
        tap()
        saves = lambda: self.trace()[traced:].count('Frename("SONG1.TMP", "SONG1.MID")')
        until(saves, "MIDI save timed out", 25)
        until(lambda: self.sent()[offset:] == locate(6), "a click elsewhere during a save is lost", 25)
        time.sleep(3)
        self.expect("clicks on Save while it saves do not save again", saves() == 1)

        # More clicks than Studio keeps, while a captured mix is saved. None of
        # them leaves the fader at the mouse when the button is up.
        reads = {bytes.fromhex("f0 41 10 00 0e 11 02 06 20 00 00 10 48 f7"): roland_data(32, range(16)),
                 bytes.fromhex("f0 41 10 00 0e 11 02 06 60 00 00 10 08 f7"): roland_data(96, range(46, 62))}
        asked, traced = len(self.sent()), len(self.trace())
        self.click(234, 149)
        for request, answer in reads.items():
            until(lambda: request in self.sent()[asked:], "a captured mix does not read the recorder")
            if answer[7] == 6 and answer[8] == 32:
                self.receive(answer)
        self.key("0x02")
        painted(tracks, "Tracks page did not open again")
        to = grab(23, 102)
        offset = len(self.sent())
        os.write(self.midi, answer)
        until(lambda: 'Fcreate("VSMIX.TMP"' in self.trace()[traced:], "the captured mix is not saved")
        saved = lambda: 'Frename("VSMIX.TMP", "VSMIX.SYX")' in self.trace()[traced:]
        for _ in range(20):
            button(True)
            time.sleep(.04)
            button(False)
            time.sleep(.04)
        inside = not saved()
        until(saved, "Snapshot save timed out", 25)
        settled(offset)
        to(23, 72)
        time.sleep(.5)
        sent = values(offset, fader)
        self.expect("more clicks than Studio keeps leave no fader at the mouse",
                    inside and sent and all(abs(value - 62) <= 4 for value in sent))

    def start_again(self, first_paint=None):
        # From the desktop. The place of the program depends on the files that
        # were saved, and Hatari writes the image when the disk comes out.
        log = self.folder / "hatari.log"
        removals = lambda: log.read_bytes().count(b"has been removed from drive")
        before = removals()
        self.control("hatari-option --disk-a none")
        until(lambda: removals() > before, "The disk does not come out")
        self.control("hatari-option --disk-a " + str(self.folder / "studio.st"))
        time.sleep(1)
        # Its pointer can be anywhere: go to the corner first.
        offset, traced = len(self.sent()), len(self.trace())
        self.control("hatari-event keydown 0x38")
        for scan, steps in (("0x4b", 82), ("0x50", 27), ("0x4d", 40), ("0x48", 12)):
            for _ in range(steps):
                self.control("hatari-event keypress " + scan)
        self.control("hatari-event keyup 0x38")
        self.point_at_program()
        self.control("hatari-event doubleclick")
        until(lambda: re.search(r'Pexec\(0, "(?:A:\\)?ISOBRONT\.PRG"', self.trace()[traced:]),
              "GEM did not start Studio again")
        if first_paint:
            # Studio takes over the vectors for the mouse and for the end of a
            # program directly before it paints its first page.
            # From the icon the arrow goes down to where that page has a fader.
            self.control("hatari-event keydown 0x38")
            for _ in range(8):
                self.control("hatari-event keypress 0x50")
            self.control("hatari-event keyup 0x38")
            commands = self.folder / "installed.ini"
            commands.write_text("savebin installed.bin 0x408 #4\n")
            self.control("hatari-debug b ($408).l < $e00000 :once :trace :file " + str(commands))
            until((self.folder / "installed.bin").exists, "Studio does not take its vectors", 40)
            self.control("hatari-option --slowdown 4")
            back = self.next_loop()
            first_paint()
            inside = not back()
            self.control("hatari-option --slowdown 1")
            if not inside:
                raise AssertionError("the first paint was over before the click")
        # Nothing answers its reads, so they take their full time.
        self.control("hatari-option --fast-forward on")
        until(lambda: bytes.fromhex("f0 41 10 00 0e 11 02 11 01 00 00 01 6b f7")
              in self.sent()[offset:], "The second start did not finish the reads", 40)
        self.control("hatari-option --fast-forward off")
        self.last_target = None

    def exercise_crash(self):
        # After bombs TOS ends the program without asking it, and its memory
        # is free. A routine of Studio that stayed in a vector would run
        # whatever lies there then: the next mouse packet ends the desktop with
        # bombs too, and TOS starts again.
        def desktop():
            # The disk window's title and first line. The colours of Studio
            # stay after a crash, so only the drawing is compared.
            rgb = self.screenshot("desktop").crop((70, 28, 400, 60)).tobytes()
            pixels = [rgb[i:i+3] for i in range(0, len(rgb), 3)]
            colours = list(dict.fromkeys(pixels))
            return [colours.index(pixel) for pixel in pixels]

        # With TOS 1.00 the desktop takes about 2 s to draw itself again.
        self.control("hatari-option --fast-forward on")
        time.sleep(2)
        self.control("hatari-option --fast-forward off")
        before = desktop()
        self.start_again()
        commands = self.folder / "crash.ini"
        commands.write_text("r pc=0\n")
        offset = len(self.trace())
        self.control("hatari-debug b AesOpcode = #79 :once :trace :file " + str(commands))

        def ended():
            # Pterm0() or Pterm(-1) after bombs, Pterm(0) when Studio ends itself.
            return re.findall(r"\b(Pterm0?\([^)]*\))", self.trace()[offset:])

        until(ended, "TOS did not end the crashed program", 20)
        until(lambda: desktop() == before, "GEM did not come back after the crash", 18)

        # The operator goes on clicking while Studio starts. Nothing of that is
        # meant for the page that comes up: this is a fader of it.
        def impatient():
            for number in (1, 3):
                for kind in (X.ButtonPress, X.ButtonRelease):
                    xtest.fake_input(self.display, kind, number)
                    self.display.sync()
                    time.sleep(.3)

        before = len(self.sent())
        self.start_again(impatient)
        crashes = ended()
        time.sleep(1)
        started = self.sent()[before:]
        self.expect("a click while Studio paints its first page does nothing",
                    not any(0xb0 <= byte < 0xc0 for byte in started) and b"\xf0\x7f" not in started)
        # Nothing answered its reads, so the joystick asks for the faders.
        offset = len(self.sent())
        self.joystick("Up")
        until(lambda: bytes.fromhex("f0 41 10 00 0e 11 02 06 20 00 00 10 48 f7") in self.sent()[offset:],
              "the joystick does not work after a crash and a second start")
        self.click(305, 5)
        until(lambda: self.screenshot("crash").getpixel((266, 2)) == (0, 170, 136),
              "the mouse does not work after a crash and a second start")
        self.expect("after a crash of Studio the desktop and the next start work",
                    len(crashes) == 1 and crashes != ["Pterm(0)"])

    def exercise_takes(self):
        read_all = bytes.fromhex("f0 41 10 00 0e 11 02 00 00 00 00 20 5e f7")
        read_last = bytes.fromhex("f0 41 10 00 0e 11 02 00 1f 00 00 01 5e f7")
        self.exchange("Takes opens with a read of all 16 statuses and V-Tracks",
                      lambda: self.click(462, 5), read_all)
        # Withhold the initial reply. Only the same read may be retried.
        first_read = len(self.sent())
        until(lambda: len(self.sent()) >= first_read + 2*len(read_all),
              "Missing bounded V-Track read retries", 12)
        self.expect("missing V-Track data retries two reads without writes",
                    self.sent()[first_read:] == read_all * 2)
        self.click(110, 34)  # Tracks 9-16
        self.exchange("picking track 16 take 16 sends no MIDI",
                      lambda: self.click(610, 164), b"")
        reply = roland_data(16, [0] * 15 + [3], bank=0)
        damaged = bytearray(reply)
        damaged[-2] ^= 1
        self.receive(damaged)
        self.exchange("an unconfirmed V-Track permits only a read",
                      lambda: self.click(287, 34), read_all)
        self.exchange("VS V-Track reply has no echo", lambda: self.receive(reply), b"")
        self.move(635, 172)
        self.control("hatari-debug screenshot takes.png")
        until(lambda: (self.folder / "takes.png").exists(), "Missing Takes screenshot")
        with Image.open(self.folder / "takes.png") as screenshot:
            pixels = screenshot.convert("RGB")
        self.expect("Takes grid distinguishes active 4 from selected 16 on track 16",
                    pixels.getpixel((235, 328)) == (0, 170, 136)
                    and pixels.getpixel((600, 328)) == (238, 102, 0)
                    and pixels.getpixel((610, 328)) == (238, 238, 204))
        self.receive(bytes([250]))
        self.exchange("V-Track apply blocked during playback",
                      lambda: self.click(288, 34), b"")
        self.receive(bytes([252]))
        self.exchange("Apply writes V-Track 16 to track 16 and queries it",
                      lambda: self.click(288, 34), roland_data(31, [15], bank=0) + read_last)
        self.exchange("pending V-Track write is not repeated",
                      lambda: self.click(288, 34), b"")
        self.receive(roland_data(31, [15], bank=0))
        self.exchange("confirmed take is not rewritten", lambda: self.click(288, 34), b"")
        self.exchange("joystick stages previous take", lambda: self.joystick("Left"), b"")
        self.exchange("joystick selection applies to the same track",
                      lambda: self.click(288, 34), roland_data(31, [14], bank=0) + read_last)
        # The recorder can decline an edit. Keep its reported value visible.
        self.receive(roland_data(31, [8], bank=0))
        self.move(635, 172)
        self.control("hatari-debug screenshot take-reply.png")
        with Image.open(self.folder / "take-reply.png") as screenshot:
            pixels = screenshot.convert("RGB")
        self.expect("recorder reply overrides the requested take",
                    pixels.getpixel((390, 328)) == (0, 170, 136)
                    and pixels.getpixel((580, 328)) == (238, 238, 204))
        self.exchange("manual read requests status and takes again",
                      lambda: self.click(204, 33), read_all)
        bulk = roland_data(0, [1] * 15 + [2] + list(range(16)), bank=0)
        self.exchange("combined status and V-Track dump has no echo",
                      lambda: self.receive(bulk), b"")
        self.move(635, 172)
        read_position = len(self.sent())
        def bulk_displayed():
            nonlocal read_position
            later = self.sent()[read_position:]
            if later:
                assert later == read_all, "Only a V-Track read can be retried"
                read_position += len(later)
                self.receive(bulk)
            frame = self.screenshot("takes-bulk")
            return all(frame.getpixel((144 + (row + 8) * 31, 132 + row * 28))
                       == (0, 170, 136) for row in range(8))
        until(bulk_displayed, "Visible V-Track selection differs from the recorder dump")
        print("PASS all eight visible active takes follow the recorder dump")

    def exercise_midi_burst(self, count):
        self.launch()
        self.click(462, 5)
        self.move(635, 172)
        self.control("hatari-debug trace gemdos,midi,midi_raw")
        expected = bytearray()
        missed = []
        for index in range(count):
            value = (index + 1) % 16
            packet = roland_data(0, [1] * 16 + [value] * 16, bank=0)
            expected.extend(packet)
            os.write(self.midi, packet)
            time.sleep(.23)

            def updated():
                image = self.screenshot("burst-takes")
                return all(image.getpixel((144 + value * 31, 132 + row * 28)) ==
                           (0, 170, 136) for row in range(8))

            try:
                until(updated, "Waiting for all eight displayed V-Tracks", 1.5)
            except RuntimeError:
                missed.append(index + 1)
        self.control("hatari-debug trace gemdos,midi")
        self.control("hatari-shortcut quit")
        trace = self.trace()
        wire = bytes(int(v, 16) for v in re.findall(r"MIDI: read byte -> \$([\da-fA-F]+)", trace))
        chip = bytes(int(v, 16) for v in re.findall(r"midi read fffc06 rdr=0x([\da-fA-F]+)", trace))
        print(f"{count} bulk messages, {len(expected)} sent bytes, {len(wire)} Hatari input bytes, "
              f"{len(chip)} Atari ACIA reads, missed screen updates {missed}", flush=True)
        assert wire == expected and chip == expected and not missed

    def exercise_mixer_restart(self):
        # Withhold the first track level dump, truncate the track pan dump,
        # and keep input 10 silent until the operator requests another read.
        values = {
            32: [0, 127, 87, 48, 96, 64, 3, 101, 28, 52, 107, 22, 79, 12, 46, 99],
            96: list(range(10, 122, 7)),
            48: list(range(7, 107, 10)),
            112: list(range(120, 20, -10)),
        }
        quit_reader, allow_input_10 = Event(), Event()
        reads = []
        # Each start of the program first asks who the recorder is. This one does not answer.
        identity = bytes.fromhex("f0 7e 10 06 01 f7")

        def recorder():
            offset = 0
            while not quit_reader.wait(.005):
                if not (self.folder / "out.bin").exists():
                    continue
                data = self.sent()[offset:]
                if data.startswith(identity):
                    offset += len(identity)
                    data = data[len(identity):]
                while len(data) >= 14:
                    req, data = data[:14], data[14:]
                    offset += 14
                    assert req[:6] == bytes.fromhex("f0 41 10 00 0e 11"), req.hex()
                    assert req[-1] == 247 and sum(req[6:-1]) % 128 == 0, req.hex()
                    if req[6:8] != bytes([2, 6]):
                        continue
                    start, n = req[8], req[11]
                    base = next((b for b, v in values.items() if b <= start < b+len(v)), None)
                    if base is None:
                        continue
                    reads.append((start, n))
                    if base == 32 and n == 16:
                        # An unsolicited panel CC supplies just track 3.
                        os.write(self.midi, bytes([0xb2, 7, values[32][2]]))
                        continue
                    end = min(start+n, base+len(values[base]))
                    if base == 96 and start == 96 and n == 16:
                        start += 5
                    if base == 48 and not allow_input_10.is_set():
                        end = min(end, 57)
                    if base == 32 and start == 32 and n > 1:
                        continue
                    if start < end:
                        os.write(self.midi, roland_data(start, values[base][start-base:end-base]))

        def check_strips(name, base, pan_base, first, count):
            def matches():
                image = self.screenshot(name)
                for col in range(count):
                    ch = first + col
                    level, pan = values[base][ch], values[pan_base][ch]
                    x = col * 80
                    cyan = (0, 170, 136)
                    rows = [y for y in range(70, 135) if image.getpixel((x+18, 2*y)) == cyan]
                    top = 70 + (127-level)*61//127
                    missing = base == 48 and ch == 9 and not allow_input_10.is_set()
                    if rows != ([] if missing else list(range(top, top+4))):
                        return False
                    if image.getpixel((x+5+(pan-1)*66//126, 328)) != cyan:
                        return False
                return True
            until(matches, name, 5)
            print("PASS", name, flush=True)

        with ThreadPoolExecutor(max_workers=1) as pool:
            worker = pool.submit(recorder)
            try:
                desktop = self.screenshot("gem-before-first-launch")
                self.launch()
                check_strips("untouched-tracks-1-8", 32, 96, 0, 8)
                self.click(160, 181)
                check_strips("untouched-tracks-9-16", 32, 96, 8, 8)
                self.click(265, 181)
                check_strips("untouched-inputs-1-8", 48, 112, 0, 8)
                self.click(265, 181)
                check_strips("silent-input-has-no-invented-level", 48, 112, 8, 2)
                self.expect("lost and partial dumps retried down to individual missing controls",
                            (32, 1) in reads and (57, 1) in reads
                            and any(96 <= a < 101 and n <= 5 for a, n in reads)
                            and all(not (a <= 34 < a+n) for a, n in reads if 32 <= a < 48 and n < 16))
                self.exchange("silent recorder has bounded recovery", lambda: time.sleep(2), b"")
                allow_input_10.set()
                self.exchange("strip heading selects without starting any MIDI read",
                              lambda: self.click(124, 31), b"")
                self.click(370, 5)
                self.click(588, 148)
                self.key("0x02")
                check_strips("explicit-Read-mix-recovers-input-without-touching-slider", 48, 112, 8, 2)
                sent = self.sent()
                self.expect("after the identity request only complete read requests went out",
                            sent.startswith(identity) and len(sent) % 14 == 6 and all(
                                sent[i:i+6] == bytes.fromhex("f0 41 10 00 0e 11")
                                for i in range(6, len(sent), 14)))

                # Return to GEM, change recorder levels while Studio is closed,
                # and launch the same PRG again from the same floppy.
                self.click(320, 100)  # empty area beside inputs 9 and 10
                trace_offset = len(self.trace())
                self.key("q")
                until(lambda: "Pterm" in self.trace()[trace_offset:], "Studio did not exit to GEM")
                values[32][:8] = [127, 0, 13, 21, 36, 61, 79, 97]
                offset = len(self.sent())
                # GEM rebuilds the disk window after Pterm. Its pointer may
                # return at a different position from the original cold boot.
                region = (70, 28, 400, 60)
                until(lambda: self.screenshot("gem-before-relaunch").crop(region).tobytes() ==
                      desktop.crop(region).tobytes(), "GEM did not restore the disk window", 18)
                self.control("hatari-event keydown 0x38")
                for scan, steps in (("0x4b", 82), ("0x50", 27), ("0x4d", 40), ("0x48", 12)):
                    for _ in range(steps):
                        self.control("hatari-event keypress " + scan)
                self.control("hatari-event keyup 0x38")
                self.point_at_program()
                self.screenshot("gem-relaunch-pointer")
                self.control("hatari-event doubleclick")
                until(lambda: 'Pexec(0, "ISOBRONT.PRG"' in self.trace()[trace_offset:], "GEM did not reopen Studio")
                until(lambda: bytes.fromhex("f0 41 10 00 0e 11 02 11 01 00 00 01 6b f7")
                      in self.sent()[offset:], "Second launch did not finish the reads", 22)
                check_strips("reopened-program-shows-new-recorder-levels", 32, 96, 0, 8)
                sent = self.sent()[offset:]
                self.expect("reopening only reads the recorder",
                            sent.startswith(identity) and len(sent) % 14 == 6 and all(
                                sent[i:i+6] == bytes.fromhex("f0 41 10 00 0e 11")
                                for i in range(6, len(sent), 14)))
            finally:
                quit_reader.set()
                worker.result()
        self.control("hatari-shortcut quit")

    def exercise_mixer_input(self, diagnostic):
        self.launch()
        if diagnostic:
            until(lambda: 'Frename("MIX01.TMP", "MIX01.JSN")' in self.trace(),
                  "Missing automatic startup capture", 25)
            time.sleep(1.5)
            self.point(300, 193)
            self.key("l")
            # A short click beside everything while a page is painted. It is
            # over before the AES is asked for the buttons.
            self.control("hatari-option --slowdown 4")
            self.control("hatari-event keypress 0x03")
            time.sleep(.3)
            # The arrow goes on, and the trace still tells where the click was.
            self.button(True)
            self.button(False)
            pointer = self.window.query_pointer()
            self.move(pointer.win_x, pointer.win_y // 2 - 90)
            self.control("hatari-option --slowdown 1")
            self.key("0x02")
        def highlighted(label, screenshot, coordinate):
            # Wait for the 8 MHz ST to present its next complete framebuffer.
            began = time.monotonic()
            until(lambda: self.screenshot(screenshot).getpixel(coordinate) == (0, 170, 136), label, 4)
            print(f"PASS {label} ({time.monotonic()-began:.2f} s to observe)", flush=True)

        self.key("0x03")
        highlighted("keyboard opens Arrange before incoming fader traffic", "keys-quiet", (181, 2))
        self.key("0x02")
        highlighted("keyboard returns to Tracks before incoming fader traffic", "keys-quiet-tracks", (96, 2))
        offset = len(self.sent())
        finish = Event()

        def faders():
            level = 0
            while not finish.wait(.03):
                # Running-status fader changes and real-time clocks across
                # four strips while the other tracks await parameter data.
                packet = b"".join(bytes((0xb0+ch, 7, level, 248, 7, (level+1) % 128))
                                  for ch in range(4))
                os.write(self.midi, packet)
                level = (level+2) % 128

        with ThreadPoolExecutor(max_workers=1) as pool:
            sender = pool.submit(faders)
            try:
                self.key("u")  # Explicit read while several positions are unknown.
                self.click(25, 31)
                self.key("0x03")
                highlighted("keyboard opens Arrange during recorder fader traffic", "keys-live", (181, 2))
                self.key("0x02")
                highlighted("keyboard returns to Tracks during fader traffic", "tracks-live", (96, 2))
                self.click(445, 31)
                highlighted("mouse selects track 6 during incomplete reads and fader traffic", "mouse-live", (404, 52))
                self.joystick("Right")
                highlighted("joystick selects track 7 while recorder faders move", "stick-live", (484, 52))
                self.click(125, 31)
            finally:
                finish.set()
                sender.result()
        levels = roland_data(32, [127, 0, 64, 16])
        self.receive(levels)
        until(lambda: self.screenshot("faders-final").getpixel((18, 142)) == (0, 170, 136),
              "Recorder fader did not reach the screen")
        sent = self.sent()[offset:]
        self.expect("explicit refresh, header selections and incoming faders produced only reads", bool(sent)
                    and len(sent) % 14 == 0 and all(sent[i:i+6] == bytes.fromhex("f0 41 10 00 0e 11")
                                                   for i in range(0, len(sent), 14)))
        if diagnostic:
            until(lambda: 'Frename("MIX02.TMP", "MIX02.JSN")' in self.trace(), "Missing second trace", 35)
            time.sleep(2)
        self.key("q")
        until(lambda: "Pterm(0)" in self.trace(), "Studio failed to exit normally")
        self.control("hatari-shortcut quit")

    def exercise(self):
        self.launch()
        self.exchange("unknown arm state requests track status without writing",
                      lambda: self.click(20, 45), bytes.fromhex("f0 41 10 00 0e 11 02 00 00 00 00 01 7d f7"))
        self.receive(roland_data(0, [1], bank=0))
        self.exchange("mouse arms track 1", lambda: self.click(20, 45), bytes.fromhex("b0 03 40"))
        self.exchange("same Arm button disarms track 1", lambda: self.click(20, 45), bytes.fromhex("b0 03 20"))
        self.receive(roland_data(0, [0x22], bank=0))
        self.exchange("recorder's externally armed track returns to Play",
                      lambda: self.click(20, 45), bytes.fromhex("b0 03 20"))
        self.exchange("status label sends nothing", lambda: self.click(20, 57), b"")
        offset = len(self.sent())
        self.move(23, 133)
        self.button(True)
        self.move(23, 101)
        self.move(23, 70)
        self.button(False)
        drag = self.sent()[offset:]
        self.expect("fader drag sends endpoints and intermediate values",
                    drag[:3] == bytes.fromhex("b0 07 00") and drag[-3:] == bytes.fromhex("b0 07 7f")
                    and len(drag) >= 9)
        self.exchange("incoming CC and meter have no echo",
                      lambda: self.receive(bytes.fromhex("b1 07 40 af 00 2d")), b"")
        self.joystick("Right")
        self.exchange("joystick trims track 2", lambda: self.joystick("Up"), bytes.fromhex("b1 07 41"))
        for cmd in (3, 1):
            self.exchange("fire sends MMC " + str(cmd), lambda: self.joystick("Control_R"),
                          bytes((240, 127, 16, 6, cmd, 247)))
        for cmd in (3, 1):
            offset = len(self.sent())
            self.button(True, 3)
            self.button(False, 3)
            self.expect("right mouse sends MMC " + str(cmd),
                        self.sent()[offset:] == bytes((240, 127, 16, 6, cmd, 247)))
        self.key("r")
        self.exchange("declining Record sends nothing", lambda: self.key("n"), b"")
        for key, cmd in (("r", None), ("y", 6), ("o", 7), ("s", 1)):
            self.exchange("transport key " + key, lambda: self.key(key),
                          bytes((240, 127, 16, 6, cmd, 247)) if cmd else b"")
        self.receive(bytes.fromhex("f1 04 f1 11 f1 23 f1 32 f1 42 f1 51 f1 61 f1 72"))
        self.move(635, 193)
        self.control("hatari-debug screenshot tracks.png")
        # Track 1 and input 1 have independent meter IDs. 0x35 (-0.25 dB)
        # is the first amber step. Values above 0x36 are undocumented.
        self.exchange("input meter data has no MIDI echo",
                      lambda: self.receive(bytes.fromhex("af 10 35 19 1b 10 7f")), b"")

        def meter_height(name, column, reading, color):
            def drawn():
                frame = self.screenshot(name)
                x = 75 + column * 80
                colored = [y for y in range(78, 134) if frame.getpixel((x, 2*y)) == color]
                return colored == list(range(133-reading, 133))

            until(drawn, name)
            print("PASS", name, flush=True)

        meter_height("track-1-meter", 0, 45, (0, 170, 136))
        self.click(259, 181)
        meter_height("input-1-meter", 0, 53, (238, 102, 0))
        self.click(259, 181)
        meter_height("input-10-meter", 1, 27, (0, 170, 136))
        self.click(579, 182)
        self.click(405, 32)
        route = roland_data(32, [0] * 16, bank=7)
        damaged = bytearray(route)
        damaged[-2] ^= 1
        self.receive(damaged)
        request = bytes.fromhex("f0 41 10 00 0e 11 02 07 20 00 00 10 47 f7")
        self.exchange("invalid routing reply permits only a fresh read",
                      lambda: self.click(27, 77), request)
        self.receive(route)
        self.exchange("routing edit and read-back request", lambda: self.click(27, 77),
                      roland_data(32, [1], bank=7) + request)
        self.click(468, 181)
        effect = bytearray(128)
        effect[1] = 1  # Delay
        self.receive(roland_data(0, effect, block=4, bank=0))
        offset = len(self.sent())
        self.click(380, 162)
        self.expect("Delay switch writes both parameter bytes",
                    self.sent()[offset:].startswith(roland_data(14, [0, 1], block=4, bank=0)))
        self.click(369, 5)
        offset = len(self.sent())
        self.click(234, 149)
        levels = roland_data(32, range(16))
        pans = roland_data(96, range(46, 62))
        reads={bytes.fromhex("f0 41 10 00 0e 11 02 06 20 00 00 10 48 f7"):levels,
               bytes.fromhex("f0 41 10 00 0e 11 02 06 60 00 00 10 08 f7"):pans}
        def return_requested_snapshot():
            nonlocal offset
            packet=self.sent()[offset:offset+14]
            if len(packet)==14:
                assert packet in reads,packet.hex(" ")
                offset+=14
                self.receive(reads[packet])
            return 'Frename("VSMIX.TMP", "VSMIX.SYX")' in self.trace()
        until(return_requested_snapshot,"Snapshot save timed out",30)
        time.sleep(2)
        self.click(345, 147)
        offset = len(self.sent())
        self.key("y")
        until(lambda: len(self.sent()) >= offset + 54, "Snapshot recall timed out")
        self.expect("snapshot round trip", self.sent()[offset:] == levels + pans)
        self.click(287, 4)
        self.click(56, 165)
        self.control("hatari-debug screenshot editor.png")
        self.click(370, 4)
        self.click(480, 148)
        self.expect("Session enables and queries Roland meter transmission",
                    roland_data(0x55, [1], block=0, bank=6) in self.sent()
                    and bytes.fromhex("f0 41 10 00 0e 11 00 06 55 00 00 01 24 f7") in self.sent())
        self.click(241, 82)
        self.click(30, 16)
        self.key("p")
        self.receive(bytes.fromhex("92 43 5a"))
        self.receive(bytes.fromhex("82 43 00"))
        self.receive(bytes.fromhex("af 36 03 ae 36 03"))
        self.receive(roland_data(0x55, [0], block=0, bank=6))
        self.receive(bytes.fromhex("af 21 02"))
        self.key("s")
        self.click(227, 41)
        until(lambda: 'Frename("SONG1.TMP", "SONG1.MID")' in self.trace(), "MIDI save timed out", 18)
        time.sleep(2)
        self.click(307, 40)
        time.sleep(4)
        offset = len(self.sent())
        self.click(30, 16)
        self.key("p")
        until(lambda: bytes.fromhex("af 21 02") in self.sent()[offset:],
              "Timed keyboard pressure missing from replay", 8)
        self.key("s")
        playback = self.sent()[offset:]
        self.expect("saved editor note and captured take play after reload",
                    all(bytes.fromhex(msg) in playback for msg in
                        ("90 3c 60", "80 3c 00", "92 43 5a", "82 43 00")))
        self.expect("reloaded keyboard pressure plays without a malformed meter event",
                    bytes.fromhex("ae 36 03") in playback and bytes.fromhex("af 21 02") in playback
                    and bytes.fromhex("af 36 03") not in playback)
        self.click(30, 16)
        self.click(241, 82)
        self.click(76, 82)
        self.exchange("external clock waits for VS Start", lambda: self.key("p"),
                      bytes.fromhex("f0 7f 10 06 03 f7"))
        offset = len(self.sent())
        self.receive(bytes([250] + [248] * 12 + [252]))
        returned = self.sent()[offset:]
        self.expect("VS Start and clock drive editor note and release",
                    bytes.fromhex("90 3c 60") in returned and bytes.fromhex("80 3c 00") in returned
                    and bytes.fromhex("f0 7f") not in returned)
        self.exercise_missed_start()
        self.exercise_midi_buffer()
        self.exercise_moving_input()
        self.exercise_repaint_clicks()
        self.exercise_drag_ends()
        self.exercise_event_order()
        self.exercise_takes()
        self.leave()
        self.exercise_crash()
        self.leave()
        self.control("hatari-shortcut quit")

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rom", required=True, type=Path)
    parser.add_argument("--xvfb", default="Xvfb")
    parser.add_argument("--disk", type=Path, default=Path(__file__).with_name("ISOBRONT.ST"),
                        help="release image or physical floppy read-back to exercise")
    parser.add_argument("--identity", action="store_true", help="verify recorder identification on screen")
    parser.add_argument("--transport-timing", action="store_true", help="test the VSREMOTE.TOS MIDI timing display")
    parser.add_argument("--soak-minutes", type=int, help="run one uninterrupted session against the virtual recorder")
    parser.add_argument("--sidecart-control", action="store_true", help="exercise the ISOCTRL.ST serial bridge")
    parser.add_argument("--mailbox", choices=["ISOCTRL", "VSCTRL"], default="ISOCTRL",
                        help="mailbox folder for --sidecart-control (VSCTRL is the one of old firmware)")
    parser.add_argument("--burst", type=int, metavar="COUNT",
                        help="trace incoming bulk MIDI packets through the serial chip and the Takes display")
    parser.add_argument("--mixer-restart", action="store_true",
                        help="exercise automatic mixer reads with missing and partial replies")
    parser.add_argument("--mixer-input", choices=["release", "trace"],
                        help="exercise mouse, keyboard and joystick while receiving fader data")
    args = parser.parse_args()
    if args.soak_minutes is not None and args.soak_minutes < 1:
        parser.error("--soak-minutes must be positive")
    if args.burst is not None and args.burst < 1:
        parser.error("--burst must be at least 1")
    folder = Path(tempfile.mkdtemp(prefix="isobront-test-"))
    print("Test evidence", folder, flush=True)
    disk = folder / "studio.st"
    shutil.copyfile(args.disk, disk)
    os.mkfifo(folder / "midiin")
    with ExitStack() as stack:
        midi = os.open(folder / "midiin", os.O_RDWR | os.O_NONBLOCK)
        stack.callback(os.close, midi)
        number = stack.enter_context((folder / "display").open("w"))
        xlog = stack.enter_context((folder / "xserver.log").open("w"))
        server = subprocess.Popen([args.xvfb, "-displayfd", str(number.fileno()), "-screen",
                                   "0", "900x700x24", "-nolisten", "tcp", "-noreset"],
                                  pass_fds=(number.fileno(),), stdout=xlog, stderr=xlog)
        stack.callback(stop, server)
        until(lambda: (folder / "display").read_text().strip(), "Xvfb did not start")
        display_name = ":" + (folder / "display").read_text().strip()
        env = dict(os.environ, DISPLAY=display_name, SDL_VIDEODRIVER="x11", SDL_AUDIODRIVER="dummy")
        log = stack.enter_context((folder / "hatari.log").open("w"))
        drive_options = []
        if args.sidecart_control:
            from sidecart import hatari_gate
            drive_options = hatari_gate.prepare(folder, args.mailbox)
        emulator = subprocess.Popen([
            "hatari", "--machine", "st", "--memsize", "1", "--monitor", "rgb", "--tos",
            str(args.rom.resolve()), "--disk-a", str(disk), "--joy1", "keys", "--borders", "off",
            "--zoom", "1", "--statusbar", "off", "--cmd-fifo", "control", "--midi-out",
            str(folder / "out.bin"), "--midi-in", str(folder / "midiin"), "--sound", "off",
            "--confirm-quit", "off", "--fast-forward", "on", "--trace", "gemdos,midi",
            "--trace-file", "trace.log", *drive_options], cwd=folder, env=env, stdout=log, stderr=log)
        stack.callback(stop, emulator)
        until(lambda: (folder / "control").exists(), "Hatari did not start")
        time.sleep(2)
        conn = display.Display(display_name)
        stack.callback(conn.close)
        bench = Bench(folder, conn, midi, emulator)
        if args.transport_timing:
            from test_transport_timing import exercise
            exercise(bench, args.rom)
        elif args.soak_minutes:
            from test_studio_soak import exercise
            exercise(bench, args.rom, args.soak_minutes)
        elif args.identity:
            from test_identity_hatari import exercise
            exercise(bench,args.rom)
        elif args.sidecart_control:
            hatari_gate.exercise(bench,args.rom)
        elif args.mixer_input:
            bench.exercise_mixer_input(args.mixer_input == "trace")
        elif args.mixer_restart:
            bench.exercise_mixer_restart()
        elif args.burst:
            bench.exercise_midi_burst(args.burst)
        else:
            bench.exercise()
        if emulator.wait(timeout=10):
            raise RuntimeError("Hatari failed")
        if args.mixer_input == "trace":
            def read_capture(number):
                return json.loads(subprocess.check_output(["mtype", "-i", disk, f"::MIX{number:02}.JSN"]))
            first, second = read_capture(1), read_capture(2)
            assert all(doc["elapsed"] >= 3600 and doc["dropped_bytes"] == 0 and doc["text_base"] > 0
                       and len(bytes.fromhex(doc["tos_crash_area"])) == 108 for doc in (first, second))
            assert all(v is None for v in first["mixer"][0])
            assert second["mixer"][0][:4] == [127, 0, 64, 16]
            assert [row[0] for row in second["events"]] == sorted(row[0] for row in second["events"])
            assert {row[1] for row in second["events"]} == {"rx", "rq1", "input", "key"}
            inputs = [bytes.fromhex(row[2]) for row in second["events"] if row[1] == "input"]
            assert any(row[6] & 8 for row in inputs)
            short = [i for i, row in enumerate(inputs) if row[4] == 1 and row[2] * 256 + row[3] >= 188]
            assert short, "a short click in a repaint is not in the trace, at its place"
            assert inputs[short[-1] + 1][4] == 0 and not any(row[4] & ~3 for row in inputs)
            rx = b"".join(bytes.fromhex(r[2]) for r in second["events"] if r[1] == "rx")
            assert roland_data(32, [127, 0, 64, 16]) in rx
            print("PASS both JSON files read back from floppy with raw MIDI, requests, input samples and mixer state")
        if args.transport_timing or args.soak_minutes or args.identity or args.sidecart_control or args.burst or args.mixer_restart or args.mixer_input:
            return
        actual = subprocess.check_output(["mtype", "-i", disk, "::VSMIX.SYX"])
        assert actual == roland_data(32, range(16)) + roland_data(96, range(46, 62))
        smf = subprocess.check_output(["mtype", "-i", disk, "::SONG1.MID"])
        assert smf.startswith(b"MThd") and smf.endswith(bytes.fromhex("ff 2f 00"))
        assert bytes.fromhex("af 36 03") not in smf
        assert bytes.fromhex("ae 36 03") in smf and bytes.fromhex("af 21 02") in smf
        print("PASS malformed meter pairs excluded and keyboard pressure retained on disk")
        print("PASS files read back from emulated floppy")

if __name__ == "__main__":
    main()

