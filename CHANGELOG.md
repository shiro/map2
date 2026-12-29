# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Changed

These changes can break 3.0 scripts:

- Every duration is now in milliseconds, so the `_ms` suffixes are gone:
  - `ChordMapper(timeout_ms=...)` is `ChordMapper(timeout=...)`, and a negative value raises
    `ValueError` (was `OverflowError`); `ModifierMapper(hold_after_ms=...)` is
    `ModifierMapper(hold_after=...)`.
  - The `timeout` of every call that waits is in milliseconds instead of seconds: `sync()`,
    `reset()`, `release_all()`, `map2.reset_all()`, `Writer.flush()` / `release_all()` / `close()`,
    `map2.wait()`, `map2.shutdown()`, `map2.session()` and `map2.testing.settle()` / `advance()` /
    `run_timers()`. Multiply existing values by 1000 (`sync(timeout=0.5)` becomes `sync(timeout=500)`).
  - `NodeState.active[...]["held_for"]` is in milliseconds.
  - Messages report milliseconds, e.g. `Mapper 'nav' didn't finish reset() within 500 ms`.
- `map2.shutdown()` and `map2.session()` default to `timeout=None`, which uses
  `map2.default(shutdown_timeout=...)` (1000 ms unless changed).
- `TextMapper.map()` accepts hotstrings of any length (the limit was 32 characters); the typed-text
  buffer grows to fit the longest one.
- A built-in function that is mapped only gets arguments for its required parameters. `mapper.map("a", d.setdefault)`
  with a dict `d` stored `d["a"] = "down"` and now stores `None`; use `lambda key, state: d.setdefault(key, state)`.
  One that takes any number of arguments, such as `print`, still gets the key and the state, and so does one whose
  signature Python can't read, such as `d.pop`.

### Added

Timings that were fixed are now arguments with the old values as defaults (all in milliseconds):

- `map2.default()` takes `async_timeout` (how long a node waits for an `async def` callback, 5000),
  `slow_callback` (when a running callback is reported as slow, 2000) and `shutdown_timeout` (the
  timeout of shutdowns that aren't given one: at interpreter exit, after `map2.exit()`, and for
  `map2.shutdown()` / `map2.session()`, 1000). `None` restores the default.
- `Reader(grab_timeout=2000)` and `Device.open(grab_timeout=2000)`: how long a grab waits for held
  keys to be released before grabbing anyway. `Reader(on_connect_timeout=2000)`: how long a device's
  events are held back while `on_connect` runs.
- `ModifierMapper(tap_duration=50)`: how long the default click holds the trigger key down.
- `TextMapper(callback_delay=10)`: per erased character, how long a hotstring callback waits after
  the backspaces.
- `Writer(close_delay=20)`: how long a closing Writer keeps its device after its last event.
- `Reader.close(timeout=1000)` and `Device.close(timeout=1000)`, like `Writer.close()`.

`ModifierMapper.interrupt()` acts as if another key was pressed while the trigger is held: the
release doesn't run the click action and, with `hold`, the trigger starts acting as its hold key.
It lets input that doesn't pass through the node, such as a mouse click on another device, cancel
the click.

Functions of map2 can be mapped as they are, e.g. `mapper.map("f12 down", map2.exit)` or `map2.reset_all`. They got
the key as their first optional argument, e.g. as the exit code, and failed.

### Fixed

- A symlink in `filter=` such as `/dev/input/by-id/...` is followed each time a device appears, not only
  when the Reader or Watcher is created. The device now opens when it is plugged in later or gets another
  event number, and another device that takes over the old number no longer matches.
- A Reader that has no permission for any matching device raises after about 1.5 seconds, however many
  devices match. With seven or more it waited 10 seconds, then raised nothing and logged "no input device
  matches the filter yet". That warning also no longer appears for a Reader created in a callback when a
  device does match.
- `ModifierMapper(hold=...)` no longer presses the hold key for a key the node maps while a virtual
  modifier it doesn't know is held.
- `ChordMapper` keeps the order of modifiers and held-back keys. Typing j and then shift gave J, and
  letting go of shift right after J gave j. Pressing or releasing a modifier now ends the wait for a
  chord.
- The key `brightness_max` can be mapped and sent. It showed up in `pressed_keys`, but `map()` didn't know
  the name.
