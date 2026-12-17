"""Independent geometry and playback checks for the optional SVG encoders."""

import contextlib
import importlib.util
import io
import itertools
import json
import math
import random
import re
import unittest
from bisect import bisect_right
from decimal import Decimal
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
from xml.etree import ElementTree as ET

from vela import Compiler, Limits, VelaError, compile_svg, parse, serialize
from vela.__main__ import main
from vela.space3d.core.motion import Orbit
from vela.space3d.core.projection import animation
from vela.svg.path_encoding import encode, read_path
from vela.svg.tracks import optimize_track

from .test_space import document, space, xml


def decode(data):
    """Expand implicit commands, relative coordinates and H/V using decimals."""
    tokens = iter(re.findall(r"[a-zA-Z]|-?(?:\d+(?:\.\d+)?|\.\d+)", data))
    out, cmd, x, y = [], None, Decimal(0), Decimal(0)
    start = x, y
    for token in tokens:
        if token.isalpha():
            cmd = token
            if cmd == "Z":
                out.append(("Z",))
                x, y = start
                continue
            token = next(tokens)
        if cmd not in "MLHVmlhv":
            raise AssertionError(cmd)
        rel = cmd.islower()
        if cmd not in "Vv":
            x = (x if rel else 0) + Decimal(token)
        if cmd not in "Hh":
            y = (y if rel else 0) + Decimal(token if cmd in "Vv" else next(tokens))
        if cmd in "Mm":
            start = x, y
            out.append(("M", x, y))
            cmd = "l" if rel else "L"
        else:
            out.append(("L", x, y))
    return out


def sample(element, t):
    values = element.get("values").split(";")
    times = (
        list(map(float, element.get("keyTimes").split(";")))
        if element.get("keyTimes")
        else [i / (len(values) - 1) for i in range(len(values))]
    )
    assert len(times) == len(values) and times == sorted(times)
    left = bisect_right(times, t) - 1
    a = decode(values[left])
    if t == times[left] or element.get("calcMode") == "discrete":
        return a
    b = decode(values[left + 1])
    assert [p[0] for p in a] == [p[0] for p in b]
    k = Decimal((t - times[left]) / (times[left + 1] - times[left]))
    return [(p[0], *(x + (y - x) * k for x, y in zip(p[1:], q[1:]))) for p, q in zip(a, b)]


REPEATED = """
for(let i=0;i<8;i++){
    line -1 $(i-4) 0 1 $(i-4) 0 stroke=navy stroke-width=2 opacity=.5;
}
"""


