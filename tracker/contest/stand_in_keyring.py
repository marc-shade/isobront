#!/usr/bin/env python3
"""Stands in for the keyring of a desktop in the tests: it holds three entries
that are no secrets, and has one more name on the same bus. It answers on the
bus of the session, which has to be one of the tests.

    stand_in_keyring.py          prints "ready"

Gaps / not covered: only the search has its real form. Each other call has no
argument here, and its answer tells which call it was, and where.
"""
import gi

gi.require_version("Gio", "2.0")
from gi.repository import Gio, GLib  # noqa: E402 (the version comes first)

ROOT = "/org/freedesktop/secrets"
SHELF = f"{ROOT}/collection/login"
ENTRIES = {f"{SHELF}/1": {"service": "mail"}, f"{SHELF}/2": {"service": "writer", "username": "me"},
           f"{SHELF}/22": {"service": "bank", "username": "me"}}
SEARCH = '<arg type="a{ss}" direction="in"/><arg type="ao" direction="out"/><arg type="ao" direction="out"/>'


def face(name, *calls, **forms):
    methods = {**dict.fromkeys(calls, '<arg type="s" direction="out"/>'), **forms}
    text = "".join(f'<method name="{call}">{form}</method>' for call, form in methods.items())
    return Gio.DBusNodeInfo.new_for_xml(f'<node><interface name="org.freedesktop.Secret.{name}">{text}'
                                        '<property name="Label" type="s" access="read"/></interface></node>').interfaces[0]


def answer(_bus, _sender, path, _face, method, given, call):
    if path == ROOT and method == "SearchItems":
        marks = given.unpack()[0].items()
        call.return_value(GLib.Variant("(aoao)", ([path for path, entry in ENTRIES.items() if marks <= entry.items()], [])))
    else:
        call.return_value(GLib.Variant("(s)", (f"{method} at {path}",)))


def main():
    bus = Gio.bus_get_sync(Gio.BusType.SESSION)
    entry = face("Item", "GetSecret")
    for path, one in [(ROOT, face("Service", "OpenSession", "Unlock", "GetSecrets", SearchItems=SEARCH)),
                      (SHELF, face("Collection", "SearchItems", "CreateItem", "Delete")),
                      (f"{ROOT}/session/s1", face("Session", "Close")), *((path, entry) for path in ENTRIES)]:
        bus.register_object(path, one, answer, lambda _bus, _sender, path, *_: GLib.Variant("s", f"Label of {path}"))
    Gio.bus_own_name_on_connection(bus, "org.example.desktop", Gio.BusNameOwnerFlags.NONE, None, None)
    Gio.bus_own_name_on_connection(bus, "org.freedesktop.secrets", Gio.BusNameOwnerFlags.NONE, lambda *_: print("ready", flush=True), None)
    GLib.MainLoop().run()


if __name__ == "__main__":
    main()
