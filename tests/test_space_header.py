"""A user function collecting named fields matches explicit scene records."""

import unittest
from tempfile import TemporaryDirectory

from vela import Compiler, VelaError, compile_svg, format_source
from vela.incremental import IncrementalCompiler

from .test_modules import HEADER
from .spatial import LIB

IMPORT = HEADER + 'import {box,project} from "std:3d";\n' + LIB
MESH = 'mesh3! ...$(box(2)) fill=#45abcd stroke=navy;'
PROJECT = 'project(view,[0,0,0])'


class SpaceHeaderTests(unittest.TestCase):
    def equivalent(self, head, settings, body=MESH, before="", after=""):
        prefix = IMPORT + 'svg! "0 0 200 180" { ' + before
        suffix = body + ' } ' + after + ' }'
        source = prefix + 'stage! ' + head + ' { ' + suffix
        original = prefix + 'spatial.scene! camera=$(' + settings + ') { ' + suffix
        options = {"strict_svg": True, "strict_refs": True}
        expected = compile_svg(original, **options)
        for program in (source, format_source(source, compact=True)):
            self.assertEqual(compile_svg(program, **options), expected)

    def test_shared_view_and_mixed_groups(self):
        self.equivalent(
            '...$view light="-2 3 4" ambient=.4',
            '{eye:[4,2,9],mode:"ortho",fx:22,fy:22,light:[-2,3,4],ambient:.4}',
            before='const view={eye:[4,2,9],mode:"ortho",fx:22,fy:22};',
            after=f'const p={PROJECT};circle! $(p[0]) $(p[1]) 2;',
        )
        self.equivalent('eye="4 2 9" light="1 3 5"', '{eye:[4,2,9],light:[1,3,5]}')

    def test_current_orbit_angle_matches_directive(self):
        self.equivalent(
            'eye="2 2 7" orbit=$(15*3)', '{orbit:45,eye:[2,2,7]}',
            after='stage! {line3! 0 0 0 1 1 1;}',
        )

    def test_header_scope_and_field_evaluation_order(self):
        self.equivalent('eye="2 2 9" ...$({eye:[1,2,7]})', '{eye:[1,2,7]}')
        self.equivalent(
            'fx=$(++n) eye=$([1,++n,12]) fy=$(++n)',
            '{eye:[1,12,12],fx:11,fy:13}',
            'const n=20;' + MESH, before='let n=10;',
        )

    def test_header_captures_vectors_before_later_fields(self):
        self.equivalent(
            'eye="1 1 7" ...$({eye:p.slice()}) fx=$((p[0]=5)+45)',
            '{eye:[2,1,8],fx:50}',
            before='const p=[2,1,8];',
        )

    def test_winning_field_diagnostics(self):
        for fields, culprit in (
            ('eye="0 0 8" ...$({near:1}) far=50 near=-1', 'near=-1'),
            ('...$({near:1}) far=2 near=3', 'near=3'),
            ('near=1 ...$({far:2}) far=.5', 'far=.5'),
            ('fy=50 fx=40 ...$({fx:0})', '{fx:0}'),
            ('...$({orbit:30}) orbit=$(NaN)', 'orbit=$(NaN)'),
            ('light="1 2 3" ...$({ambient:.2}) ambient=-1', 'ambient=-1'),
        ):
            src = IMPORT + "svg! { stage! " + fields + " {} }"
            with self.subTest(fields=fields), self.assertRaises(VelaError) as caught:
                compile_svg(src)
            self.assertEqual((caught.exception.code, caught.exception.offset), ("E_3D", src.index(culprit)))

    def test_invalid_field_and_duplicate_group(self):
        for field, body, code in (
            ('1', '', 'E_DUP_ATTR'), ('unknown=1', '', 'E_3D'),
            ('eye="2 2 9" eye="1 2 7"', '', 'E_DUP_ATTR'),
            ('fx=220 fx=100', '', 'E_DUP_ATTR'),
            ('ambient=.2', '', 'E_3D'),
            ('light="0 0 0"', '', 'E_3D'),
            ('orbit=90 orbit=45', '', 'E_DUP_ATTR'),
        ):
            with self.subTest(field=field), self.assertRaises(VelaError) as error:
                compile_svg(IMPORT + 'svg! { stage! ' + field + ' {' + body + '} }')
            self.assertEqual(error.exception.code, code)

    def test_local_module_relocation_and_incremental_edit(self):
        entry = HEADER + 'import {draw} from part;svg! {draw();}'
        library = IMPORT + 'export macro draw(){stage! eye="3 4 9" {' + MESH + '}}'
        with TemporaryDirectory() as root:
            previous = None
            for eye, same in ((3, False), (5, False), (5, True)):
                src = library.replace('3 4 9', f'{eye} 4 9')
                options = {"modules": {"part.vela": src}}
                full = Compiler(entry, **options)
                cached = IncrementalCompiler(entry, root, **options)
                actual = cached.compile()
                self.assertEqual(full.compile(), actual)
                self.assertEqual(full.steps, cached.steps)
                if previous is not None:
                    self.assertEqual(actual == previous, same)
                previous = actual
                cached.store.commit()
