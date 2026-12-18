"""Translate a native error outside a compilation, with no VM source table."""

import json

from . import _core
from .common.errors import from_native


def invoke(function, *args):
    try:
        return function(*args)
    except _core.NativeError as error:
        raise from_native(json.loads(str(error))) from None
