#!/usr/bin/env python3
"""Fake org.kde.StatusNotifierWatcher for the qualification harness.

Runs on the private session bus created by dbus-run-session. Implements the
watcher surface the application's ksni client uses (ksni-0.3.7
StatusNotifierWatcherProxy):

  methods      RegisterStatusNotifierItem(s), RegisterStatusNotifierHost(s)
  properties   RegisteredStatusNotifierItems (as), IsStatusNotifierHostRegistered (b),
               ProtocolVersion (i), ProtocolRevision (i)
  signals      StatusNotifierItemRegistered(s), StatusNotifierItemUnregistered(s),
               StatusNotifierHostRegistered()

Lifecycle control comes from stdin lines (the harness holds the write end):

  exit     release the name and quit; the item sees the watcher disappear
  drop     release the name and stay alive
  restore  re-acquire the name; the item re-registers
  host on / host off   flip IsStatusNotifierHostRegistered
  items    dump the registered items to stdout

Status lines go to stdout so tests can assert registrations.
"""

import os
import signal
import sys

import dbus
import dbus.service
from dbus.mainloop.glib import DBusGMainLoop
from gi.repository import GLib

BUS_NAME = "org.kde.StatusNotifierWatcher"
PATH = "/StatusNotifierWatcher"
IFACE = "org.kde.StatusNotifierWatcher"

DBusGMainLoop(set_as_default=True)
loop = GLib.MainLoop()


def say(msg: str) -> None:
    print(f"watcher: {msg}", flush=True)


class Watcher(dbus.service.Object):
    def __init__(self, conn):
        self.items = []
        self.host_registered = True
        super().__init__(conn, PATH)

    # --- item registration ---------------------------------------------------

    @dbus.service.method(IFACE, in_signature="s", out_signature="")
    def RegisterStatusNotifierItem(self, service):
        if service not in self.items:
            self.items.append(service)
            say(f"item registered {service}")
            self.StatusNotifierItemRegistered(service)

    @dbus.service.method(IFACE, in_signature="s", out_signature="")
    def RegisterStatusNotifierHost(self, service):
        say(f"host registered {service}")
        self.host_registered = True
        self.StatusNotifierHostRegistered()

    # --- properties -----------------------------------------------------------

    @dbus.service.method(dbus.PROPERTIES_IFACE, in_signature="ss", out_signature="v")
    def Get(self, interface, name):
        return self.GetAll(interface)[name]

    @dbus.service.method(dbus.PROPERTIES_IFACE, in_signature="s", out_signature="a{sv}")
    def GetAll(self, interface):
        if interface != IFACE:
            raise dbus.exceptions.DBusException(
                "org.freedesktop.DBus.Error.InvalidArgs",
                name=f"no such interface {interface}",
            )
        return {
            "RegisteredStatusNotifierItems": dbus.Array(self.items, signature="s"),
            "IsStatusNotifierHostRegistered": dbus.Boolean(self.host_registered),
            "ProtocolVersion": dbus.Int32(0),
            "ProtocolRevision": dbus.Int32(0),
        }

    @dbus.service.method(dbus.PROPERTIES_IFACE, in_signature="ssv", out_signature="")
    def Set(self, interface, name, value):
        raise dbus.exceptions.DBusException(
            "org.freedesktop.DBus.Error.AccessDenied", name="properties are read-only"
        )

    # --- signals ---------------------------------------------------------------

    @dbus.service.signal(IFACE, signature="s")
    def StatusNotifierItemRegistered(self, service):
        pass

    @dbus.service.signal(IFACE, signature="s")
    def StatusNotifierItemUnregistered(self, service):
        pass

    @dbus.service.signal(IFACE)
    def StatusNotifierHostRegistered(self):
        pass

    # --- owner tracking ---------------------------------------------------------

    def forget(self, name):
        if name in self.items:
            self.items.remove(name)
            say(f"item unregistered {name}")
            self.StatusNotifierItemUnregistered(name)

    def handle_name_owner_changed(self, name, old, new):
        if old and not new:
            self.forget(name)


def main() -> int:
    bus = dbus.SessionBus()
    watcher = Watcher(bus)
    bus.add_signal_receiver(
        watcher.handle_name_owner_changed,
        signal_name="NameOwnerChanged",
        dbus_interface=dbus.BUS_DAEMON_IFACE,
        arg0=None,
    )

    acquired = bus.request_name(BUS_NAME, dbus.bus.NAME_FLAG_DO_NOT_QUEUE)
    if acquired != dbus.bus.REQUEST_NAME_REPLY_PRIMARY_OWNER:
        say(f"could not acquire {BUS_NAME}")
        return 1
    say(f"{BUS_NAME} online")

    # stdin control channel: the harness keeps the write end.
    try:
        GLib.io_add_watch(
            sys.stdin, GLib.PRIORITY_DEFAULT, GLib.IO_IN, on_stdin, watcher, bus
        )
    except (OSError, ValueError) as err:
        say(f"stdin control unavailable: {err}")

    def on_term(*_):
        loop.quit()
        return False

    signal.signal(signal.SIGTERM, on_term)
    signal.signal(signal.SIGINT, on_term)
    loop.run()
    say("watcher stopped")
    return 0


def on_stdin(fd, _cond, watcher, bus):
    line = fd.readline()
    if not line:
        loop.quit()
        return False
    cmd = line.strip().split()
    if not cmd:
        return True
    op = cmd[0]
    if op == "exit":
        loop.quit()
        return False
    if op == "drop":
        bus.release_name(BUS_NAME)
        say("name dropped")
    elif op == "restore":
        bus.request_name(BUS_NAME, dbus.bus.NAME_FLAG_DO_NOT_QUEUE)
        say("name restored")
    elif op == "host" and len(cmd) == 2:
        watcher.host_registered = cmd[1] == "on"
        say(f"host registered = {watcher.host_registered}")
    elif op == "items":
        say(f"items: {watcher.items}")
    else:
        say(f"unknown command {op}")
    return True


if __name__ == "__main__":
    if os.geteuid() == 0:
        print("watcher: refuses to run as root", file=sys.stderr)
        sys.exit(2)
    sys.exit(main())
