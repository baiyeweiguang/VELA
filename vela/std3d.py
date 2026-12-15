"""The opt-in std:3d module. Only the linker can introduce these Native values."""

from . import geometry
from .std3d_common import arity, point, unit
from .std3d_extrude import extrude
from .std3d_primitives import box, cone, cylinder, icosahedron, sphere, torus
from .std3d_queries import bounds, project
from .std3d_surfaces import lathe, loft, surface, sweep
from .stdlib import Native

# Bump when a standard function changes its result or resource charges.
REVISION = 1


def dot(vm, args, at):
    arity(args, at, "dot", 2)
    vm.charge(at, 6, 192)
    return geometry.dot(point(args[0], at), point(args[1], at))


def cross(vm, args, at):
    arity(args, at, "cross", 2)
    vm.capacity(3, at, 3)
    vm.charge(at, 9, 192)
    return list(geometry.cross(point(args[0], at), point(args[1], at)))


def normalize(vm, args, at):
    arity(args, at, "normalize", 1)
    vm.capacity(3, at, 3)
    vm.charge(at, 8, 192)
    return unit(point(args[0], at), at)


FUNCTIONS = {f"std:3d.{fn.__name__}": fn for fn in (
    box, sphere, cylinder, cone, torus, icosahedron, extrude, lathe, loft, sweep,
    surface, project, bounds, dot, cross, normalize,
)}
EXPORTS = {fn.__name__: Native(name) for name, fn in FUNCTIONS.items()}
