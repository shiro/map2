"""Waiting in tests: for a condition, not for a time that should be long enough. The limits only end a test that hangs."""

import time

from map2 import testing as t

LIMIT = 240  # seconds, also on a very busy machine; below pytest's --timeout
HOUR = 3_600_000  # a timeout (ms) that never passes during a test


def eventually(cond, limit=LIMIT):
    """Waits until `cond()` is true and returns its value."""
    deadline = time.monotonic() + limit
    while not (value := cond()):
        assert time.monotonic() < deadline, "condition not reached"
        time.sleep(0.005)
    return value


class Waits:
    """Counts how often map2 calls made on this thread inside the `with` block waited for map2."""

    def __enter__(self):
        self.start = t._blocking_waits()
        return self

    def __exit__(self, *_exc):
        self.count = t._blocking_waits() - self.start
        return False
