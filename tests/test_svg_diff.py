"""Object and timing hints do not require a browser or VELA source."""

import json
import unittest
from xml.etree import ElementTree as ET

from vela.svg.model import SVG, XLINK
from vela.tools.svg_diff import compare_svg


def compare(a, b):
    def parse(body):
        return ET.fromstring(f'<svg xmlns="{SVG}" xmlns:xlink="{XLINK}">{body}</svg>')

    result = compare_svg(parse(a), parse(b))
    json.dumps(result, allow_nan=False)
    return result


class SvgDiffTests(unittest.TestCase):
    def test_animation_inside_named_group_survives_metadata_and_definition_reorder(self):
        first = '<linearGradient id="one"><stop offset="0"/></linearGradient>'
        second = '<linearGradient id="two"><stop offset=".5"/></linearGradient>'
        group = """<g id="bell-rain"><circle>
            <animate attributeName="r" to="42" dur="1s"/>
            <animate attributeName="opacity" begin="5.25" dur="1.2s"
                     values="0;0.8;0" keyTimes="0;0.05;1"/>
        </circle></g>"""
        left = f"<defs>{first}{second}</defs>" + group
        right = f"<desc>Reissue</desc><defs>{second}{first}</defs>" + group.replace("0.8", "0.08")
        report = compare(left, right)
        self.assertEqual(report["count"], 4)
        self.assertFalse(report["truncated"])
        change, one, two, extra = report["changes"]
        self.assertEqual(change["object_id"], "bell-rain")
        self.assertEqual(change["before_index"] + 1, change["after_index"])
        self.assertEqual(change["attributes"], {"values": {"before": "0;0.8;0", "after": "0;0.08;0"}})
        anim = change["animation"]
        self.assertEqual(anim["attribute"], "opacity")
        self.assertEqual(anim["before"], anim["after"])
        self.assertEqual(anim["before"], dict(begin=5.25, end=6.45, key_times=[5.25, 5.31, 6.45]))
        self.assertEqual(anim["changed_keys"], [
            dict(index=1, before="0.8", after="0.08", before_time=5.31, after_time=5.31)
        ])
        for item in (one, two):
            self.assertEqual(list(item["attributes"]), ["#order"])
        self.assertEqual(extra["kind"], "added")
        self.assertIsNone(extra["before_index"])

    def test_reference_target_and_changing_clock(self):
        for href in ("href", "xlink:href"):
            with self.subTest(href=href):
                left = f"""<g xml:id="outer"><circle id="a-b"/>
                    <animate {href}="#a%2Db" attributeName="r" begin="250ms"
                             dur="00:02" repeatCount="3" values="0;1;0"/>
                    </g>"""
                right = left.replace("250ms", "1s").replace("0;1;0", "0;2;0").replace("00:02", "4s")
                change, = compare(left, right)["changes"]
                self.assertEqual(change["object_id"], "a-b")
                anim = change["animation"]
                self.assertEqual(anim["before"], dict(begin=.25, end=6.25, key_times=[.25, 1.25, 2.25]))
                self.assertEqual(anim["after"], dict(begin=1, end=13, key_times=[1, 3, 5]))
                self.assertEqual([(k["before_time"], k["after_time"]) for k in anim["changed_keys"]],
                                 [(.25, 1), (1.25, 3), (2.25, 5)])

    def test_peak_moves_without_a_value_change(self):
        left = '<animate attributeName="opacity" dur="400ms" values="0;1;0" keyTimes="0;.15;1"/>'
        change, = compare(left, left.replace(".15", ".25"))["changes"]
        key, = change["animation"]["changed_keys"]
        self.assertEqual(key, dict(index=1, before="1", after="1", before_time=.06, after_time=.1))

    def test_only_simple_clocks_have_known_times(self):
        changes = compare("", """
          <animateMotion dur="4s" path="M0 0L30 30" repeatCount="indefinite"/>
          <set attributeName="x" begin="a.end+1s" dur="2s" to="10"/>
          <animate attributeName="y" values="3;2;1" calcMode="discrete" dur="3s" end="1.5s"/>
          <animate attributeName="fill" values="red;green" dur="1s" keyTimes="1;0"/>
        """)["changes"]
        motion, event, discrete, invalid = [entry["animation"] for entry in changes]
        self.assertEqual(motion["attribute"], "transform")
        self.assertEqual(motion["after"], dict(begin=0, end=None, key_times=[]))
        self.assertIsNone(event["before"])
        self.assertEqual(event["after"], dict(begin=None, end=None, key_times=[]))
        self.assertEqual(discrete["after"], dict(begin=0, end=1.5, key_times=[0, 1]))
        self.assertEqual(invalid["after"]["key_times"], [])

    def test_style_content_removed_shape_and_unchanged_siblings(self):
        left = '<style>.cls{opacity:0}</style><g id="g"><rect/><rect id="marked"/><rect fill="red"/></g>'
        right = left.replace('opacity:0', 'opacity:1').replace('<rect id="marked"/>', '').replace('red', 'green')
        style, removed, changed = compare(left, right)["changes"]
        self.assertEqual(style["attributes"]["#text"]["after"], ".cls{opacity:1}")
        self.assertEqual(removed["object_id"], "marked")
        self.assertEqual(removed["kind"], "removed")
        self.assertIsNone(removed["after_index"])
        self.assertEqual(changed["object_id"], "g")
        self.assertEqual(changed["attributes"]["fill"], dict(before="red", after="green"))

    def test_long_sequence_keeps_changed_instant_and_output_is_bounded(self):
        values = ";".join(["0"] * 200 + ["1"])
        left = '<path/>' * 1000 + f'<animate attributeName="x" dur="2s" values="{values}"/>'
        right = left.replace("<path/>", '<path fill="blue"/>').replace(';1"', ';2"')
        report = compare(left, right)
        self.assertTrue(report["truncated"])
        self.assertEqual(report["count"], 1001)
        self.assertLess(len(report["changes"]), report["count"])
        animation = report["changes"][0]
        field = animation["attributes"]["values"]
        self.assertNotEqual(field["before"], field["after"])
        key, = animation["animation"]["changed_keys"]
        self.assertEqual((key["index"], key["after_time"]), (200, 2))

    def test_named_element_moved_and_root_renamed(self):
        left = '<svg id="a"><g id="x"><circle id="sun"/></g><g id="y"/></svg>'
        right = '<svg id="b"><g id="x"/><g id="y"><circle id="sun"/></g></svg>'
        root, circle = compare_svg(ET.fromstring(left), ET.fromstring(right))["changes"]
        self.assertEqual(root["attributes"]["id"], dict(before="a", after="b"))
        self.assertEqual(circle["object_id"], "sun")
        self.assertEqual(circle["attributes"]["#parent"], dict(before=1, after=2))

    def test_extreme_sequence_does_not_expand(self):
        left = '<animate attributeName="x" values="' + '0;' * 50_000 + '1" dur="1s"/>'
        report = compare(left, left.replace('1s', '2s'))
        self.assertTrue(report["truncated"])
        self.assertEqual(report["changes"][0]["animation"]["before"]["key_times"], [])

    def test_deep_identical_documents(self):
        document = '<g>' * 3000 + '<rect/>' + '</g>' * 3000
        self.assertEqual(compare(document, document), dict(count=0, truncated=False, changes=[]))
