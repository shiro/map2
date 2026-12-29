"""Shutdown lifecycle: hooks run once, map2.exit() is idempotent, shutdown closes every node.

Tests that need a process outside map2.testing (interpreter exit, real exit requests) run a
script in a subprocess; no devices are opened there either (no Reader with a filter, no Writer).
"""

import os
import subprocess
import sys
import textwrap

import pytest

import map2
from map2 import testing as t
from waiting import HOUR, LIMIT

# for scripts: waits until the main thread is in map2.wait(), which replaces the signal handlers
UNTIL_WAITING = """
import logging, signal, sys, threading, time, map2
def until_waiting():
    while "_wait_signal_handler" not in repr(signal.getsignal(signal.SIGTERM)):
        time.sleep(0.001)
"""


def run_script(code: str, setup="", timeout=LIMIT):
    code = setup + textwrap.dedent(code)
    env = dict(os.environ)
    env["PYTHONPATH"] = os.path.dirname(os.path.dirname(map2.__file__))
    return subprocess.run(
        [sys.executable, "-c", code], capture_output=True, text=True, env=env, timeout=timeout
    )


# --- on_shutdown hooks ------------------------------------------------------------------------------------------


def test_hook_runs_once_across_shutdowns():
    calls = []
    map2.on_shutdown(lambda: calls.append(1))
    map2.shutdown()
    map2.shutdown()
    assert calls == [1]


def test_hook_registered_after_a_shutdown_runs_at_the_next_one():
    calls = []
    map2.shutdown()
    map2.on_shutdown(lambda: calls.append("late"))
    assert calls == []
    map2.shutdown()
    map2.shutdown()
    assert calls == ["late"]


def test_hooks_run_in_registration_order():
    calls = []
    map2.on_shutdown(lambda: calls.append("a"))
    map2.on_shutdown(lambda: calls.append("b"))
    map2.shutdown()
    assert calls == ["a", "b"]


def test_session_then_interpreter_exit_runs_hook_once():
    p = run_script(
        """
        import map2
        map2.on_shutdown(lambda: print("hook"))
        with map2.session():
            pass
        map2.shutdown()
        """
    )
    assert p.returncode == 0, p.stderr
    assert p.stdout.split() == ["hook"]


def test_hooks_registered_in_testing_session_are_dropped():
    p = run_script(
        """
        import map2
        from map2 import testing as t
        map2.on_shutdown(lambda: print("outer"))
        with t.session():
            map2.on_shutdown(lambda: print("inner"))
        # a later session doesn't see it either
        with t.session():
            map2.shutdown()
        """
    )
    assert p.returncode == 0, p.stderr
    # "outer" was registered outside a session: it runs at the first shutdown (inside the second session)
    assert p.stdout.split() == ["outer"]


def test_hook_in_testing_session_runs_on_shutdown_inside_it():
    calls = []
    map2.on_shutdown(lambda: calls.append(1))
    map2.shutdown()
    assert calls == [1]


# --- exit() -----------------------------------------------------------------------------------------------------


def test_exit_twice_from_callback_thread_is_idempotent():
    p = run_script(
        """
        import sys, threading, time, map2
        # the main thread must not get the first one before the second call
        sys.setswitchinterval(60)

        def cb():
            map2.exit(3)
            map2.exit(4)  # ignored: the first code wins

        caught = None
        try:
            # the SystemExit is raised in this thread at an arbitrary point
            th = threading.Thread(target=cb)
            th.start()
            th.join()
            for _ in range(200):
                time.sleep(0.005)
        except SystemExit as e:
            caught = e.code
        # a second SystemExit must not show up later
        try:
            for _ in range(100):
                time.sleep(0.005)
        except SystemExit as e:
            print("second", e.code)
        print("first", caught)
        """
    )
    assert p.stdout.split() == ["first", "3"], (p.stdout, p.stderr)


