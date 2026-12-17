"""Format source through the native parser."""

from .. import _core
from .._binding import invoke


def format_source(source, compact=False):
    return invoke(_core.format_source, source, compact)
