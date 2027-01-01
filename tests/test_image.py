"""File capabilities, container checks and raster embedding in the Rust compiler."""

import io
import json
import os
import unittest
from base64 import b64decode, b64encode
from contextlib import redirect_stderr
from hashlib import sha256
from pathlib import Path
from struct import pack
from tempfile import TemporaryDirectory
from unittest.mock import patch
from xml.etree import ElementTree
from zlib import crc32

from vela import Compiler, Limits, VelaError, compile_svg
from vela.__main__ import main
from vela.modules import FileModules

from .test_modules import BACKENDS, HEADER

USE = HEADER + 'import {read} from "std:image";\n'
DRAW = USE + 'svg! "0 0 10 10" {image! 0 0 10 10 href=$(read("./pic.png"));}'

# Real, tiny images. No image codecs or JavaScript runtime required.
PNG = b64decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=")
JPEG = b64decode(
    "/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAgGBgcGBQgHBwcJCQgKDBQNDAsLDBkSEw8UHRofHh0aHBwgJC4nICIs"
    "IxwcKDcpLDAxNDQ0Hyc5PTgyPC4zNDL/wAALCAACAAMBAREA/8QAFAABAAAAAAAAAAAAAAAAAAAAB//EABQQAQAA"
    "AAAAAAAAAAAAAAAAAAD/2gAIAQEAAD8AKX//2Q=="
)
WEBP = b64decode("UklGRjAAAABXRUJQVlA4ICQAAABQAQCdASoDAAIAAUAmJQBOgC6gAP78mMOT9L38kvUn5WCIAAA=")
LOSSLESS = b64decode("UklGRhwAAABXRUJQVlA4TA8AAAAvAkAAAAcQVYn+ByKi/wEA")
ALPHA = b64decode(
    "UklGRlIAAABXRUJQVlA4WAoAAAAQAAAAAgAAAQAAQUxQSAcAAAAAAAAAAAAAAFZQOCAkAAAA"
    "UAEAnQEqAwACAAFAJiUAToAuoAD+/JjDk/S9/JL1J+VgiAAA"
)
ANIMATED = b64decode(
    "UklGRrgAAABXRUJQVlA4WAoAAAACAAAAAgAAAQAAQU5JTQYAAAAAAAAAAABBTk1GPgAAAAAAAAAAAAIAAAEAAAAA"
    "AAJWUDggJgAAADABAJ0BKgMAAgABQCYlAACMMAD+/JjH+9y0Uiv/qJ7CO++YAAAAQU5NRkYAAAAAAAAAAAACAAAB"
    "AAAAAAAAVlA4IC4AAAA0AQCdASoDAAIAAAAmJaAAA3AA/vtV4///S4P/+lwf/9Lg/9Lg//rV5Vesq6AA"
)


def resized_header(w, h):
    header = PNG[12:16] + pack(">II", w, h) + PNG[24:29]
    return PNG[:12] + header + pack(">I", crc32(header)) + PNG[33:]


