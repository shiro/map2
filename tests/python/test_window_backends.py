"""map2.Window against a real X server (Xvfb) and a fake Hyprland, in a process of its own: outside a testing session."""

import os
import shutil
import socket
import struct
import subprocess
import sys
import threading
import time

import pytest

# prints every focus/blur as it happens
WATCH = """
import map2
w = map2.Window()
w.on("focus", lambda i: print("focus", i["class"], i["title"], flush=True))
w.on("blur", lambda i: print("blur", flush=True))
map2.wait()
"""


class Watching:
    def __init__(self, **env):
        base = {k: v for k, v in os.environ.items() if k not in ("DISPLAY", "WAYLAND_DISPLAY", "XDG_SESSION_TYPE")}
        self.proc = subprocess.Popen(
            [sys.executable, "-c", WATCH], env={**base, **env}, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True
        )
        self.lines = []
        threading.Thread(target=lambda: self.lines.extend(iter(self.proc.stdout.readline, "")), daemon=True).start()

    def expect(self, line, timeout=15):
        deadline = time.monotonic() + timeout
        while line + "\n" not in self.lines:
            assert self.proc.poll() is None, self.proc.stderr.read()
            assert time.monotonic() < deadline, (line, self.lines)
            time.sleep(0.01)
        self.lines.clear()

    def stop(self):
        self.proc.kill()
        self.proc.wait()


class X11Client:
    """The few requests the test needs, over the X11 wire protocol (little endian, no authentication)."""

    def __init__(self, display):
        self.sock = socket.socket(socket.AF_UNIX)
        self.sock.connect(f"/tmp/.X11-unix/X{display}")
        self.sock.sendall(struct.pack("<BxHHHHxx", ord("l"), 11, 0, 0, 0))
        ok, _, _, _, length = struct.unpack("<BBHHH", self.read(8))
        setup = self.read(length * 4)
        assert ok == 1, setup
        self.id_base = struct.unpack_from("<I", setup, 4)[0]
        vendor, formats = struct.unpack_from("<H", setup, 16)[0], setup[21]
        self.root = struct.unpack_from("<I", setup, 32 + (vendor + 3) // 4 * 4 + 8 * formats)[0]

    def read(self, n):
        data = b""
        while len(data) < n:
            data += self.sock.recv(n - len(data)) or pytest.fail("the X server closed the connection")
        return data

    def request(self, opcode, data, body):
        body += b"\0" * (-len(body) % 4)
        self.sock.sendall(struct.pack("<BBH", opcode, data, 1 + len(body) // 4) + body)

    def atom(self, name):
        self.request(16, 0, struct.pack("<Hxx", len(name)) + name.encode())
        return struct.unpack_from("<I", self.read(32), 8)[0]

    def window(self, n):
        self.request(1, 0, struct.pack("<IIhhHHHHII", self.id_base + n, self.root, 0, 0, 9, 9, 0, 1, 0, 0))
        return self.id_base + n

    def set(self, window, prop, kind, fmt, value):
        count = len(value) // (fmt // 8)
        self.request(18, 0, struct.pack("<IIIBxxxI", window, prop, kind, fmt, count) + value)

    def activate(self, window):
        self.set(self.root, self.atom("_NET_ACTIVE_WINDOW"), 33, 32, struct.pack("<I", window))

    def title(self, window, title):
        self.set(window, self.atom("_NET_WM_NAME"), self.atom("UTF8_STRING"), 8, title.encode())


@pytest.fixture
def xvfb():
    if not shutil.which("Xvfb"):
        pytest.skip("needs Xvfb")
    display, procs = 90 + os.getpid() % 900, []

    def start():
        procs.append(subprocess.Popen(["Xvfb", f":{display}", "-ac"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
        deadline = time.monotonic() + 10
        while True:
            try:
                return procs[-1], X11Client(display)
            except OSError:
                assert time.monotonic() < deadline, "Xvfb didn't start"
                time.sleep(0.05)

    yield display, start
    for p in procs:
        p.kill()
        p.wait()


def test_x11_focus_title_change_and_restart(xvfb):
    display, start = xvfb
    server, x = start()
    first, second = x.window(1), x.window(2)
    x.set(first, 67, 31, 8, b"one\0One\0")  # WM_CLASS
    x.title(first, "hello")
    x.activate(first)
    watching = Watching(DISPLAY=f":{display}")
    try:
        watching.expect("focus One hello")
        x.title(first, "changed")
        watching.expect("focus One changed")
        x.set(second, 67, 31, 8, b"two\0Two\0")
        x.title(second, "other")
        x.activate(second)
        watching.expect("focus Two other")
        x.activate(0)
        watching.expect("blur")

        x.activate(second)
        watching.expect("focus Two other")
        server.kill()
        server.wait()
        watching.expect("blur")
        _, x = start()
        w = x.window(1)
        x.set(w, 67, 31, 8, b"three\0Three\0")
        x.title(w, "back")
        x.activate(w)
        watching.expect("focus Three back")
    finally:
        watching.stop()


def test_hyprland_reconnects_and_asks_for_the_active_window(tmp_path):
    base = tmp_path / "hypr" / "sig"
    base.mkdir(parents=True)

    def serve(path, reply=None):
        (base / path).unlink(missing_ok=True)
        s = socket.socket(socket.AF_UNIX)
        s.bind(str(base / path))
        s.listen()
        return s

    def answer(server, title):
        conn, _ = server.accept()
        conn.recv(100)
        conn.sendall(b'{"class": "foot", "title": "%s"}' % title)
        conn.close()

    request, events = serve(".socket.sock"), serve(".socket2.sock")
    watching = Watching(HYPRLAND_INSTANCE_SIGNATURE="sig", XDG_RUNTIME_DIR=str(tmp_path))
    try:
        conn, _ = events.accept()
        answer(request, b"first")
        watching.expect("focus foot first")
        conn.sendall(b"workspace>>2\nactivewindow>>firefox,caf\xe9, web\n")
        watching.expect("focus firefox caf\ufffd, web")
        conn.close()
        watching.expect("blur")
        conn, _ = events.accept()
        answer(request, b"second")
        watching.expect("focus foot second")
    finally:
        watching.stop()
