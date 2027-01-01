"""Compare generated paths to an independent ray/triangle intersection oracle."""

import functools
import json
import operator
import random
import re
import unittest
from .spatial import LIB
from itertools import pairwise
from xml.etree import ElementTree as ET

from vela import compile_svg


def diff(a, b):
    return tuple(x - y for x, y in zip(a, b))


def det(a, b, c):
    x, y, z = a
    u, v, w = b
    h, i, j = c
    return x * (v * j - w * i) - y * (u * j - w * h) + z * (u * i - v * h)


def hit(origin, ray, triangle):
    # Solve origin + t*ray = a + u*(b-a) + v*(c-a) via Cramer's rule.
    a, b, c = triangle
    e, f = diff(a, b), diff(a, c)
    q = diff(a, origin)
    denom = det(ray, e, f)
    if denom == 0:
        return None
    t = det(q, e, f) / denom
    if 1 <= t <= 10:
        u = det(ray, q, f) / denom
        v = det(ray, e, q) / denom
        if u >= 0 and v >= 0 and u + v <= 1:
            return t
    return None


def contours(d):
    loops = []
    for piece in re.findall(r"M([^Z]*)Z", d):
        ps = [tuple(map(float, p.split())) for p in piece.split("L")]
        loops.extend(pairwise(ps + [ps[0]]))
    return loops


def inside(x, y, edges):
    winding = 0
    for (ax, ay), (bx, by) in edges:
        if (ay > y) != (by > y) and ax + (bx - ax) * (y - ay) / (by - ay) > x:
            winding += 1 if by > ay else -1
    return bool(winding)


class RayTests(unittest.TestCase):
    def test_nonconvex_meshes_with_crossings_and_clipping(self):
        rng = random.Random(4418)
        meshes = {}
        for color in ("#c52", "#48a", "#e94", "#ac2"):
            vertices = [
                (rng.uniform(-5, 5), rng.uniform(-5, 5), rng.uniform(-12, -0.1)) for _ in range(9)
            ]
            meshes[color] = [vertices[i : i + 3] for i in range(0, 9, 3)]
        for mode in ("ortho 15 15", "65 65"):
            source = 'vela! 0.3;' + LIB + 'svg! "0 0 160 160" { stage! eye=$([0,0,0]) target=$([0,0,-1]) near=1 far=10 '
            source += ("mode=ortho fx=15 fy=15" if mode.startswith("ortho") else "fx=65 fy=65") + " cx=80 cy=80 {"
            for color, tris in meshes.items():
                source += f"mesh3! $({json.dumps(functools.reduce(operator.iadd, tris, []))}) $([[0,1,2],[3,4,5],[6,7,8]]) fill={color};"
            doc = ET.fromstring(compile_svg(source + "}}"))
            shapes = {p.get("fill"): contours(p.get("d")) for p in doc}
            for _ in range(1200):
                x, y = rng.uniform(0, 160), rng.uniform(0, 160)
                if mode.startswith("ortho"):
                    origin, ray = ((x - 80) / 15, (80 - y) / 15, 0), (0, 0, -1)
                else:
                    origin, ray = (0, 0, 0), ((x - 80) / 65, (80 - y) / 65, -1)
                hits = [
                    (t, color)
                    for color, tris in meshes.items()
                    for tri in tris
                    if (t := hit(origin, ray, tri)) is not None
                ]
                expected = [min(hits)[1]] if hits else []
                # Even hidden surfaces underneath the nearest one must be absent.
                actual = [color for color, edges in shapes.items() if inside(x, y, edges)]
                self.assertEqual(actual, expected, (mode, x, y))
