"""Read old VELA source/archives through a frozen compiler. Preview by default."""
import argparse
import base64
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import zlib

LIMIT = 64 << 20
MAGIC = "VELA/0.9.0/"
TOKEN = re.compile(
    r'"""[\s\S]*?"""|\{(=*)\|.*?\|\1\}|'
    r"""//[^\n]*|/\*.*?\*/|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|"""
    r"\x60(?:\\.|[^\x60\\])*\x60|!\w+|[{};]", re.S)
SPACE = {"!space3d", "!camera", "!intrinsic", "!light", "!orbit"}


def literal_record(fields, positions, allowed):
    """A small, statically checkable subset. Never evaluate an old expression."""
    result = {}
    for field in fields:
        if "Named" in field:
            key, _, expr = field["Named"]
        elif "Arg" in field and len(result) < len(positions):
            key, expr = positions[len(result)], field["Arg"]
        else:
            return None
        if key in result or key not in allowed:
            return None
        kind = expr["kind"]
        if not isinstance(kind, dict):
            return None
        if "Str" in kind:
            value = kind["Str"]
        elif "Bare" in kind:
            value = kind["Bare"][0]
        else:
            return None
        if key in {"x", "y", "z", "r", "fx", "fy", "cx", "cy"}:
            if not re.fullmatch(r"-?(?:\d+(?:\.\d*)?|\.\d+)", value):
                return None
            number = float(value)
            if not -1e24 <= number <= 1e24:
                return None
            value = int(number) if number.is_integer() else number
        result[key] = value
    if not all(key in result for key in positions):
        return None
    return json.dumps(result, ensure_ascii=False, separators=(",", ":"))


def unpack(blob):
    header, encoded = blob.split(b"\n", 1)
    magic, checksum = header.decode().split(" ")
    if magic not in (MAGIC+"unit-1", MAGIC+"linked-1"):
        raise ValueError("expected 0.9.0 unit-1 or linked-1")
    if len(blob) > LIMIT or hashlib.sha256(encoded).hexdigest() != checksum:
        raise ValueError("oversized archive or bad checksum")
    stream = zlib.decompressobj()
    raw = stream.decompress(base64.b64decode(encoded, validate=True), LIMIT+1)
    if len(raw) > LIMIT or not stream.eof or stream.unused_data:
        raise ValueError("invalid or oversized compressed archive")
    return magic.split("/")[-1], json.loads(raw)


def inputs(path):
    data = path.read_bytes()
    if not data.startswith(b"VELA/"):
        return "source", {path.name: data.decode()}
    kind, obj = unpack(data)
    if kind == "unit-1":
        pairs = [(obj["name"], obj["source"])]
    else:
        pairs = obj["modules"]
        via = obj["via"]
        if not pairs or len(via) != len(pairs) or via[0] is not None or any(
                not 0 <= parent < i for i, (parent, _) in enumerate(via[1:], 1)):
            raise ValueError("incomplete module graph")
    modules = {}
    for name, source in pairs:
        if (not name.endswith(".vela") or re.search(r"[\\:\x00-\x1f]", name)
                or any(x in ("", ".", "..") for x in name.split("/"))
                or name.casefold() in {k.casefold() for k in modules}
                or not isinstance(source, str) or not source.strip()):
            raise ValueError(f"unsafe, duplicate or missing module: {name!r}")
        modules[name] = source
    return kind, modules


def parse(cli, source):
    # Never trust serialized instructions or their offsets. Reparse embedded text.
    with tempfile.TemporaryDirectory() as d:
        Path(d, "input.vela").write_bytes(source.encode())
        p = subprocess.run([cli, "build", "--unit", "input.vela", "--module-root", ".",
                            "-o", "unit.vprog"], cwd=d, capture_output=True)
        if p.returncode:
            raise ValueError(p.stderr.decode().strip())
        kind, obj = unpack(Path(d, "unit.vprog").read_bytes())
        if kind != "unit-1" or obj["source"] != source:
            raise ValueError("legacy compiler source mismatch")
        return obj["program"]


