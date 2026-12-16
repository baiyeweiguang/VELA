"""SVG 0.3 array fields, list-aware validation and fragment references."""

import unittest
from xml.etree import ElementTree as ET

from vela import Limits, VelaError, compile_svg, format_source

from .test_motion import BACKENDS, document, xml


class SvgArrayTests(unittest.TestCase):
    def test_overrides_validate_final_arrays_and_capture_nested_values(self):
        body = """
          const points=[[1,2],[3,4],[5,6]];
          polygon points=$([1]) ...({points}) data-x=$(points[0][0]=7);
          path stroke-dasharray=$([-1]) stroke-dasharray=$([1,2]);
          feConvolveMatrix order=1 kernelMatrix=$([[],[1]]) kernelMatrix=$([[2]]);
        """
        for backend in BACKENDS:
            root = xml(body, backend=backend, strict_svg=True)
            self.assertEqual(root[0].get("points"), "1 2 3 4 5 6")
            self.assertEqual(root[0].get("data-x"), "7")
            self.assertEqual(root[1].get("stroke-dasharray"), "1 2")
            self.assertEqual(root[2].get("kernelMatrix"), "2")
            for value in ("undefined", "[1,2]", "t=>t"):
                with self.assertRaises(VelaError) as err:
                    xml(f"g fill=$({value}) fill=red;", backend=backend)
                self.assertEqual(err.exception.code, "E_SVG_VALUE")

    def test_positions_dash_and_affine(self):
        source = """!vela 0.3;
        const p=[1,"2em"], m=[1,0,0,1,-2,.25];
        svg $([-5,0,100,80]) {
          text $p $([3,4]) dx=$([-1,"3%"]) dy=$([0,2]) rotate=$([-5,0]) {
            tspan ...({x:[0,"5px"],y:["2rem",1]}) { !text "ab"; }
          }
          g transform=$m stroke-dasharray=$([0,"3px","5%"]) data-x=$(m[4]=7);
          linearGradient gradientTransform=$m;
          pattern ...({patternTransform:m,viewBox:[0,0,3,4]});
        }"""
        outputs = []
        for backend in BACKENDS:
            output = compile_svg(source, backend=backend)
            outputs.append(output)
            self.assertEqual(
                compile_svg(format_source(source, True), backend=backend, strict_svg=True), output
            )
            root = ET.fromstring(output)
            self.assertEqual(root.get("viewBox"), "-5 0 100 80")
            self.assertEqual(
                root[0].attrib,
                {"x": "1 2em", "y": "3 4", "dx": "-1 3%", "dy": "0 2", "rotate": "-5 0"},
            )
            self.assertEqual(root[0][0].attrib, {"x": "0 5px", "y": "2rem 1"})
            self.assertEqual(root[1].get("stroke-dasharray"), "0 3px 5%")
            self.assertEqual(root[1].get("transform"), "matrix(1 0 0 1 -2 0.25)")
            self.assertEqual(root[2].get("gradientTransform"), "matrix(1 0 0 1 7 0.25)")
            self.assertEqual(root[3].get("patternTransform"), root[2].get("gradientTransform"))
            self.assertEqual(root[3].get("viewBox"), "0 0 3 4")
        self.assertEqual(outputs[0], outputs[-1])

    def test_filter_matrices(self):
        body = """
        const c=[[1,0,0,0,.5],[0,1,0,0,0],[0,0,1,0,0],[0,0,0,1,0]];
        const kernel=[[1,2,3],[4,5,6]];
        filter {
          feColorMatrix values=$c;
          feColorMatrix values=$(c.flat()) type=matrix;
          feColorMatrix type=hueRotate values=$([120]);
          feColorMatrix values=$([.3]) type=saturate;
          feColorMatrix type=luminanceToAlpha;
          feConvolveMatrix kernelMatrix=$kernel order="3 2";
          feConvolveMatrix order=$([3,2]) kernelMatrix=$(kernel.flat());
          feConvolveMatrix kernelMatrix=$([[0,1,0],[1,2,1],[0,1,0]]);
          feConvolveMatrix kernelMatrix=$kernel order=1 kernelMatrix=1;
        }"""
        for backend in BACKENDS:
            group = xml(body, backend=backend, strict_svg=True)[0]
            self.assertEqual(group[0].get("values"), "1 0 0 0 0.5 0 1 0 0 0 0 0 1 0 0 0 0 0 1 0")
            self.assertEqual(group[0].get("values"), group[1].get("values"))
            self.assertEqual(group[2].get("values"), "120")
            self.assertEqual(group[3].get("values"), "0.3")
            self.assertEqual(group[5].get("kernelMatrix"), "1 2 3 4 5 6")
            self.assertEqual(group[5].attrib, group[6].attrib)
            self.assertEqual(group[7].get("kernelMatrix"), "0 1 0 1 2 1 0 1 0")
            self.assertEqual(group[8].get("kernelMatrix"), "1")

    def test_invalid_arrays_fail_without_strict(self):
        for body in (
            "g data-x=$([1,2]);",
            "rect x=$([1,2]);",
            'f:g xmlns:f="urn:test" transform=$([1,0,0,1,0,0]);',
            "svg $([0,0,1]);",
            "svg $([0,0,1,-1]);",
            "g transform=$([1,0,0,1,2]);",
            'g transform=$([1,0,0,1,"1 2",0]);',
            "linearGradient gradientTransform=$([1,0,0,1,NaN,0]);",
            "pattern patternTransform=$([[1,0,0],[0,1,0]]);",
            'path stroke-dasharray=$([2,"-1px"]);',
            "tspan dx=$([true]);",
            "text x=$([]);",
            'text y=$(["1;2"]);',
            'text rotate=$([1,"2px"]);',
            "feColorMatrix type=matrix values=$([1,2]);",
            "feColorMatrix type=saturate values=$([1,2]);",
            "feColorMatrix values=$(Array.from({length:5},()=>[1,0,0,1]));",
            "feConvolveMatrix order=2 kernelMatrix=$([[1],[2,3,4]]);",
            'feConvolveMatrix kernelMatrix=$([[1,2,3],[4,5,6]]) order="2 3";',
            "feConvolveMatrix kernelMatrix=$([1,2,3,4]);",
            "feConvolveMatrix order=1 kernelMatrix=$([[Infinity]]);",
        ):
            with self.subTest(body=body):
                with self.assertRaises(VelaError) as error:
                    xml(body)
                self.assertEqual(error.exception.code, "E_SVG_VALUE")

    def test_budget_and_component_diagnostics(self):
        for backend in BACKENDS:
            with self.assertRaises(VelaError) as err:
                compile_svg(
                    "!vela 0.3;svg {g transform=$([1,0,0,1,0,0]);}",
                    limits=Limits(string=18),
                    backend=backend,
                )
            self.assertEqual(err.exception.details["budget"]["used"], 19)
            self.assertEqual(err.exception.details["attribute"], "transform")
            with self.assertRaises(VelaError) as err:
                xml("feConvolveMatrix order=2 kernelMatrix=$([[1,2],[NaN,4]]);", backend=backend)
            self.assertEqual(err.exception.details["row"], 1)
            self.assertEqual(err.exception.details["column"], 0)


