"""Self-tests of map2.testing: notation, settle(), the virtual clock, error capture."""

import gc
import threading

import pytest

import map2
from map2 import testing as t
from waiting import HOUR, LIMIT


# --- notation ---------------------------------------------------------------------------------------------

@pytest.mark.parametrize(
    "spec",
    ["+left_ctrl +a -a -left_ctrl", "=a", "+btn_left -btn_left", "rel:x:-15", "abs:hat0x:1", "|", "msc:scan:4"],
)
def test_notation_roundtrip(spec):
    assert str(t.ev(spec)) == spec


def test_notation_tap_and_case():
    assert t.ev("a KEY_B") == "+a -a +b -b"
    assert t.ev("+Left-Meta") == "+left_meta"
    assert t.tap("a", "b") == "+a -a +b -b"
    assert t.hold("left_ctrl", t.tap("a")) == "+left_ctrl +a -a -left_ctrl"


def test_notation_rejects_unknown_key():
    with pytest.raises(ValueError, match="notakey"):
        t.ev("+notakey")


def test_event_object():
    e = t.Event("+a")
    assert (e.type, e.code, e.value) == (1, 30, 1)
    assert e.name == "KEY_A"
    assert e == t.Event(type=1, code=30, value=1)
    assert repr(e) == "Event('+a')"
    assert hash(e) == hash(t.Event("+a"))
    with pytest.raises(ValueError):
        t.Event("a")  # a tap is two events


def test_events_compare_with_str_and_list():
    evs = t.ev("+a -a")
    assert evs == "+a -a"
    assert evs == [t.Event("+a"), t.Event("-a")]
    assert evs != "+a"
    assert t.ev("") == ""


# --- settle / push / drain --------------------------------------------------------------------------------

def test_push_into_writer_directly():
    w = map2.Writer()
    t.push(w, "+a -a")
    t.settle()
    assert t.peek(w) == "+a -a"
    assert t.drain(w, frames=True) == "+a | -a |"
    assert t.drain(w) == ""


def test_settle_waits_for_python_callback(chain):
    r, m, w = chain(map2.Mapper())
    done = []

    def slow(*_):
        x = 0
        for i in range(200_000):
            x += i
        done.append(x)
        return "b"

    m.map("a", slow)
    t.push(r, "+a")
    t.settle()
    assert done
    assert t.drain(w) == "+b -b"


def test_settle_from_callback_raises(chain):
    r, m, w = chain(map2.Mapper())
    seen = []

    def cb(*_):
        try:
            t.settle()
        except RuntimeError as e:
            seen.append(str(e))

    m.map("a", cb)
    t.push(r, "+a")
    t.settle()
    assert seen and "callback" in seen[0]


def test_settle_timeout_reports_stuck_work(chain):
    r, m, w = chain(map2.Mapper(name="stuck"))
    gate = threading.Event()
    m.map("a", lambda *_: gate.wait(LIMIT) and None)
    t.push(r, "+a")
    with pytest.raises(t.SettleTimeout, match="in flight"):
        t.settle(timeout=200)
    gate.set()
    t.settle()


def test_callback_error_reraised_on_settle(chain):
    r, m, w = chain(map2.Mapper())

    def boom(*_):
        raise ValueError("boom")

    m.map("a", boom)
    t.push(r, "+a")
    with pytest.raises(ValueError, match="boom") as ei:
        t.settle()
    assert any("background" in n for n in getattr(ei.value, "__notes__", []))
    assert ei.value.errors == [ei.value]
    # the inbox is cleared once raised
    t.settle()


def test_multiple_background_errors_first_raised_rest_attached(chain):
    r, m, w = chain(map2.Mapper())

    def boom(*_):
        raise ValueError("first")

    def boom2(*_):
        raise KeyError("second")

    m.map("a", boom)
    m.map("b", boom2)
    t.push(r, "+a +b")
    with pytest.raises(ValueError, match="first") as ei:
        t.settle()
    assert [type(e) for e in ei.value.errors] == [ValueError, KeyError]


def test_invalid_callback_return_raises_typeerror_on_settle(chain):
    r, m, w = chain(map2.Mapper())
    m.map("a", lambda *_: 5)
    t.push(r, "+a")
    with pytest.raises(TypeError, match="returned a value of type 'int'"):
        t.settle()
    assert t.drain(w) == ""  # the event is dropped


