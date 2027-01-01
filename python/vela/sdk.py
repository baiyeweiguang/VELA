"""Explicit, synchronous Python bindings for VELA functions."""
import inspect
import json
import math
import threading
import weakref
from array import array
from dataclasses import asdict
from fractions import Fraction

from . import _core
from .common.errors import VelaError
from .vm.runtime import Limits


undefined = object()


class _Diagnostic(VelaError):
    def __init__(self, error):
        data = json.loads(str(error))
        super().__init__(data["at"], data["message"], data["code"])
        self.details = data.get("details", {})
        self.stack = tuple(map(tuple, data.get("stack", ())))
        self.report = json.loads(error.report) if hasattr(error, "report") else None
        if self.report:
            self.file = self.report.get("file")

    def diagnostic(self, source="", filename="<input>"):
        return self.report or super().diagnostic(source, filename)


def _native(fn, *args):
    try:
        return fn(*args)
    except _core.NativeError as error:
        raise _Diagnostic(error) from error.__cause__


class _Inputs:
    """One graph per transfer. Keep exporters alive while keying by identity."""

    def __init__(self, scope):
        self.scope = scope
        self.seen = {}
        self.storage = {}

    def pack(self, x):
        try:
            return self._pack(x)
        except (_core.NativeError, _core.TransferError):
            raise
        except (TypeError, ValueError, BufferError, OverflowError) as exc:
            raise _core.TransferError("E_INPUT", str(exc)) from exc

    def _pack(self, x):
        scope = self.scope
        if x is undefined:
            return _core.Raw(...)
        if x is None or type(x) in (bool, float, int, str):
            if type(x) is int and abs(x) >= 2**53:
                raise OverflowError("Expected a safe VELA integer")
            if type(x) is float and not math.isfinite(x):
                raise ValueError("Expected a finite VELA number")
            if type(x) is str:
                x.encode("utf8")  # Reject unpaired surrogates. Use utf16 for units.
            return _core.Raw(x)
        if isinstance(x, Value):
            return x._raw(scope)
        if id(x) in self.seen:
            return self.seen[id(x)][1]
        if type(x) in (list, tuple, dict):
            record = type(x) is dict
            raw = scope.object() if record else scope.array([_core.Raw(...)] * len(x))
            self.seen[id(x)] = x, raw
            for k, v in x.items() if record else enumerate(x):
                if record and type(k) is not str:
                    raise TypeError("VELA record keys must be strings")
                scope.set(raw, str(k), self.pack(v))
            return raw
        if type(x) not in (bytes, bytearray, array, memoryview):
            raise TypeError(f"Unsupported VELA input {type(x).__name__}")
        view = memoryview(x)
        owner = view.obj
        if type(owner) not in (bytes, bytearray, array):
            raise BufferError("Expected bytes, bytearray or array.array storage")
        widths = {"B": 1, "H": 2, "I": 4, "f": 4, "d": 8}
        if not view.c_contiguous or view.ndim != 1 or widths.get(view.format) != view.itemsize:
            raise BufferError("Expected a contiguous native B/H/I/f/d vector")
        if id(owner) not in self.storage:
            base = memoryview(owner).cast("B")
            self.storage[id(owner)] = base, scope.bytes(owner if type(owner) is bytes else bytes(base))
        base, storage = self.storage[id(owner)]
        raw = storage if type(x) is bytes else scope.typed_view(
            storage, view.format, base, view.cast("B"), len(view))
        self.seen[id(x)] = x, raw
        return raw


class Value:
    """A rooted VELA value. Operations are checked by its owning execution."""

    def __init__(self, session, raw):
        self._owner = weakref.ref(session)
        self._thread = session._thread
        self._scope = session._scope
        self._local = raw
        self._root = self._scope.retain(raw) if self._scope else raw

    def release(self):
        if self._thread is not threading.current_thread():
            raise RuntimeError("VELA instances are thread-local")
        self._root = self._local = self._scope = None

    def _raw(self, scope):
        # Check before PyO3 tries to borrow an unsendable Rust handle, even
        # when the value is nested in another thread's argument graph.
        if self._thread is not threading.current_thread():
            raise _core.TransferError("E_HANDLE", "Value belongs to another thread")
        if self._root is None:
            raise _core.TransferError("E_HANDLE", "Released value")
        return self._local if scope is self._scope else self._root

    def _op(self, name, *args, values=()):
        owner = self._owner()
        if owner is None:
            raise VelaError(0, "Expired instance", "E_HANDLE")

        def apply(scope):
            pack = _Inputs(scope).pack
            params = [[pack(x) for x in values]] if name in ("call", "method") else list(map(pack, values))
            result = getattr(scope, name)(self._raw(scope), *args, *params)
            return owner._unpack(result)
        return owner._use(apply)

    @property
    def kind(self):
        return self._op("kind")

    def __getitem__(self, key):
        return self._op("get", str(key))

    def __setitem__(self, key, value):
        self._op("set", str(key), values=(value,))

    def __call__(self, *args):
        return self._op("call", values=args)

    def method(self, name, *args):
        return self._op("method", name, values=args)

    def same(self, other):
        return self._op("same", values=(other,))

    def identity(self):
        return self._op("identity")

    def inspect(self, options=undefined):
        return self._op("inspect", values=(options,))

    def units(self):
        return self._op("units")

    def elements(self):
        return self._op("elements")

    @property
    def view_info(self):
        return self._op("view_info")

    def same_storage(self, other):
        return self._op("same_storage", values=(other,))

    def buffer(self, start=0, count=None):
        if count is None:
            count = self.view_info[2] - start
        kind, data = self._op("buffer", start, count)
        return memoryview(data).cast(kind)


