"""Command line helpers: ``python -m map2 devices`` and ``python -m map2 monitor``.

- ``devices``: list input devices (path, name, kind, vendor:product), to find what to put in
  ``Reader(filter=...)``.
- ``monitor [FILTER]``: print the keys and axis events of matching devices as map2 sees them,
  without grabbing (the desktop keeps receiving the events). Each key is printed as a
  ``Mapper.map()`` source, including the modifiers held with it (``^c``, ``+{f1}``).
"""

from __future__ import annotations

import argparse
import functools
import re
import sys
from collections.abc import Callable, Sequence
from typing import Any

import map2


def _kinds(info: map2.DeviceInfo) -> str:
    return ",".join(sorted(info.kind)) or "-"


def list_devices(out: Callable[[str], object] = print) -> list[map2.DeviceInfo]:
    """Print every input device, one per line, and return them."""
    devices = sorted(map2.list_devices(), key=lambda d: d.path)
    rows = [(d.path, d.name or "", _kinds(d), f"{d.vendor:04x}:{d.product:04x}") for d in devices]
    if not rows:
        out("no input devices found (is udev running?)")
        return devices
    widths = [max(len(r[i]) for r in rows + [("PATH", "NAME", "KIND", "ID")]) for i in range(4)]
    for row in [("PATH", "NAME", "KIND", "ID"), *rows]:
        out("  ".join(col.ljust(w) for col, w in zip(row, widths)).rstrip())
    return devices


def parse_filter(spec: str | None) -> Any:
    """``FILTER`` on the command line: a path (``/dev/...``), ``kind=keyboard``, ``vendor=0x046d``,
    ``product=0xc31c`` or anything else as a regex searched in the device name. Several are combined
    with commas: ``kind=keyboard,name=Logitech``."""
    if not spec:
        return {"kind": "keyboard"}
    if spec.startswith("/"):
        return spec
    if "=" not in spec:
        return re.compile(spec)
    matcher: dict[str, Any] = {}
    for part in spec.split(","):
        key, _, value = part.partition("=")
        key = key.strip()
        if key in ("vendor", "product", "bustype"):
            matcher[key] = int(value, 0)
        elif key == "name":
            matcher[key] = re.compile(value)
        else:
            matcher[key] = value
    return matcher


_SIGILS = {"ctrl": "^", "alt": "!", "shift": "+", "meta": "#"}
_MODIFIER_KEYS = {f"{side}_{kind}" for side in ("left", "right") for kind in _SIGILS}

# Keys that callbacks report as the character they type, although that character as a source means another key: "+" is
# the one in the main block, "<" on a US layout is shift+comma, "\\" on a Japanese one is the ro key. They are printed
# by name.
_SHADOWED_KEYS = (
    "kpplus", "kpminus", "kpasterisk", "kpslash", "kpdot", "kpcomma", "kpequal", "kpleftparen", "kprightparen", "102nd",
    "yen",
)  # fmt: skip


def as_source(key: str, modifiers: frozenset[str]) -> str:
    """The key as a ``Mapper.map()`` source, with the held modifiers as prefixes: ``"^c"``, ``"\\!"``,
    ``"+{f1}"``. A typed character already includes shift (``"A"`` is shift+a), so shift is only added to
    named keys."""
    if key in _MODIFIER_KEYS:
        return key
    kinds = [kind for kind in _SIGILS if any(m.endswith("_" + kind) for m in modifiers)]
    if len(key) == 1:
        kinds = [k for k in kinds if k != "shift"]
        body = "\\" + key if key in "^!+#{}\\" else key
    else:
        body = "{" + key + "}" if kinds else key
    return "".join(_SIGILS[k] for k in kinds) + body


# without the flush, a pipe (`monitor | tee log`) would only get the output in blocks
_print_line = functools.partial(print, flush=True)


def monitor(filter: Any, out: Callable[[str], object] = _print_line) -> tuple[map2.Reader, map2.Mapper]:
    """Start printing the events of the devices matching ``filter`` (read-only, no grab).

    Returns the nodes; call ``map2.wait()`` to keep them running.
    """
    reader = map2.Reader(filter=filter, grab=False, name="monitor")
    mapper = map2.Mapper(name="monitor")
    map2.link([reader, mapper])

    def on_key(key: str, state: str) -> None:
        if state != "repeat":
            out(f"{state:<4} {as_source(key, mapper.modifiers)}")

    def on_axis(axis: str, value: int) -> None:
        out(f"     {axis} {value}")

    def by_name(name: str) -> Callable[[str, str], None]:
        return lambda _key, state: on_key(name, state)

    mapper.map_fallback(on_key)
    for name in _SHADOWED_KEYS:
        mapper.map("*" + name, by_name(name))
    mapper.map_relative(on_axis)
    mapper.map_absolute(on_axis)

    def connected(device: map2.Device) -> None:
        out(f"# reading {device.path} ({device.name}), press Ctrl+C to stop")

    def disconnected(device: map2.Device) -> None:
        out(f"# {device.path} disconnected")

    reader.on_connect(connected)
    reader.on_disconnect(disconnected)
    return reader, mapper


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="python -m map2", description="map2 command line helpers")
    parser.add_argument("--version", action="version", version=f"map2 {map2.__version__}")
    sub = parser.add_subparsers(dest="command", required=True)
    sub.add_parser("devices", help="list input devices")
    mon = sub.add_parser(
        "monitor",
        help="print key names and events of devices, without grabbing them",
        description=parse_filter.__doc__,
    )
    mon.add_argument("filter", nargs="?", help="device path, NAME regex or key=value,... (default: kind=keyboard)")
    args = parser.parse_args(argv)

    if args.command == "devices":
        list_devices()
        return 0
    try:
        reader, _ = monitor(parse_filter(args.filter))
    except (map2.Error, ValueError, TypeError, re.error) as err:
        print(f"error: {err}", file=sys.stderr)
        return 1
    if not reader.devices:
        _print_line("# no matching device yet, waiting (python -m map2 devices lists them)")
    map2.wait()
    return 0


if __name__ == "__main__":
    sys.exit(main())