- `"<"` means shift+comma on the US layout instead of the extra key of ISO keyboards, which ANSI keyboards
  don't have. `map("<", ...)` never fired there. The same goes for a few other layouts where both type
  the character, e.g. Polish. Map `102nd` for the extra key.
- `python -m map2 monitor` prints numpad keys and the extra ISO key by name (`kpplus`, `102nd`). It
  printed the character they type, which means another key when you use it in `map()`.
- `is_pressed("ctrl")` on a Reader or Device matches either side, like `is_held("ctrl")`. It only looked at
  the left key.
- `Device.send()` on a Reader's device uses the Reader's layout. With `Reader(layout="de")`, `send("z")`
  typed y.
- `map2.testing.settle()` waits for keys sent with `Device.send()`. A test could read the Writer before they
  arrived.
- `Reader.grab()` and `Reader.ungrab()` handle every device before they raise. After an error on one device,
  the rest stayed as they were.
- A Reader keeps trying to open a matching device that is busy or not permitted yet. It gave up after the
  first try until the device was plugged in again. When no matching device can be opened, the constructor
  still raises.
- A Reader or `Device.open()` with a broad filter such as `{"kind": "keyboard"}` no longer opens the virtual
  devices of the script's own Writers. Grabbing one took the output away from the desktop and fed it back
  into the script. Give the exact `path` or `name` of such a device to read it.
- `map2.shutdown()` closes Watchers, as documented. They kept calling `on_connect` afterwards and `closed`
  stayed false.
- `TextMapper` matches what appears on screen when Caps Lock is on: typing btw shows BTW, so the hotstring
  `"btw"` no longer fires and `"BTW"` does. Pressing Caps Lock no longer forgets the text typed before it.
  If your desktop gives Caps Lock another meaning with an XKB option such as `ctrl:nocaps`, set the same
  `options=` in `map2.default()`.
- `ChordMapper` types held-back keys in the order you pressed them. Pressing j and l and letting go of l
  first typed "lj" when a longer chord such as j+k+l was mapped.
- Removing a link (`unlink_to()`, `unlink_from()`, `insert_after()`, ...) while a key is held releases the
  key in the node behind it. The key stayed down, and your desktop kept repeating it, until you pressed it
  again with the link restored.
- `map2.wait(signals=[...])` with a signal that is unknown, can't be handled or is listed twice leaves the
  signal handlers as they were. Ctrl+C no longer did anything afterwards.
- `VirtualWriter.send()` types every code point. Flags, joined emoji and combining accents lost all but
  their first one.
- `map2.Window` connects again when the X11 or Wayland display server goes away and comes back; it stopped
  for good. Until then no window counts as focused, on Hyprland too.
- On X11, `map2.Window` notices when the focused window changes its title, as on the other desktops.
- A default Writer can send the keys `zoom` and `screen`. They were missing from its key list, so the kernel
  dropped them.
- `python -m map2 monitor` prints the yen key of Japanese keyboards as `yen`. The backslash it showed maps
  another key.
- `layout=` on a node or in `map2.default()` no longer inherits the `variant` of the default layout, and a
  layout that can't be loaded is reported with its variant.
- `python -m map2 monitor` prints every line at once when its output goes to a pipe or a file.
- A mapping to an `"up"` or `"repeat"` state also runs when the key itself is mapped to a single key
  (`map("a", "b")` and `map("a up", "c")`). It was ignored, except when a modifier ended the mapping.
- The modifiers of a mapping's destination no longer reach the next key. With `map("1", "!")`, pressing a
  before letting go of 1 gave `!A`, and with `map_key("c", "^c")` the next letter became a ctrl shortcut.
  Pressing another key now ends such a mapping first, as it already did for `map("^a", "b")`. A key mapped to
  a modifier keeps it for the following keys.
- After `ModifierMapper.reset()`, letting go of a trigger that was held no longer runs a mapping of its `"up"`
  state, as for every other key held during a reset.
- `VirtualWriter` ends its keymap with a NUL byte, which compositors read up to. Without it, a keymap that
  filled its last memory page could crash the compositor.
- Several `*` mappings no longer switch each other off. With `map("*capslock", "{esc}")` and
  `map("*^h", "{left}")`, ctrl+capslock stayed capslock.
- Callbacks no longer get `"A"` for a when the shift you hold is remapped or the trigger of a
  `ModifierMapper`. The mapping matched without shift, only the name had it.
