"""Audio event starts and scene positions use seconds."""

import unittest

from vela import AudioOptions, VelaError, compile_media, format_source

from .test_audio import document, samples
from .test_dynamic3d import frames


class TimingTests(unittest.TestCase):
    def test_shared_marks_in_seconds(self):
        source = """vela! 0.9;
            import {pcm} from "std:audio";
            duration! 2.25s;
            const begin=1, length=1.25;
            svg! "0 0 320 100" {
                ellipse! 160 52 30 $(keyframes(time,[[1,2],[1.25,18],[1.75,8],[2.25,2]]));
                sound! $(pcm(length,(s,n)=>n===0?.25:0)) track=4 begin=$begin;
            }
        """
        for program in (source, format_source(source, compact=True)):
            views = frames(program, 0, 1, 1.25, 1.75, 2.25)
            self.assertEqual([v[0].get("ry") for v in views], ["2", "2", "18", "8", "2"])
            for rate in (44100, 48000):
                media = compile_media(program, audio=AudioOptions(rate))
                self.assertEqual(media.timing.end, 2.25)
                event, = media.manifest["audio"]["events"]
                self.assertEqual((event["track"], event["start_frame"], event["frames"]),
                                 (4, rate, rate * 5 // 4))

    def test_adjacent_events_share_one_rounded_boundary(self):
        source = document("""
            sound! $(pcm(5ms,s=>.25));
            const at=5ms;sound! $(pcm(5ms,(s,n)=>n===0?.5:.75,begin:at)) track=1 begin=$at;
        """)
        for rate, first, second in ((44100, 221, 220), (48000, 240, 240)):
            media = compile_media(source, audio=AudioOptions(rate))
            self.assertEqual(
                samples(media.audio),
                [(0.25, 0.25)] * first + [(0.5, 0.5)] + [(0.75, 0.75)] * (second - 1),
            )

    def test_sound_does_not_accept_marker_lists(self):
        with self.assertRaises(VelaError) as error:
            compile_media(document("sound! $(pcm([0,.001,.002],s=>0));"))
        self.assertEqual(error.exception.code, "E_AUDIO_TIME")

    def test_3d_and_2d_read_the_same_seconds(self):
        src = """vela! 0.9;import * as d from "std:3d";svg! {
            const x=keyframes(time,[[0,0],[.125,5],[2,15]]);
            circle! $x 0 2;
            d.scene! camera=$({mode:"ortho",fx:1,fy:1,cx:0,cy:0}) { d.point! $({x,y:0,z:0}); }
        }"""
        for root in frames(src, 0, .125, .5, 2):
            self.assertEqual(root[0].get("cx"), root[1].get("cx"))
