"""File capabilities, container checks and raster embedding in both VMs."""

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
from vela.image import data_uri, read
from vela.modules import FileModules
from vela.vm.runtime import Cell

from .test_modules import BACKENDS, HEADER

USE = HEADER + 'import {read} from "std:image";\n'
DRAW = USE + 'svg "0 0 10 10" {image 0 0 10 10 href=$(read("./pic.png"));}'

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
            svg data-size=$(copy.byteLength) {
                image href=$icon;
                filter {feImage href=$(texture());}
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
        self.assertIn(b"<svg", compile_svg(USE + "svg;"))

    def test_read_requires_one_string_argument(self):
        for args in ("", "3", "null", '["./pic.png"]', '"./pic.png", 0'):
            with self.subTest(args=args), self.assertRaises(VelaError) as caught:
                compile_svg(USE + f"const img=read({args});svg;", modules=self.files)
            self.assertEqual(caught.exception.code, "E_TYPE")

    def test_reject_corrupt_or_unsupported_data_at_both_boundaries(self):
        vm = Compiler(DRAW, modules=self.files)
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
            for fn, value in ((read, "./pic.png"), (data_uri, data)):
                with self.subTest(fn=fn, prefix=data[:10], size=len(data)), self.assertRaises(VelaError) as caught:
                    fn(vm, value, 6)
                self.assertEqual(caught.exception.code, "E_IMAGE_FORMAT")
                self.assertEqual(caught.exception.offset, 6)
        self.assertFalse(vm.image_resources)

    def test_byte_payload_is_validated_independently_of_read(self):
        for backend in BACKENDS:
            vm = Compiler(HEADER + "svg {image href=$payload;}", backend=backend)
            vm.globals["payload"] = Cell(JPEG)
            self.assertIn(b"data:image/jpeg;base64," + b64encode(JPEG), vm.compile())
            vm = Compiler(HEADER + "svg {image href=$payload;}", backend=backend)
            vm.globals["payload"] = Cell(b"not-an-image")
            with self.assertRaises(VelaError) as caught:
                vm.compile()
            self.assertEqual(caught.exception.code, "E_IMAGE_FORMAT")

    def test_bytes_are_only_embedded_in_svg_image_references(self):
        src = USE + 'const pic=read("./pic.png");svg {'
        for backend in BACKENDS:
            def draw(body):
                return compile_svg(src + body + "}", modules=self.files, backend=backend)

            expected = b"data:image/png;base64," + b64encode(PNG)
            self.assertIn(b'xlink:href="' + expected + b'"', draw(
                'image xlink:href=$pic xmlns:xlink="http://www.w3.org/1999/xlink";'
            ))
            self.assertIn(b'href="./pic.png"', draw('image href="./pic.png";'))
            for body in (
                "image x=$pic;", "use href=$pic;", "rect href=$pic;", "!text $pic;",
                'image xmlns="urn:custom" href=$pic;',
                'image xmlns:xlink="urn:custom" xlink:href=$pic;',
            ):
                with self.subTest(body=body, backend=backend), self.assertRaises(VelaError):
                    draw(body)

    def test_budget_checks_precede_file_read_and_encoding(self):
        for metric, fn, arg in (
            ("export_bytes", read, "./pic.png"), ("allocation", read, "./pic.png"),
            ("export_bytes", data_uri, PNG), ("allocation", data_uri, PNG), ("output", data_uri, PNG),
        ):
            vm = Compiler(DRAW, modules=self.files, limits=Limits(**{metric: len(PNG) - 1}))
            with (self.subTest(metric=metric, fn=fn), patch.object(self.files, "read") as load,
                  patch("vela.image.b64encode") as encode, self.assertRaises(VelaError) as caught):
                fn(vm, arg, 0)
            self.assertEqual(caught.exception.details["budget"]["metric"], metric)
            load.assert_not_called()
            encode.assert_not_called()

    def test_reject_unsafe_paths_before_opening(self):
        vm = Compiler(DRAW, modules=self.files)
        (self.root / "pic.png").write_bytes(PNG)
        paths = ["pic.png", "../pic.png", str(self.file), "https://example.invalid",
                 "./a:b", "./a\\b", "./a\0b", "./a\nb", "./\ud800", "./", "./missing.png"]
        if hasattr(os, "mkfifo"):
            os.mkfifo(self.file.parent / "pipe")
            paths.append("./pipe")
        with patch.object(self.files, "read") as load:
            for name in paths:
                with self.subTest(name=name), self.assertRaises(VelaError) as caught:
                    read(vm, name, 0)
                self.assertEqual(caught.exception.code, "E_IMAGE_PATH")
            load.assert_not_called()

    def test_reject_symlink_escape_and_output_aliases(self):
        target = self.root / "outside.png"
        target.write_bytes(PNG)
        try:
            (self.file.parent / "escape").symlink_to(target)
            (self.file.parent / "out").hardlink_to(self.file)
        except OSError:
            self.skipTest("links unavailable")
        files = FileModules(self.entry, outputs=[self.file.parent / "out"])
        vm = Compiler(DRAW, modules=files)
        for path in ("./escape", "./pic.png"):
            with self.assertRaises(VelaError) as caught:
                read(vm, path, 0)
            self.assertEqual(caught.exception.code, "E_IMAGE_PATH")

    def test_changed_resource_cannot_overwrite_earlier_manifest_entry(self):
        vm = Compiler(DRAW, modules=self.files)
        self.assertEqual(read(vm, "./pic.png", 0), PNG)
        self.file.write_bytes(WEBP)
        with self.assertRaises(VelaError) as caught:
            read(vm, "././pic.png", 0)
        self.assertEqual(caught.exception.code, "E_IMAGE_PATH")
        self.assertEqual(vm.image_resources["pic.png"]["sha256"], sha256(PNG).hexdigest())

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
        self.cli("build", self.entry, "-o", self.file, fail="E_IMAGE_PATH")
        self.cli("build", self.entry, "-o", self.file / "out.svg", fail="E_IMAGE_PATH")
        self.cli("check", self.entry, "--manifest", self.file, fail="E_IMAGE_PATH")
        self.assertEqual(self.file.read_bytes(), PNG)
        for args, error in (((), "E_IMAGE_DISABLED"), (("--module-root", self.entry.parent), None)):
            with patch("sys.stdin", io.TextIOWrapper(io.BytesIO(DRAW.encode()))):
                self.cli("check", "-", *args, fail=error)
        out = self.root / "out.svg"
        self.cli("build", self.entry, "-o", out)
        self.assertIn(b64encode(PNG), out.read_bytes())
        page = self.root / "out.html"
        self.cli("export", self.entry, "-o", page)
        self.assertIn(b64encode(out.read_bytes()), page.read_bytes())
        self.file.write_bytes(b"malformed")
        self.cli("build", self.entry, "-o", out, fail="E_IMAGE_FORMAT")
        self.assertIn(b64encode(PNG), out.read_bytes())
