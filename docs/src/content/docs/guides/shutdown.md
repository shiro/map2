---
title: Running and stopping
description: Keep a script running with map2.wait(), stop it cleanly, and run your own cleanup.
---

A map2 script sets up its nodes, then hands control to `map2.wait()`. When the script ends,
map2 releases every key it pressed, ungrabs your devices and removes its virtual devices.

```python
import map2

reader = map2.Reader(filter="/dev/input/by-id/my-keyboard")
mapper = map2.Mapper()
writer = map2.Writer(clone_from=reader)
map2.link([reader, mapper, writer])
mapper.map("capslock", "{esc}")

signal = map2.wait()   # blocks until Ctrl+C, SIGTERM or SIGHUP
print("stopped by", signal)
```

## `map2.wait()`

`map2.wait()` blocks until one of these happens:

- one of the signals arrives: it returns the signal name, e.g. `"SIGINT"`;
- `timeout` milliseconds pass: it returns `None`;
- a callback calls [`map2.exit()`](#exiting-from-a-callback): it shuts down and raises
  `SystemExit`;
- with `raise_errors=True`, a callback raises: the exception is re-raised, see
  [Handling errors](/map2/guides/errors/#stopping-on-the-first-error).

| Argument | Default | Meaning |
| --- | --- | --- |
| `signals` | `("SIGINT", "SIGTERM", "SIGHUP")` | signal names to wait for; an unknown name raises `ValueError` |
| `timeout` | `None` | milliseconds to wait, `None` for no limit |
| `raise_errors` | `False` | re-raise the first unhandled background error |

While `wait()` runs it replaces the handlers of those signals (in the main thread) and restores
them afterwards. Ctrl+C therefore makes `wait()` return `"SIGINT"` instead of raising
`KeyboardInterrupt`. Code after `wait()` still runs with everything active; cleanup happens when
the script ends.

`wait()` is optional: any other way of keeping the main thread alive works too, e.g. your own event
loop or GUI. The timeout makes a demo script stop by itself:

```python
import map2

writer = map2.Writer()
writer.send("hello")
map2.wait(timeout=5000)  # run for 5 seconds, then exit (and clean up)
```

## What cleanup does

Cleanup runs at interpreter exit: after the last line, on an unhandled exception, after
`sys.exit()`, Ctrl+C, SIGTERM or SIGHUP. It goes in this order:

1. your [`on_shutdown`](#your-own-cleanup) hooks run, while devices are still grabbed and writers
   still work (a hook may send keys);
2. every Reader closes: for each key still held on a device, a release goes through the graph, so
   mappers release what they hold; then the devices are ungrabbed and closed;
3. map2 waits (bounded) until the mappers processed those releases;
4. every Writer writes what is queued, releases any key it still holds and destroys its virtual
   device.

The whole sequence is bounded by a timeout, 1000 ms by default, so a stuck callback can't keep
the process alive. A script with many devices, or `on_shutdown` hooks that need longer, can raise it
with [`map2.default(shutdown_timeout=...)`](/map2/reference/map2/#defaultoptions); it applies to
every shutdown that isn't given its own timeout:

```python
import map2

map2.default(shutdown_timeout=3000)
```

:::tip[Second Ctrl+C]
Pressing Ctrl+C again while cleanup runs skips the waiting: map2 queues the releases without
waiting for them and exits right away with status 130.

A Ctrl+C or SIGTERM does the same while the end of the script
[waits for a shutdown](/map2/reference/map2/#shutdowntimeoutnone) that a callback or another thread
has started (status 143 for SIGTERM). Exiting right away skips the rest of Python's own cleanup too, so output
that wasn't flushed can be lost.
:::

If the process is killed with SIGKILL (`kill -9`), no cleanup code can run. The kernel still
removes map2's virtual devices and their keys are released, and grabs end with the process.

## Signals

When you create the first Reader or Writer, map2 makes SIGTERM and SIGHUP raise `SystemExit`
(exit status 128 + the signal number), unless your script has already installed a handler for
them. So `systemctl stop`, closing the terminal and `kill` all unwind your script normally:
`finally` blocks and `with` statements run, then cleanup. During `map2.wait()`, these signals
make `wait()` return instead.

## Exiting from a callback

`map2.exit(code)` ends the script cleanly with exit status `code` (default `0`). From a
callback, it wakes up `map2.wait()`, which shuts map2 down and raises `SystemExit(code)`; from
the main thread, it shuts down and raises `SystemExit` right away.

```python
import map2

reader = map2.Reader(filter="/dev/input/by-id/my-keyboard")
mapper = map2.Mapper()
writer = map2.Writer(clone_from=reader)
map2.link([reader, mapper, writer])

def quit_script(key, state):
    if state == "down":
        map2.exit(0)

mapper.map("^!+q", quit_script)  # ctrl+alt+shift+q stops the script
map2.wait()
```

Calling `exit()` again while an exit is already pending does nothing, the first exit code wins.

Add a shortcut like this while you develop a script that grabs your keyboard, so you can always stop it.

## Your own cleanup

`map2.on_shutdown(fn)` registers `fn()` to run at the start of cleanup. It returns `fn`, so it
works as a decorator:

```python
import map2

writer = map2.Writer()

@map2.on_shutdown
def goodbye():
    print("map2 is shutting down")

map2.wait()
```

Errors in hooks are reported like other [background errors](/map2/guides/errors/#errors-in-callbacks).
Each hook runs once, at the first shutdown after you registered it, so a script that calls
`map2.shutdown()` itself (or leaves a `with map2.session():` block) doesn't run it again at exit.
Register a hook again if you want it to run again. Don't wait in a hook for a thread that calls
`map2.shutdown()`: that call [waits for the running shutdown](/map2/reference/map2/#shutdowntimeoutnone).
Hooks registered inside a [`map2.testing.session()`](/map2/reference/testing/) are dropped when the session
ends.

## Shutting down early

`map2.shutdown()` runs the cleanup now, for example before the script goes on to do
something else. Calling it again does no harm. Afterwards every node that existed is closed:
Readers and Writers report `closed`, and `send()`, `press()` and the other methods that feed or
drive a Reader, Writer or mapper raise `map2.NodeClosed`. Configuring a mapper (`map()`) and reading
state still work. Nodes you create after a shutdown are open again.

Pass `timeout=` (milliseconds) to bound this one shutdown differently; without it the
`shutdown_timeout` default applies.

For short scripts, `with map2.session():` does the same at the end of the block, however the block
ends (it takes the same `timeout=`):

```python
import map2

with map2.session():
    writer = map2.Writer()
    writer.send("{mute}")
    writer.flush()
# here: keys released, virtual device removed
print("done")
```

## Running in the background

To start a script at login or boot and restart it when it fails, run it as a systemd service; see
[Autostart](/map2/guides/autostart/). Stopping the service sends SIGTERM, which ends `wait()`, and
cleanup runs as described above.

## See also

- [Autostart](/map2/guides/autostart/)
- [Module reference](/map2/reference/map2/)