def test_nodes_of_an_earlier_session_do_not_fail_the_next(chain):
    r, m, w = chain(map2.Mapper())
    t.push(r, "+a")
    t.settle()
    w.close(timeout=HOUR)
    t._session_exit()
    with t.session():
        map2.reset_all(timeout=HOUR)  # also reaches m, which releases "a" into the closed writer
    t._session_enter(clock="virtual", errors="collect")


def test_stuck_work_does_not_leak_into_next_session():
    # leave work parked on a virtual timer, end the session without advancing, and check that a new session
    # starts quiescent
    t._session_exit()  # leave the fixture's session; a session is active again at the end
    t._session_enter()
    r, c, w = map2.Reader(), map2.ChordMapper(), map2.Writer()
    map2.link([r, c, w])
    c.map(["a", "b"], "c")
    t.push(r, "+a")
    t.settle()
    assert len(t.pending_timers()) == 1
    t._session_exit()
    t._session_enter()
    assert t.pending_timers() == []
    t.settle()
    assert t._inflight() == 0


# --- virtual clock ----------------------------------------------------------------------------------------

def test_advance_without_timers_moves_time():
    start = t.now_ms()
    t.advance(25)
    assert t.now_ms() == start + 25
    assert t.pending_timers() == []


def test_timer_fires_only_on_advance(chain):
    r, c, w = chain(map2.ChordMapper())
    c.map(["a", "b"], "c")
    t.push(r, "+a")
    t.settle()
    assert t.drain(w) == ""
    assert len(t.pending_timers()) == 1
    t.advance(49)
    assert t.drain(w) == ""
    t.advance(1)
    assert t.drain(w) == "+a"
    assert t.pending_timers() == []


def test_run_timers(chain):
    r, c, w = chain(map2.ChordMapper())
    c.map(["a", "b"], "c")
    t.push(r, "+a")
    t.run_timers()
    assert t.drain(w) == "+a"


# --- session ----------------------------------------------------------------------------------------------

def test_session_flags(session):
    assert t.active()
    assert session is not None


def test_wait_returns_and_exit_is_recorded(session):
    map2.wait()
    map2.exit(3)
    map2.exit()
    assert t._exit_requests() == [3, 0]


def test_stats_reports_nodes(chain):
    r, m, w = chain(map2.Mapper(name="the-mapper"))
    t.push(r, "a")
    t.settle()
    st = t.stats()
    assert st["the-mapper"]["received"] == 2
    assert st["the-mapper"]["dropped"] == 0
    assert st["the-mapper"]["queued"] == 0


def test_nested_session_rejected():
    # (the autouse fixture already opened a session)
    with pytest.raises(RuntimeError, match="already active"):
        with t.session():
            pass


def test_event_compares_equal_to_its_notation():
    assert t.Event("+a") == "+a"
    assert t.Event("+a") != "-a"
    assert t.Event("+a") != "+a -a"  # more than one event
    assert t.Event("+a") != "not an event"
    assert t.Event("rel:x:5") == "rel:x:5"
    assert "+a" == t.Event("+a")  # reflected
    assert t.Event("+a") == t.Event(type=1, code=30, value=1)
    assert len({t.Event("+a"), t.Event("+a"), t.Event("-a")}) == 2  # still hashable
    assert t.Event("+a") != 5


def test_event_equality_with_virtual_names_and_aliases():
    assert t.Event("+&nav") == "+&nav"
    assert t.Event("+%launch") != "+&nav"
    assert t.Event("-%launch") == "-%launch"
    assert t.Event("+left_ctrl") == "+leftctrl"  # aliases parse to the same event
    assert t.Event("+&nav") != "+%launch"


def test_a_timer_of_a_freed_node_is_not_a_dropped_event():
    m, w = map2.ChordMapper(), map2.Writer()
    m.map(["a", "b"], "x")
    m.link_to(w)
    t.push(m, "+a")  # waits for b
    t.settle()
    del m
    gc.collect()
    t.run_timers()  # the end of the test's session fails if the timer counts


def test_settle_waits_for_what_a_callback_closes():
    """Closing releases the held keys, and doesn't wait for that in a callback: settle() does."""
    m, dev = map2.Mapper(), t.add_device("Keyboard")
    m.map("x", lambda key, state: closing.close() if state == "down" else None)
    for i in range(60):  # without the wait, a few of them come too late
        r, w = map2.Reader(filter=dev.path), map2.Writer()
        r.link_to(w)
        dev.write("+a")
        t.settle()
        closing = [r, r.devices[0], w][i % 3]
        t.push(m, "x")
        t.settle()
        assert t.drain(w) == "+a -a", closing
        r.unlink_all()
        r.close(timeout=HOUR)
        dev.write("-a")
