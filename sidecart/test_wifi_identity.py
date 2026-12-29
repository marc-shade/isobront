"""Meet firmware from before and after the name Isobront, over real loopback TLS.

The server counts every connection, so a command that went out twice or a try
that was not needed shows. With ISO_MBEDTLS=DIR (the pinned Pico SDK's
lib/mbedtls) the firmware's own TLS server is built and asked as well.
"""
from contextlib import contextmanager
import json
import os
from pathlib import Path
import secrets
import socket
import ssl
import struct
import subprocess
import sys
import tempfile
from threading import Thread
import time
import unittest
from unittest.mock import patch

from . import relay
from .control import transact
from .test_wifi import server_context
from .wifi import IDENTITIES, WifiTarget, forget_key, wifi_connection

HERE = Path(__file__).resolve().parent
NEW, OLD = IDENTITIES
# A stand-in for the codec of the other project. gem_control.py needs a batch
# and an acknowledgement, not their meaning.
CODEC = '''
def make_batch(session, seq, commands):
    return f"{session} {seq} {commands[0]}".encode()
def parse_ack(data):
    session, seq, _ = data.decode().split(" ", 2)
    return dict(session=session, seq=int(seq), ok=True)
'''


def answer(line):
    """The replies that the programs under test wait for."""
    request = json.loads(line)
    if "gem" in request:
        return dict(gem=request["gem"], result="ok", part=0, hex=request["cmd"])
    if "diag" in request:
        return dict(diag=1, source="pico", gem=dict(polls=dict(opens=1)), studio=dict(polls=dict(opens=1)))
    return dict(v=1, id=request["id"], result="ok", page=0, desk=0, strip=1, bank=1, track=1, pending=0)


class Cartridge:
    """A TLS server that keeps what each connection brought.

    connections has one list for each connection: the identity that opened it,
    or None when the handshake failed, and then the lines that came.
    """

    def __init__(self, key, identities, *, delay=0, leave=None):
        self.key, self.identities, self.delay, self.leave = key, identities, delay, leave
        self.connections = []

    def handle(self, sock):
        seen = [None]
        self.connections.append(seen)
        offered = []

        def key_for(identity):
            offered.append(identity)
            return self.key if identity in self.identities else b""

        context = server_context(self.key)
        context.set_psk_server_callback(key_for)
        time.sleep(self.delay)
        if self.leave == "hello":
            sock.recv(4096)
            sock.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
            return
        tls = context.wrap_socket(sock, server_side=True)
        seen[0] = offered[-1]
        with tls, tls.makefile("rb") as lines:
            if self.leave == "handshake":
                tls.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
                return
            for line in lines:
                seen.append(line)
                if self.leave == "command":
                    tls.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
                    return
                if self.leave != "silence":
                    tls.sendall(json.dumps(answer(line)).encode() + b"\n")

    @contextmanager
    def listen(self):
        with socket.create_server(("127.0.0.1", 0)) as listener:
            listener.settimeout(20)

            def serve():
                while True:
                    try:
                        sock, _ = listener.accept()
                    except OSError:
                        return
                    with sock:
                        sock.settimeout(20)
                        try:
                            self.handle(sock)
                        except OSError:
                            pass  # The client under test left. The lists hold what it did.

            worker = Thread(target=serve, daemon=True)
            worker.start()
            try:
                yield listener.getsockname()
            finally:
                listener.shutdown(socket.SHUT_RDWR)
                worker.join(timeout=10)

    @property
    def names(self):
        return [seen[0] for seen in self.connections]


