"""Authenticated TLS 1.2 client for the cartridge command port."""
import argparse
from contextlib import contextmanager
import ipaddress
import os
from queue import Empty, Queue
import re
import socket
import ssl
from threading import Thread
import time


DEFAULT_PORT = 41680
CIPHER = "PSK-AES128-GCM-SHA256"
# Firmware from before the name Isobront knows only the second one.
IDENTITIES = ("isobront", "vs-studio")
# Names of the variable with the key. The second one is from before the new name.
KEY_NAMES = ("ISOBRONT_WIFI_PSK", "VS_STUDIO_WIFI_PSK")


def address(value):
    """Parse a hostname or IP, optionally followed by a port (bracket IPv6)."""
    match = re.fullmatch(r"(?:\[([^\]]+)\]|([^\s:/\[\]]+))(?::([0-9]{1,5}))?", value)
    if not match:
        raise argparse.ArgumentTypeError("expected HOST[:PORT] or [IPv6][:PORT]")
    ipv6, host, port = match.groups()
    if ipv6 is not None:
        try:
            host = str(ipaddress.IPv6Address(ipv6))
        except ValueError as exc:
            raise argparse.ArgumentTypeError("invalid IPv6 address") from exc
    number = int(port) if port else DEFAULT_PORT
    if not 1 <= number <= 65535:
        raise argparse.ArgumentTypeError("Wi-Fi port must be in 1..65535")
    return host, number


def forget_key(environment):
    """Remove the key, and the name of a file with it, from what a program passes on."""
    for name in KEY_NAMES:
        environment.pop(name, None)
        environment.pop(name + "_FILE", None)


def client_context(identity=IDENTITIES[0]):
    # The old name counts only when the new one is not set at all. A new one with
    # a mistake is reported, never replaced by a key that may be out of use.
    name = next((name for name in KEY_NAMES if name in os.environ), KEY_NAMES[0])
    encoded = os.environ.get(name, "")
    if not re.fullmatch(r"[0-9a-fA-F]{64}", encoded):
        raise ValueError(f"{name} must contain exactly 64 hex digits")
    if not getattr(ssl, "HAS_PSK", False):
        raise RuntimeError("--wifi requires Python 3.13+ with OpenSSL PSK support")
    key = bytes.fromhex(encoded)
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    ctx.minimum_version = ctx.maximum_version = ssl.TLSVersion.TLSv1_2
    # The selected suite authenticates both peers with the PSK.
    ctx.check_hostname = False
    ctx.verify_mode = ssl.CERT_NONE
    ctx.set_ciphers(CIPHER)
    ctx.set_psk_client_callback(lambda hint: (identity, key))
    return ctx


def remaining(deadline):
    seconds = deadline - time.monotonic()
    if seconds <= 0:
        raise TimeoutError("Wi-Fi connection timed out")
    return seconds


def resolve(endpoint, deadline):
    # getaddrinfo can block beyond the socket timeout, including on mDNS.
    result = Queue(maxsize=1)

    def lookup():
        try:
            result.put(socket.getaddrinfo(*endpoint, type=socket.SOCK_STREAM))
        except (OSError, UnicodeError) as exc:
            result.put(exc)

    Thread(target=lookup, daemon=True).start()
    try:
        addresses = result.get(timeout=remaining(deadline))
    except Empty:
        raise TimeoutError("Wi-Fi address lookup timed out") from None
    if isinstance(addresses, Exception):
        raise addresses
    return addresses


class WifiTarget:
    """Keep one operator configuration across a relay's fresh connections."""

    def __init__(self, endpoint):
        self.endpoint = endpoint
        # The identity that the cartridge accepted last comes first.
        self.contexts = [client_context(identity) for identity in IDENTITIES]


def dial(target, deadline):
    """Open one TLS session. Nothing but a refused identity leads to a second try."""
    last_error = None
    for family, kind, proto, _, addr in resolve(target.endpoint, deadline):
        for context in tuple(target.contexts):
            with socket.socket(family, kind, proto) as sock:
                sock.settimeout(remaining(deadline))
                try:
                    sock.connect(addr)
                except OSError as exc:
                    last_error = exc
                    break
                sock.settimeout(remaining(deadline))
                try:
                    tls = context.wrap_socket(sock)
                except ssl.SSLError as exc:
                    # The cartridge sends this alert before the handshake is over,
                    # so it cannot have received a command.
                    if (exc.reason != "TLSV1_ALERT_UNKNOWN_PSK_IDENTITY"
                            or context is target.contexts[-1]):
                        raise
                    continue
            target.contexts.remove(context)
            target.contexts.insert(0, context)
            return tls
    raise last_error or ConnectionError("Wi-Fi host has no stream address")


@contextmanager
def wifi_connection(endpoint, timeout=5):
    target = endpoint if isinstance(endpoint, WifiTarget) else WifiTarget(endpoint)
    # One time limit covers the address, both identities and both handshakes.
    with dial(target, time.monotonic() + timeout) as tls:
        yield tls
