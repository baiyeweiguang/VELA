"""Public names for the native std:3d module."""

from .stdlib import Native

# Bump when a model operation changes its result or resource charges.
REVISION = 2

EXPORTS = {
    name: Native(f"std:3d.{name}")
    for name in (
        "box", "sphere", "cylinder", "cone", "torus", "icosahedron",
        "extrude", "lathe", "loft", "sweep", "surface",
        "project", "bounds", "dot", "cross", "normalize",
    )
}
