import json
import re
import unittest
from contextlib import redirect_stdout
from io import StringIO
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch
from xml.etree import ElementTree

from vela import (
    Compiler,
    VelaError,
    compile_media,
    compile_svg,
    format_source,
    import_svg,
    optimize,
)
from vela.__main__ import main
from vela.svg.model import SVG
from vela.tools import token_count
from vela.tools.importer import equivalent
from vela.tools.token_count import asset, sha, tokenizer

from . import bench
from .bench_repr import lines, projection_options, summarize
from .examples import EXAMPLE_OPTIONS, EXAMPLES, FIXTURES
from .test_compiler import HEADER

ROOT = EXAMPLES.parent
READY = asset("o200k_base").is_file()


def documented_programs(text):
    """Unnamed blocks stand alone. Named blocks form one virtual project."""
    projects = [(s, None) for s in re.findall(r"```vela\n(.*?)```", text, re.DOTALL)]
    files = dict(re.findall(r"```vela ([\w./-]+\.vela)\n(.*?)```", text, re.DOTALL))
    if files:
        projects.append((files.pop("main.vela"), files))
    return projects


class ConversionTests(unittest.TestCase):
    def test_documented_examples(self):
        seen = set()
        for name in (
            "README.md", "README_CN.md",
            "docs/model-guide.md", "docs/verification.md", "docs/verification_CN.md",
            "docs/spec.md", "docs/spec_CN.md",
            "docs/std-3d.md", "docs/std-3d_CN.md",
            "docs/std-audio.md", "docs/std-audio_CN.md",
            "docs/usage.md", "docs/usage_CN.md",
        ):
            samples = documented_programs((ROOT / name).read_text(encoding="utf-8"))
            self.assertTrue(samples, name)
            for index, (source, modules) in enumerate(samples):
                key = source, tuple((modules or {}).items())
                if key in seen:
                    continue
                seen.add(key)
                self.check_documented_program(name, index, source, modules)

    def check_documented_program(self, name, index, source, modules):
        with self.subTest(document=name, example=index + 1):
            vm = Compiler(source, modules=modules, strict_refs=True, seed=42)
            svg = vm.check()
            if name.startswith("docs/std-audio"):
                self.assertIsNotNone(vm.audio)
                self.assertTrue(any(vm.audio.pcm))
            for compact in (False, True):
                formatted = format_source(source, compact=compact)
                formatted_modules = modules and {
                    path: format_source(code, compact=compact) for path, code in modules.items()
                }
                self.assertEqual(
                    Compiler(formatted, modules=formatted_modules, strict_refs=True, seed=42).check(),
                    svg,
                )
            self.assertEqual(ElementTree.fromstring(svg).tag, f"{{{SVG}}}svg")

    def test_vela_skill(self):
        skill = ROOT / "skills" / "vela"
        entry = (skill / "SKILL.md").read_text(encoding="utf-8")
        references = {p.relative_to(skill).as_posix() for p in skill.glob("references/*.md")}
        self.assertNotIn("std:3d", entry)
        self.assertIn("references/space3d.md", entry)
        advanced = {"references/modeling.md", "references/shading.md", "references/surfaces.md"}
        visited = set()
        pending = ["SKILL.md"]
        while pending:
            page = pending.pop()
            if page in visited:
                continue
            visited.add(page)
            text = (skill / page).read_text(encoding="utf-8")
            links = {(Path(page).parent / href).as_posix()
                     for href in re.findall(r"\]\(([^):#]+\.md)(?:#[^)]*)?\)", text)}
            self.assertFalse(links - references, page)
            if page == "references/space3d.md":
                self.assertTrue(advanced <= links)
            elif page not in advanced:
                self.assertFalse(advanced & links, page)
            pending.extend(links - visited)
        self.assertEqual(visited, references | {"SKILL.md"})
        for name in sorted(visited):
            text = (skill / name).read_text(encoding="utf-8")
            samples = documented_programs(text)
            self.assertTrue(samples, name)
            for index, (source, modules) in enumerate(samples, 1):
                with self.subTest(document=name, example=index):
                    vm = Compiler(source, modules=modules, strict_refs=True, strict_svg=True, seed=42)
                    svg = vm.check()
                    self.assertEqual(ElementTree.fromstring(svg).tag, f"{{{SVG}}}svg")
                    if "sound!" in source:
                        self.assertIsNotNone(vm.audio)
                        self.assertTrue(any(vm.audio.pcm))

    def test_xml_characters_and_explicit_spaces(self):
        src = (
            HEADER
            + """
        svg! data-label="A & B" {
            text! 0 0 { characters! "x < y"; characters! " "; tspan! { characters! "A & B"; } }
        }
        """
        )
        self.assertEqual(
            compile_svg(src),
            b'<svg xmlns="http://www.w3.org/2000/svg" data-label="A &amp; B">'
            b'<text x="0" y="0">x &lt; y <tspan>A &amp; B</tspan></text></svg>',
        )

    def test_unicode_and_whitespace(self):
        result = compile_svg(HEADER + r'characters! "\r\n";svg! x=$("\u{1F600}");')
        self.assertTrue(result.startswith(b"\r\n<svg"))
        self.assertIn("😀", result.decode())
        data = f'<svg xmlns="{SVG}">汉字 <g></svg>'
        with self.assertRaises(VelaError) as error:
            import_svg(data)
        self.assertEqual(error.exception.offset, data.index("</svg>") + 2)

    def test_xml_roundtrip(self):
        for original in [
            f'<s:svg xmlns:s="{SVG}"><circle/><s:circle/><s:g xmlns="urn:x"><circle/></s:g></s:svg>',
            f' \n<!--comment--><?p x?><svg xmlns="{SVG}">\n  <function class="x" __proto__="foo"/>\n'
            "<text>abc &amp; x <tspan> 嗨 </tspan> end<![CDATA[&]]><![CDATA[]]></text>\t</svg> \n",
            f'<svg xmlns="{SVG}" opacity=".10" xml:space="preserve" r="-0.00" a="&#10;&#9;&#13;">'
            '<path d="M1e-3 2L30-1Z"/><f:foo xmlns:f="urn:a" f:a="v" a="v" /></svg>',
            f'<svg xmlns="{SVG}" a="http://example.org" b="$x" c="//server">'
            '<style>p { color: red; }</style><script onclick="missing()">noJs()</script></svg>',
            f'<svg xmlns="{SVG}" xmlns:x="urn:p"><g xmlns=""><circle/> <x:g/> </g></svg>',
        ]:
            for compact in (True, False):
                with self.subTest(original=original, compact=compact):
                    source = import_svg(original, compact=compact)
                    self.assertTrue(equivalent(original, compile_svg(source)))
                    if "<function" in original:
                        self.assertIn('"function"! "class"=x __proto__=foo;', source)
        self.assertFalse(equivalent(f'<svg xmlns="{SVG}"/>', f'<svg xmlns="{SVG}"/>\n'))
        self.assertFalse(equivalent(f'<svg xmlns="{SVG}"/>', f'<svg xmlns="{SVG}" xmlns:p="urn:p"/>'))

    def test_dtd_and_raw(self):
        payload = f'<!DOCTYPE svg SYSTEM "file:///never-read"><svg xmlns="{SVG}"/>'
        with self.assertRaises(VelaError):
            import_svg(payload)
        vm = Compiler(HEADER + "raw-svg! " + json.dumps(payload) + ";")
        svg = vm.compile()
        self.assertEqual(svg, payload.encode())
        self.assertTrue(vm.manifest(svg)["opaque"])

    def test_fixtures(self):
        sources = sorted(FIXTURES.glob("*.vela"))
        self.assertTrue(sources)
        self.assertCountEqual([p.with_suffix(".svg") for p in sources], FIXTURES.glob("*.svg"))
        for source in sources:
            with self.subTest(pair=source.stem):
                xml = source.with_suffix(".svg").read_bytes()
                pretty = import_svg(xml)
                self.assertEqual(pretty, source.read_text(encoding="utf-8"))
                compact = format_source(pretty, compact=True)
                self.assertEqual(compact, import_svg(xml, compact=True))
                # Exercise the optimizer offline. Token costs are checked separately.
                with patch("vela.tools.token_count.tokenizer", return_value=(len, {})):
                    optimized = optimize(pretty)
                for variant in (pretty, compact, optimized):
                    output = compile_svg(variant, strict_refs=True)
                    self.assertTrue(equivalent(xml, output))

    def test_example_pairs(self):
        sources = {p.stem for p in EXAMPLES.glob("*.vela")}
        self.assertTrue(sources)
        self.assertEqual(sources, {p.stem for p in EXAMPLES.glob("*.svg")})
        self.assertLessEqual(set(EXAMPLE_OPTIONS), sources)
        for name, options in EXAMPLE_OPTIONS.items():
            self.assertEqual(projection_options({"case_id": name, **options}), options)

    def test_example_index_and_gallery(self):
        for name, heading in (("README.md", "Examples and documentation"),
                              ("README_CN.md", "示例与文档")):
            with self.subTest(document=name):
                self.check_example_index((ROOT / name).read_text(encoding="utf-8"), heading)

    def check_example_index(self, readme, heading):
        files = {p.name for p in EXAMPLES.glob("*") if p.suffix in (".vela", ".svg")}
        index = readme.split("## " + heading, 1)[1]
        self.assertCountEqual(re.findall(r"\(examples/([\w-]+\.(?:vela|svg))\)", index), files)
        gallery = readme.split("<table>", 1)[1].split("</table>", 1)[0]
        rows = re.findall("<tr>(.*?)</tr>", gallery, re.DOTALL)
        self.assertTrue(rows)
        for row in rows:
            cells = re.findall(r"<td\b[^>]*>(.*?)</td>", row, re.DOTALL)
            self.assertEqual(len(cells), 2)
            for cell in cells:
                (name,) = re.findall(r'<img src="examples/((?:[\w-]+/)*[\w-]+)\.svg"', cell)
                self.assertIn(f'href="examples/{name}.vela"', cell)
                self.assertIn(f'href="examples/{name}.svg"', cell)
                tree = ElementTree.parse(EXAMPLES / f"{name}.svg")
                self.assertEqual(tree.getroot().tag, f"{{{SVG}}}svg")
                program = (EXAMPLES / f"{name}.vela").read_text()
                self.assertIn("time", program, name)
                self.assertTrue(any(n.tag in {f"{{{SVG}}}animate", f"{{{SVG}}}animateTransform"}
                                    for n in tree.iter()), name)

    def test_showcase_programs(self):
        for name in ("pelican", "astrolabe", "orbit", "visibility", "viaduct"):
            with self.subTest(name=name):
                program = (EXAMPLES / f"{name}.vela").read_text()
                svg = (EXAMPLES / f"{name}.svg").read_bytes()
                compact = format_source(program, compact=True)
                self.assertEqual(format_source(compact, compact=True), compact)
                for variant in (program, compact):
                    self.assertEqual(compile_svg(variant, strict_refs=True), svg)
                self.assertTrue(equivalent(compile_svg(import_svg(svg), strict_refs=True), svg))

    def test_format_lexical(self):
        text = (
            HEADER
            + r'''
        // comments do not affect literal content
        const v = 3;
        const t = v + +v;
        function f(x) {return x - -v;}
        const o = { n: 2 };
        /* closed */ svg! a=http://example.org b="1 + 2" c=$(f(t)) z=$(o.n) {
          script! { characters! """ // comment
            let x = "hello  spaces"; """; }
          characters! $(`z ${v + 2} / ${f(2)}`);
        }'''
        )
        for compact in (True, False):
            result = format_source(text, compact)
            self.assertEqual(compile_svg(text), compile_svg(result))
            self.assertIn("hello  spaces", result)
            self.assertIn("http://example.org", result)

    def test_raw_text_blocks(self):
        for level, text in (
            ("", ""),
            ("", ' \r\n\tconst s = `${value}`; // } & <tag> ]]>\n /[}]/; "\\n" /* '),
            ("=", 'const end = "|}"; /* {| */'),
            ("==", "|} |=} {==| |===} 中文"),
        ):
            with self.subTest(level=level, text=text):
                block = "{" + level + "|" + text + "|" + level + "}"
                source = HEADER + "svg! {script! " + block + " title! {|OK|}}"
                explicit = "svg! {script! { characters! " + json.dumps(text) + "; } title! { characters! OK; }}"
                expected = compile_svg(HEADER + explicit)
                self.assertEqual(compile_svg(source), expected)
                for compact in (False, True):
                    formatted = format_source(source, compact)
                    self.assertIn(block, formatted)
                    self.assertEqual(format_source(formatted, compact), formatted)
                    self.assertEqual(compile_svg(formatted), expected)
                    if text:
                        self.assertIn(block, import_svg(expected, compact=compact))

    def test_cli_steps_atomic_failure(self):
        with TemporaryDirectory() as dirname:
            folder = Path(dirname)
            src = folder / "test.vela"
            svg = folder / "test.svg"
            info = folder / "manifest.json"
            src.write_text(HEADER + "macro m(){g!;}svg!{m();}")
            self.assertEqual(main(["export", str(src), "-o", str(svg), "--manifest", str(info)]), 0)
            self.assertEqual(json.loads(info.read_text())["origins"][1]["calls"][0]["name"], "m")
            original = svg.read_bytes()
            src.write_text(HEADER + "macro m(){g!;missing();}svg!{use! #x;m();}")
            with patch("sys.stderr", new_callable=StringIO) as errors:
                self.assertEqual(main(["export", str(src), "-o", str(svg), "--json-errors"]), 1)
                self.assertEqual(json.loads(errors.getvalue())["code"], "E_NAME")
                self.assertEqual(svg.read_bytes(), original)
                with redirect_stdout(StringIO()) as output:
                    self.assertEqual(main(["check", str(src), "--steps", "--snapshot-dir", str(folder)]), 1)
            events = [json.loads(line) for line in output.getvalue().splitlines()]
            self.assertEqual(
                [e["kind"] for e in events], ["syntax", "computed", "reference_pending", "node"]
            )
            self.assertEqual(
                Path(events[-1]["snapshot"]).read_bytes(), compile_svg(HEADER + "svg!{use! #x;}")
            )

    def test_summary_exclusions(self):
        info = summarize(
            [
                {
                    "case_id": "bad",
                    "eligible": False,
                    "failure": "bad input",
                    "opaque": False,
                    "exclusion": "bad input",
                }
            ]
        )
        self.assertEqual(info["inputs"], info["failed"])
        self.assertEqual(info["excluded"], {"bad": "bad input"})

    def test_optimizer_requires_explicit_tokenizer_preparation(self):
        tokenizer.cache_clear()
        with (
            TemporaryDirectory() as directory,
            patch.object(token_count, "CACHE", Path(directory)),
            patch.object(token_count, "urlopen") as download,
            self.assertRaisesRegex(ValueError, "python -m vela.tools.token_count"),
        ):
            optimize(HEADER + "svg!;")
        download.assert_not_called()

    def test_tokenizer_preparation_checks_dependencies_before_downloading(self):
        with (
            patch.object(token_count, "find_spec", return_value=None),
            patch.object(token_count, "prepare") as prepare,
            patch("sys.stderr", new_callable=StringIO) as errors,
            self.assertRaises(SystemExit),
        ):
            token_count.main([])
        prepare.assert_not_called()
        self.assertIn("vela-svg[optimize]", errors.getvalue())


