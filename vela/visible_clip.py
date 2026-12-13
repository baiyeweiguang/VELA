"""Export a 3D primitive's visible fill in root SVG coordinates."""

GEOMETRY = {"d", "cx", "cy", "r", "rx", "ry", "transform"}


def visible_clip(vm, shape, surfaces, make):
    """Share the final geometry strings, without paint, CSS classes or lighting.

    SVG unions clipPath children. A mesh can have one surface per shade or
    texture face, each with its own timing and possibly holes. An empty clip
    is still a valid, referenceable result for a fully occluded primitive.
    """
    parts = []
    for surface in surfaces:
        attrs = {a.name: a.value for a in surface.attributes if a.name in GEOMETRY}
        children = []
        for anim in surface.children:
            fields = {a.name: a.value for a in anim.attributes}
            if fields.get("attributeName") in GEOMETRY:
                children.append(make(vm, shape, anim.name, fields))
        part = make(vm, shape, surface.name, attrs, children)
        if vm.optimization:
            # Keep the 2D optimizer from independently refitting this track.
            vm.projected.append(part)
        parts.append(part)
    clip = make(vm, shape, "clipPath", {"id": shape.clip_id}, parts)
    return make(vm, shape, "defs", {}, [clip])