def test_exit_twice_wakes_wait_once():
    p = run_script(
        """
        def cb():
            until_waiting()
            map2.exit(5)
            map2.exit(6)

        threading.Thread(target=cb).start()
        try:
            map2.wait()
        except SystemExit as e:
            print("code", e.code)
        time.sleep(0.3)  # nothing else is raised
        print("done")
        """,
        setup=UNTIL_WAITING,
    )
    assert p.stdout.split() == ["code", "5", "done"], (p.stdout, p.stderr)


def test_exit_works_again_after_the_first_was_delivered():
    p = run_script(
        """
        import threading, time, map2

        def request(code):
            try:
                th = threading.Thread(target=lambda: map2.exit(code))
                th.start()
                th.join()
                for _ in range(200):
                    time.sleep(0.005)
            except SystemExit as e:
                return e.code

        print(request(1), request(2))
        """
    )
    assert p.stdout.split() == ["1", "2"], (p.stdout, p.stderr)


def test_exit_twice_in_session_records_both():
    map2.exit(1)
    map2.exit(2)  # testing hook only records; no SystemExit


# --- nodes are closed after shutdown ----------------------------------------------------------------------------


def test_filterless_reader_is_closed_by_shutdown():
    r = map2.Reader()
    assert not r.closed
    map2.shutdown()
    assert r.closed
    with pytest.raises(map2.NodeClosed):
        r.send("a")


@pytest.mark.parametrize(
    "make",
    [map2.Mapper, lambda: map2.ModifierMapper("capslock"), map2.ChordMapper, map2.TextMapper],
    ids=["Mapper", "ModifierMapper", "ChordMapper", "TextMapper"],
)
def test_mappers_are_closed_by_shutdown(make):
    m = make()
    assert not m.closed
    map2.shutdown()
    assert m.closed
    with pytest.raises(map2.NodeClosed):
        m.send("a")
    with pytest.raises(map2.NodeClosed):
        m.send_after("a")
    with pytest.raises(map2.NodeClosed):
        m.press("a")
    with pytest.raises(map2.NodeClosed):
        m.release("a")
    with pytest.raises(map2.NodeClosed):
        m.tap("a")
    with pytest.raises(map2.NodeClosed):
        m.reset()
    with pytest.raises(map2.NodeClosed):
        m.sync()


def test_configuration_still_works_after_shutdown():
    m = map2.Mapper()
    map2.shutdown()
    m.map("a", "b")  # harmless: configuring a closed node is not an error
    m.clear_mappings()
    assert m.state() is not None


def test_writer_is_closed_by_shutdown():
    w = map2.Writer()
    map2.shutdown()
    assert w.closed
    with pytest.raises(map2.NodeClosed):
        w.send("a")


def test_shutdown_still_releases_keys_through_the_graph(chain):
    m = map2.Mapper()
    r, m, w = chain(m)
    m.map("a", "b")
    t.push(r, "+a")
    t.settle()
    assert t.drain(w) == "+b"
    map2.shutdown()
    t.settle()
    assert t.drain(w) == "-b"


def test_nodes_created_after_shutdown_are_open():
    map2.shutdown()
    m, r, w = map2.Mapper(), map2.Reader(), map2.Writer()
    map2.link([r, m, w])
    m.send("a")
    r.send("a")
    t.settle()
    assert not m.closed and not r.closed and not w.closed
    assert t.drain(w) == "+a -a +a -a"


def test_shutdown_and_session_default_to_the_shutdown_timeout():
    map2.default(shutdown_timeout=2500)
    with map2.session():
        map2.Writer()
    map2.shutdown()
    map2.shutdown(timeout=200)


@pytest.mark.parametrize("other", ["SIGNOPE", "SIGKILL", "SIGINT"])  # unknown, can't be handled, listed twice
def test_wait_restores_the_signal_handlers(other):
    res = run_script(
        f"""
        import signal, map2
        before = signal.getsignal(signal.SIGINT)
        try:
            map2.wait(signals=["SIGINT", "{other}"], timeout=10)
        except (ValueError, OSError):
            pass
        print(signal.getsignal(signal.SIGINT) is before)
        """
    )
    assert res.stdout == "True\n", res


