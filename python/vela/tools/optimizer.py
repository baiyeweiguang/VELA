"""Optimize VELA through the native compiler with the selected token counter."""

import json

from .. import _core
from .._binding import invoke
from ..common.errors import VelaError
from ..compiler import Compiler
from ..syntax.formatting import format_source


def optimize(source, encoding="o200k_base", *, report=None, seed=None, filename=None, modules=None):
    from .token_count import tokenizer

    count, _ = tokenizer(encoding)
    compiler = Compiler(source, seed=seed, filename=filename, modules=modules)
    try:
        compact = format_source(source, compact=True)
        text, changes = invoke(_core.optimize, source, compact, json.dumps(compiler._options), count)
    except UnicodeEncodeError as error:
        raise VelaError(error.start, "Invalid Unicode in source", "E_XML") from None
    if report is not None:
        report.extend(json.loads(changes))
    return text
