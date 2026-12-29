"""A script ends while other threads are busy in map2. Python ends them when they want the GIL again: up to 3.12 by
unwinding their stack, which must not reach map2's Rust code (see src/python_calls.rs). Newer versions let them hang, so
there these tests pass anyway."""
import os
import pathlib
import re
import shutil
import subprocess
import sys

import map2
import pytest

from waiting import LIMIT

# Python drops the modules when it shuts down. `Late` hands over the GIL then, and each busy thread gets its turn.
SCRIPT = """
import os, re, sys, threading, time, map2
from map2 import testing as t

busy = threading.Event()

class Late:
    def __del__(self, sleep=time.sleep, write=os.write):
        sleep(0.3)
        write(1, b"ended\\n")  # sys.stdout may be gone already

def stay_busy(*args):
    busy.set()
    while True:
        time.sleep(0.001)

def in_thread(f):
    threading.Thread(target=f, daemon=True).start()

def again_and_again(f):
    f()
    busy.set()
    while True:
        f()

map2.default(shutdown_timeout=1)
sys.modules["late"] = Late()
"""

NODE = "m = map2.Mapper()\n"
FAKE_DEVICE = """
session = t.session()
session.__enter__()
r = map2.Reader(filter=re.compile("Pad"))
"""

BUSY = {
    "sync": NODE + "in_thread(lambda: again_and_again(m.sync))",
    "shutdown": "in_thread(lambda: again_and_again(map2.shutdown))",
    "list_devices": "in_thread(lambda: again_and_again(map2.list_devices))",
    "key callback": NODE + "m.map('a down', stay_busy); m.send('a')",
    "key callback that never waits": NODE + "m.map('a down', lambda: again_and_again(int)); m.send('a')",
    "on_shutdown hook": "map2.on_shutdown(stay_busy); in_thread(map2.shutdown)",
    "on_connect": FAKE_DEVICE + "r.on_connect(stay_busy); t.add_device('Pad')",
    "on_connect in a thread": FAKE_DEVICE
    + "t.add_device('Pad'); t.settle(); in_thread(lambda: r.on_connect(stay_busy))",
    "device filter": FAKE_DEVICE + "t.add_device('Pad'); in_thread(lambda: map2.Reader(filter=stay_busy))",
}


# Functions that neither take the GIL nor run Python code, allocate nothing that the garbage collector tracks and drop no
# object, as far as map2 and pyo3 use them.
HARMLESS = set("""
PyBytes_AsString PyBytes_Size PyCallable_Check PyDict_Next PyDict_Size PyErr_Fetch PyErr_GivenExceptionMatches
PyErr_Occurred PyEval_GetBuiltins PyEval_SaveThread PyException_GetCause PyException_GetTraceback
PyFloat_FromDouble PyInterpreterState_Get PyInterpreterState_GetID PyList_Append PyList_GetItem PyList_SetItem
PyList_Size PyLong_AsUnsignedLongLong PyLong_AsUnsignedLongLongMask PyLong_FromLong PyLong_FromSsize_t
PyLong_FromUnsignedLongLong PyModule_GetDict PyModule_GetNameObject PyObject_GC_UnTrack PySequence_Check
PyThreadState_SetAsyncExc PyTuple_GetItem PyTuple_SetItem PyTuple_Size PyType_GetFlags PyType_GetSlot
PyType_IsSubtype PyUnicode_AsEncodedString PyUnicode_AsUTF8AndSize PyUnicode_FromStringAndSize
PyUnicode_InternInPlace PyWeakref_GetObject Py_GetVersion Py_InitializeEx Py_IsInitialized Py_NewRef
Py_XNewRef _Py_IncRef
""".split()) | {
    "PyGILState_Ensure",  # pyo3 has the same guard for it
    "PyObject_GenericGetDict",  # only Python calls these two, as getter and setter
    "PyObject_GenericSetDict",
}


@pytest.mark.skipif(not shutil.which("nm"), reason="needs nm (binutils)")
def test_every_python_function_is_wrapped_or_harmless():
    """If this fails: add the function to the list in src/python_calls.rs or, if it's harmless, to the one above."""
    source = pathlib.Path(__file__).parents[2] / "src/python_calls.rs"
    wrapped = set(re.findall(r"^    fn (\w+)\(.*;$", source.read_text(), re.M))
    module = sys.modules["map2.map2"].__file__
    symbols = subprocess.run(["nm", "-D", "--undefined-only", module], capture_output=True, text=True, check=True).stdout
    used = set(re.findall(r"\b_?Py\w+", symbols))
    used = {name for name in used if not re.search(r"^PyExc_|Type$|Struct$", name)}  # not the variables
    assert "PyEval_RestoreThread" in used & wrapped
    assert used - wrapped - HARMLESS == set()


@pytest.mark.parametrize("what", BUSY)
def test_script_ends_while_a_thread_is_busy(what):
    code = SCRIPT + BUSY[what] + "\nbusy.wait()\n"
    env = dict(os.environ, PYTHONPATH=os.path.dirname(os.path.dirname(map2.__file__)))
    res = subprocess.run([sys.executable, "-c", code], capture_output=True, text=True, env=env, timeout=LIMIT)
    assert (res.returncode, res.stdout) == (0, "ended\n"), res
