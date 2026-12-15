"""Shortest encodings for projected polylines, including SMIL-compatible runs.

The input is the compiler's absolute M/L/Z dialect or a checked subset of
authored polylines. Deltas use integers on the input's original decimal grid.
"""

from __future__ import annotations

import re
from dataclasses import dataclass

_COMMAND = re.compile(r"([ML])(-?\d+(?:\.\d+)?) (-?\d+(?:\.\d+)?)|(Z)")


# Bounded decimal tokens. Other legal SVG syntax, such as exponential notation,
# is left to the browser. Match at the cursor so an invalid suffix is cheap.
_VALUE = r"-?(?:[0-9]{1,12}(?:\.[0-9]{1,6})?|\.[0-9]{1,6})"
_SEP = r"(?: +|, ?|(?=-))"
_POLYLINE = re.compile(rf"(?: *([ML]) *|{_SEP})({_VALUE}){_SEP}({_VALUE})| *(Z)")


@dataclass(frozen=True)
class Path:
    commands: str
    points: tuple[int, ...]


def read_path(data, digits, *, authored=False):
    """Reject the entire path on any unknown command, including conic arcs."""
    commands = []
    points = []
    end = 0
    pattern = _POLYLINE if authored else _COMMAND
    while end < len(data):
        match = pattern.match(data, end)
        if not match:
            return None
        end = match.end()
        action, x, y, close = match.groups()
        if (not commands or commands[-1] == "Z") and action != "M":
            return None
        commands.append(action or close or "L")
        if not close:
            for value in (x, y):
                root, _, frac = value.partition(".")
                if len(frac) > digits:
                    return None
                points.append(int(root + frac.ljust(digits, "0")))
    if end == len(data) and commands and commands[0] == "M":
        return Path("".join(commands), tuple(points))
    return None


def fmt(x, digits=6):
    text = f"{x:.{digits}f}"
    if digits:
        text = text.rstrip("0").rstrip(".")
    return "0" if text == "-0" else text


def number(n, digits):
    if not n or not digits:
        return str(n)
    s = str(abs(n)).zfill(digits)
    return ("-" if n < 0 else "") + (s[:-digits] + "." + s[-digits:]).rstrip("0").rstrip(".")


def _sep(left, right):
    # A minus sign or a second decimal point starts a new SVG number.
    return "" if right.startswith("-") or (right.startswith(".") and "." in left) else " "


def _options(action, coords, digits, first):
    """Candidate command and one argument string per sample in a linear run."""
    for relative in (False, True):
        if relative and first:
            continue
        pairs = [
            (
                number(x - px if relative else x, digits),
                number(y - py if relative else y, digits),
            )
            for x, y, px, py in coords
        ]
        yield (
            action.lower() if relative else action,
            [a + _sep(a, b) + b for a, b in pairs],
            [b for _, b in pairs],
        )
        if action == "L":
            if all(y == py for x, y, px, py in coords):
                xs = [a for a, _ in pairs]
                yield "h" if relative else "H", xs, xs
            if all(x == px for x, y, px, py in coords):
                ys = [b for _, b in pairs]
                yield "v" if relative else "V", ys, ys


def encode(paths, digits):
    """Minimize total bytes, with the same expanded commands for every pose.

    A state records the command that can be omitted next, last numeric
    arguments and a backpointer. A moveto implies subsequent lineto pairs.
    No path prefix strings are copied while exploring alternatives.
    """
    count = len(paths)
    prev = start = [(0, 0)] * count
    states = {"": (0, None, None)}
    offset = 0
    for action in paths[0].commands:
        if action == "Z":
            cost, _, link = min(states.values(), key=lambda item: item[0])
            states = {"": (cost + count, None, (link, ["Z"] * count))}
            prev = start
            continue
        points = [path.points[offset : offset + 2] for path in paths]
        coords = [(x, y, px, py) for (x, y), (px, py) in zip(points, prev)]
        new = {}
        base, _, parent = min(states.values(), key=lambda item: item[0])
        for op, args, last in _options(action, coords, digits, offset == 0):
            pieces = [op + arg for arg in args]
            cost, link = base + sum(map(len, pieces)), parent
            if op in states:
                prior, tails, prior_link = states[op]
                implicit = [_sep(a, b) + b for a, b in zip(tails, args)]
                size = prior + sum(map(len, implicit))
                if size <= cost:
                    cost, link, pieces = size, prior_link, implicit
            state = {"M": "L", "m": "l"}.get(op, op)
            new[state] = cost, last, (link, pieces)
        states = new
        prev = points
        if action == "M":
            start = points
        offset += 2
    _, _, link = min(states.values(), key=lambda item: item[0])
    chunks = []
    while link:
        link, pieces = link
        chunks.append(pieces)
    return ["".join(parts) for parts in zip(*reversed(chunks))]
