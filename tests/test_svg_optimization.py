"""Independent geometry and projection checks for the optional SVG encoders."""

import contextlib
import io
import json
import random
import re
import unittest
from decimal import Decimal
from pathlib import Path
from tempfile import TemporaryDirectory
from xml.etree import ElementTree as ET

from vela import Compiler, Limits, VelaError, compile_svg, parse, serialize
from vela.__main__ import main

from .test_space import VIEW, document, space, xml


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


REPEATED = """
for(let i=0;i<8;i++){
    line3! -1 $(i-4) 0 1 $(i-4) 0 stroke=navy stroke-width=2 opacity=.5;
}
"""


def encoded(values):
    # Exercise the real encoder via a compiled document. The oracle below
    # deliberately uses independent Decimal arithmetic.
    body = "".join(f'path! "{data}";' for data in values)
    root = ET.fromstring(compile_svg(document(body), optimization=1, optimize_2d=True))
    return [path.get("d") for path in root]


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
                result = encoded(values)
                self.assertLessEqual(sum(map(len, result)), sum(map(len, values)))
                self.assertEqual([decode(x) for x in result], [decode(x) for x in values])

    def test_shortest_commands_and_pen_lifts(self):
        path = "M600 350L620 350L620 370L600 370Z"
        self.assertEqual(encoded([path]), ["M600 350h20v20H600Z"])
        for data in (
            "M0.3 0.4L0.1 -0.3M0 0L0.3 0.8",
            "M10 20L10 20ZM80 0",
            "M1000 0L998 2L997 -1M0 0L-0.5 -0.5",
        ):
            self.assertEqual(decode(encoded([data])[0]), decode(data))
        self.assertEqual(encoded(["M1 2A1 2 0 0 0 1 0"]), ["M1 2A1 2 0 0 0 1 0"])

    def test_static_and_authored_paths(self):
        src = space("rect3! -1 -1 0 2 2 fill=navy;")
        self.assertEqual(compile_svg(src), compile_svg(src, optimization=0))
        opt = compile_svg(src, optimization=1)
        self.assertLess(len(opt), len(compile_svg(src)))
        self.assertEqual(decode(xml(src)[0].get("d")), decode(ET.fromstring(opt)[0].get("d")))
        authored = document('path! "M600 350L620 350L620 370L600 370Z";')
        self.assertEqual(compile_svg(authored), compile_svg(authored, optimization=2))
        opaque = 'vela! 0.3;raw-svg! "<svg/>";'
        self.assertEqual(compile_svg(opaque, optimization=2), b"<svg/>")

    def test_projection_and_occlusion_preserve_visible_points(self):
        for angle in (0, 27.5, 90, 175, 300):
            src = space("""
                point3! 1 0 0;
                circle3! 0 0 0 2 fill=none stroke=red;
                rect3! -1 -2 0 2 4 fill=navy;
                line3! -3 0 -1 3 0 -1 stroke=gold;
                polyline3! "-1 0 1 0 .4 1 2 0 .5";
            """, VIEW + f"orbit={angle}")
            raw = xml(src)
            for level in (1, 2):
                with self.subTest(level=level, angle=angle):
                    optimized = xml(src, optimization=level)
                    for ref, obj in zip(raw, optimized, strict=True):
                        self.assertEqual(ref.tag, obj.tag)
                        if ref.get("d"):
                            self.assertEqual(decode(obj.get("d")), decode(ref.get("d")))
                        else:
                            self.assertEqual(ref.attrib, obj.attrib)