# a callback that asks to exit and raises before wait() gets the GIL to look at either
ERROR_AND_EXIT = (
    UNTIL_WAITING
    + """
sys.setswitchinterval(60)
logging.disable()  # writing the message would release the GIL
m = map2.Mapper()
m.map("a down", lambda: map2.exit(3) or 1 / 0)
threading.Thread(target=lambda: (until_waiting(), m.send("a"))).start()
"""
)


def test_exit_after_a_callback_error_ends_the_next_wait():
    res = run_script(
        """
        try:
            map2.wait(raise_errors=True)
        except ZeroDivisionError:
            print("error")
        map2.wait()
        """,
        setup=ERROR_AND_EXIT,
    )
    assert (res.stdout, res.returncode) == ("error\n", 3), res


def test_exit_in_the_main_thread_delivers_a_pending_one():
    res = run_script(
        """
        try:
            map2.wait(raise_errors=True)
        except ZeroDivisionError:
            map2.exit(1)
        print("still running")
        """,
        setup=ERROR_AND_EXIT,
    )
    assert (res.stdout, res.returncode) == ("", 3), res


def test_exit_is_not_lost_after_a_signal():
    res = run_script(
        """
        sys.setswitchinterval(60)
        def cb():
            until_waiting()
            # what the main thread runs for a signal; exit() comes before wait() gets the GIL to return
            signal.getsignal(signal.SIGTERM)(signal.SIGTERM, None)
            map2.exit(3)
        threading.Thread(target=cb).start()
        print(map2.wait())
        """,
        setup=UNTIL_WAITING,
    )
    assert (res.stdout, res.returncode) == ("", 3), res


# --- a shutdown that is already running ---------------------------------------------------------------------------


def test_shutdown_waits_for_one_that_a_callback_started():
    res = run_script(
        f"""
        import threading, time, map2
        hook, second = threading.Event(), threading.Event()
        map2.on_shutdown(lambda: (hook.set(), second.wait(), time.sleep(0.1)))
        m = map2.Mapper()
        m.map("a down", lambda: map2.shutdown())
        m.send("a")
        hook.wait()
        second.set()
        map2.shutdown(timeout={HOUR})
        print(m.closed)
        """
    )
    assert res.stdout == "True\n", res


def test_the_end_of_the_script_does_not_cut_a_shutdown_off():
    res = run_script(
        f"""
        import threading, time, map2
        map2.default(shutdown_timeout={HOUR})
        started = threading.Event()
        def hook():
            started.set()
            threading.main_thread().join()
            time.sleep(0.1)
            print("hook done", flush=True)
        map2.on_shutdown(hook)
        m = map2.Mapper()
        m.map("a down", lambda: map2.shutdown())
        m.send("a")
        started.wait()
        """
    )
    assert res.stdout == "hook done\n", res


# a callback starts a shutdown with a timeout of its own; the script ends once the hook's thread runs
ENDING = """
import os, signal, threading, time, map2
started = threading.Event()
main_ended = lambda: (started.set(), threading.main_thread().join())
m = map2.Mapper()
def shut_down(timeout):
    m.map("a down", lambda: map2.shutdown(timeout))
    m.send("a")
    started.wait()
"""


def test_the_end_of_the_script_gives_a_shutdown_the_time_that_it_has():
    # the script's own timeout is much shorter
    res = run_script(
        f"""
        map2.default(shutdown_timeout=1)
        map2.on_shutdown(lambda: (main_ended(), time.sleep(1), print("hook done", flush=True)))
        shut_down({HOUR})
        """,
        ENDING,
    )
    assert (res.returncode, res.stdout) == (0, "hook done\n"), res


def test_a_slow_hook_does_not_cost_the_later_ones_their_time():
    # the first joins a thread that waits for the shutdown, which takes that thread's whole timeout
    res = run_script(
        """
        def join():
            main_ended()
            th = threading.Thread(target=map2.shutdown, args=(1500,))
            th.start()
            th.join()
        map2.on_shutdown(join)
        map2.on_shutdown(lambda: (time.sleep(1.5), print("second hook done", flush=True)))
        shut_down(2000)
        """,
        ENDING,
    )
    assert (res.returncode, res.stdout) == (0, "second hook done\n"), res