- `map2.testing`: an event dropped by a node left over from an earlier session no longer fails the current one (`map2.reset_all()` reaches such nodes).
- A mapper that is freed releases the keys it holds in the nodes behind it. A hotkey that replaced its own
  mapper (`map("^a", ...)`) left ctrl pressed on your desktop.
- A key held by two mappers that feed the same node no longer stays down after the keyboard of one is
  unplugged.
- Linking a device of a Reader directly to a Writer that the Reader is linked to no longer leaves a key down
  that was held at that moment.
- A modifier that a callback forwards by returning `True` ends mappings that don't expect it, like an unmapped
  modifier.
- `TextMapper` counts numpad digits as typed text while Num Lock is on. They cleared the buffer, so a hotstring
  such as `"v2"` never fired with the 2 of the numpad.
- `map2.exit()` is no longer lost when `map2.wait(raise_errors=True)` raises a callback's error at the same
  moment. The next `wait()` went on, and every later `exit()` did nothing.
- `map2.testing`: a timer of a node that was freed no longer fails the session as a dropped event.
- `VirtualWriter.send()` presses Enter for `"\n"`. It sent the Linefeed key, which most applications ignore.
- `Reader.grab()` and `Reader.ungrab()` also reach a device that was plugged in and is still being opened. It
  kept the mode from before the call.
- Ctrl+C while `Writer.close()` waits raises `KeyboardInterrupt`. It was lost if closing took longer than
  50 ms.
- A closing Writer keeps its device for `close_delay` (20 ms) after its last event, not only when it still had
  keys to release. The last characters of a script that types something and exits could get lost.
- A `map2.Window` is closed when map2 shuts down, as documented. Its callbacks kept running and failed with
  `NodeClosed` when they changed a mapping.
- `examples/hello_world.py` waits a second before typing. Desktops miss what a new virtual keyboard sends before
  they have opened it, so the text could get lost.
- `VirtualWriter.send()` can be called from several threads at once, e.g. by callbacks of two mappers. One text
  is typed after the other; the second call failed with `RuntimeError: Already borrowed` and its text was lost.
- `map2.testing`: a burst of a loop (see `map2.LoopError`) ends on the virtual clock, after `advance(500)`. It
  ended after 500 ms of real time, so what a test saw depended on how fast it ran.
- `map2.exit()` is no longer lost when a signal ends `map2.wait()` at the same moment. `wait()` returned the
  signal's name, and every later `exit()` did nothing.
- `map2.shutdown()` waits for a shutdown that a callback or another thread has started, within its `timeout`, and so
  does the end of the script, for as long as the other one may take. With `mapper.map("esc", lambda:
  map2.shutdown())`, a script that ended at that moment cut off its `on_shutdown` hooks and the release of held keys.
- A panic in an `on_shutdown` hook no longer keeps every later shutdown from closing anything.
- The first `async def` callback of a script works after the main thread has ended, while other threads keep the
  script running. It failed with `can't register atexit after shutdown`. It also no longer delays the first key by
  the time that importing asyncio takes.
- `Reader.close()` and `Writer.close()` wait for a close that a callback has started. Opening the device again
  right after that could fail with `DeviceBusy`.
- At the end of a script, a Writer that was already closed or freed still gets its `close_delay`. The last characters
  that a function typed with a Writer of its own could get lost.
- `Window.close()`, `Window.off()`, `Watcher.close()` and `Reader.close()` also end the callbacks for events that
  are still queued, e.g. while an earlier callback was running. `Reader.close()` still calls `on_disconnect` for its
  devices, except for one that `on_connect` wasn't called for because of the close. `Window.off()` with a
  subscription of another Window does nothing; it removed one of its own.
- `Reader.on_connect()` called while a device connects no longer lets the callback that it replaced run after the
  new one for that device.
- A script no longer crashes at its end ("FATAL: exception not rethrown" or a segmentation fault) with Python 3.10 to
  3.12 if a callback is still running then, or if a daemon thread is in a map2 call that waits, such as
  `mapper.sync()`.
- A device's events are held back while a callback that `Reader.on_connect()` sets runs for it, as documented, also if
  the device is open already or connects at that moment. They were delivered while the callback was still running.
- `VirtualWriter.send()` connects again after the compositor was restarted, instead of failing until a new
  `VirtualWriter` is created.
- `map2.testing`: starting a session forgets the callback errors stored before it, so a later
  `map2.wait(raise_errors=True)` doesn't raise them.
