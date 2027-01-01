"""Run with the installed vela-svg wheel. No source files or loader needed."""
from vela import Engine, VelaError

source = """vela! 0.9;
import {println} from "std:io";
extern function add(a, b);
export function main(){ println(add(b:22, a:20)); }
"""
engine = Engine().register("add", lambda a, b: a + b)
archive = engine.build(source)
for program in (source, archive):
    status, text = engine.run(program)
    assert (status, text) == (0, "42\n")
    print(text, end="")

try:
    Engine().run(archive)
except VelaError as error:
    assert error.code == "E_BINDING"
    print(error.code, error.diagnostic()["line"])
else:
    raise AssertionError("Missing add should fail")

library = """vela! 0.9;
extern function add(a, b);
export function increment(x){ return add(x, 1); }
"""
with engine.instance(library) as vm:
    print(int(vm.call("increment", 41)))
