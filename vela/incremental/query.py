"""Validate the previous read set and replay the interpreter's charges."""

from contextlib import contextmanager

from ..common.errors import VelaError
from .inputs import DECLINE, Reads, Uncacheable


class Meter:
    """A hit must consume the same logical budgets and random stream as a miss."""

    def __init__(self, vm):
        self.vm = vm
        self.before = self.values()
        self.stream = [vm.seed, vm.active_seed, vm.random_position]
        self.reset = False
        self.counters = [group.copy() for group in self.groups()]

    def values(self):
        v = self.vm
        return v.steps, v.allocated, v.node_count, v.byte_count, v.panel_count, v.random_calls

    def groups(self):
        v = self.vm
        return v.numeric_stats, v.svg_stats, v.audio_stats, v.backend3d.counters

    def delta(self):
        costs = [x - y for x, y in zip(self.values(), self.before)]
        if (self.reset or costs[-1]) and self.stream[0] is None:
            raise Uncacheable
        counters = [{k: n - old.get(k, 0) for k, n in group.items() if n != old.get(k, 0)}
                    for group, old in zip(self.groups(), self.counters)]
        backend = self.vm.backend3d
        model = [backend.used, backend.build_info] if counters[-1].get("model_calls") else None
        return {
            "costs": costs, "counters": counters, "model": model,
            "stream": self.stream if costs[-1] or self.reset else None,
            "end": [self.vm.active_seed, self.vm.random_position] if self.reset else None,
        }

    def fits(self, meta):
        limits = self.vm.limits
        if meta["stream"] and meta["stream"] != self.stream:
            return False
        # Run normally when the remaining budget is too low so the diagnostic
        # points to the operation that actually exceeded the limit.
        bounds = limits.steps, limits.allocation, limits.nodes, limits.output
        return all(start + cost <= limit
                   for start, cost, limit in zip(self.before, meta["costs"], bounds))

    def apply(self, meta):
        v = self.vm
        steps, size, nodes, output, panels, draws = meta["costs"]
        v.steps += steps
        v.allocated += size
        v.node_count += nodes
        v.byte_count += output
        v.panel_count += panels
        v.random_position += draws
        v.random_calls += draws
        if meta["end"] is not None:
            v.active_seed, v.random_position = meta["end"]
        for group, delta in zip(self.groups(), meta["counters"]):
            for key, amount in delta.items():
                group[key] = group.get(key, 0) + amount


class Query:
    def __init__(self, vm, kind, code, env, args, positions, context=()):
        self.vm = vm
        self.kind = kind
        self.env = env
        self.args = args
        self.positions = positions
        self.meter = Meter(vm)
        self.reads = self.inputs(())
        # Keep distinct loop instances from evicting each other's history.
        self.key = vm.query_key(kind, [code, context, self.reads.key() if args else None])

    def inputs(self, names):
        reads = Reads(self.vm, self.env, self.args, self.positions)
        for name in names:
            reads.observe(name)
        return reads

    def lookup(self):
        # The interpreter visits statements in order. Values already reflect
        # all preceding edits. An equal result stops invalidation here.
        store = self.vm.store
        for row in store.candidates(self.key):
            if not self.meter.fits(row["meta"]):
                continue
            try:
                reads = self.inputs(row["reads"]) if row["reads"] else self.reads
                if reads.key() != row["inputs"]:
                    continue
            except DECLINE:
                continue
            # Lazily validate the backend only for a matching result that
            # actually evaluated a 3D builtin. On failure execute the source
            # again so the import diagnostic points to the exact call.
            model = row["meta"].get("model")
            if model:
                backend = self.vm.backend3d
                try:
                    backend.ensure(0)
                except VelaError:
                    continue
                if model != [backend.used, backend.build_info]:
                    continue
            data = store.get(self.key, row)
            if data is not None:
                self.meter.apply(row["meta"])
                self.reads = reads
                return data

    @contextmanager
    def evaluate(self, native_names=(), *, outputs=()):
        previous, self.vm.active_query = self.vm.active_query, self
        if outputs:
            # A declaration may read a binding initialized earlier in the
            # same declaration. Those values are outputs, not external inputs.
            def observe(name):
                if name not in outputs:
                    self.reads.observe(name)
        else:
            observe = self.reads.observe
        if self.env is not None:
            observer = self.env.observe
            self.env.observe = observe
        try:
            if self.vm.vm["used"] == "cpp":
                # Native lookups can bypass Env.resolve. Track all possible
                # free names at this boundary, including transitive captures.
                for name in native_names:
                    observe(name)
            yield
        finally:
            if self.env is not None:
                self.env.observe = observer
            self.vm.active_query = previous

    def publish(self, produce, *, loop=False):
        if self.vm.store.read_only:
            return
        try:
            if self.reads.unchanged(loop):
                meta = self.meter.delta()
                data = produce()
                self.vm.store.put(self.key, self.kind, self.reads.key(), data, meta, self.reads.names)
        except DECLINE:
            pass