class CompilerOptimizationTests(unittest.TestCase):
    def test_paint_pool_and_namespaces(self):
        plain = space(REPEATED)
        for src in [
            plain,
            plain.replace("svg! ", 's:svg! xmlns:s="http://www.w3.org/2000/svg" viewBox='),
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
        src = document("".join(f'path! "{value}";' for value in values))
        self.assertEqual(compile_svg(src), compile_svg(src, optimization=2))
        for level in (1, 2):
            vm = Compiler(src, optimization=level, optimize_2d=True)
            out = vm.compile()
            self.assertEqual(vm.byte_count, len(out))
            self.assertEqual(vm.svg_stats["paths_2d"], len(values))
            self.assertLess(len(out), len(compile_svg(src)))
            for path, value in zip(ET.fromstring(out), values, strict=True):
                self.assertEqual(decode(path.get("d")), decode(value))

    def test_unsupported_2d_is_opaque(self):
        with self.assertRaises(ValueError):
            Compiler("", optimize_2d=True)
        base = "M456 123L457 123L457 124Z"
        for body in (
            f'path! "{base}" {{ title! {{ characters! "original"; }} }}',
            f'path! "{base}"; script!;',
            f'path! "{base}"; g! class=custom;',
            f'path! "{base}"; style!;',
            'path! "M10 10C11 11 12 12 22 22";',
            'path! "M10 10L12 12.1234567";',
            'path! "M10 10L20 20bad";',
            'path! "M10 10Z 12 10";',
        ):
            src = document(body)
            vm = Compiler(src, optimization=2, optimize_2d=True)
            self.assertEqual(compile_svg(src), vm.compile())
            self.assertEqual(vm.svg_stats["paths_2d"], 0)

    def test_2d_snapshot_cli(self):
        with TemporaryDirectory() as folder, contextlib.redirect_stdout(io.StringIO()):
            root = Path(folder)
            source = document('path! "M600 350 620 350 620 370 600 370Z";')
            path = root / "test.vela"
            path.write_text(source, encoding="utf-8")
            args = ["check", "--steps", str(path), "-O1", "--optimize-2d", "--snapshot-dir", folder]
            self.assertEqual(main(args), 0)
            last = max(root.glob("[0-9]*.svg")).read_bytes()
            self.assertIn(b"M600 350h20v20H600Z", last)
            self.assertEqual(last, compile_svg(source, optimization=1, optimize_2d=True))

    def test_css_guard_and_references(self):
        for snippet in (
            'style! { characters! "path{fill:black}"; }',
            "script!;",
            "g! class=v0;",
            "g! onload=x;",
            "foreignObject!;",
            'g! style="fill:navy";',
        ):
            src = space(REPEATED)[:-1] + snippet + "}"
            self.assertEqual(compile_svg(src), compile_svg(src, optimization=1))
        unsafe = space(REPEATED.replace("stroke=navy", 'stroke="navy;fill:red"'))
        self.assertEqual(compile_svg(unsafe, optimization=1).count(b'stroke="navy;fill:red"'), 8)
        src = space(REPEATED.replace("stroke=navy", 'stroke="url(#paint)"'))
        with self.assertRaisesRegex(VelaError, "#paint"):
            compile_svg(src, optimization=1, strict_refs=True)
        valid = src[:-1] + "defs! { linearGradient! id=paint; }}"
        self.assertIn(b"url(#paint)", compile_svg(valid, optimization=1, strict_refs=True))

    def test_invalid_options_and_budgets(self):
        for value in (-1, True, 3, 1.0, "1"):
            with self.assertRaises(ValueError):
                Compiler("", optimization=value)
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
                self.assertEqual(main(["export", *args, "-o", str(target)]), 0)
                self.assertEqual(main(["check", *args]), 0)
                self.assertEqual(main(["check", "--steps", *args, "--snapshot-dir", folder]), 0)
                info = json.loads(manifest.read_text(encoding="utf-8"))
                self.assertEqual(info["svg_optimization"]["level"], level)
                self.assertEqual(info["output_bytes"], target.stat().st_size)
                self.assertEqual(
                    max(root.glob("[0-9]*.svg")).read_bytes(),
                    target.read_bytes(),
                )

    def test_optimized_program_reuses_the_same_pose(self):
        src = space("rect3! -1 -1 0 2 2;" + REPEATED, VIEW + "orbit=$(75*time)")
        for level in (1, 2):
            program = Compiler(src, optimization=level).compile(target="program")
            a, b, again = [program.evaluate("svg", at=t)[0] for t in (1, 0, 1)]
            self.assertNotEqual(a, b)
            self.assertEqual(a, again)
