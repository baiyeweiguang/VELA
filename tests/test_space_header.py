"""Scene header sugar shares the directive evaluator and both VM backends."""

import unittest
from tempfile import TemporaryDirectory

from vela import Compiler, VelaError, compile_svg, format_source
from vela.incremental import IncrementalCompiler

from .examples import NATIVE_3D
from .test_modules import BACKENDS, HEADER

# Header semantics remain testable with an explicit mesh and the core projection API.
IMPORT = HEADER + ('import {box,project} from "std:3d";\n' if NATIVE_3D else '')
TRIANGLE = '$([[-1,-1,0],[1,-1,0],[0,1,0]]) $([[0,1,2]])'
MESH = 'mesh ' + ('...(box(2))' if NATIVE_3D else TRIANGLE) + ' fill=#45abcd stroke=navy;'
UNIT = '...(box())' if NATIVE_3D else TRIANGLE
PROJECT = 'project(view,[0,0,0])' if NATIVE_3D else 'camera.project([0,0,0])'


class SpaceHeaderTests(unittest.TestCase):
    def equivalent(self, head, settings, body=MESH, before="", after=""):
        prefix = IMPORT + 'svg "0 0 200 180" { ' + before + '!space3d '
        suffix = body + ' } ' + after + ' }'
        source = prefix + head + ' { ' + suffix
        original = prefix + '{ ' + settings + suffix
        for backend in BACKENDS:
            with self.subTest(backend=backend):
                options = {"backend": backend, "strict_svg": True, "strict_refs": True}
                expected = compile_svg(original, **options)
                for program in (source, format_source(source, compact=True)):
                    self.assertEqual(compile_svg(program, **options), expected)

    def test_shared_view_and_mixed_groups(self):
        self.equivalent(
            '...view light="-2 3 4" ambient=.4',
            '!camera 4 2 9; !intrinsic ortho 22 22; !light -2 3 4 ambient=.4;',
            before='const view={eye:[4,2,9],mode:"ortho",fx:22,fy:22};',
            after=f'const p={PROJECT};circle $(p[0]) $(p[1]) 2;',
        )
        self.equivalent('eye="4 2 9"', '!camera 4 2 9;', '!light 1 3 5;' + MESH)

    def test_orbit_clock_precedes_dynamic_configuration(self):
        self.equivalent(
            'eye=$(t=>[t,2,9]) fx=$(t=>180+t) light=$(t=>[2,t,1]) '
            'orbit=50 dur=2s repeatCount=2 keyTimes=$([0,.2,.2,1])',
            '!orbit 50 dur=2s repeatCount=2 keyTimes=$([0,.2,.2,1]);'
            '!camera eye=$(t=>[t,2,9]); !intrinsic fx=$(t=>180+t);'
            '!light direction=$(t=>[2,t,1]);',
            after='!space3d {line 0 0 0 1 1 1;}',
        )
        self.equivalent(
            'dur=2s samples=3', '!orbit 0 dur=2s samples=3;',
            f'mesh {UNIT} transform=$(t=>"rotateX("+90*t+")") fill=#45abcd;',
        )
        self.equivalent(
            'eye="2 2 7" orbit=45', '!orbit 45; !camera 2 2 7;',
            before='!timeline dur=5s samples=4 {', after='}',
        )

    def test_header_scope_and_field_evaluation_order(self):
        self.equivalent('eye="2 2 9" ...({eye:[1,2,7]})', '!camera 1 2 7;')
        self.equivalent(
            'fx=$(++n) eye=$([1,++n,12]) fy=$(++n)',
            '!camera 1 12 12; !intrinsic 11 13;',
            'const n=20;' + MESH, before='let n=10;',
        )

    def test_override_retains_callback_slot_and_group_order(self):
        # The clock is established first. Camera, lens and light then each
        # run three samples, retaining fx ahead of fy despite the final spread.
        prefix = HEADER + """svg {
          let trace="";
          const mark=(key,value)=>t=>{trace+=key;return value;};
        """
        lens = 'fx=$(mark("!",0)) fy=$(mark("Y",80)) ...({fx:mark("X",50)})'
        for scene in (
            f'!space3d {lens} light=$(mark("L",[1,2,3])) eye=$(mark("E",[0,0,9])) '
            'keyTimes="0" keyTimes="0;.5;1" {}',
            '!space3d { !orbit 0 keyTimes="0" keyTimes="0;.5;1"; '
            f'!camera eye=$(mark("E",[0,0,9])); !intrinsic {lens}; '
            '!light direction=$(mark("L",[1,2,3])); }',
        ):
            for backend in BACKENDS:
                with self.subTest(scene=scene, backend=backend):
                    svg = compile_svg(prefix + scene + 'g data-calls=$trace;}', backend=backend)
                    self.assertIn(b'data-calls="EEEXYXYXYLLL"', svg)

    def test_header_captures_vectors_before_later_fields(self):
        self.equivalent(
            'eye="1 1 7" ...({eye:p}) fx=$((p[0]=5)+45)',
            '!camera 2 1 8; !intrinsic 50;',
            before='const p=[2,1,8];',
        )

    def test_winning_field_diagnostics(self):
        for fields, culprit in (
            ('eye="0 0 8" near=1 far=50 near=-1', 'near=-1'),
            ('near=1 far=2 near=3', 'near=3'),
            ('near=1 far=2 far=.5', 'far=.5'),
            ('fy=50 fx=40 ...({fx:0})', '{fx:0}'),
            ('orbit=30 dur=1s dur=0s', 'dur=0s'),
            ('orbit=30 dur=1s dur=$(null)', 'dur=$(null)'),
            ('orbit=30 samples=10 samples=0', 'samples=0'),
            ('orbit=30 repeatCount=1 repeatCount=.5', 'repeatCount=.5'),
            ('light="1 2 3" ambient=.2 ambient=-1', 'ambient=-1'),
        ):
            src = HEADER + "svg { !space3d " + fields + " {} }"
            with self.subTest(fields=fields), self.assertRaises(VelaError) as caught:
                compile_svg(src)
            self.assertEqual((caught.exception.code, caught.exception.offset), ("E_3D", src.index(culprit)))

    def test_invalid_field_and_duplicate_group(self):
        for field, body, code in (
            ('1', '', 'E_3D'), ('unknown=1', '', 'E_3D'),
            ('eye="2 2 9"', '!camera 1 2 7;', 'E_3D'),
            ('fx=220', '!intrinsic;', 'E_3D'),
            ('ambient=.2', '', 'E_3D'),
            ('light="0 0 0"', '', 'E_3D'),
            ('orbit=90', '!orbit 45;', 'E_3D'),
        ):
            with self.subTest(field=field), self.assertRaises(VelaError) as error:
                compile_svg(HEADER + 'svg { !space3d ' + field + ' {' + body + '} }')
            self.assertEqual(error.exception.code, code)

    def test_local_module_relocation_and_incremental_edit(self):
        entry = HEADER + 'import {draw} from part;svg {draw();}'
        library = IMPORT + 'export macro draw(){!space3d eye="3 4 9" {' + MESH + '}}'
        for backend in BACKENDS:
            with TemporaryDirectory() as root:
                previous = None
                for eye, same in ((3, False), (5, False), (5, True)):
                    src = library.replace('3 4 9', f'{eye} 4 9')
                    options = {"modules": {"part.vela": src}, "backend": backend}
                    full = Compiler(entry, **options)
                    cached = IncrementalCompiler(entry, root, **options)
                    actual = cached.compile()
                    self.assertEqual(full.compile(), actual)
                    self.assertEqual(full.steps, cached.steps)
                    if previous is not None:
                        self.assertEqual(actual == previous, same)
                    previous = actual
                    cached.store.commit()