def convert(source, program):
    edits, issues, calls = [], [], []
    components = {alias for imp in program["imports"] for _, alias, _ in imp["names"]}
    components.update(st["kind"]["Function"]["name"] for st in program["block"]["code"]
                      if isinstance(st["kind"], dict) and "Function" in st["kind"])
    tokens = [(m.start(), m.group()) for m in TOKEN.finditer(source)]
    ends, stack = {}, []
    for pos, token in tokens:
        if token == "{":
            stack.append(pos)
        elif token == "}" and stack:
            ends[stack.pop()] = pos

    def location(i):
        return dict(offset=i, line=source.count("\n", 0, i)+1,
                    column=i-source.rfind("\n", 0, i))

    def issue(i, reason):
        issues.append(dict(**location(i), reason=reason))

    def edit(i, old, new):
        if not source.startswith(old, i):
            raise ValueError(f"legacy parser offset mismatch at {i}")
        edits.append(dict(**location(i), old=old, new=new))

    def suffix(i):
        m = re.match(r"!\w+", source[i:])
        if not m:
            raise ValueError(f"expected directive at {i}")
        word = m.group()
        edit(i, word, "characters!" if word == "!text" else word[1:]+"!")

    def statement_end(i):
        return next((j for j, t in tokens if j >= i and t == ";"
                     and not any(i <= a < j < b for a, b in ends.items())), None)

    def points(i, fields, body):
        # A second scope may inherit the first camera. Require manual review
        # for the entire file in that case, even with two literal headers.
        if sum(t == "!space3d" for _, t in tokens) != 1 or not body["code"]:
            return False
        camera = literal_record(fields, (), {"eye", "target", "up", "fx", "fy", "cx", "cy", "mode"})
        if camera is None or "point" in components:
            return False
        start = next((j for j, t in tokens if j > i and t == "{"), None)
        if start not in ends or any(i < j < ends[start] and t.startswith(("//", "/*"))
                                    for j, t in tokens):
            return False
        alias = "d3"
        while re.search(r"\b"+alias+r"\b", source):
            alias += "_"
        records = []
        for child in body["code"]:
            k = child["kind"]
            if not isinstance(k, dict) or "Element" not in k:
                return False
            name, args, nested = k["Element"]
            if name != "point" or nested is not None:
                return False
            record = literal_record(args, ("x", "y", "z"), {"x", "y", "z", "r", "fill"})
            end = statement_end(child["at"])
            if record is None or end is None:
                return False
            records.append((child["at"], end, record))
        index = next(j for j, t in tokens if t == ";")+1
        edit(index, "", f'\nimport * as {alias} from "std:3d";')
        edit(i, source[i:start], f"{alias}.scene! camera=$({camera}) ")
        for pos, end, record in records:
            edit(pos, source[pos:end], f"{alias}.point! $({record})")
        return True

    trivia = r"(?:\s|//[^\n]*(?:\n|$)|/\*[\s\S]*?\*/)*"
    depth = 0
    for i, t in tokens:
        if not depth and (t == "!vela" and not edits or
                          t == "!params" and program["contracts"]["params"]
                          and re.match(trivia+r"\(", source[i+7:]) or
                          t == "!verify" and re.match(trivia+r"(?:(?:ideal|artifact)"+trivia+r")?\{", source[i+7:])):
            suffix(i)
        depth += (t == "{") - (t == "}")

    scopes = [{name: "import" for name in components}]

    def walk(node, context="ordinary"):
        if isinstance(node, list):
            for child in node:
                walk(child, context)
        elif isinstance(node, dict):
            if "Get" in node:
                obj, key, _ = node["Get"]
                if obj["kind"] == {"Id": "camera"} and key["kind"] == {"Str": "project"}:
                    issue(obj["at"], "replace ambient projection with project(view, point)")
            if "code" in node:
                bindings = {}
                for stmt in node["code"]:
                    for name in stmt["names"]:
                        bindings[name] = ("collector" if source.startswith("element", stmt["at"])
                                          else "ordinary" if source.startswith("function", stmt["at"])
                                          else "unresolved")
                scopes.append(bindings)
                for stmt in node["code"]:
                    statement(stmt, context)
                scopes.pop()
            else:
                for key, value in node.items():
                    walk(value, "ordinary" if key in ("Lambda", "Fragment") else context)

    def statement(stmt, context):
        i = stmt["at"]
        k = stmt["kind"]
        if isinstance(k, str):
            return
        tag, value = next(iter(k.items()))
        if tag == "Raw":
            edit(i, "!raw-svg", "raw-svg!")
            return
        if tag == "Function":
            if source.startswith("element", i):
                start = value["body"]["code"][0]["at"]
                if start not in ends:
                    issue(i, "cannot locate element body")
                else:
                    edit(i, "element", "function")
                    edit(start, "{", "{ fragment {")
                    edit(ends[start], "}", "} }")
            walk(value)
            return
        if tag == "Element":
            name, fields, body = value
            if name in ("plane", "mesh") and body:
                issue(i, "verify textured surface, UV mapping and clip references with a fragment provider")
            if name == "g" and body and any("Named" in f and f["Named"][0] == "transform"
                                           for f in fields) and context == "spatial":
                issue(i, "compose inherited group transform into each geometry record")
            if source[i] == '"':
                token = TOKEN.match(source, i).group()
                edit(i, token, token+"!")
            else:
                edit(i, name, name+"!")
            for field in fields:
                if "Spread" not in field:
                    continue
                # The legacy expression offset may point at a member or
                # operator. Match the outer dots, ignoring strings, comments
                # and nested JS spreads such as ...({...base}).
                end = field["Spread"]["at"]
                candidates = [m.start() for m in re.finditer(r"(?<!\.)\.\.\.", source[i:end])
                              if not any(a <= i+m.start() < a+len(t) for a, t in tokens)]
                if not candidates:
                    issue(end, "cannot locate attribute spread")
                else:
                    at = i+candidates[-1]+3
                    if any(e["offset"] == at for e in edits):
                        issue(end, "ambiguous attribute spread")
                    else:
                        edit(at, "", "$")
            walk(fields)
            # Ordinary XML containers draw children directly. A component
            # collects calls. Unresolved XML/component collisions need review.
            if body:
                native = name in ("svg", "g", "defs", "symbol", "mask", "pattern",
                                  "clipPath", "marker", "filter", "text", "tspan",
                                  "linearGradient", "radialGradient", "a", "switch")
                root = name.split(".")[0]
                binding = next((s[root] for s in reversed(scopes) if root in s), None)
                if context == "spatial":
                    walk(body, context)
                elif binding == "collector":
                    walk(body, "collector")
                elif native and binding in (None, "ordinary"):
                    walk(body)
                else:
                    walk(body, "collector" if binding == "import" and not native else "unresolved")
            return
        if tag == "Expr" and isinstance(value["kind"], dict) and "Call" in value["kind"]:
            calls.append(dict(**location(i), collected=context == "collector", context=context))
            if context == "unresolved":
                issue(i, "resolve XML container versus data collector before submitting call")
            elif context == "collector":
                end = statement_end(i)
                if end is None:
                    issue(i, "cannot delimit collected call")
                else:
                    edit(i, "", "emit! $(")
                    edit(end, "", ")")
        if tag in ("Setting", "Seed", "Literal") and source[i] == "!":
            if tag == "Setting" and value[0] in SPACE:
                if value[0] == "!space3d" and points(i, value[1], value[2]):
                    return
                issue(i, value[0]+" requires explicit camera and scene records")
                if value[0] == "!space3d":
                    walk(value, "spatial")
                    return
            elif tag == "Setting" and value[0] == "!sound":
                issue(i, "adapt legacy track, duration and waveform to a PCM source")
            elif tag == "Setting" and value[0] == "!emit":
                end = statement_end(i)
                if end is None:
                    issue(i, "cannot delimit emit expression")
                else:
                    start = i + len("!emit")
                    while start < end and source[start] in " \t":
                        start += 1
                    if re.fullmatch(r"[a-zA-Z_]\w*", source[start:end]):
                        edit(i, source[i:start], "emit! $")
                    else:
                        edit(i, source[i:start], "emit! $(")
                        edit(end, "", ")")
            else:
                suffix(i)
        walk(value, context)

    walk(program["block"])
    parts, start, offset = [], 0, 0
    for e in sorted(edits, key=lambda x: x["offset"]):
        i = e["offset"]
        if i < start:
            raise ValueError("overlapping source edits")
        parts.extend((source[start:i], e["new"]))
        e["output_offset"] = i+offset
        offset += len(e["new"])-len(e["old"])
        start = i+len(e["old"])
    parts.append(source[start:])
    return dict(edits=edits, issues=issues, calls=calls,
                source=None if issues else "".join(parts))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("input", type=Path)
    parser.add_argument("--legacy", required=True, type=Path)
    parser.add_argument("--out", type=Path, help="new directory only")
    parser.add_argument("--candidate", type=Path, help="rebuild inside --out")
    args = parser.parse_args()
    if args.candidate and not args.out:
        parser.error("--candidate requires --out")
    kind, modules = inputs(args.input)
    report = {}
    for name, src in modules.items():
        try:
            report[name] = convert(src, parse(args.legacy.resolve(), src))
        except ValueError as e:
            raise ValueError(f"{name}: {e}") from e
    print(json.dumps(report, ensure_ascii=False, indent=2))
    if any(row["issues"] for row in report.values()):
        return 2
    if args.out:
        args.out.mkdir()
        for name, row in report.items():
            path = args.out/name
            path.parent.mkdir(parents=True, exist_ok=True)
            with path.open("xb") as f:
                f.write(row["source"].encode())
        if args.candidate:
            cmd = [args.candidate.resolve(), "build", next(iter(report)), "--module-root",
                   ".", "-o", "rebuilt.vprog"]
            if kind == "unit-1":
                cmd.append("--unit")
            return subprocess.run(cmd, cwd=args.out).returncode
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, KeyError, TypeError, IndexError, zlib.error, RecursionError) as e:
        sys.exit(f"migration failed: {e}")