class EncodingTests(unittest.TestCase):
    def test_path_roundtrip(self):
        rng = random.Random(19)
        for digits in (0, 1, 2, 6):
            for _ in range(35):
                values = []
                for _ in range(3):
                    chunks, x, y = [], 0, 0
                    for cmd in "MLLLLLZMLLLMLLZ":
                        if cmd == "Z":
                            chunks.append(cmd)
                            continue
                        if rng.randrange(3):
                            x = rng.randint(-120, 120)
                        if rng.randrange(3):
                            y = rng.randint(-120, 120)
                        chunks.append(
                            f"{cmd}{x / 10**digits:.{digits}f} {y / 10**digits:.{digits}f}"
                        )
                    values.append("".join(chunks))
                result = encode([read_path(v, digits) for v in values], digits)
                self.assertLessEqual(sum(map(len, result)), sum(map(len, values)))
                self.assertEqual([decode(x) for x in result], [decode(x) for x in values])

    def test_shortest_commands_and_pen_lifts(self):
        path = "M600 350L620 350L620 370L600 370Z"
        self.assertEqual(encode([read_path(path, 0)], 0), ["M600 350h20v20H600Z"])
        for data in (
            "M0.3 0.4L0.1 -0.3M0 0L0.3 0.8",
            "M10 20L10 20ZM80 0",
            "M1000 0L998 2L997 -1M0 0L-0.5 -0.5",
        ):
            self.assertEqual(decode(encode([read_path(data, 2)], 2)[0]), decode(data))
        self.assertIsNone(read_path("M1 2A1 2 0 0 0 1 0", 2))

    def test_static_and_authored_paths(self):
        src = space("rect -1 -1 0 2 2 fill=navy;")
        self.assertEqual(compile_svg(src), compile_svg(src, optimization=0))
        opt = compile_svg(src, optimization=1)
        self.assertLess(len(opt), len(compile_svg(src)))
        self.assertEqual(decode(xml(src)[0].get("d")), decode(ET.fromstring(opt)[0].get("d")))
        authored = document(
            'path "M600 350L620 350L620 370L600 370Z" { animate d values="M0 0;M0 0;M4 5"; }'
        )
        self.assertEqual(compile_svg(authored), compile_svg(authored, optimization=2))
        opaque = '!vela 0.3;!raw-svg "<svg/>";'
        self.assertEqual(compile_svg(opaque, optimization=2), b"<svg/>")

    def test_discrete_holds_linear_plateaus_and_final_value(self):
        vm = Compiler("", optimization=1)
        values = ["none"] * 10 + ["inline"] * 8 + ["none"]
        track = optimize_track(vm, 0, "display", values, False)
        self.assertEqual(track.values, ["none", "inline", "none"])
        self.assertEqual(track.times, ["0", ".555556", "1"])
        self.assertTrue(track.discrete)
        values = ["M100 400L105 410"] * 9 + ["M110 420L120 430"] * 8
        track = optimize_track(vm, 0, "d", values, True)
        self.assertEqual(track.times, ["0", ".5", ".5625", "1"])
        self.assertFalse(track.discrete)
        self.assertEqual(decode(track.values[-1]), decode(values[-1]))

    def test_only_generated_discrete_clocks_can_drop_aligned_holds(self):
        values = ["M0 0"] * 3 + ["M2 2"] * 2 + ["M0 0"] * 2
        grid = [i / 6 for i in range(7)]
        uniform = Orbit(360, "4s", 6, "indefinite", 0)
        clock = uniform.aligned(grid)
        self.assertNotEqual(clock.time(5), grid[5])  # timer guard
        shape = SimpleNamespace(at=0, calls=(), kind="line")

        def build(orbit, level, linear=False):
            vm = Compiler("", optimization=level)
            node = animation(vm, shape, orbit, "d", values, linear)
            return {a.name: a.value.split(";") for a in node.attributes}, vm.svg_stats

        original, _ = build(clock, 0)
        self.assertEqual(original["values"], values)
        for level in (1, 2):
            compact, stats = build(clock, level)
            self.assertEqual(compact["calcMode"], ["discrete"])
            for key in ("keyTimes", "values"):
                self.assertEqual(compact[key], [original[key][i] for i in (0, 3, 5, 6)])
            self.assertEqual((stats["input_keys"], stats["output_keys"]), (7, 4))
            self.assertEqual(build(clock, level, True)[0]["keyTimes"], original["keyTimes"])
            for authored in (clock.times, [0, .1, .1, .5, .6, .9, 1]):
                explicit = Orbit(360, "4s", 6, "indefinite", 0, times=tuple(authored))
                self.assertEqual(build(explicit, level)[0]["values"], values)
            extra = uniform.aligned([0, .15, .2, .5, .7, .9, 1])
            self.assertEqual(build(extra, level)[0]["values"], values)

    def test_anchor_and_arc_fallback(self):
        src = space("!orbit 90 samples=72; point 1 0 0;")
        self.assertLess(
            len(compile_svg(src, optimization=2)), len(compile_svg(src, optimization=1))
        )
        src = space("!orbit 360 samples=6; circle 0 0 0 2 fill=none stroke=red;")
        reference = xml(src)[0][0]
        for level in (1, 2):
            a = xml(src, optimization=level)[0][0]
            self.assertEqual(a.get("values"), reference.get("values"))
            self.assertEqual(a.get("keyTimes"), reference.get("keyTimes"))
            self.assertEqual(a.get("calcMode", "linear"), "linear")

    def test_occluded_paths_and_bounded_fit(self):
        src = space("""!orbit 360 samples=96 repeatCount=2;
        rect -1 -2 0 2 4 fill=navy;
        line -3 0 -1 3 0 -1 stroke=gold;
        """)
        raw = xml(src)
        self.assertIn("M0 0", raw[1][0].get("values"))
        for level in (1, 2):
            config = {"optimization": level}
            if level == 2:
                config["visual_error"] = 0.08
            optimized = xml(src, **config)
            self.assertLess(len(compile_svg(src, **config)), len(compile_svg(src)))
            for ref, obj in zip(raw, optimized):
                a, b = ref[0], obj[0]
                self.assertEqual((b.get("repeatCount"), b.get("fill")), ("2", "freeze"))
                self.assertEqual(decode(obj.get("d")), decode(ref.get("d")))
                times = list(map(float, a.get("keyTimes").split(";")))
                for t in times:
                    expected, actual = sample(a, t), sample(b, t)
                    self.assertEqual([p[0] for p in expected], [q[0] for q in actual])
                    for p, q in zip(expected, actual):
                        self.assertLessEqual(
                            math.dist(p[1:], q[1:]), 0 if level == 1 else 0.0800001
                        )
                for lo, hi in itertools.pairwise(times):
                    middle = (lo + hi) / 2
                    if level == 1:
                        self.assertEqual(sample(a, middle), sample(b, middle))
                    else:
                        self.assertEqual(
                            [p[0] for p in sample(a, middle)],
                            [p[0] for p in sample(b, middle)],
                        )

    def test_continuous_fit_preserves_all_vertex_errors(self):
        src = space('!orbit 35 samples=80; polyline "-1 0 1 0 .4 1 2 0 .5";')
        raw = xml(src)[0][0]
        compact = xml(src, optimization=2, visual_error=0.02)[0][0]
        self.assertLess(len(compact.get("values")), len(raw.get("values")))
        for i in range(81):
            for a, b in zip(sample(raw, i / 80), sample(compact, i / 80)):
                self.assertLessEqual(math.dist(a[1:], b[1:]), 0.0200001)


