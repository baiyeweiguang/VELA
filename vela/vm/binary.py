"""Immutable binary values. Only numeric views expose their elements."""

from dataclasses import dataclass, field

Bytes = bytes


class _EmptyBytes(Bytes):
    # CPython interns b"". Distinct buffers returned by JS must still have
    # distinct identities for ===, Map and Set.
    __slots__ = ()


def from_buffer(view):
    return Bytes(view) if view else _EmptyBytes()


# The VM and worker always run on the same host, in native byte order.
WIDTHS = {"f": 4, "d": 8, "H": 2, "I": 4}


@dataclass(frozen=True, eq=False)
class TypedArray:
    """An immutable numeric view retaining element type and object identity."""

    kind: str
    data: bytes = field(repr=False)
    view: memoryview = field(init=False, repr=False)

    def __post_init__(self):
        if self.kind not in WIDTHS or not isinstance(self.data, bytes) or len(self.data) % WIDTHS[self.kind]:
            raise ValueError("Invalid typed array data")
        object.__setattr__(self, "view", memoryview(self.data).cast(self.kind))

    def __len__(self):
        return len(self.view)

    def __getitem__(self, index):
        return float(self.view[index])

    def __iter__(self):
        return map(float, self.view)