- `map2.testing.settle()` waits until a Reader, Writer or Device that a callback closes has released its keys. A test
  could read the Writer before that.

## [3.0.0] - 2026-12-25

3.0 is a breaking release; most scripts need small edits. See the "Upgrading from 2.x" docs page.
Python 3.10 or newer is required.

### Changed

These changes can break 2.x scripts:

- `Reader(patterns=[...])` is replaced by `Reader(filter=...)`. A device path works as is
  (`filter="/dev/input/by-id/my-keyboard"`, or a list of paths); see `filter=` below for regexes.
  Passing `patterns=` raises `TypeError`.
- A Python function mapped to a key is called on **every** key state (down, repeat, up) as
  `callback(key, state)`; in 2.x it was called once, on down, with no arguments. Callbacks that take
  fewer parameters still work (`lambda: ...`), so check `state` if you only want to act once.
- `async def` mapping callbacks are awaited by the node: their return value works like a regular
  callback's and key order is kept, so a slow coroutine delays that node (2.x started the coroutine
  and moved on). A coroutine still running after 5 s is cancelled and its event dropped (with an
  error). Hotplug, window and `on_shutdown` callbacks, `on_error` handlers and device filters
  raise `TypeError` for `async def` functions.
- When a modifier changes while a mapped key is held so the mapping no longer matches (`^a → b`,
  release ctrl, keep holding a), the mapped output is released right away and the rest of that key
  press is ignored. In 2.x this left `b` stuck.
- `map2.wait()` returns the name of the signal (e.g. `"SIGINT"`) instead of exiting the process, so
  code after it runs. Cleanup (releasing keys, ungrabbing, removing virtual devices) runs when the
  script ends, also on exceptions, SIGTERM and SIGHUP.
- Errors raise Python exceptions instead of exiting the process or raising `PanicException`:
  callback errors are logged and map2 keeps running (see `map2.on_error`); unsupported window
  platform (`BackendUnavailable`), missing virtual-keyboard protocol for `VirtualWriter`, device
  permission problems (`DevicePermissionError`), invalid `clone_from` paths and capabilities. Parse
  errors are `map2.ParseError` (a `ValueError`) instead of `RuntimeError`.
- Unknown keyword arguments, unknown filter keys and empty filters raise `TypeError` (in 2.x a typo
  was silently ignored).
- `map()` raises `TypeError` for a callback map2 can't call (more than two required positional
  parameters, or a required keyword-only parameter other than `ctx`) instead of failing on the first
  key press, and `map2.ParseError` for a motion (`{relative X 5}`) used as a mapping source.
- `Window.on_window_change(cb)` is replaced by `Window.on("focus", cb)`, and
  `remove_on_window_change(s)` by `Window.off(s)`. The callback gets a dict with `class`, `instance`
  and `title` instead of the class string, so `cls == "firefox"` becomes `win["class"] == "firefox"`.