class _Session:
    def __init__(self, engine, source, modules):
        self._thread = threading.current_thread()
        self._scope = None
        self._cancel = None
        self._callbacks = tuple(item[0] for item in engine._bindings.values())
        bindings = [(m, n, a, w) for (m, n), (_, a, w) in engine._bindings.items()]
        options = dict(limits=asdict(engine.limits))
        archive = isinstance(source, bytes)
        if archive:
            if modules is not None:
                raise ValueError("Packages cannot load source modules")
            source = source.decode("utf8")
        elif modules is not None:
            options.update(filename=str(modules.entry), module_root=str(modules.root), modules_enabled=True)
        self._host = _native(_core.Host, source, archive, json.dumps(options), bindings, weakref.ref(self))

    def _check(self):
        if self._thread is not threading.current_thread():
            raise RuntimeError("VELA instances are thread-local")
        if self._host is None:
            raise VelaError(0, "Instance closed", "E_HANDLE")

    def __enter__(self):
        self._check()
        return self

    def __exit__(self, *_):
        self.close()

    def close(self):
        if self._host is not None:
            self._check()
            if self._scope is not None:
                raise RuntimeError("Cannot close during a callback")
            self._host = None
            self._callbacks = ()
            self._cancel = None

    def _unpack(self, raw):
        if not isinstance(raw, _core.Raw):
            return raw
        x = raw.unpack()
        if x is ...:
            return undefined
        return Value(self, raw) if isinstance(x, _core.Raw) else x

    def __call__(self, scope, index, args):
        previous, self._scope = self._scope, scope
        try:
            result = self._callbacks[index](*(self._unpack(arg) for arg in args))
            return _Inputs(scope).pack(result)
        finally:
            self._scope = previous

    def _use(self, fn, time=0):
        self._check()
        if self._scope is not None:
            return fn(self._scope)

        def scoped(scope):
            self._scope = scope
            try:
                return fn(scope)
            finally:
                self._scope = None
        return _native(self._host.scope, scoped, time)


class Instance(_Session):
    """Persistent exports, scoped to the creating thread until close()."""

    def call(self, name, *args, time=0):
        self._check()
        if self._scope is not None:
            raise RuntimeError("Reenter through a VELA callable value")

        def prepare(scope):
            pack = _Inputs(scope).pack
            return [scope.retain(pack(arg)) for arg in args]

        params = self._use(prepare, time) if args else []
        return self._unpack(_native(self._host.call, name, params, time))

    def construct(self, name, *args):
        def make(scope):
            return self._unpack(scope.construct(name, list(map(_Inputs(scope).pack, args))))
        return self._use(make)

    def matrix(self, elements):
        return self._use(lambda scope: self._unpack(scope.matrix(elements)))

    def utf16(self, units):
        return self._use(lambda scope: self._unpack(scope.utf16(units)))

    def take_stdout(self):
        self._check()
        return bytes(self._host.take_stdout())

    def set_cancel(self, check):
        self._check()
        if check is not None and not callable(check):
            raise TypeError("Expected a callable or None")
        self._host.set_cancel(None if check is None else weakref.ref(self))
        self._cancel = check

    def collect(self):
        self._check()
        _native(self._host.collect)

    def reset(self):
        self._check()
        _native(self._host.reset)
        self._cancel = None


class Scene(_Session):
    def frame(self, seconds):
        self._check()
        t = Fraction(seconds).limit_denominator(10**9)
        return _native(self._host.frame, t.numerator, t.denominator)


class Engine:
    """A registry. Every execution snapshots the current bindings."""

    def __init__(self, *, limits=Limits()):
        self.limits = limits
        self._bindings = {}

    def register(self, name, fn, *, module="", mutable=(), arity=None):
        key = module, name
        if key in self._bindings:
            raise VelaError(0, f"Duplicate registration {module}::{name}", "E_BINDING")
        if not callable(fn) or inspect.iscoroutinefunction(fn):
            raise TypeError("Expected a synchronous callable")
        if arity is None:
            sig = inspect.signature(fn)
            arity = len(sig.parameters)
            if any(p.kind not in (p.POSITIONAL_ONLY, p.POSITIONAL_OR_KEYWORD)
                   for p in sig.parameters.values()):
                raise TypeError("Specify arity for variable signatures")
        if isinstance(mutable, str):
            raise TypeError("Supply a sequence of writable parameter names")
        self._bindings[key] = fn, arity, tuple(mutable)
        return self

    def build(self, source, *, modules=None):
        with _Session(self, source, modules) as session:
            return _native(session._host.build)

    def run(self, source, args=(), *, modules=None):
        with _Session(self, source, modules) as session:
            return _native(session._host.run, list(args))

    def instance(self, source, *, modules=None, allocation=None):
        vm = Instance(self, source, modules)
        _native(vm._host.start, self.limits.allocation if allocation is None else allocation)
        return vm

    def scene(self, source, *, modules=None):
        scene = Scene(self, source, modules)
        _native(scene._host.bind)
        return scene

    def svg(self, source, *, modules=None):
        with _Session(self, source, modules) as session:
            return _native(session._host.svg)

    def audio_events(self, source, start, duration, *, modules=None):
        with _Session(self, source, modules) as session:
            return _native(session._host.audio, start, duration)
