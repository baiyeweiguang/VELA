"""Select the computation engine independently of the 3D kernel."""

import os
from contextlib import contextmanager
from functools import lru_cache
from importlib import import_module
from importlib.util import find_spec

from ..common.errors import VelaError

MODULE = "_vela_nativevm"
API_VERSION = 2
BACKENDS = ("python", "cpp", "auto")


def select_backend(requested):
    if requested is None:
        requested = os.environ.get("VELA_BACKEND", "python")
    if requested not in BACKENDS:
        raise ValueError("backend must be python, cpp or auto")
    return requested


def _load(requested):
    if requested == "python":
        return None
    try:
        try:
            module = import_module(MODULE)
        except ModuleNotFoundError as exc:
            if exc.name != MODULE or find_spec(MODULE) is not None:
                raise
            if requested == "auto":
                return None
            raise ImportError("Install vela-svg-native or run python -m pip install ./native") from exc
        if getattr(module, "API_VERSION", None) != API_VERSION:
            raise ImportError(f"{MODULE} API version mismatch. Expected version {API_VERSION}. Reinstall ./native")
        if not callable(module.Machine) or not isinstance(module.__version__, str):
            raise TypeError(f"{MODULE} is missing the execution engine or version information")
        return module
    except Exception as exc:
        raise VelaError(0, f"Cannot load the C++ execution backend ({exc})", "E_BACKEND") from exc


def _child(block, parent, sink):
    # Compiler.emit yields this request to the VM's explicit block stack.
    return block, parent, sink


@contextmanager
def execution(compiler):
    info = compiler.vm
    module = _load(info["requested"])
    info["used"] = "cpp" if module else "python"
    if module is None:
        yield
        return

    machine = module.Machine(compiler)
    info["version"] = module.__version__
    sincos = getattr(module, "sincos", None)
    # The first development builds of 0.3.0 with sincos shipped the call
    # hook alongside it, before the hook had its own capability flag.
    legacy_hook = module.__version__ == "0.3.0" and callable(sincos)
    info["capabilities"] = {
        "numeric_call": getattr(module, "NUMERIC_CALL", legacy_hook),
        "sincos": callable(sincos),
        "loop_context": getattr(module, "LOOP_CONTEXT", False),
    }
    # The shared SVG sink, library callbacks and destructuring helpers must
    # re-enter this same machine. Restore the instance even on cancellation
    # and sever the compiler -> bound method -> machine -> compiler cycle.
    routes = {
        "eval": machine.eval,
        "call": machine.call,
        "execute": machine.execute,
        "execute_block": _child,
    }
    if compiler.numeric_enabled and callable(sincos):
        routes["native_sincos"] = lru_cache(maxsize=32768)(sincos)
    saved = {key: vars(compiler)[key] for key in routes if key in vars(compiler)}
    vars(compiler).update(routes)
    try:
        yield
    finally:
        for key in routes:
            vars(compiler).pop(key, None)
        vars(compiler).update(saved)
        info["blocks"], info["expressions"] = machine.code_counts