- Stricter key-sequence parsing: `\` escapes exactly one character (`\\` is a backslash), `"\n"`
  types Enter, modifier flags on motion actions (`"^{relative X 5}"`) and trailing input after a
  single key are errors, and number overflow is reported.
- The default keyboard layout honours `XKB_DEFAULT_MODEL`/`LAYOUT`/`VARIANT`/`OPTIONS` (still
  `pc105`/`us` when unset).
- Unplugging a device or closing a Reader releases every key it was holding.
- Shutdown closes every Reader and mapper: afterwards `send()`, `press()`, `release()`, `tap()`,
  `reset()`, `release_all()` and `sync()` of a mapper raise `NodeClosed` (mappers have a `closed`
  property); `map()` and state reads keep working. Nodes created after a shutdown are open.
- Writer: events are written in the frames they arrive in, without the 1 ms delay after every key.
- Writer: key holds are counted per upstream (each device, each linked node, `send()`), like a desktop
  counts presses across a seat's keyboards: a key held on two keyboards stays down until both release
  it. Unlinking an upstream releases the keys only it held.
- `Writer(name=...)` is the node's own name, as on every node; the virtual device's name is
  `device_name=` (in 2.x `name=` named the device).
- Diagnostics go through Python's `logging` module (logger `"map2"`) instead of being printed.
- Calls that wait for map2 raise the new `map2.Timeout` (a `map2.Error` and a `TimeoutError`) when
  they time out, and return `None`. They used to return `False` on timeout and `True` otherwise, so
  `if not mapper.sync(): ...` must become `try`/`except map2.Timeout`. Affected: `reset()`,
  `release_all()` and `sync()` of every node, `map2.reset_all()`, `Writer.flush()` and
  `Writer.release_all()`. `map2.testing.SettleTimeout` is now a `map2.Timeout`.
- Calling map2 from a callback can no longer freeze map2. In any function map2 calls (key, axis,
  chord and text callbacks, hotplug and window callbacks, device filters, `on_shutdown` hooks, the
  `on_error` handler), calls that normally wait (`sync()`, `reset()`, `release_all()`,
  `Writer.flush()`, `Device.grab()`, `Reader.close()`, `map2.reset_all()`, `map2.shutdown()`, ...)
  are queued in order and return at once. For example, `device.grab()` in `Reader.on_connect` used
  to block for 2 s and then fail. `sync()`, `Writer.flush()`, `map2.wait()` and
  `map2.testing.settle()` only wait, so they raise `RuntimeError` in a callback.
- Wheels use the stable ABI (`abi3`): one wheel per platform works on every CPython >= 3.10.

### Added

- `async def` mapping callbacks (`Mapper.map`, `map_fallback`, `map_relative`, `map_absolute`,
  `ModifierMapper`, `ChordMapper`, `TextMapper`): called like regular callbacks, their coroutine
  runs on an asyncio loop map2 runs in a daemon thread. Their map2 calls never wait (`sync()` and
  `Writer.flush()` raise `RuntimeError`), also on the loop's executor threads
  (`asyncio.to_thread`), which are daemon threads so leftover work doesn't delay exit. Coroutines
  still running at shutdown are cancelled; `map2.testing.settle()` waits for running coroutines.
  Async generator functions are rejected with `TypeError`.
- `filter=` on `Reader`, `Watcher`, `Device.open` and `list_devices`: a device path, a
  `re.Pattern` (matched against the device name), a dict (keys `path`, `name`, `phys`, `uniq`,
  `vendor`, `product`, `bustype`, `kind`, `properties`), a callable `(DeviceInfo) -> bool`, or a
  list of these (any of them matches).
- Grab options on `Reader` and `Device.open`: `grab: bool = True` and `grab_immediately: bool =
  False`. By default map2 waits until no key on the device is held, then grabs (the Enter key used
  to start a script no longer gets stuck); `grab_immediately=True` grabs right away; `grab=False`
  reads without grabbing (other programs keep receiving the events). `grab()` takes
  `immediately: bool = False`; `ungrab()` is new.
- `map2.Device` (one open device: `pressed_keys`, `is_pressed()`, `abs_value()`, `grab()`,
  `ungrab()`, `close()`, `send()`, its own links), `map2.DeviceInfo` and `map2.list_devices()`.
- `Reader` is a live group of Devices with hotplug: `reader.devices`, `on_connect(device)` (also
  called for devices already connected; return `False` to reject a device), `on_disconnect(device)`,
  `pressed_keys`, `is_pressed()`, `close()`.
- `map2.Watcher`: device hotplug notifications without opening or grabbing anything.
- `map2.ModifierMapper`: turn any key into a modifier with its own mappings, optionally with a tap
  action.
- `Window.on("focus" | "blur", cb)`, `Window.off(subscription)`, `Window.close()`; focus callbacks
  get the current window right away.
- Routing: `map2.unlink()`; `link_to`/`unlink_to`/`link_from`/`unlink_from`/`insert_before`/
  `insert_after`/`unlink_all` on nodes, and the `next`/`prev` properties. Nodes stay alive while
  linked, so `map2.link([map2.Reader(...), mapper, writer])` works without variables.
- Links may form loops, also a node linked to itself. A hop limit keeps events from going around
  forever: every event counts the nodes it went through (keys sent from a callback, also an
  `async def` one, continue the count of the key that called it), and one that reaches
  `map2.default(max_hops=...)` (64 by default) is dropped and reported once per burst as the new
  `map2.LoopError`. Key releases are never dropped, so no key stays stuck. Because the hop limit
  bounds depth, not breadth, a node also caps the events that came around a loop (more than 8 nodes)
  per burst: past `map2.default(max_loop_events=...)` (1000 by default, `None` turns it off) it drops
  the rest of the burst and reports a `LoopError`, so a loop that fans out can't multiply events.
- State and control on every mapper: `state()` (a consistent `NodeState` snapshot), the `modifiers`,
  `pressed_keys` and `output_keys` properties, `is_held()`, `reset()` (release what the node holds and
  clear temporary state, keep the mappings), `release_all()`, `press()`/`release()`/`tap()`,
  `sync()`, `clear_mappings()`, plus `map2.reset_all()`.
- Read-only state is exposed as properties (`name`, `next`, `prev`, `pressed_keys`, `devices`,
  `closed`, ...); key sets are `frozenset[str]` of canonical key names (`"left_ctrl"`).
- Modifiers: `^ ! + #` match either side; `{left_ctrl}a` matches only that side.
- Key names: sided aliases for all modifiers, `return`, `del`, `ins`, `super`, `win`, `altgr`,
  `pgup`/`pgdn`, `kp_N`; names are case-insensitive and `_`/`-` are interchangeable. Unknown keys get
  a "did you mean" hint.