@unittest.skipUnless(READY, "run python -m vela.tools.token_count for real tokenizer tests")
class BenchmarkTests(unittest.TestCase):
    def test_representation_report(self):
        with TemporaryDirectory() as directory, patch("tests.bench_repr.FILES", ("o200k_base",)):
            folder = Path(directory)
            manifest = folder / "cases.jsonl"
            (folder / "tiny.svg").write_text(f'<svg xmlns="{SVG}"><g/></svg>')
            manifest.write_text('{"case_id":"tiny","svg":"tiny.svg"}\n')
            out = folder / "out.jsonl"
            with redirect_stdout(StringIO()) as output:
                self.assertEqual(bench.main(["repr", "--manifest", str(manifest), "--out", str(out)]), 0)
            row, = lines(out)
            self.assertTrue(row["eligible"])
            self.assertTrue(row["variants"]["optimized"]["structure_equal"])
            summary = json.loads(out.with_suffix(".summary.json").read_text())
            self.assertEqual(summary, json.loads(output.getvalue()))
            self.assertEqual(summary["o200k_base"]["success"], 1)

    def test_optimizer_preserves_version_and_space(self):
        for src in (
            "vela! 0.3;svg!{" + "circle! cx=2 cy=4 r=5 fill=navy;" * 10 + "}",
            (EXAMPLES / "visibility.vela").read_text(),
        ):
            with self.subTest(program=src[:60]):
                short = optimize(src)
                self.assertEqual(short.partition(";")[0], src.partition(";")[0])
                self.assertEqual(compile_svg(short), compile_svg(src))

    def test_actual_tokenizer(self):
        count, meta = tokenizer("o200k_base")
        original = (FIXTURES / "08-pelican-import.svg").read_text(encoding="utf-8")
        self.assertEqual(count(original), 11274)
        # b7ac59a source/compact counts and the measured migration deltas.
        # Keep both costs exact, including punctuation merged by the tokenizer.
        for name, svg_tokens, source_tokens, compact_tokens, delta, compact_delta in (
            ("pelican", 216838, 15320, 14447, 393, 394),
            ("astrolabe", 26068, 880, 786, 6, 5),
            ("orbit", 223794, 429, 396, 84, 94),
        ):
            with self.subTest(name=name):
                source = (EXAMPLES / f"{name}.vela").read_text(encoding="utf-8")
                svg = (EXAMPLES / f"{name}.svg").read_text(encoding="utf-8")
                self.assertEqual(count(svg), svg_tokens)
                self.assertEqual(count(source), source_tokens + delta)
                self.assertEqual(count(format_source(source, compact=True)), compact_tokens + compact_delta)
        beats = (EXAMPLES / "beats.vela").read_text(encoding="utf-8")
        silent = "".join(
            line for line in beats.splitlines(keepends=True)
            if not line.lstrip().startswith(('import {pcm} from "std:audio";', "const tone ", "sound! "))
        )
        self.assertEqual(compile_svg(silent), compile_svg(beats))
        legacy = (129, 176)
        self.assertEqual((count(silent), count(beats)), (legacy[0] + 5, legacy[1] + 17))
        guide = (ROOT / "docs/model-guide.md").read_text(encoding="utf-8").rstrip("\r\n")
        self.assertLessEqual(count(guide), 1000)
        self.assertEqual(meta["library"], "tiktoken/0.14.0")

    def test_keep_imported_animation_lossless_during_optimization(self):
        text = (FIXTURES / "08-pelican-import.vela").read_text(encoding="utf-8")
        self.assertIn("raw-svg!", text)
        self.assertNotIn("!raw-svg", text)
        self.assertTrue(equivalent(compile_svg(text), compile_svg(optimize(text))))

    def test_optimizer_namespace_and_state(self):
        subtree = '<circle __proto__="v" long-attr="some-long-value" fill="orchid"/>'
        content = '<g xmlns="urn:x">' + subtree * 6 + '</g><g xmlns="">' + subtree * 6 + "</g>"
        data = f'<svg xmlns="{SVG}">{content}</svg>'
        short = optimize(import_svg(data))
        self.assertTrue(equivalent(compile_svg(short), data))
        self.assertNotIn('"__proto__":', short)
        stateful = HEADER + "let x=0;function next(){return x++;}svg!{g! x=$(next());g! x=$(next());}"
        self.assertIn("function next", optimize(stateful))

    def test_generation_mock_and_dry_run(self):
        with TemporaryDirectory() as directory:
            config = Path(directory) / "config.json"
            settings = {
                "endpoint": "https://example.invalid",
                "api_key_env": "VELA_TEST_KEY",
                "model": "mock",
                "settings": {},
                "max_repairs": 1,
                "conditions": ["SVG", "G0", "G1", "G2", "G3"],
                "rules": str(ROOT / "docs/model-guide.md"),
                "example": str(EXAMPLES / "dial.vela"),
                "spec": str(ROOT / "docs/spec.md"),
                "encoding": "o200k_base",
            }
            config.write_text(json.dumps(settings), encoding="utf-8")
            task = Path(directory) / "task.jsonl"
            out = Path(directory) / "out.jsonl"
            task.write_text('{"case_id":"x","prompt":"test"}\n')
            args = [
                "generate", "--config", str(config),
                "--out", str(out), "--tasks", str(task),
            ]
            with patch("tests.bench_generation.request") as request, redirect_stdout(StringIO()):
                self.assertEqual(bench.main(args), 0)
                request.assert_not_called()
            self.assertTrue(
                all(row["api_usage"] is None and row["repair_count"] is None for row in lines(out))
            )
            guides = {row["guide_variant"]: row["guide_sha256"] for row in lines(out)}
            self.assertCountEqual(guides, settings["conditions"])
            for variant, name in (("G1", "model-guide.md"), ("G3", "spec.md")):
                expected = (ROOT / "docs" / name).read_text(encoding="utf-8").rstrip("\r\n")
                self.assertEqual(guides[variant], sha(expected.encode()))

            def reply(_, messages):
                text = "invalid"
                if len(messages) > 2:
                    text = (
                        f'<svg xmlns="{SVG}"/>'
                        if "only SVG" in messages[0]["content"]
                        else HEADER + "svg!;"
                    )
                return {
                    "choices": [{"message": {"content": text}}],
                    "usage": {
                        "total_tokens": 12,
                        "prompt_tokens": 10,
                        "completion_tokens": 2,
                        "prompt_tokens_details": {"cached_tokens": 5},
                    },
                }

            with (
                patch.dict("os.environ", {"VELA_TEST_KEY": "test-only"}),
                patch("tests.bench_generation.request", side_effect=reply),
                redirect_stdout(StringIO()),
            ):
                self.assertEqual(bench.main(args + ["--live"]), 0)
            self.assertEqual(len(list(lines(out))), 10)
            for entry in json.loads(out.with_suffix(".summary.json").read_text()).values():
                self.assertEqual(entry["total_usage"]["total_tokens"], 24)
                self.assertEqual(entry["first_success_rate"], 0)
                self.assertEqual(entry["final_success_rate"], 1)
