"""Reference sources and compile options for the SVG pairs."""

import importlib.util
from contextlib import contextmanager
from pathlib import Path

NATIVE_3D = importlib.util.find_spec("_vela_native3d") is not None

EXAMPLES = Path(__file__).resolve().parents[1] / "examples"
FIXTURES = Path(__file__).resolve().parent / "fixtures"
EXAMPLE_OPTIONS = {
    "west-lake": {"projection_digits": 2},
    "summit": {"projection_digits": 2, "optimization": 1},
    "crane-lantern": {"projection_digits": 2, "optimization": 1},
}


def missing_modeling_import(source):
    """Return only a real standard-library import, never a comment or a string."""
    if NATIVE_3D or "std:3d" not in source:
        return None

    from vela.syntax.parser import Parser

    parser = Parser(source)
    parser.parse()
    return next((ref for ref in parser.imports if ref.path == "std:3d"), None)


@contextmanager
def compiling_sample(test, source):
    """Without native modeling, require the exact import diagnostic for this sample."""
    ref = missing_modeling_import(source)
    if ref is None:
        yield
        return

    from vela import VelaError

    with test.assertRaises(VelaError) as failure:
        yield
    error = failure.exception
    test.assertEqual(error.code, "E_BACKEND", str(error))
    test.assertEqual(error.offset, ref.at)
    test.assertIn("std:3d", str(error))
