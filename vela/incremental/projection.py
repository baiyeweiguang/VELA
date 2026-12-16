"""Cache projected geometry separately from the current SVG artwork."""

from ..svg.model import Element
from . import tree
from .inputs import Uncacheable


def _groups(nodes):
    pending = list(reversed(nodes))
    while pending:
        node = pending.pop()
        if isinstance(node, Element):
            if node.name == "g":
                yield node
            pending.extend(reversed(node.children))


def pack(vm, nodes, anchors, projected, shapes, artwork):
    # panels.draw shares the panel's child list with its generated source
    # group. Perspective tiling may prepend a backing rect to that list.
    # Keep the backing in the cache, but omit the authored children and
    # their source locations. Identify slots by preorder, never by user IDs.
    slots, restore = [], []
    try:
        if artwork:
            for index, group in enumerate(_groups(nodes)):
                slot = artwork.get(id(group.children))
                if slot is not None:
                    shape, count = slot
                    slots.append((index, shape))
                    restore.append((group, group.children))
                    group.children = group.children[:-count]
            if len(slots) != len(artwork):
                raise Uncacheable
        return tree.pack(vm, nodes, anchors, projected, shapes=shapes), slots
    finally:
        for group, children in restore:
            group.children = children


def unpack(vm, data, anchors, shapes):
    packed, slots = data
    nodes = tree.unpack(vm, packed, anchors, shapes=shapes)
    if slots:
        # Resolve all positions before adding any new nested groups.
        groups = list(_groups(nodes))
        for index, shape in slots:
            groups[index].children.extend(shapes[shape].panel.content)
    return nodes
