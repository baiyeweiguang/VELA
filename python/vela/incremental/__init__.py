"""Explicitly publish incremental results after the outputs have been written."""

from collections import Counter

from .._binding import invoke
from ..compiler import Compiler


class Store:
    def __init__(self, directory):
        self.directory = directory
        self.pending = None
        self.stats = Counter()

    def commit(self):
        if self.pending is not None:
            invoke(self.pending.commit)
            self.pending = None


class IncrementalCompiler(Compiler):
    def __init__(self, source, directory=None, *, store=None, **options):
        super().__init__(source, **options)
        self.store = store if store is not None else Store(directory)
        if self.store.directory is not None:
            self._options["cache"] = str(self.store.directory)
