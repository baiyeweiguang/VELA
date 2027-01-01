"""One source clock, including discontinuities, independent local phases and edits."""

import unittest
from xml.etree import ElementTree as ET

from vela import Compiler, VelaError, compile_svg, format_source


def points(program, *times):
    return [
        [(float(n.get("cx")), float(n.get("cy"))) for n in
         ET.fromstring(program.evaluate("svg", at=t)[0]).findall(".//{*}circle")]
        for t in times
    ]


class TimeKeys(unittest.TestCase):
    def test_exact_keys_and_export_have_the_same_timing(self):
        src = """vela! 0.9; duration! 2s;
            const x=keyframes(time,[[0,10],[500ms,20],[2,5]]);
            svg! {circle! $x 4 1;}"""
        for text in (src, format_source(src), format_source(src, True)):
            scene = Compiler(text).compile(target="program")
            self.assertEqual(points(scene, 0, .25, .5, 1, 2, 9, .25),
                             [[(x, 4)] for x in (10, 15, 20, 15, 5, 5, 15)])
            doc = ET.fromstring(compile_svg(text))
            animation = doc.find(".//{*}animate")
            self.assertEqual(animation.get("attributeName"), "cx")
            self.assertEqual(animation.get("keyTimes"), "0;0.25;1")
            self.assertEqual(animation.get("values"), "10;20;5")
            self.assertEqual(animation.get("dur"), "2s")
            self.assertEqual(animation.get("fill"), "freeze")

    def test_right_continuous_step_and_independent_local_time(self):
        src = """vela! 0.9;
            const a=timeline(time,{begin:100ms,duration:100ms,loop:true});
            const b=timeline(time,2s);
            svg! {circle! $(keyframes(time,[[0,0],[1,4],[1,6],[2,8]])) $b.progress 1;
                 circle! $a.iteration $a.progress 1;}"""
        p = Compiler(src).compile(target="program")
        self.assertEqual(points(p, 1, .3, 1.5, .05),
                         [[(6, .5), (9, 0)], [(1.2, .15), (2, 0)],
                          [(7, .75), (14, 0)], [(.2, .025), (0, 0)]])
        with self.assertRaisesRegex(VelaError, "--start"):
            compile_svg(src)

    def test_delayed_first_key(self):
        src = 'vela! 0.9;svg!{circle! $(keyframes(time,[[.5,1],[2,4]])) 0 1;}'
        a = ET.fromstring(compile_svg(src)).find(".//{*}animate")
        self.assertEqual((a.get("begin"), a.get("dur")), ("0.5s", "1.5s"))
        self.assertEqual(points(Compiler(src).compile(target="program"), 0, 1, 3),
                         [[(1, 0)], [(2, 0)], [(4, 0)]])

    def test_invalid_track_is_not_masked_by_unobserved_time(self):
        for rows in ("[]", "[[2,1],[1,2]]", "[[0,2],[NaN,3]]"):
            with self.subTest(rows=rows), self.assertRaises(VelaError):
                Compiler(f"vela! 0.9;svg!{{circle! $(keyframes(time,{rows})) 0 1;}}").check()

    def test_spline_rotation_and_repeated_source(self):
        src = """vela! 0.9; duration! 1s;
            const x=keyframes(time,[[.1,2],[.2,4],[.3,1]],{easing:"ease-in-out"});
            svg! {g! transform=$(rotate(90*time)) {
                for(let i=0;i<2;i++){circle! $x $i 1;}
                g! {const x=123;circle! $x 0 1;}
            }}"""
        doc = ET.fromstring(compile_svg(src))
        self.assertEqual(doc.find(".//{*}animateTransform").get("values"), "0;90")
        a, b, static = doc.findall(".//{*}circle")
        for node in (a, b):
            track, = node.findall("{*}animate")
            self.assertEqual(track.get("dur"), "0.2s")
            self.assertEqual(track.get("keyTimes"), "0;0.5;1")
            self.assertEqual(track.get("keySplines"), "0.42 0 0.58 1;0.42 0 0.58 1")
        self.assertFalse(len(static))

    def test_shadowed_keyframes_are_ordinary_functions(self):
        src = """vela! 0.9; duration! 2s;
            const keyframes=(t,k)=>Math.sin(t);
            svg!{circle! $(keyframes(time,[[0,0],[2,1]])) 0 1;}"""
        track = ET.fromstring(compile_svg(src)).find(".//{*}animate")
        self.assertGreater(len(track.get("values").split(";")), 2)
        self.assertAlmostEqual(float(track.get("values").split(";")[-1]), .90929743, places=6)

    def test_mixed_motion_must_not_partially_export(self):
        for expr in ("time*time", "Math.sin(time)", "Math.floor(time)", "(1e16+time)-1e16"):
            source = """vela! 0.9; duration! 1s; svg! {
                circle! $(keyframes(time,[[0,5],[1,10]])) 0 1;
                rect! $(EXPR) 0 1 1;
            }""".replace("EXPR", expr)
            vm = Compiler(source)
            data = vm.compile()
            root = ET.fromstring(data)
            self.assertGreater(vm.manifest(data)["svg_optimization"]["sampled_intervals"], 1)
            circle, rect = root
            self.assertEqual(circle[0].get("attributeName"), "cx")
            if expr.startswith("(1e16"):
                # This expression rounds to zero throughout the work.
                self.assertEqual(rect.get("x"), "0")
                self.assertFalse(len(rect))
            else:
                self.assertEqual(rect[0].get("attributeName"), "x")
                self.assertEqual(rect[0].get("fill"), "freeze")
            with self.assertRaisesRegex(VelaError, "--start"):
                compile_svg(source.replace("duration! 1s;", ""))

    def test_scoped_click_and_random_replay_during_sampling(self):
        from .examples import FIXTURES
        src = (FIXTURES / "events/scoped-click.vela").read_text()
        vm = Compiler(src, strict_refs=True, strict_svg=True)
        data = vm.compile()
        self.assertIsInstance(vm.seed, int)
        self.assertEqual(data, compile_svg(src, seed=vm.seed))
        self.assertNotEqual(data, compile_svg(src))
        self.assertEqual(compile_svg(src, seed=0), compile_svg(src, seed=0))
        root = ET.fromstring(data)
        self.assertEqual(root[0].text, "#p--trigger,#q--trigger{fill:red}")
        for name, group in zip(("p", "q"), root[1:], strict=True):
            trigger = name + "--trigger"
            self.assertEqual(group[0].get("id"), trigger)
            self.assertEqual(group[1].get("href"), "#" + trigger)
            event, motion = group[2]
            self.assertEqual(event.get("begin"), trigger + ".click+0s")
            self.assertEqual(motion.get("attributeName"), "cy")
            self.assertEqual(motion.get("repeatCount"), "indefinite")
            self.assertGreater(len(motion.get("values").split(";")), 3)
        self.assertEqual(root[1][2].get("r"), root[2][2].get("r"))

    def test_cycle_and_click_are_declarative(self):
        src = """vela! 0.9; duration! 2s repeatCount=indefinite;
          svg! { circle! $(5+time) 0 4 id=go {
            set! attributeName=fill to=red begin=go.click dur=1.5s;
          }}"""
        for text in (src, format_source(src), format_source(src, True)):
            root = ET.fromstring(compile_svg(text, strict_svg=True, strict_refs=True))
            click, motion = root[0]
            self.assertEqual(click.get("begin"), "go.click")
            self.assertEqual(motion.get("values"), "5;7")
            self.assertEqual(motion.get("repeatCount"), "indefinite")
            program = Compiler(text).compile(target="program")
            self.assertFalse(len(ET.fromstring(program.evaluate("svg", at=0)[0])[0]))
        for bad in ("attributeName=href", "begin=onclick", "to=javascript:alert",
                    "dur=indefinite", "repeatCount=unknown", "to=$(time)"):
            field = bad.split("=")[0]
            previous = next(w for w in src.split() if w.startswith(field + "="))
            with self.subTest(bad=bad), self.assertRaises(VelaError):
                compile_svg(src.replace(previous.rstrip(";"), bad))
