"""A single authored sampling clock for 2D callbacks, 3D poses and SVG output."""

import unittest
from xml.etree import ElementTree as ET

from vela import Compiler, Limits, VelaError, compile_svg, format_source
from vela.svg.tracks import optimize_track

from .test_audio import BACKENDS as VM_BACKENDS
from .test_dynamic3d import BACKENDS, MOVE, animated, tracks
from .test_space import document, space
from .test_svg_optimization import decode


class TimeKeys(unittest.TestCase):
    def test_marked_progress_rounds_once_when_scaled(self):
        source = document("""
            const seconds=12, ts=Array.from({length:241},(_,i)=>i/20);
            !timeline $ts {
                g {
                    animate x values=$(t=>t*12);
                    animate y values=$(u=>seconds*u);
                    animate opacity values=$(t=>t*12<8.4 ? 0 : 1);
                    animate r values=$(t=>t*120);
                }
            }
        """)
        for backend in VM_BACKENDS:
            for numeric in (False, True):
                root = ET.fromstring(compile_svg(source, backend=backend, numeric=numeric))[0]
                x, y, cuts, radii = [[float(s) for s in a.get("values").split(";")] for a in root]
                self.assertEqual(x, [i / 20 for i in range(241)])
                self.assertEqual(y, x)
                self.assertEqual(cuts[167:170], [0, 1, 1])
                self.assertEqual(radii, [i / 2 for i in range(241)])

    def test_only_the_original_marked_progress_is_scaled(self):
        root = self.render(document("""
            const ts=[1,9.3999,9.4,9.4,13];
            const f=t=>t*12;
            !timeline $ts {
                ts[2]=9;
                g {
                    animate x values=$f;
                    animate y values=$(t=>t);
                    animate x values=$(t=>.7*12);
                    animate y values=$f keyTimes="0;.7;1";
                    animate r values=$(t=>{ t=.7; return t*12; });
                    animate rx values=$(t=>t*t);
                }
            }
            !timeline dur=12s keyTimes="0;.7;1" {g {animate x values=$f;}}
            text { !text $(f(.7)); }
        """))
        x, y, literal, override, write, square = (n.get("values") for n in root[0])
        self.assertEqual(x, "0;8.3999;8.4;8.4;12")
        self.assertEqual(y, root[0][0].get("keyTimes"))
        self.assertEqual(y.split(";")[2], "0.7")
        self.assertEqual(literal, ";".join([str(.7 * 12)] * 5))
        self.assertEqual(write, literal)
        self.assertEqual(square.split(";")[2], str(.7 * .7))
        self.assertEqual(override, root[1][0].get("values"))
        self.assertEqual(override, f"0;{.7 * 12};12")
        self.assertEqual(root[2].text, str(.7 * 12))

    def test_scale_capture_and_callback_scope(self):
        root = self.render(document("""
            macro key(d) {
                const seconds=d;
                animate x values=$(t=>seconds*t);
            }
            !timeline $([0,8.4,12]) {
                g {
                    key(12); key(6);
                    const k=12;
                    animate x values=$(t=>{ if(t===.7){return (t)*k;} return 0; });
                    animate y values=$(t=>{ let k=5; return t*k; });
                    animate x values=$(t=>t===0 ? t*(-12) : -12*t);
                    animate y values=$(t=>t>=0 ? t*12 : t*missing);
                    animate r values=$(t=>t===0 && 1/(t*(-12))<0 ? 1 : 0);
                }
            }
        """))[0]
        self.assertEqual([n.get("values") for n in root], [
            "0;8.4;12", "0;4.2;6", "0;8.4;0", "0;3.5;5",
            "0;-8.4;-12", "0;8.4;12", "1;0;0",
        ])

    def test_scaled_callback_runs_once_and_preserves_user_bindings(self):
        src = document("""
            let calls=0;
            !timeline $([0,8.4,12]) {
                g {animate x values=$(t=>{
                    calls++;
                    return t*12<8.4 ? 0 : missing;
                });}
            }
        """)
        for backend in VM_BACKENDS:
            with self.assertRaises(VelaError) as caught:
                compile_svg(src, backend=backend)
            details = caught.exception.details
            self.assertEqual((details["keyframe"], details["keyframe_time"]), (1, .7))
            self.assertEqual(details["bindings"], {"t": .7, "calls": 2})

    def test_marked_2d_transforms_and_3d_callbacks_share_the_cut(self):
        root = self.render(document("""
            !timeline $([0,8.4,12]) {
                g transform=$(t=>[1,0,0,1,t*12<8.4?0:4,0]);
                !space3d {
                    !intrinsic ortho 10 10;
                    point 0 0 0 transform=$(t=>"translate("+(t*12<8.4?0:4)+" 0 0)");
                }
                !space3d {
                    !intrinsic ortho 10 10;
                    !camera eye=$(t=>[t*12<8.4?0:2,0,10]) target=$(t=>[t*12<8.4?0:2,0,0]);
                    point 0 0 0;
                }
                !space3d {
                    !intrinsic ortho 10 10;
                    !orbit 0 keyTimes="0;.7;1";
                    point 0 0 0 transform=$(t=>"translate("+(t*12<8.4?0:4)+" 0 0)");
                }
            }
        """))
        self.assertEqual(root[0][0].get("values"), "0 0;4 0;4 0")
        self.assertEqual([n.get("values") for n in tracks(root, "cx")],
                         ["50;90;90", "50;30;30", "50;50;90"])

    def render(self, source, level=0):
        expected = None
        for backend, renderer in BACKENDS:
            vm = Compiler(
                source,
                backend=backend,
                backend3d=renderer,
                strict_refs=True,
                strict_svg=True,
                optimization=level,
                seed=12,
            )
            out = vm.compile()
            self.assertEqual(vm.byte_count, len(out))
            result = out, vm.steps, vm.allocated, vm.random_calls
            if expected is not None:
                self.assertEqual(result, expected)
            expected = result
        return ET.fromstring(out)

    def test_shared_callback_clock_and_unrelated_values(self):
        source = document("""
            const keys=[0,.125,1];
            !timeline ...({dur:"2s",keyTimes:keys}) samples=8 {
                keys[1]=.7;
                g {
                    animate x values=$((t,i)=>t*100+i);
                    animate y values=$(t=>t) keyTimes=$keys;
                    animate opacity values=$([0,1]);
                    animate fill values="red;teal";
                    animateMotion values=$(t=>[10*t,t]);
                    set opacity to=1;
                }
                !timeline samples=1 {g {animate x values=$(t=>t);}}
                !space3d { !intrinsic ortho 10 10; point 0 0 0 transform=$(t=>"translate("+2*t+" 0 0)"); }
            }
        """)
        root = self.render(source)
        self.assertEqual(root[0][0].get("values"), "0;13.5;102")
        self.assertEqual(root[0][1].get("values"), "0;0.7;1")
        self.assertEqual(root[0][4].get("values"), "0 0;1.25 0.125;10 1")
        self.assertEqual(root[0][4].get("calcMode"), "linear")
        self.assertEqual(root[1][0].get("values"), "0;1")
        for e in (root[0][2], root[0][3], root[0][5], root[1][0]):
            self.assertNotIn("keyTimes", e.attrib)
        cx = tracks(root, "cx")[0]
        self.assertEqual(cx.get("values"), "50;52.5;70")
        for e in (root[0][0], root[0][4], cx):
            self.assertEqual(e.get("keyTimes"), "0;0.125;1")
        self.assertEqual(compile_svg(format_source(source, True)), compile_svg(source))

    def test_arrays_match_only_the_active_explicit_clock(self):
        root = self.render(document("""
            const opacity = [0,1,1,0];
            const points = [[0,0],[5,5],[6,6],[9,9]];
            macro fade() { animate opacity values=$opacity; }
            g {
                !timeline $([1,1.25,1.25,3]) {
                    fade();
                    animateTransform transform translate ...({values:points});
                    !timeline dur=2s keyTimes="0;.2;.6;1" {
                        animateMotion values=$points calcMode=linear;
                    }
                    !timeline dur=2s samples=3 { fade(); }
                    animate x values=$opacity calcMode=discrete;
                    animate y values=$opacity keyTimes=$([0,.1,.7,1]);
                    animate r values=$([0,1]);
                    animate x values=$opacity values="0;1;1;0";
                    animate y values=$opacity calcMode=paced;
                    animateMotion values=$points;
                }
            }
        """))[0]
        outer = "0;0.125;0.125;1"
        self.assertEqual([n.get("keyTimes") for n in root], [
            outer, outer, "0;0.2;0.6;1", None, outer, "0;0.1;0.7;1",
            None, None, None, None,
        ])
        self.assertEqual(root[0].get("values"), "0;1;1;0")
        self.assertEqual(root[1].get("values"), "0 0;5 5;6 6;9 9")
        self.assertEqual((root[0].get("begin"), root[0].get("dur")), ("1", "2"))

    def test_orbit_angles_and_query_use_true_times(self):
        root = self.render(
            document("""
            const xs=[];
            !space3d {
                !intrinsic ortho 10 10;
                !orbit 180 keyTimes="0;.3333333333333333;1";
                point 1 0 0 transform=$(t=>{
                    xs.push(Math.round(camera.project([1,0,0])[0]));
                    return "scale(1)";
                });
            }
            text { !text $(xs.join(";")); }
        """)
        )
        track = tracks(root, "cx")[0]
        self.assertEqual(track.get("keyTimes"), "0;0.3333333333333333;1")
        self.assertEqual(track.get("values"), "60;55;40")
        self.assertEqual(root[-1].text, track.get("values"))

    def test_orbit_overrides_and_snapshots(self):
        timing = 'keyTimes="0;.3;1" dur=2s'
        uniform = self.render(animated("!orbit 0 samples=2;" + MOVE, timing))
        self.assertEqual(tracks(uniform, "cx")[0].get("values"), "50;60;70")
        local = animated(
            """const table=[0,.2,1];
               !orbit 0 keyTimes=$table samples=4 repeatCount=$((table[1]=.6)+.4);"""
            + MOVE,
            timing,
        )
        track = tracks(self.render(local), "cx")[0]
        self.assertEqual(track.get("values"), "50;54;70")
        self.assertEqual(track.get("keyTimes"), "0;0.2;1")
        standalone = space("!orbit 0 keyTimes=$([0,1]);" + MOVE)
        self.assertEqual(tracks(self.render(standalone), "cx")[0].get("values"), "50;70")

    def test_repeated_keys_and_close_cuts_survive_optimization(self):
        source = animated(
            """
            point 0 0 0 transform=$((t,i)=>"translate("+i+" 0 0)");
            line 0 1 0 1 1 0 transform=$(t=>"translate("+t+" 0 0)");
        """,
            "dur=1s keyTimes=$([0,.4,.4,.40000004,1])",
        )
        for level in range(3):
            root = self.render(source, level)
            self.assertEqual(tracks(root, "cx")[0].get("values"), "50;60;70;80;90")
            for attr in ("cx", "d"):
                track = tracks(root, attr)[0]
                self.assertEqual(track.get("keyTimes"), "0;0.4;0.4;0.40000004;1")
                self.assertEqual(len(track.get("values").split(";")), 5)

    def test_repeated_time_splits_path_encoding_runs(self):
        values = [
            "M100 100L190 100L190 150Z",
            "M130 100L220 100L220 150Z",
            "M0 0",
            "M0 0",
            "M110 110L110 130",
            "M120 140L120 160",
        ]
        keys = [0.0, 0.3, 0.3, 0.48, 0.48, 1.0]
        for level in (1, 2):
            vm = Compiler("", optimization=level)
            track = optimize_track(vm, 0, "d", values, True, times=keys)
            self.assertEqual(track.times, ["0", "0.3", "0.3", "0.48", "0.48", "1"])
            self.assertFalse(track.discrete)
            self.assertEqual(list(map(decode, values)), list(map(decode, track.values)))
            self.assertTrue(all(len(track.values[i]) < len(values[i]) for i in (0, 1, 4, 5)))
            # A command change at unequal times cannot be optimized as a cut.
            unsafe = optimize_track(vm, 0, "d", values[:3], True, times=[0.0, 0.3, 1.0])
            self.assertEqual(unsafe.values, values[:3])
            # Preserve an analytic arc without penalizing other independent runs.
            arc = "M1 1A2 2 0 0 1 3 3"
            path = optimize_track(
                vm, 0, "d", [*values[:2], arc, arc], True, times=[0.0, 0.3, 0.3, 1.0]
            )
            self.assertEqual(path.values, [*track.values[:2], arc, arc])

    def test_dynamic_callbacks_only_run_at_authored_keys(self):
        source = document("""
            let calls=0;
            !timeline keyTimes=$([0,.07,.07,.95,1]) dur=1s {
                !space3d {
                    !intrinsic ortho 10 10;
                    !camera eye=$(t=>{calls++;return [Math.random(),0,10];});
                    !orbit 30;
                    g transform=$(t=>"translate("+Math.random()+" 0 0)") {
                        point 0 0 0;
                        rect -1 -1 1 1 2;
                    }
                }
            }
            text { !text $calls; }
        """)
        for backend, renderer in BACKENDS:
            vm = Compiler(source, backend=backend, backend3d=renderer, seed=171)
            self.assertEqual(ET.fromstring(vm.compile())[-1].text, "5")
            self.assertEqual(vm.random_calls, 10)

    def test_invalid_or_late_schedules(self):
        for table in (
            "$([0])",
            '"0;.8"',
            '"1;1"',
            '"0;.7;.6;1"',
            '"0;;1"',
            "$([0,NaN,1])",
            '$([0,".2;.4",1])',
            "$([0,...Array.from({length:2048},()=>.2),1])",
        ):
            for src in (
                document("!timeline keyTimes=" + table + " {}"),
                space("!orbit keyTimes=" + table + ";"),
            ):
                with self.subTest(table=table), self.assertRaises(VelaError) as err:
                    compile_svg(src)
                self.assertEqual(err.exception.offset, src.index(table.removeprefix("$(")))
        late = animated('!camera eye=$(t=>[t,0,10]); !orbit 90 keyTimes="0;.4;1"; point 0 0 0;')
        with self.assertRaisesRegex(VelaError, "!orbit"):
            compile_svg(late)
        with self.assertRaises(VelaError) as err:
            compile_svg(document('!timeline keyTimes="0;.5;1" {}'), limits=Limits(array=2))
        self.assertEqual(err.exception.details["budget"]["metric"], "array")

    def test_actual_time_in_diagnostics(self):
        for body in (
            "g {animate x values=$((t,i)=>i===1?missing:t);}",
            "!space3d {!camera eye=$(t=>t===.17?[0,0,0]:[0,0,10]); point 0 0 0;}",
        ):
            src = document('!timeline dur=1s keyTimes="0;.17;.29;1" {' + body + "}")
            for backend, renderer in BACKENDS:
                with self.assertRaises(VelaError) as err:
                    compile_svg(src, backend=backend, backend3d=renderer)
                self.assertEqual(err.exception.frame, 1)
                self.assertEqual(err.exception.details["keyframe_time"], 0.17)
                self.assertEqual(err.exception.details["keyframe_count"], 4)
