"""map2.Window and map2.VirtualWriter against a fake Wayland compositor, in a process of their own: outside a testing
session."""

import ctypes
import ctypes.util
import os
import socket
import struct
import subprocess
import sys
import threading

import pytest
from test_window_backends import Watching
from waiting import LIMIT

GLOBALS = {"wl_seat": 7, "zwlr_foreign_toplevel_manager_v1": 3, "zwp_virtual_keyboard_manager_v1": 1}


def string(s):
    data = s.encode() + b"\0"
    return struct.pack("<I", len(data)) + data + b"\0" * (-len(data) % 4)


class Compositor:
    """One client connection: the few requests the tests need, over the wire protocol (little endian)."""

    def __init__(self, server):
        self.sock, _ = server.accept()
        self.interfaces = {1: "wl_display"}
        self.ids, self.data, self.fds = {}, b"", []
        self.keymap = None
        self.keys = []
        self.manager_bound = threading.Event()
        self.handles = 0
        self.lock = threading.Lock()

    def event(self, obj, opcode, body=b""):
        with self.lock:
            self.sock.sendall(struct.pack("<II", obj, (8 + len(body)) << 16 | opcode) + body)

    def read(self):
        """Handles requests until the client goes away."""
        while True:
            try:
                data, fds, _, _ = socket.recv_fds(self.sock, 65536, 8)
            except OSError:
                return
            if not data:
                return
            self.data += data
            self.fds += fds
            while len(self.data) >= 8:
                obj, header = struct.unpack_from("<II", self.data)
                if len(self.data) < header >> 16:
                    break
                body, self.data = self.data[8 : header >> 16], self.data[header >> 16 :]
                self.request(self.interfaces.get(obj), obj, header & 0xFFFF, body)

    def request(self, interface, obj, opcode, body):
        args = struct.unpack_from(f"<{len(body) // 4}I", body)
        if interface == "wl_display" and opcode == 0:  # sync
            self.event(args[0], 0, struct.pack("<I", 0))
            self.event(1, 1, struct.pack("<I", args[0]))
        elif interface == "wl_display":  # get_registry
            self.interfaces[args[0]] = "wl_registry"
            for name, (iface, version) in enumerate(GLOBALS.items()):
                self.event(args[0], 0, struct.pack("<I", name) + string(iface) + struct.pack("<I", version))
        elif interface == "wl_registry":  # bind
            self.interfaces[args[-1]] = iface = list(GLOBALS)[args[0]]
            self.ids[iface] = args[-1]
            if iface == "zwlr_foreign_toplevel_manager_v1":
                self.manager_bound.set()
        elif interface == "zwp_virtual_keyboard_manager_v1":  # create_virtual_keyboard
            self.interfaces[args[1]] = "zwp_virtual_keyboard_v1"
        elif interface == "zwp_virtual_keyboard_v1" and opcode == 0:  # keymap
            self.keymap = (self.fds.pop(0), args[-1])
        elif interface == "zwp_virtual_keyboard_v1" and opcode == 1:  # key
            self.keys.append((args[1], args[2], self.keymap))

    def toplevel(self, app_id, title, active):
        handle = 0xFF000000 + self.handles
        self.handles += 1
        self.event(self.ids["zwlr_foreign_toplevel_manager_v1"], 0, struct.pack("<I", handle))
        self.event(handle, 1, string(app_id))
        self.event(handle, 0, string(title))
        self.activate(handle, active)
        return handle

    def activate(self, handle, active):
        state = struct.pack("<II", 4, 2) if active else struct.pack("<I", 0)
        self.event(handle, 4, state)
        self.event(handle, 5)


@pytest.fixture
def compositor(socket_dir):
    path = socket_dir / "wayland-0"
    server = connection = None

    def start():
        nonlocal server
        server = socket.socket(socket.AF_UNIX)
        server.bind(str(path))
        server.listen()

    def accept():
        nonlocal connection
        connection = Compositor(server)
        threading.Thread(target=connection.read, daemon=True).start()
        return connection

    def stop():
        server.close()
        path.unlink(missing_ok=True)
        if connection:
            connection.sock.shutdown(socket.SHUT_RDWR)

    start()
    yield str(path), start, accept, stop
    stop()