- `ChordMapper` supports chords of more than two keys and passes the chord to callbacks.
- `Mapper(modifier_scope="shared" | "physical" | "node")`: track modifiers per physical device or per
  node.
- Shutdown: `map2.shutdown()`, `map2.on_shutdown(fn)`, `with map2.session():`, `map2.wait(signals=...,
  timeout=..., raise_errors=...)`; `map2.exit(code)` works from callbacks.
- Errors: `map2.on_error(handler)` and the exception hierarchy `map2.Error`, `ParseError`,
  `DeviceError` (`DeviceNotFound`, `DevicePermissionError`, `DeviceBusy`, `DeviceDisconnected`),
  `BackendUnavailable`, `NodeClosed`, `LoopError`; each also subclasses the matching builtin
  (`ValueError`, `OSError`, `PermissionError`, `RuntimeError`).
- `Writer`: `release_all()`, `flush()`, `close()`, `pressed_keys`, `closed`; `clone_from=` accepts a
  Device or a Reader; `capabilities={"abs": True}` works (non-multitouch axes).
- `map2.testing`: deterministic in-memory testing of your own scripts (fake devices, fake window
  backend, virtual clock); ships in the wheel.
- Type stubs (`py.typed`) that match the bindings, with docstrings.
- Virtual keys and modifiers, names that only exist inside map2: `{&nav}` is a modifier,
  `{%launch}` a key. Any mapping, callback, `send()` or `press()` can hold them, they travel to
  later nodes in order with the other events, later mappers match them (`"{&nav}h"`, `"%launch"`),
  and Writers drop them. They show up as `"&nav"`/`"%launch"` in `modifiers`, `pressed_keys`,
  `output_keys`, `state()`, `is_held()` and callback keys; `reset()`, `release_all()` and unplugging
  release them. Virtual keys chord, trigger a `ModifierMapper` and go to fallbacks like any key;
  TextMapper ignores both. Names are `[a-z][a-z0-9_]*` (at most 32 characters, 504 per process) and
  a name is either a key or a modifier. The `map2.testing` notation accepts `+&nav`, `%launch`.
- `*` in front of a mapping source (`"*{&nav}h"`, `"*capslock"`) also matches while extra modifiers
  are held; mappings without `*` win. A single-key target keeps the extra modifiers (shift held +
  `"*{&nav}h" -> "{left}"` sends shift+left), and a held `*` mapping lets changes of modifiers it doesn't
  require through. It breaks out like an exact mapping when a modifier its source requires (real or
  virtual) is released.
- `map2.__version__`, the installed version (handy in bug reports).
- `ChordMapper(timeout_ms=50)`: the time window for the keys of a chord (it was fixed at 50 ms).
- `map()` (Mapper, ModifierMapper, ChordMapper, `map_click`) warns with a `UserWarning` when the
  destination is most likely a mistake: a bare key name (`"esc"` types e-s-c, use `"{esc}"`), a bare
  virtual name (`"%launch"`, use `"{%launch}"`) or a modifier combination (`"^c"` types ^ and c, use
  `map_key()`). TextMapper doesn't warn.
- A Reader whose filter matches no device when it is created logs a warning (it still waits for the
  device to be plugged in), so a wrong path or name no longer looks like a script that does nothing.
- `python -m map2 devices` lists input devices as a table, and `python -m map2 monitor [FILTER]`
  prints key names and axis events of matching devices without grabbing them (the names `map()`
  accepts).