class StrictValidationTests(unittest.TestCase):
    def test_animated_text_positions(self):
        source = document("""
            macro move() {animate x values=$([[1,2],[3,4]]) dur=1s;}
            text id=label {
              move();
              tspan {animate y from="1%,2%" to="0 5" dur=1s;}
              !timeline samples=1 { animate y values=$(t=>[t,t+1]); }
              !text "ab";
            }
            animate x href=#label values="0 5;1 6" dur=1s;
            set y href=#label to="1px 2px";
        """)
        default = compile_svg(source)
        self.assertEqual(compile_svg(source, strict_svg=True, strict_refs=True), default)
        self.assertEqual(ET.fromstring(default)[0][0].get("values"), "1 2;3 4")
        with self.assertRaises(VelaError):
            xml("rect {animate x values=$([[1,2],[3,4]]);}")
        with self.assertRaises(VelaError) as err:
            xml('text {animate x values="1 2;3 NaN";}', strict_svg=True)
        self.assertEqual(err.exception.details["keyframe"], 1)

    def test_lengths_compact_coordinates_and_svg_view(self):
        source = document("""
          rect 0 0 100dvw 100dvh;
          rect 1svw 2lvh 3dvmin 4svmax;
          circle 2cqi 1cqh 3rlh stroke-dasharray="5px 3%";
          polyline "20-10 3e1-5" {animate points values="20-10 3e1-5;0,0 5,5"; }
          a href="#svgView(viewBox(0,0,10,10))";
          a xmlns:xlink="http://www.w3.org/1999/xlink"
            xlink:href="#svgView%28viewBox%280%200%2010%2010%29%29";
        """)
        self.assertEqual(
            compile_svg(source, strict_svg=True, strict_refs=True), compile_svg(source)
        )
        with self.assertRaises(VelaError):
            xml("a href=#svgViewMissing;", strict_refs=True)

    def test_strict_only_string_checks(self):
        for body in (
            "rect 0 0 1dvhz 2;",
            'text x="1,,2";',
            'polyline "20-10 3";',
            'pattern patternTransform="scale(1,2,3)";',
            'linearGradient gradientTransform="matrix(1,2,3)";',
            'path stroke-dasharray="1,-2px";',
            'feColorMatrix type=matrix values="1 2 3";',
            'feColorMatrix type=hueRotate values="0 0";',
            'feConvolveMatrix order="2 3" kernelMatrix="1 2 3";',
            'feConvolveMatrix order="0" kernelMatrix="1";',
            'feConvolveMatrix order="1.2" kernelMatrix="1";',
            'feConvolveMatrix order="1e0" kernelMatrix="1";',
            'feConvolveMatrix order=2 {animate kernelMatrix values="1 0 0 1;0 1 1";}',
        ):
            with self.subTest(body=body):
                xml(body)
                with self.assertRaises(VelaError):
                    xml(body, strict_svg=True)

    def test_ordinary_transform_diagnostic(self):
        body = 'g {animate transform values="translate(1);translate(2)" dur=1s;}'
        xml(body)
        with self.assertRaisesRegex(VelaError, "animateTransform") as err:
            xml(body, strict_svg=True)
        self.assertEqual(err.exception.code, "E_SVG_ANIMATION")
        xml(
            'linearGradient {animateTransform gradientTransform rotate values="0;90";}',
            strict_svg=True,
        )
