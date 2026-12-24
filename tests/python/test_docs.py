"""Every public object of map2 and map2.testing has a runtime docstring (help() works).

KNOWN_UNDOCUMENTED is a ratchet: it may only shrink. When you document one of these, remove it from the list.
"""

import inspect

import pytest

import map2
from map2 import testing as t

DESCRIPTOR_TYPES = ("getset_descriptor", "method_descriptor", "builtin_function_or_method", "staticmethod", "classmethod")


def public_members():
    for modname, mod in (("map2", map2), ("map2.testing", t)):
        for name in sorted(getattr(mod, "__all__", dir(mod))):
            if name.startswith("_"):
                continue
            obj = getattr(mod, name)
            if inspect.ismodule(obj):
                continue
            yield f"{modname}.{name}", obj.__doc__
            if inspect.isclass(obj) and not issubclass(obj, BaseException):
                for attr, value in vars(obj).items():
                    if attr.startswith("_"):
                        continue
                    if isinstance(value, property) or callable(value) or type(value).__name__ in DESCRIPTOR_TYPES:
                        # staticmethods made through the C API (pyo3) don't copy __doc__ from the function
                        target = value.__func__ if isinstance(value, (staticmethod, classmethod)) else value
                        doc = getattr(target, "__doc__", None)
                        if doc == type(value).__doc__:
                            doc = None
                        yield f"{modname}.{name}.{attr}", doc


# owners: routing methods of the 4 mappers -> E (src/node/shell.rs node_pymethods!)
_ROUTING = ["unlink_to", "unlink_to_all", "link_from", "unlink_from", "unlink_from_all", "unlink_all", "insert_before",
            "insert_after", "name", "next", "prev"]  # fmt: skip
KNOWN_UNDOCUMENTED: set[str] = set()

MEMBERS = dict(public_members())


@pytest.mark.parametrize("name", sorted(MEMBERS))
def test_public_object_has_docstring(name):
    documented = bool((MEMBERS[name] or "").strip())
    if name in KNOWN_UNDOCUMENTED:
        assert not documented, f"{name} is documented now: remove it from KNOWN_UNDOCUMENTED"
    else:
        assert documented, f"{name} has no docstring"


def test_known_undocumented_entries_exist():
    assert not (KNOWN_UNDOCUMENTED - set(MEMBERS)), "stale KNOWN_UNDOCUMENTED entries"