@unittest.skipUnless(getattr(ssl, "HAS_PSK", False), "requires OpenSSL PSK and Python 3.13+")
class IdentityTest(unittest.TestCase):
    def setUp(self):
        self.key = secrets.token_bytes(32)
        self.enterContext(patch.dict(os.environ))
        forget_key(os.environ)
        os.environ["ISOBRONT_WIFI_PSK"] = self.key.hex()
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))

    def test_firmware_of_every_age(self):
        self.assertEqual((NEW, OLD), ("isobront", "vs-studio"))
        for known, names in (((NEW, OLD), [NEW]), ((NEW,), [NEW]), ((OLD,), [None, OLD])):
            cartridge = Cartridge(self.key, known)
            with self.subTest(known=known), cartridge.listen() as endpoint:
                with wifi_connection(endpoint) as tls:
                    self.assertEqual(transact(tls, "S", (), 5)["result"], "ok")
                self.assertEqual(cartridge.names, names)
                self.assertEqual(len(cartridge.connections[-1]), 2, "one command")
        cartridge = Cartridge(self.key, ())
        with cartridge.listen() as endpoint:
            with self.assertRaisesRegex(ssl.SSLError, "UNKNOWN_PSK_IDENTITY"), wifi_connection(endpoint):
                self.fail("a server without the identity was accepted")
        self.assertEqual(cartridge.names, [None, None])

    def test_other_failures_open_no_second_connection(self):
        os.environ["ISOBRONT_WIFI_PSK"] = secrets.token_hex(32)
        cartridge = Cartridge(self.key, IDENTITIES)
        with cartridge.listen() as endpoint, self.assertRaises(ssl.SSLError), wifi_connection(endpoint):
            self.fail("a wrong key was accepted")
        self.assertEqual(cartridge.names, [None])
        os.environ["ISOBRONT_WIFI_PSK"] = self.key.hex()
        cartridge = Cartridge(self.key, IDENTITIES, leave="hello")
        with cartridge.listen() as endpoint, self.assertRaises(OSError), wifi_connection(endpoint):
            self.fail("a server that hung up was accepted")
        self.assertEqual(cartridge.names, [None])

    def test_break_after_the_handshake_sends_nothing_again(self):
        for known in (IDENTITIES, (OLD,)):
            before = [None] * (known == (OLD,))
            for leave, commands in (("handshake", 0), ("command", 1)):
                cartridge = Cartridge(self.key, known, leave=leave)
                with self.subTest(known=known, leave=leave):
                    with cartridge.listen() as endpoint, self.assertRaises(OSError):
                        with wifi_connection(endpoint) as tls:
                            transact(tls, "K", [ord("+")], 5)
                    self.assertEqual(cartridge.names, before + [known[0]])
                    self.assertEqual(len(cartridge.connections[-1]) - 1, commands)

    def test_one_time_limit_for_both_tries(self):
        cartridge = Cartridge(self.key, (OLD,), delay=.8)
        with cartridge.listen() as endpoint, self.assertRaises(TimeoutError):
            with wifi_connection(endpoint, timeout=1.2):
                self.fail("the second try had a time limit of its own")
        self.assertEqual(len(cartridge.connections), 2)

    def test_the_accepted_identity_comes_first_next_time(self):
        target = WifiTarget(None)
        for known, names in (((OLD,), [None, OLD]), ((OLD,), [OLD]), (IDENTITIES, [OLD]),
                             ((NEW,), [None, NEW]), (IDENTITIES, [NEW])):
            cartridge = Cartridge(self.key, known)
            with self.subTest(known=known), cartridge.listen() as endpoint:
                target.endpoint = endpoint
                with wifi_connection(target) as tls:
                    transact(tls, "S", (), 5)
                self.assertEqual(cartridge.names, names)

    def program(self, name, endpoint, *arguments):
        host, port = endpoint
        return subprocess.run([sys.executable, "-B", HERE/name, "--wifi", f"{host}:{port}", *arguments],
                              capture_output=True, text=True, timeout=30)

    def test_both_command_programs_with_old_firmware(self):
        (self.root/"scripts").mkdir()
        (self.root/"scripts/remote.py").write_text(CODEC)
        (self.root/"scripts/stprobe.py").touch()
        for name, arguments in (("control.py", ["key", "+"]), ("gem_control.py", ["--bench", self.root, "status"])):
            cartridge = Cartridge(self.key, (OLD,))
            with self.subTest(program=name), cartridge.listen() as endpoint:
                done = self.program(name, endpoint, *arguments)
                self.assertEqual(done.returncode, 0, done.stderr)
                self.assertEqual(cartridge.names, [None, OLD])
                self.assertEqual(len(cartridge.connections[-1]), 2, "one command")

    def relay(self, endpoint, *arguments, **environment):
        host, port = endpoint
        proc = self.enterContext(subprocess.Popen(
            [sys.executable, "-B", relay.__file__, "--wifi", f"{host}:{port}", "--directory", self.root/"link",
             *arguments], env=dict(os.environ, **environment), stdout=subprocess.PIPE, stderr=subprocess.PIPE))
        self.addCleanup(lambda: proc.poll() is None and proc.terminate())
        return proc

    def wait(self, ready, proc):
        end = time.monotonic() + 30
        while not ready():
            self.assertIsNone(proc.poll(), proc.poll() is not None and proc.stderr.read())
            self.assertLess(time.monotonic(), end)
            time.sleep(.05)

    def test_relay_comes_back_with_the_identity_that_worked(self):
        # Every session dies at the first probe, so the relay connects again.
        cartridge = Cartridge(self.key, (OLD,), leave="command")
        with cartridge.listen() as endpoint:
            proc = self.relay(endpoint, "--debug-log", self.root/"remote.jsonl", "--pico-stats")
            self.wait(lambda: cartridge.names.count(OLD) >= 3, proc)
            proc.terminate()
            proc.communicate(timeout=10)
        self.assertEqual(cartridge.names[:4], [None, OLD, OLD, OLD])

    def test_diary_variables_and_folder(self):
        state = self.root/"state"
        os.environ["XDG_STATE_HOME"] = str(state)
        new, old = self.root/"new.jsonl", self.root/"old.jsonl"
        wanted = (({"ISOBRONT_DEBUG_LOG": str(new), "VS_STUDIO_DEBUG_LOG": str(old)}, new),
                  ({"VS_STUDIO_DEBUG_LOG": str(old)}, old), ({}, state/"isobront/remote.jsonl"))
        for number, (variables, path) in enumerate(wanted, 1):
            with self.subTest(variables=list(variables)):
                cartridge = Cartridge(self.key, IDENTITIES)
                with cartridge.listen() as endpoint:
                    proc = self.relay(endpoint, **variables)
                    self.wait((self.root/"link/output").is_fifo, proc)
                    proc.terminate()
                    proc.communicate(timeout=10)
                self.assertIn('"connected"', path.read_text())
                self.assertEqual(len([*self.root.glob("*.jsonl"), *state.rglob("*.jsonl")]), number)

    def test_relay_forgets_both_keys_before_it_connects(self):
        os.environ.update(VS_STUDIO_WIFI_PSK="1", ISOBRONT_WIFI_PSK_FILE="2", VS_STUDIO_WIFI_PSK_FILE="3")
        left = []

        def connect(*_, **__):
            left.extend(name for name in os.environ if "WIFI_PSK" in name)
            raise OSError("the environment is noted")

        with (patch.object(sys, "argv", ["relay.py", "--wifi", "127.0.0.1", "--directory", str(self.root/"link")]),
              patch.object(relay, "wifi_connection", connect), patch.object(relay.signal, "signal"),
              patch.object(sys, "stderr")):
            self.assertEqual(relay.main(), 1)
        self.assertEqual(left, [])

    @unittest.skipUnless(os.environ.get("ISO_MBEDTLS"), "set ISO_MBEDTLS to the pinned Pico SDK's lib/mbedtls")
    def test_firmware_server(self):
        from .build_firmware import check_wifi_tls
        check_wifi_tls(self.root, Path(os.environ["ISO_MBEDTLS"]).resolve())
        gate = self.root/"host/wifi_tls_gate"
        for key, names in ((self.key, 1), (secrets.token_bytes(32), 0)):
            with socket.create_server(("127.0.0.1", 0)) as listener:
                target = WifiTarget(listener.getsockname())
                servers = []

                def serve():
                    while True:
                        try:
                            sock, _ = listener.accept()
                        except OSError:
                            return
                        with sock:
                            servers.append(subprocess.run([gate, str(sock.fileno()), "0"], input=key,
                                                          pass_fds=(sock.fileno(),), capture_output=True, timeout=30))

                worker = Thread(target=serve, daemon=True)
                worker.start()
                with self.subTest(right_key=bool(names)):
                    if names:
                        for contexts in (target.contexts, target.contexts[::-1]):
                            target.contexts = contexts
                            with wifi_connection(target) as tls:
                                tls.sendall(b'{"diag":1}\n')
                                self.assertIn(b'"source":"pico"', tls.recv(640))
                    else:
                        with self.assertRaises(OSError), wifi_connection(target):
                            self.fail("the firmware took a wrong key")
                listener.shutdown(socket.SHUT_RDWR)
                worker.join(timeout=30)
                self.assertEqual(len(servers), 2 if names else 1)


if __name__ == "__main__":
    unittest.main()