def test_window_follows_focus_and_reconnects(compositor):
    path, start, accept, stop = compositor
    watching = Watching(WAYLAND_DISPLAY=path)
    try:
        c = accept()
        assert c.manager_bound.wait(LIMIT)
        term = c.toplevel("foot", "shell", True)
        watching.expect("focus foot shell")
        c.event(term, 0, string("vim"))
        c.event(term, 5)
        watching.expect("focus foot vim")
        web = c.toplevel("firefox", "web", False)
        c.activate(term, False)
        watching.expect("blur")
        c.activate(web, True)
        watching.expect("focus firefox web")
        c.event(web, 6)  # closed
        watching.expect("blur")
        c.activate(term, True)
        watching.expect("focus foot vim")

        stop()
        watching.expect("blur")
        start()
        c = accept()
        assert c.manager_bound.wait(LIMIT)
        c.toplevel("foot", "again", True)
        watching.expect("focus foot again")
    finally:
        watching.stop()


class Xkb:
    """Reads a keymap the way a compositor does: `mmap`, then the text up to its NUL."""

    def __init__(self):
        lib = self.lib = ctypes.CDLL(ctypes.util.find_library("xkbcommon") or "libxkbcommon.so.0")
        for f in ("xkb_context_new", "xkb_keymap_new_from_string", "xkb_state_new"):
            getattr(lib, f).restype = ctypes.c_void_p
        self.context = ctypes.c_void_p(lib.xkb_context_new(0))

    def state(self, text):
        keymap = self.lib.xkb_keymap_new_from_string(self.context, ctypes.c_char_p(text), 1, 0)
        assert keymap, text
        return ctypes.c_void_p(self.lib.xkb_state_new(ctypes.c_void_p(keymap)))

    def char(self, state, key):
        return chr(self.lib.xkb_state_key_get_utf32(state, key + 8))


def typed_text(keys):
    xkb, states, typed = Xkb(), {}, ""
    for (key, down, keymap), (key2, down2, _) in zip(keys[::2], keys[1::2]):
        assert (key, down, down2) == (key2, 1, 0)
        if keymap not in states:
            fd, size = keymap
            data = os.pread(fd, size + 1, 0)
            assert len(data) == size and data.index(b"\0") == size - 1
            states[keymap] = xkb.state(data)
        typed += xkb.char(states[keymap], key)
    return typed


def test_virtual_writer_types_text(compositor):
    path, _, accept, _ = compositor
    text = "Hi é\n\u65e5\u672c \U0001f1ef\U0001f1f5e\u0301~"
    script = f"import map2; w = map2.VirtualWriter(); w.send({text!r}); w.send('again')"
    env = {**os.environ, "WAYLAND_DISPLAY": path}
    proc = subprocess.Popen([sys.executable, "-c", script], env=env)
    c = accept()
    assert proc.wait(LIMIT) == 0
    assert typed_text(c.keys) == text.replace("\n", "\r") + "again"  # Enter


def test_virtual_writer_types_one_text_after_the_other(compositor):
    path, _, accept, _ = compositor
    script = """
import map2
from concurrent.futures import ThreadPoolExecutor
w = map2.VirtualWriter()
with ThreadPoolExecutor(3) as pool:
    list(pool.map(w.send, ["a" * 200, "b" * 200, "c" * 200]))
"""
    proc = subprocess.Popen([sys.executable, "-c", script], env={**os.environ, "WAYLAND_DISPLAY": path})
    c = accept()
    assert proc.wait(LIMIT) == 0
    parts = {typed_text(c.keys[i : i + 400]) for i in (0, 400, 800)}
    assert parts == {"a" * 200, "b" * 200, "c" * 200}


def test_virtual_writer_connects_again(compositor):
    path, start, accept, stop = compositor
    script = """
import map2
w = map2.VirtualWriter()
w.send("one")
print("typed", flush=True)
input()
try:
    w.send("lost")
except map2.BackendUnavailable:
    print("gone", flush=True)
input()
w.send("two")
"""
    env = {**os.environ, "WAYLAND_DISPLAY": path}
    proc = subprocess.Popen([sys.executable, "-c", script], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
    first = accept()
    assert proc.stdout.readline() == "typed\n"
    assert typed_text(first.keys) == "one"
    stop()
    print(file=proc.stdin, flush=True)
    assert proc.stdout.readline() == "gone\n"
    start()
    print(file=proc.stdin, flush=True)
    second = accept()
    assert proc.wait(LIMIT) == 0
    assert typed_text(second.keys) == "two"
