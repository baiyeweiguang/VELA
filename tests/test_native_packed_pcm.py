"""Direct checks of the optional renderer's immutable PCM input contract."""

import math
import unittest
from array import array

from vela.audio.backend import module as native


def sample(data, rate=48000.0):
    return "sample", (rate,), data


@unittest.skipUnless(getattr(native, "packed_pcm", False), "packed native audio required")
class NativePackedPCMTests(unittest.TestCase):
    def test_mono_stereo_and_resampling_match_scalar_tables(self):
        for kind in ("f", "d"):
            data = array(kind, [-0., .3, -.1, .25, -.5, .7]).tobytes()
            # An aligned load would be unsafe at this slice offset.
            raw = memoryview(b"!" + data)[1:]
            for shape in ((6,), (3, 2)):
                with raw.cast(kind, shape) as view:
                    for rate in (48000., 24000., 96000.):
                        with self.subTest(kind=kind, shape=shape, rate=rate):
                            ref = native.render([sample(view.tolist(), rate)], 13, 48000)
                            self.assertIsNotNone(ref)
                            self.assertEqual(native.render([sample(view, rate)], 13, 48000), ref)

    def test_mix_keeps_double_precision_and_multiple_buffers_alive(self):
        left = memoryview(array("d", [1 + 2**-30]).tobytes()).cast("d")
        pair = memoryview(array("f", [-1., -.5]).tobytes()).cast("f", (1, 2))
        result = native.render([sample(left), sample(pair), ("mix", (0, 1), None)], 1, 48000)
        self.assertEqual(result, (2, array("f", [2**-30, .5]).tobytes()))
        left.release()
        pair.release()

    def test_decline_unsupported_views(self):
        raw = memoryview(bytes(24))
        mutable = memoryview(bytearray(24)).cast("f")
        released = raw.cast("f")
        released.release()
        for view in (
            raw, raw.cast("i"), raw.cast("f")[::2], raw.cast("d")[::-1],
            raw.cast("f")[:0], raw[:4].cast("f", ()), raw.cast("f", (6, 1)),
            raw.cast("f", (2, 3)), raw.cast("f", (1, 3, 2)),
            mutable, mutable.toreadonly(), released,
        ):
            with self.subTest(view=view):
                self.assertIsNone(native.render([sample(view)], 1, 48000))
        points = memoryview(array("f", [0., .5, 1., .25]).tobytes()).cast("f", (2, 2))
        envelope = ("envelope", (), points)
        self.assertIsNone(native.render([envelope], 1, 48000))

    def test_float32_range_applies_to_output_only(self):
        data = memoryview(array("d", [2.0**150]).tobytes()).cast("d")
        self.assertIsNone(native.render([sample(data)], 1, 48000))
        graph = [sample(data), ("gain", (0, 2.0**-151), None)]
        self.assertEqual(native.render(graph, 1, 48000), (1, array("f", [.5]).tobytes()))

    def test_check_only_frames_read_including_interpolation_neighbors(self):
        for kind in ("f", "d"):
            for value in (math.inf, -math.inf, math.nan):
                for shape in ((3,), (3, 2)):
                    raw = memoryview(array(kind, [0.] * (math.prod(shape) - 1) + [value]).tobytes())
                    for rate in (48000., 36000.):
                        with self.subTest(kind=kind, value=value, shape=shape, rate=rate):
                            with raw.cast(kind, shape) as view:
                                # The third output reads frame 2 directly or
                                # interpolates frames 1 and 2 at position 1.5.
                                # A downstream limiter must not hide infinity.
                                graph = [sample(view, rate), ("limit", (0, .5), None)]
                                self.assertIsNotNone(native.render(graph, 2, 48000))
                                self.assertIsNone(native.render(graph, 3, 48000))