class CompilerOptimizationTests(unittest.TestCase):
    def test_paint_pool_and_namespaces(self):
        plain = space(REPEATED)
        for src in [
            plain,
            plain.replace("svg ", 's:svg xmlns:s="http://www.w3.org/2000/svg" viewBox='),
        ]:
            vm = Compiler(src, optimization=1)
            out = vm.compile()
            self.assertEqual(serialize(parse(src, optimization=1)), out)
            self.assertEqual(vm.byte_count, len(out))
            self.assertEqual(
                vm.manifest(out)["svg_optimization"]["style_bytes_saved"],
                len(compile_svg(src)) - len(out),
            )
            root = ET.fromstring(out)
            self.assertTrue(root[0].get("class"))
            self.assertIn("stroke:navy", root.find("{http://www.w3.org/2000/svg}style").text)
            self.assertEqual(len(root), 9)

    def test_explicit_2d_optimization(self):
        values = [f"M{600 + i} 350 {620 + i},350 {620 + i},370 {600 + i} 370Z" for i in range(17)]
        src = document(f'path "{values[0]}" {{ animate d values="{";".join(values)}" dur=1s; }}')
        self.assertEqual(compile_svg(src), compile_svg(src, optimization=2))
        original = xml(src)[0][0]
        for level in (1, 2):
            vm = Compiler(src, optimization=level, optimize_2d=True)
            out = vm.compile()
            self.assertEqual(vm.byte_count, len(out))
            self.assertEqual(vm.svg_stats["paths_2d"], 1)
            self.assertEqual(vm.svg_stats["output_keys"], 2 if level == 2 else len(values))
            self.assertLess(len(out), len(compile_svg(src)))
            path = ET.fromstring(out)[0]
            self.assertEqual(decode(path.get("d")), decode(values[0]))
            for i in range(33):
                self.assertEqual(sample(path[0], i / 32), sample(original, i / 32))

    def test_unsupported_2d_is_opaque(self):
        with self.assertRaises(ValueError):
            Compiler("", optimize_2d=True)
        base = "M456 123L457 123L457 124Z"
        for clause in (
            'keyTimes="0;1"',
            "calcMode=discrete",
            "calcMode=paced",
            "additive=sum",
            'href="#target"',
            'attributeType="XML"',
        ):
            src = document(
                f'path "{base}" id=target {{ animate d values="{base};{base}" {clause}; }}'
            )
            self.assertEqual(compile_svg(src), compile_svg(src, optimization=2, optimize_2d=True))
        for body in (
            f'path "{base}" {{ animate d values="{base};M1 2"; }}',
            f'path "{base}" id=x; animate d href="#x" values="M1 2;M3 4";',
            f'path "{base}"; script;',
            f'path "{base}"; g class=custom;',
            f'path "{base}"; style;',
            'path "M10 10C11 11 12 12 22 22";',
            'path "M10 10L12 12.1234567";',
            'path "M10 10L20 20bad";',
            'path "M10 10Z 12 10";',
        ):
            src = document(body)
            vm = Compiler(src, optimization=2, optimize_2d=True)
            self.assertEqual(compile_svg(src), vm.compile())
            self.assertEqual(vm.svg_stats["paths_2d"], 0)

    def test_2d_snapshot_cli(self):
        with TemporaryDirectory() as folder, contextlib.redirect_stdout(io.StringIO()):
            root = Path(folder)
            source = document('path "M600 350 620 350 620 370 600 370Z";')
            path = root / "test.vela"
            path.write_text(source, encoding="utf-8")
            args = ["check", "--steps", str(path), "-O1", "--optimize-2d", "--snapshot-dir", folder]
            self.assertEqual(main(args), 0)
            last = max(root.glob("[0-9]*.svg")).read_bytes()
            self.assertIn(b"M600 350h20v20H600Z", last)
            self.assertEqual(last, compile_svg(source, optimization=1, optimize_2d=True))

    def test_css_guard_and_references(self):
        for snippet in (
            'style { !text "path{fill:black}"; }',
            "script;",
            "g class=v0;",
            "g onload=x;",
            "foreignObject;",
            'g style="fill:navy";',
        ):
            src = space(REPEATED)[:-1] + snippet + "}"
            self.assertEqual(compile_svg(src), compile_svg(src, optimization=1))
        unsafe = space(REPEATED.replace("stroke=navy", 'stroke="navy;fill:red"'))
        self.assertEqual(compile_svg(unsafe, optimization=1).count(b'stroke="navy;fill:red"'), 8)
        src = space(REPEATED.replace("stroke=navy", 'stroke="url(#paint)"'))
        with self.assertRaisesRegex(VelaError, "#paint"):
            compile_svg(src, optimization=1, strict_refs=True)
        valid = src[:-1] + "defs { linearGradient id=paint; }}"
        self.assertIn(b"url(#paint)", compile_svg(valid, optimization=1, strict_refs=True))

    def test_invalid_options_and_budgets(self):
        for value in (-1, True, 3, 1.0, "1"):
            with self.assertRaises(ValueError):
                Compiler("", optimization=value)
        for value in (False, 0, -1, float("nan"), float("inf"), "1"):
            with self.assertRaises(ValueError):
                Compiler("", optimization=2, visual_error=value)
        with self.assertRaises(ValueError):
            Compiler("", visual_error=0.3)
        src = space(REPEATED)
        out = compile_svg(src, optimization=1, limits=Limits(nodes=9))
        self.assertNotIn(b"<style", out)
        with self.assertRaises(VelaError) as ctx:
            compile_svg(src, optimization=2, limits=Limits(output=100))
        self.assertEqual(ctx.exception.code, "E_BUDGET")

    def test_cli_manifest_and_snapshot(self):
        with TemporaryDirectory() as folder, contextlib.redirect_stdout(io.StringIO()):
            root = Path(folder)
            src = root / "demo.vela"
            src.write_text(space(REPEATED), encoding="utf-8")
            target = root / "output.svg"
            manifest = root / "out.json"
            for level in (0, 1, 2):
                args = [str(src), f"-O{level}", "--manifest", str(manifest)]
                if level == 2:
                    args.extend(["--visual-error", ".25"])
                self.assertEqual(main(["build", *args, "-o", str(target)]), 0)
                self.assertEqual(main(["check", *args]), 0)
                self.assertEqual(main(["check", "--steps", *args, "--snapshot-dir", folder]), 0)
                info = json.loads(manifest.read_text(encoding="utf-8"))
                self.assertEqual(info["svg_optimization"]["level"], level)
                self.assertEqual(info["output_bytes"], target.stat().st_size)
                self.assertEqual(
                    max(root.glob("[0-9]*.svg")).read_bytes(),
                    target.read_bytes(),
                )

    @unittest.skipUnless(importlib.util.find_spec("_vela_native3d"), "native backend unavailable")
    def test_optimized_backend_parity(self):
        src = space("!orbit 75 samples=32;rect -1 -1 0 2 2;" + REPEATED)
        for level in (1, 2):

            def run(backend, level=level):
                vm = Compiler(src, optimization=level, backend3d=backend)
                return vm.compile(), vm.svg_stats, vm.steps, vm.allocated

            self.assertEqual(run("python"), run("cpp"))