- Debug trace: `map2.trace()` (or `MAP2_TRACE=1` in the environment) makes every node log one line
  per event it handles on the `logging` logger `"map2.trace"`: the event, what the node sent on and
  why (passthrough, which mapping matched, what a callback returned, break-outs, swallowed keys),
  e.g. `[Mapper 'nav'] +a => +b  (mapping "a": hold b)`. `nodes=` limits it to some nodes. Without a
  logging configuration the lines are printed to stderr. Off by default; then it costs one flag
  check per event. `map2.testing.capture_trace()` collects the lines in tests.
- Dual-role keys: `ModifierMapper(key, hold=...)`. When a key that has no mapping in the mapper is
  pressed while the trigger is held, the trigger acts as the `hold` key (e.g. `"left_ctrl"`) until it
  is released; a tap alone still runs the click action. `ModifierMapper("capslock",
  hold="left_ctrl")` with `map_click("{esc}")` is escape when tapped and ctrl when held, including
  for named keys, mouse buttons and key repeat (no `map_fallback` workaround needed). Explicit
  mappings still win and run without `hold`. `hold_after_ms=` also engages `hold` after the trigger
  was held that long on its own (e.g. for ctrl+scroll). `NodeState.holding` reports whether the
  trigger currently acts as `hold`.
- `map2.Window` works on Sway, river, Wayfire, labwc, niri and other Wayland compositors with the
  `wlr-foreign-toplevel-management` protocol (used when `WAYLAND_DISPLAY` is set and the session is
  neither Hyprland nor X11). `class` is the Wayland `app_id`, `instance` is empty. Compositors
  without the protocol (GNOME, KDE Plasma) still raise `BackendUnavailable`.
- Faster event path: Python callbacks run in place on the node's thread instead of being handed to a
  thread pool (about twice the callback throughput), nodes skip rebuilding their `state()` snapshot
  for events that can't change it, and mapping lookups, snapshots and output flushing allocate less
  (about 1.6× the throughput of a single Mapper, 1.8× for three chained ones). Benchmarks and numbers
  are in `bench/`.

### Fixed

- Stuck keys: when modifiers change while a remapped key is held, on unplug, on exit, and for keys
  held while a script starts.
- Events were silently dropped when a node or callback was busy (bounded queues); `send()` of long
  strings raised `PanicException`.
- TextMapper: crash on Delete, characters read on key release, hotstrings firing while ctrl/alt/meta
  were held, wrong backspace count for non-ASCII text, non-ASCII hotstrings, auto-repeated keys
  (a held Backspace) not counted in the hotstring buffer, the key completing a hotstring held on the
  output while the replacement was typed (`btw` -> `by the way` left `w` held).
- `release(key)` didn't release the modifiers `press()` added on TextMapper and ChordMapper, and
  pressing a key twice with different modifiers leaked the first ones on Mapper.
- ChordMapper: only 2-key chords fired. ModifierMapper: key repeat reset the tap state.
- ModifierMapper with the trigger held on several keyboards: the first release turned the layer off
  and typed the tap; unplugging a keyboard that held the trigger typed the tap.
- Typing `#$()*+` (and digits on `fr`) used keypad or exotic keycodes; AltGr characters were misread;
  `left_ctrl` mapped to the right control key; right shift was recorded as left shift.
- Callbacks no longer release and re-press modifiers around every call (which could open the GNOME
  overview or KDE launcher on meta).
- X11 window callbacks could not call mapper methods; the Hyprland backend works for any user id and
  stops when the Window is dropped.
- Mappers leaked themselves; Readers without a variable stopped immediately.
- Device removal is detected (udev monitor instead of inotify), so `on_disconnect` works and hotplug
  callbacks no longer deadlock.
- `on_shutdown` hooks ran again on every later shutdown (`with map2.session():` plus exit), and hooks
  registered in a `map2.testing` session leaked into later sessions; repeated `map2.exit()` calls
  raised one `SystemExit` each (the first code now wins).
- Use-after-free and type-confusion soundness bugs in the vendored evdev bindings.
- AUR package: install the abi3 wheel with `python-installer` (it pinned a Python 3.12 wheel, which
  doesn't install on newer Arch Python), and drop the bogus i686 source entry.

### Removed

- `Reader(patterns=...)` (see Changed).
- `Window.on_window_change()` and `Window.remove_on_window_change()` (see Changed).
- Dict-style access to device info (`info["path"]`): use attributes (`info.path`).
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
