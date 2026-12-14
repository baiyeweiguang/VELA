"""Absolute seconds in !timeline and !sound share endpoints, not sample rates."""

import unittest
from xml.etree import ElementTree as ET

from vela import AudioOptions, VelaError, compile_media, compile_svg, format_source

from .test_audio import BACKENDS, document, samples


class TimingMarksTests(unittest.TestCase):
    def test_shared_clock(self):
        source = document("""
            const ts=[1,1.25,1.75,2.25], heights=[2,18,8,2];
            !timeline $ts {
                ellipse 160 52 30 2 {
                    animate ry values=$((t,i)=>heights[i]);
                }
                text opacity=0 { set opacity to=1; !text "台词"; }
            }
            !sound 4 $ts $((s,n)=>n===0?.25:0);
        """)
        expanded = source.replace("!timeline $ts", "!timeline begin=1 dur=1.25 keyTimes=$([0,.2,.6,1])")
        expanded = expanded.replace("!sound 4 $ts", "!sound 4 1.25").replace("?.25:0);", "?.25:0) begin=1;")
        for rate in (44100, 48000):
            for backend in BACKENDS:
                options = {
                    "backend": backend,
                    "audio": AudioOptions(rate),
                    "strict_svg": True,
                    "optimization": 1,
                }
                actual = compile_media(source, **options)
                other = compile_media(expanded, **options)
                self.assertEqual(actual.svg, other.svg)
                self.assertEqual(actual.audio, other.audio)
                self.assertEqual(actual.timing.end, 2.25)
                self.assertEqual(actual.svg, compile_svg(format_source(source, True), **options))
                (event,) = actual.manifest["audio"]["events"]
                self.assertEqual(
                    (event["track"], event["start_frame"], event["frames"]), (4, rate, rate * 5 // 4)
                )

    def test_adjacent_events_share_one_rounded_boundary(self):
        source = document("""
            const ts=[0,.005,.010];
            !sound $(ts.slice(0,2)) $(s=>.25);
            !sound 1 $(ts.slice(1)) $((s,n)=>n===0?.5:.75);
        """)
        for rate, first, second in ((44100, 221, 220), (48000, 240, 240)):
            media = compile_media(source, audio=AudioOptions(rate))
            self.assertEqual(
                samples(media.audio),
                [(0.25, 0.25)] * first + [(0.5, 0.5)] + [(0.75, 0.75)] * (second - 1),
            )

    def test_absolute_sound_overrides_inherited_begin_and_does_not_restart(self):
        source = document("""
            !timeline begin=click {
                !sound $([.001,.0011,.0011,.00125]) $((s,n)=>n/16);
            }
            !timeline $([.001,.002]) { !sound 1ms $(s=>0); }
        """)
        media = compile_media(source)
        events = media.manifest["audio"]["events"]
        self.assertEqual([(e["start_frame"], e["frames"]) for e in events], [(48, 12), (48, 48)])
        self.assertEqual(samples(media.audio)[48:60], [(n / 16, n / 16) for n in range(12)])

    def test_snapshots_and_decimal_normalization(self):
        source = document("""
            const ts=[1.1,1.41,1.41,2.03,2.65];
            !timeline $ts repeatCount=$((ts[1]=1.2)?1:2) {
                g {
                    animate x values=$((t,i)=>i);
                    animate y values=$(t=>t) keyTimes=$([0,.5,1]);
                    animate opacity values=$([0,1]);
                }
            }
            const a=[0,.001];
            !sound $a $((a[1]=1)?s=>0:null);
        """)
        media = compile_media(source, strict_svg=True)
        node = ET.fromstring(media.svg)[0]
        self.assertEqual(node[0].get("dur"), "1.55")
        self.assertEqual(node[0].get("keyTimes"), "0;0.2;0.2;0.6;1")
        self.assertEqual(node[1].get("keyTimes"), "0;0.5;1")
        self.assertIsNone(node[2].get("keyTimes"))
        self.assertEqual(media.audio.frames, 48)

    def test_smil_clocks_do_not_use_exponents(self):
        svg = compile_svg(
            document("""
            !timeline $([1e-7,3e-7]) { g { set opacity to=1; } }
        """),
            strict_svg=True,
        )
        node = ET.fromstring(svg)[0][0]
        self.assertEqual((node.get("begin"), node.get("dur")), ("0.0000001", "0.0000002"))

    def test_3d_and_2d_share_uneven_keys(self):
        source = """!vela 0.4; svg "0 0 100 100" {
            !timeline $([.5,.625,1.5]) {
                circle 0 0 1 transform=$(t=>"translate("+t+" 0)");
                !space3d {
                    !intrinsic ortho 10 10;
                    point 0 0 0 transform=$(t=>"translate("+t+" 0 0)");
                }
            }
        }"""
        explicit = source.replace("$([.5,.625,1.5])", "begin=0.5 dur=1 keyTimes=$([0,.125,1])")
        for level in range(3):
            self.assertEqual(
                compile_svg(source, optimization=level, strict_svg=True),
                compile_svg(explicit, optimization=level, strict_svg=True),
            )

    def test_marks_require_version_04(self):
        with self.assertRaises(VelaError) as exc:
            compile_svg("!vela 0.3; svg { !timeline $([0,1]) {} }")
        self.assertEqual(exc.exception.code, "E_VERSION")

    def test_invalid_and_conflicting_marks(self):
        for value in (
            "[]",
            "[1]",
            "[0,-1,1]",
            "[1,.5,2]",
            "[1,1]",
            "[0,NaN]",
            "[0,Infinity]",
            "[0,'1']",
            "[0,true]",
            "Array.from({length:2050},(_,i)=>i)",
        ):
            for body, code in (
                (f"!timeline $({value}) {{}}", "E_TIMELINE"),
                (f"!sound $({value}) $(s=>0);", "E_AUDIO_TIME"),
            ):
                with self.subTest(body=body), self.assertRaises(VelaError) as exc:
                    compile_svg(document(body))
                self.assertEqual(exc.exception.code, code)
        for field in ("begin=1", "dur=1", "samples=2", "keyTimes=bad", "$([0,1])", "...({dur:1})"):
            with self.subTest(field=field), self.assertRaises(VelaError):
                compile_svg(document(f"!timeline $([0,1]) {field} {{}}"))
        for body in (
            "!sound $([0,1]) $(s=>0) begin=0;",
            "!sound $([1,1.000001]) $(s=>0);",
            "!timeline repeatCount=2 { !sound $([0,1]) $(s=>0); }",
        ):
            with self.subTest(body=body), self.assertRaises(VelaError):
                compile_svg(document(body))
