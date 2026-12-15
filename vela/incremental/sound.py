"""Reusable local samples, inverse transforms and ordered mix slices."""

from array import array
from hashlib import sha256
from struct import pack

from .inputs import DECLINE
from .query import Meter, Query
from .store import fingerprint


def samples(vm, fn, frames, rate, at, render):
    # Start time and track affect scheduling only. Captured values used by
    # the waveform itself are still included in its input fingerprint.
    try:
        q = Query(vm, "pcm", [frames, rate], None, [fn], (), len(vm.stack))
        data = q.lookup()
        if data is not None:
            return len(data) // (4 * frames), array("f", data)
    except DECLINE:
        return render(vm, fn, frames, rate, at)
    with q.evaluate():
        channels, pcm = render(vm, fn, frames, rate, at)
    q.publish(pcm.tobytes)
    return channels, pcm


def inverse(vm, spectra, hop, at, decode):
    # Use the frozen spectrum, not the per-VM mdct[N] handle. Keep double
    # precision until ordinary linear resampling and float32 conversion.
    from ..audio import backend

    # The two FFTs have different rounding at binary64 precision.
    key = vm.query_key("mdct", [backend.inverse is not None, hop, fingerprint(list(spectra))])
    meter = Meter(vm)
    for row in vm.store.candidates(key):
        if meter.fits(row["meta"]):
            data = vm.store.get(key, row)
            if data is not None:
                spectra.clear()
                meter.apply(row["meta"])
                width = hop * 8
                return {int.from_bytes(data[i:i+8], "little"): array("d", data[i+8:i+8+width])
                        for i in range(0, len(data), width + 8)}
    blocks = decode(vm, spectra, hop, at)
    data = b"".join(i.to_bytes(8, "little") + row.tobytes() for i, row in blocks.items())
    vm.store.put(key, "mdct", key, data, meter.delta())
    return blocks


def mix_key(mode, first, stop, events):
    """Only intersecting bytes matter. Preserve the binary64 summation order."""
    h = sha256(b"mix:" + mode.encode("ascii"))
    h.update(pack("<I", stop - first))
    for e in events:
        start, end = max(first, e.start), min(stop, e.start + e.frames)
        h.update(pack("<III", start - first, end - first, e.channels))
        h.update(memoryview(e.pcm)[(start - e.start) * e.channels:(end - e.start) * e.channels])
    return h.hexdigest()
