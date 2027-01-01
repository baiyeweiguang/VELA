"""Time persistent Python SDK calls or retain and release 100,000 closures."""
from array import array
from pathlib import Path
import sys
from time import perf_counter_ns

from vela import Engine

root = Path(sys.argv[1])
callbacks = (root / "callbacks.vprog").read_bytes()
saved = []


def probe(xs):
    view = xs.buffer()
    if view.format != "f" or view[0] != .5 or view[-1] != .5:
        raise AssertionError(view)
    return len(view)


engine = Engine().register("save", saved.append).register("invoke", lambda f: f())
engine.register("add", lambda a, b: a + b)
engine.register("data", lambda n: array("f", [.5]) * int(n)).register("probe", probe)


def measure(source, name, count, *args):
    expected = args[0] + 1 if args else 42
    with engine.instance(source) as vm:
        for _ in range(23):
            start = perf_counter_ns()
            for _ in range(count):
                value = vm.call(name, *args)
                if value != expected:
                    raise AssertionError(value)
            print(name, count, perf_counter_ns() - start, expected)


if sys.argv[2:] == ["stress"]:
    for _ in range(100):
        with engine.instance(callbacks) as vm:
            for _ in range(1000):
                vm.call("make")
                f = saved.pop()
                if f() != 11:
                    raise AssertionError("wrong closure result")
                f.release()
    print("100 instances, 100000 closures invoked and released")
else:
    measure("vela! 0.9; extern function add(a,b); export function scalar(){return add(20,22);}",
            "scalar", 1000)
    measure(callbacks, "roundtrip", 1000)
    for size in (12288, 96000):
        measure((root / "batch.vprog").read_bytes(), "batch", 100, size)
