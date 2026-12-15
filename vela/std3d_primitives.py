"""Indexed solids for std:3d. Positive Y is up and each face winds outwards."""

import math

from .rotation import sincos
from .std3d_common import arity, error, number, positive, reserve, segments
from .values import UNDEFINED


def option(args, i, default):
    return args[i] if i < len(args) and args[i] is not UNDEFINED else default


def box(vm, args, at):
    arity(args, at, "box", 0, 3)
    w = positive(option(args, 0, 1.0), at)
    h = positive(option(args, 1, w), at)
    d = positive(option(args, 2, w), at)
    x, y, z = w / 2, h / 2, d / 2
    reserve(vm, at, 8, 6)
    vertices = [
        [-x, -y, -z],
        [x, -y, -z],
        [x, y, -z],
        [-x, y, -z],
        [-x, -y, z],
        [x, -y, z],
        [x, y, z],
        [-x, y, z],
    ]
    faces = [
        [0.0, 3.0, 2.0, 1.0],
        [4.0, 5.0, 6.0, 7.0],
        [0.0, 1.0, 5.0, 4.0],
        [1.0, 2.0, 6.0, 5.0],
        [2.0, 3.0, 7.0, 6.0],
        [3.0, 0.0, 4.0, 7.0],
    ]
    return {"vertices": vertices, "faces": faces}


def icosahedron(vm, args, at):
    arity(args, at, "icosahedron", 0, 1)
    s = positive(option(args, 0, 2.0), at) / 2
    t = s * ((1 + math.sqrt(5)) / 2)
    reserve(vm, at, 12, 20)
    vertices = [
        [-s, t, 0.0],
        [s, t, 0.0],
        [-s, -t, 0.0],
        [s, -t, 0.0],
        [0.0, -s, t],
        [0.0, s, t],
        [0.0, -s, -t],
        [0.0, s, -t],
        [t, 0.0, -s],
        [t, 0.0, s],
        [-t, 0.0, -s],
        [-t, 0.0, s],
    ]
    faces = (
        (0, 11, 5),
        (0, 5, 1),
        (0, 1, 7),
        (0, 7, 10),
        (0, 10, 11),
        (1, 5, 9),
        (5, 11, 4),
        (11, 10, 2),
        (10, 7, 6),
        (7, 1, 8),
        (3, 9, 4),
        (3, 4, 2),
        (3, 2, 6),
        (3, 6, 8),
        (3, 8, 9),
        (4, 9, 5),
        (2, 4, 11),
        (6, 2, 10),
        (8, 6, 7),
        (9, 8, 1),
    )
    return {"vertices": vertices, "faces": [list(map(float, f)) for f in faces]}


def revolve(vm, at, profile, n, *, closed=False, caps=False):
    """Turn a validated (radius, y) profile about Y, sharing poles and seams."""
    m = len(profile)
    poles = sum(r == 0 for r, _ in profile)
    strips = m if closed else m - 1
    bottom = caps and profile[0][0] > 0
    top = caps and profile[-1][0] > 0
    reserve(vm, at, (m - poles) * n + poles, strips * n + bottom + top)
    vm.charge(at, m + n * (bottom + top), 32 * (m + n * (bottom + top)))
    vertices, faces, lower, upper = [], [], [], []

    def connect(a, b):
        for j in range(strips):
            k = (j + 1) % m
            if a[j] == b[j]:
                faces.append([a[j], a[k], b[k]])
            elif a[k] == b[k]:
                faces.append([a[j], a[k], b[j]])
            else:
                faces.append([a[j], a[k], b[k], b[j]])

    first = previous = None
    for i in range(n):
        vm.charge(at)
        sine, cosine = sincos(math.tau * i / n)
        row = []
        for j, (r, y) in enumerate(profile):
            if not r and i:
                row.append(first[j])
            else:
                row.append(float(len(vertices)))
                vertices.append([r * cosine, y, r * sine])
        if i:
            connect(previous, row)
        else:
            first = row
        previous = row
        if bottom:
            lower.append(row[0])
        if top:
            upper.append(row[-1])
    connect(previous, first)
    if bottom:
        faces.append(lower)
    if top:
        upper.reverse()
        faces.append(upper)
    return {"vertices": vertices, "faces": faces}


def _frustum(vm, args, at, name):
    arity(args, at, name, 0, 3)
    r = positive(option(args, 0, 1.0), at)
    y = positive(option(args, 1, 1.0), at) / 2
    n = segments(option(args, 2, 24.0), at)
    profile = [(r, -y), (0.0 if name == "cone" else r, y)]
    return revolve(vm, at, profile, n, caps=True)


def cylinder(vm, args, at):
    return _frustum(vm, args, at, "cylinder")


def cone(vm, args, at):
    return _frustum(vm, args, at, "cone")


def sphere(vm, args, at):
    arity(args, at, "sphere", 0, 3)
    r = positive(option(args, 0, 1.0), at)
    n = segments(option(args, 1, 24.0), at)
    m = segments(option(args, 2, 12.0), at, 2)
    vm.charge(at, 8 * m, 128 * m)
    profile = [(0.0, -r)]
    for j in range(1, m):
        sine, cosine = sincos(math.pi * j / m - math.pi / 2)
        profile.append((r * cosine, r * sine))
    profile.append((0.0, r))
    return revolve(vm, at, profile, n)


def torus(vm, args, at):
    arity(args, at, "torus", 0, 4)
    major = positive(option(args, 0, 1.0), at)
    tube = positive(option(args, 1, 0.25), at)
    n = segments(option(args, 2, 36.0), at)
    m = segments(option(args, 3, 16.0), at)
    if tube >= major:
        raise error(at, "torus 管半径必须小于主半径")
    number(major + tube, at)
    vm.charge(at, 8 * m, 128 * m)
    profile = []
    for j in range(m):
        sine, cosine = sincos(math.tau * j / m)
        profile.append((major + tube * cosine, tube * sine))
    return revolve(vm, at, profile, n, closed=True)
