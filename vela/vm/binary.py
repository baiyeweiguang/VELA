"""Opaque binary data shared by the VM, Node bridge and image loader.

Both dispatchers retain host objects by reference. Bytes use the existing
object rules for truth, typeof and identity, including for empty payloads.
The VM exposes only byteLength and never iterates the underlying buffer.
"""

Bytes = bytes


class _EmptyBytes(Bytes):
    # CPython interns b"". Distinct buffers returned by JS must still have
    # distinct identities for ===, Map and Set.
    __slots__ = ()


def from_buffer(view):
    return Bytes(view) if view else _EmptyBytes()
