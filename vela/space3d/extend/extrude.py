"""Adapt a closed SVG path to the native extruder using the shared Path2D sampler."""

from ...common.errors import VelaError
from ...svg.checks import path_commands
from ...svg.model import Attribute
from ...svg.path_metrics import Path2D


def _svg_rings(vm, profile, at):
    path = profile if isinstance(profile, Path2D) else Path2D(vm, profile, at)
    d = path.source
    vm.charge(at, len(d) + len(path._pieces))
    count = 0
    opened = False
    for cmd, _, _ in path_commands(d, Attribute("d", d, at)):
        if (cmd == "M" and opened) or (cmd != "M" and not opened):
            raise VelaError(at, "Each SVG subpath in extrude must start with M and close with Z", "E_TYPE")
        if cmd == "Z":
            count += 1
        opened = cmd != "Z"
    if opened or not count:
        raise VelaError(at, "extrude requires SVG contours closed with Z", "E_TYPE")

    # Arc-length integration subdivides curves non-uniformly. Visit each
    # original segment once and keep its exact endpoints, including corners.
    ring = []
    previous = None
    for start, end, curve, _, _, high, _ in path._pieces:
        if high != 1:
            continue
        if start != previous:
            if ring:
                yield ring
            ring = []
            count -= 1
        samples = 16 if curve else 1
        vm.capacity(len(ring) + samples, at, samples)
        vm.charge(at, 8 * samples, 128 * samples)
        for i in range(samples):
            p = curve(i / samples) if i else start
            ring.append([p.real, -p.imag])
        previous = end
    if count:
        raise VelaError(at, "An extrude subpath is degenerate or its contours touch", "E_TYPE")
    yield ring
