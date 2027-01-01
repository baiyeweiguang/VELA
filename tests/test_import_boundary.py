"""Only VELA modules and the standard library are executable imports."""

import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

from vela import Compiler, FileModules, VelaError


class ImportBoundary(unittest.TestCase):
    def test_unused_imports_fail_before_module_initialization(self):
        with TemporaryDirectory() as folder:
            entry = Path(folder, "main.vela")
            for spec in ("./lib.js", "./lib.cjs", "./lib.mjs", "npm:lib", "npm:lib/sub.vela"):
                with self.subTest(spec=spec):
                    if spec.startswith("./"):
                        entry.with_name(spec[2:]).write_text("throw Error('executed')")
                    source = f'vela! 0.9;\nimport {{unused}} from "{spec}";\nsvg!;'
                    entry.write_text(source)
                    with self.assertRaises(VelaError) as err:
                        Compiler(source, modules=FileModules(entry)).compile()
                    self.assertEqual(err.exception.code, "E_IMPORT_PATH")

    def test_compiler_has_no_node_option(self):
        with self.assertRaises(TypeError):
            Compiler("vela! 0.9; svg!;", node="node")
