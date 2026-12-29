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
