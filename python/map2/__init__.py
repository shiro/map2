"""map2: remap keys, buttons and other input devices on Linux with Python scripts."""

from . import map2 as _ext
from .map2 import *  # noqa: F401,F403
from .map2 import testing  # noqa: F401  (also registered as sys.modules["map2.testing"])

__doc__ = _ext.__doc__ or __doc__
__version__: str = _ext.__version__
__all__ = [name for name in dir(_ext) if not name.startswith("_")]