class ImageTests(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        project = self.root / "project"
        project.mkdir()
        self.entry = project / "main.vela"
        self.entry.write_text(DRAW, encoding="utf-8")
        self.file = project / "pic.png"
        self.file.write_bytes(PNG)
        self.files = FileModules(self.entry)

    def test_mime_and_dimensions_come_from_the_content(self):
        for kind, data, w, h in (
            ("png", PNG, 1, 1), ("jpeg", JPEG, 3, 2), ("webp", WEBP, 3, 2),
            ("webp", LOSSLESS, 3, 2), ("webp", ALPHA, 3, 2), ("webp", ANIMATED, 3, 2),
        ):
            self.file.write_bytes(data)
            for backend in BACKENDS:
                with self.subTest(kind=kind, size=len(data), backend=backend):
                    vm = Compiler(DRAW, modules=self.files, backend=backend, strict_svg=True,
                                  limits=Limits(string=32))
                    svg = vm.compile()
                    image = ElementTree.fromstring(svg)[0]
                    self.assertEqual(image.get("href"), f"data:image/{kind};base64," + b64encode(data).decode())
                    self.assertEqual(vm.manifest(svg)["images"], [{
                        "path": "pic.png", "sha256": sha256(data).hexdigest(), "size": len(data),
                        "format": kind, "width": w, "height": h,
                    }])

    def test_read_resolves_in_the_defining_module_and_deduplicates_manifest(self):
        lib = self.entry.parent / "lib" / "art.vela"
        lib.parent.mkdir()
        lib.write_text(USE + """
            export const icon=read("../pic.png");
            export function texture(){return read("./local");}
        """, encoding="utf-8")
        (lib.parent / "local").write_bytes(LOSSLESS)
        src = USE + """
            import {icon,texture} from "./lib/art.vela";
            const copy=read("./pic.png");
            svg! data-size=$(copy.byteLength) {
                image! href=$icon;
                filter! {feImage! href=$(texture());}
            }
        """
        for backend in BACKENDS:
            vm = Compiler(src, modules=self.files, backend=backend)
            svg = vm.compile()
            self.assertIn(f'data-size="{len(PNG)}"'.encode(), svg)
            self.assertIn(b64encode(PNG), svg)
            self.assertIn(b64encode(LOSSLESS), svg)
            self.assertCountEqual([row["path"] for row in vm.manifest(svg)["images"]], ["pic.png", "lib/local"])
        (lib.parent / "local").unlink()
        with self.assertRaises(VelaError) as caught:
            compile_svg(src, modules=self.files)
        self.assertEqual(caught.exception.code, "E_IMAGE_PATH")
        self.assertEqual(caught.exception.file, str(lib))

    def test_python_api_does_not_grant_file_access_implicitly(self):
        for modules, name in ((None, self.entry), ({}, "main.vela")):
            with self.assertRaises(VelaError) as caught:
                compile_svg(DRAW, modules=modules, filename=name)
            self.assertEqual(caught.exception.code, "E_IMAGE_DISABLED")
        self.assertIn(b"<svg", compile_svg(USE + "svg!;"))

    def test_read_requires_one_string_argument(self):
        for args in ("", "3", "null", '["./pic.png"]', '"./pic.png", 0'):
            with self.subTest(args=args), self.assertRaises(VelaError) as caught:
                compile_svg(USE + f"const img=read({args});svg!;", modules=self.files)
            self.assertEqual(caught.exception.code, "E_TYPE")

    def test_reject_corrupt_or_unsupported_data_at_both_boundaries(self):
        for data in (
            b"", b"<svg/>", b"GIF89a", b"data:image/png;base64," + b64encode(PNG),
            PNG[:33] + PNG[-12:], PNG[:-1], PNG[:-1] + b"\x00",
            resized_header(0, 1), resized_header(10001, 10000),
            b"\xff\xd8\xff\xd9", JPEG[:-2], JPEG.replace(b"\xff\xc0", b"\xff\xe0"),
            WEBP[:-1], WEBP.replace(b"\x9d\x01\x2a", b"abc"),
            LOSSLESS.replace(b"/", b"0"), ALPHA[:4] + pack("<I", 22) + ALPHA[8:30],
            ANIMATED.replace(b"ANIM", b"XXXX"),
        ):
            self.file.write_bytes(data)
            with self.subTest(prefix=data[:10], size=len(data)), self.assertRaises(VelaError) as caught:
                compile_svg(DRAW, modules=self.files)
            self.assertEqual(caught.exception.code, "E_IMAGE_FORMAT")

    def test_bytes_are_only_embedded_in_svg_image_references(self):
        src = USE + 'const pic=read("./pic.png");svg! {'
        for backend in BACKENDS:
            def draw(body):
                return compile_svg(src + body + "}", modules=self.files, backend=backend)

            expected = b"data:image/png;base64," + b64encode(PNG)
            self.assertIn(b'xlink:href="' + expected + b'"', draw(
                'image! xlink:href=$pic xmlns:xlink="http://www.w3.org/1999/xlink";'
            ))
            self.assertIn(b'href="./pic.png"', draw('image! href="./pic.png";'))
            for body in (
                "image! x=$pic;", "use! href=$pic;", "rect! href=$pic;", "characters! $pic;",
                'image! xmlns="urn:custom" href=$pic;',
                'image! xmlns:xlink="urn:custom" xlink:href=$pic;',
            ):
                with self.subTest(body=body, backend=backend), self.assertRaises(VelaError):
                    draw(body)

    def test_budget_checks_precede_file_read_and_encoding(self):
        for metric in ("export_bytes", "allocation", "output"):
            with self.subTest(metric=metric), self.assertRaises(VelaError) as caught:
                compile_svg(DRAW, modules=self.files, limits=Limits(**{metric: len(PNG)-1}))
            self.assertEqual(caught.exception.details["budget"]["metric"], metric)

    def test_reject_unsafe_paths_before_opening(self):
        (self.root / "pic.png").write_bytes(PNG)
        paths = ["pic.png", "../pic.png", str(self.file), "https://example.invalid",
                 "./a:b", "./a\\b", "./a\0b", "./a\nb", "./\ud800", "./", "./missing.png"]
        if hasattr(os, "mkfifo"):
            os.mkfifo(self.file.parent / "pipe")
            paths.append("./pipe")
        for name in paths:
            with self.subTest(name=name), self.assertRaises(VelaError) as caught:
                compile_svg(DRAW.replace('"./pic.png"',json.dumps(name)),modules=self.files)
            self.assertEqual(caught.exception.code, "E_IMAGE_PATH")

    def test_reject_symlink_escape_and_output_aliases(self):
        target = self.root / "outside.png"
        target.write_bytes(PNG)
        try:
            (self.file.parent / "escape").symlink_to(target)
            (self.file.parent / "out").hardlink_to(self.file)
        except OSError:
            self.skipTest("links unavailable")
        files = FileModules(self.entry, outputs=[self.file.parent / "out"])
        for path in ("./escape", "./pic.png"):
            with self.assertRaises(VelaError) as caught:
                compile_svg(DRAW.replace("./pic.png",path),modules=files)
            self.assertEqual(caught.exception.code, "E_IMAGE_PATH")

    def test_changed_resource_cannot_overwrite_earlier_manifest_entry(self):
        src = USE + 'const a=read("./pic.png"); const b=read("././pic.png"); svg!;'

        def change(event, _document):
            if event["kind"] == "computed":
                self.file.write_bytes(WEBP)

        with self.assertRaises(VelaError) as caught:
            compile_svg(src, modules=self.files, on_step=change)
        self.assertEqual(caught.exception.code, "E_IMAGE_PATH")

    def cli(self, *args, fail=None):
        with redirect_stderr(io.StringIO()) as err:
            code = main([*map(str, args), "--json-errors"])
        self.assertEqual(code, int(bool(fail)), err.getvalue())
        if fail:
            self.assertEqual(json.loads(err.getvalue())["code"], fail)

    def test_cli_access_and_output_protection(self):
        self.cli("check", self.entry)
        self.cli("check", self.entry, "--no-imports", fail="E_IMAGE_DISABLED")
        self.cli("check", self.entry, "--max-export-bytes", len(PNG) - 1, fail="E_BUDGET")
        self.cli("export", self.entry, "-o", self.file, fail="E_IMAGE_PATH")
        self.cli("export", self.entry, "-o", self.file / "out.svg", fail="E_IMAGE_PATH")
        self.cli("check", self.entry, "--manifest", self.file, fail="E_IMAGE_PATH")
        self.assertEqual(self.file.read_bytes(), PNG)
        for args, error in (((), "E_IMAGE_DISABLED"), (("--module-root", self.entry.parent), None)):
            with patch("sys.stdin", io.TextIOWrapper(io.BytesIO(DRAW.encode()))):
                self.cli("check", "-", *args, fail=error)
        out = self.root / "out.svg"
        self.cli("export", self.entry, "-o", out)
        self.assertIn(b64encode(PNG), out.read_bytes())
        page = self.root / "out.html"
        self.cli("export", self.entry, "-o", page)
        self.assertIn(b64encode(out.read_bytes()), page.read_bytes())
        self.file.write_bytes(b"malformed")
        self.cli("export", self.entry, "-o", out, fail="E_IMAGE_FORMAT")
        self.assertIn(b64encode(PNG), out.read_bytes())