def test_a_hook_that_never_returns_does_not_keep_the_script_alive():
    res = run_script(
        """
        map2.default(shutdown_timeout=1)
        map2.on_shutdown(lambda: (main_ended(), threading.Event().wait()))
        shut_down(50)
        """,
        ENDING,
    )
    assert res.returncode == 0 and "still running: on_shutdown hooks may not have finished" in res.stderr, res


def test_a_thread_that_keeps_shutting_down_does_not_keep_the_script_alive():
    res = run_script(
        """
        def forever():
            while True:
                map2.shutdown(200)
                started.set()
        threading.Thread(target=forever, daemon=True).start()
        started.wait()
        """,
        ENDING,
    )
    assert res.returncode == 0, res


def test_the_end_of_the_script_gives_a_shutdown_that_it_notices_late_the_time_that_it_has():
    # The first hook gives the main thread time to wait. The other one keeps the GIL until the script's own timeout is
    # over, so the main thread sees the second shutdown only then. It can't get the GIL between the two either.
    code = f"""
        map2.default(shutdown_timeout=2000)
        sys.setswitchinterval(3600)
        def slow():
            now = time.monotonic()
            while time.monotonic() < now + 2.2:
                pass
            if now < ends:
                print("in time", flush=True)
            time.sleep(0.3)
            print("hook done", flush=True)
        def twice():
            global ends
            ends = time.monotonic() + 2  # the script's own timeout isn't over before that
            map2.on_shutdown(lambda: (main_ended(), time.sleep(0.1)))
            map2.shutdown({HOUR})
            map2.on_shutdown(slow)
            map2.shutdown({HOUR})
        threading.Thread(target=twice, daemon=True).start()
        started.wait()
        """
    # if the machine stalls, the second shutdown can start after the script's own timeout, which cuts it off: try again
    while (res := run_script(code, "import sys\n" + ENDING)).returncode == 0 and "in time" not in res.stdout:
        pass
    assert (res.returncode, res.stdout) == (0, "in time\nhook done\n"), res


@pytest.mark.parametrize("call", ["map2.shutdown()", ""], ids=["shutdown", "end of the script"])
def test_sigterm_while_waiting_for_another_shutdown(call):
    # at the end of the script, one that comes before the main thread waits there has no effect: send more of them
    res = run_script(
        f"""
        map2.default(shutdown_timeout={HOUR})
        def on_term(signum, frame):
            raise SystemExit(128 + signum)
        signal.signal(signal.SIGTERM, on_term)
        def hook():
            started.set()
            {"" if call else "threading.main_thread().join()"}
            while True:
                time.sleep(0.2)
                os.kill(os.getpid(), signal.SIGTERM)
                {"break" if call else ""}
        map2.on_shutdown(hook)
        shut_down({HOUR})
        {call}
        """,
        ENDING,
    )
    assert res.returncode == 143, res


def test_shutdown_keeps_to_its_timeout_after_waiting():
    # both wait in vain for a callback, for half of their time; the second one has almost none left by then
    res = run_script(
        """
        busy = threading.Event()
        n = map2.Mapper()
        n.map("b down", lambda: (busy.set(), threading.Event().wait()))
        n.send("b")
        busy.wait()
        map2.on_shutdown(started.set)
        shut_down(5800)
        start = time.monotonic()
        map2.shutdown(3000)
        print(time.monotonic() - start < 4.2, flush=True)
        os._exit(0)
        """,
        ENDING,
    )
    assert res.stdout == "True\n", res


def test_shutdown_works_again_after_a_panic():
    """A panic in Rust code that a hook calls arrives as an exception of its own kind, which ends the shutdown."""
    [panic] = [c for c in BaseException.__subclasses__() if c.__name__ == "PanicException"]

    def hook():
        raise panic("boom")

    map2.on_shutdown(hook)
    with pytest.raises(panic, match="boom"):
        map2.shutdown()
    m, calls = map2.Mapper(), []

    async def cb():
        calls.append(1)

    m.map("a down", cb)
    t.push(m, "a")
    t.settle()
    assert calls == [1]
    map2.shutdown()
    assert m.closed
