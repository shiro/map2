# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

3.0 is a breaking release. See the "Migrating to 3.0" docs page.

### Added

- Grab options on `Reader` and `Device.open`: `grab: bool = True` and `grab_immediately: bool =
  False`. By default map2 waits until no key on the device is held, then grabs (keys held while
  starting a script no longer get stuck); `grab_immediately=True` grabs right away; `grab=False` is
  read-only (events are not consumed and other programs keep receiving them).
  `grab=False, grab_immediately=True` raises `ValueError`. `Reader.grab()`/`Device.grab()` take
  `immediately: bool = False` and likewise wait until no key is held by default.
- `map2.Device` (one open device: `pressed_keys`, `is_pressed()`, `abs_value()`, `grab()`,
  `ungrab()`, `close()`, `send()`, per-device links), `map2.DeviceInfo` and `map2.list_devices()`.
  `Device.open(filter)` opens exactly one device.
- `Reader` is a live group of Devices: `reader.devices` are Device objects, `on_connect(device)` runs
  before the device's first event (return `False` to reject it), plus `grab()`, `ungrab()`,
  `pressed_keys`, `is_pressed()`. Events go to the device's own links and the Reader's links.
- `Reader(filter=...)` accepts a path, a `re.Pattern` (device name), a dict (keys `path`, `name`,
  `phys`, `uniq`, `vendor`, `product`, `bustype`, `kind`, `properties`), a callable
  `(DeviceInfo) -> bool` or a list of these. `filter=` is the only way to choose devices (also for
  `Watcher`, `Device.open` and `list_devices`).
- `Mapper(modifier_scope="shared" | "physical" | "node")`: modifiers per physical device or node.
- `map2.shutdown()`, `map2.on_shutdown(fn)`, `with map2.session():`, `map2.wait(signals=...,
  timeout=..., raise_errors=...)`, `map2.on_error(handler)`, `map2.reset_all()`.
- `Writer(clone_from=...)` accepts a Device or a Reader.
- `Reader.close()`, `Writer.close()`, `Watcher.close()`, `Window.close()`.
- `Writer.release_all()`, `Writer.flush()`, `Writer.pressed_keys`, `closed` properties.
- Read-only node state is exposed as properties on every class: `name` (Reader, Watcher, Writer,
  mappers), `next` (Reader, Device, mappers), `prev` (mappers, Writer), `pressed_keys` (Reader,
  Device, Writer, mappers), `modifiers`/`output_keys` (mappers), `closed` (Reader, Writer, Watcher).
  Key sets are always `frozenset[str]` of canonical key names (`"left_ctrl"`). Methods are kept for
  calls that take arguments or do work (`is_pressed(key)`, `is_held(key)`, `state()`, `reset()`,
  ...).
- Exception hierarchy: `map2.Error`, `ParseError`, `DeviceError` (`DeviceNotFound`,
  `DevicePermissionError`, `DeviceBusy`, `DeviceDisconnected`), `BackendUnavailable`, `NodeClosed`;
  each also subclasses the matching builtin (`ValueError`, `OSError`, `PermissionError`,
  `RuntimeError`).
- `map2.testing`: deterministic in-memory testing (ships in the wheel).
- Window focus callbacks get the current window right away on X11 too.
- `Window.on("focus" | "blur", callback)` / `Window.off(subscription)` (since 2.1.1).
- `map2.Watcher` for device hotplug notifications without grabbing (since 2.1.1).

### Changed

- Unplugging a device (or closing a Reader) releases every key it was holding; keys no longer get
  stuck. Releases lost in a kernel buffer overflow (`SYN_DROPPED`) are forwarded.
- Device removal is detected (udev monitor instead of inotify); `on_disconnect` works.
- `on_connect` is also called for devices that are already connected when it is set, and device
  events are held back until it returns. Hotplug callbacks no longer deadlock when they use the
  Reader.
- Open Readers stay alive until `close()` or exit, even without a variable, so
  `map2.link([map2.Reader(...), mapper, writer])` works.
- Writer: events are written in the frames they arrive in (smooth diagonal mouse motion,
  multitouch, gamepad axes); no 1 ms delay per key; `send()` never panics on long strings.
- `Writer(capabilities={"abs": True})` works (it enables the non-multitouch axes).
- `filters=` is renamed `filter=` (`filters=` still works with a `DeprecationWarning`). `name=` is
  the node's own debug name on every class, including `Reader` and `Watcher`.
- `map2.wait()` returns the signal name instead of exiting the process; cleanup runs at exit, also
  on SIGTERM/SIGHUP and exceptions. `map2.exit(code)` works from callbacks.
- Watcher callbacks get `DeviceInfo` objects (`info["path"]` still works).
- Unknown keyword arguments, unknown filter keys and empty filters raise `TypeError` (before, a
  typo could silently grab every input device). `patterns=` is rejected with a hint to use
  `filters=`.
- Errors raise Python exceptions instead of exiting the process or raising `PanicException`:
  unsupported window platform (`BackendUnavailable`), missing virtual-keyboard protocol for
  `VirtualWriter`, device permission problems (`DevicePermissionError` with a hint), invalid
  `clone_from` paths, invalid capabilities.
- Diagnostics go through Python's `logging` module (logger `"map2"`).
- `Window.on("foo", ...)` raises `ValueError`; `Window.off()` actually unsubscribes; deprecated
  window methods emit `DeprecationWarning`.
- Changes from 3.0 pre-release builds (no compatibility aliases):
  - The filter shortcut kwargs `name=`, `kind=`, `vendor=`, `product=`, `path=` are removed from
    `Reader`, `Watcher`, `Device.open` and `list_devices`; use `filter={"kind": ...}` etc. (passing
    them raises `TypeError` showing the `filter=` form). `node_name=` is removed; use `name=`.
  - The grab mode strings are removed: `grab="when_idle"` is the default (`grab=True`),
    `grab="immediate"` is `grab_immediately=True`. `grab=True` used to mean "immediate" and now
    means the default wait-until-idle grab. Strings raise `TypeError` explaining the new kwargs.
    `Reader.grab()`/`Device.grab()` used to grab right away; they now wait until no key is held
    unless `immediately=True`.
- Accessors that were methods in 3.0 pre-release builds are properties now (no compatibility
  aliases): `name()` → `name`, `next()` → `next`, `prev()` → `prev` (Reader, Watcher, Writer,
  Device, mappers), `Reader.pressed_keys()`/`Device.pressed_keys()` → `pressed_keys`.
  `Writer.pressed_keys` and `map2.testing.FakeDevice.pressed_keys` return a `frozenset[str]` of
  canonical names instead of a `list[str]` (FakeDevice used evdev-style names such as
  `"leftctrl"`).
- Python 3.10 or newer is required.
- Rust edition 2024, pyo3 0.25.

### Fixed

- Use-after-free and type-confusion soundness bugs in the vendored evdev bindings, and a
  dangling pointer when enabling absolute axes.
- X11 window backend no longer blocks a runtime worker or opens a connection per event; the
  Hyprland backend stops when the Window is dropped and works for any user id.

### Removed

- The pre-release `hyprland` crate and many unused dependencies.

## [2.1.1] - 2024-08-08

### Added

- Active window change handler now gets called when created (Hyprland)

## [2.0.19] - 2024-06-04

### Added

- We now build aarch64 wheels as well!
- Improved e2e tests
- Stabilized text mapper
- Stabilized chord mapper
- Documentation for text and chord mappers
- New changelog
- Github actions CI for release notes

### Fixed

- Text mapper bugs
- Documentation cleanup
