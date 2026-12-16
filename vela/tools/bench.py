"""Paired representation costs, including complete programs and failed cases."""

from __future__ import annotations

import json
import platform
import subprocess
from collections import Counter
from pathlib import Path
from time import perf_counter

from .. import Compiler, VelaError, format_source, import_svg, optimize, serialize
from ..compiler import BACKEND, VERSION
from ..syntax.parser import Parser
from .importer import read_xml, signature
from .token_count import FILES, prepare, sha, tokenizer

PACKAGE = Path(__file__).resolve().parents[1]
ROOT = PACKAGE.parent
BENCH_SEED = 42
VARIANTS = ("original", "canonical", "pretty", "compact", "optimized")


def provenance():
    digest = sha(b"".join(
        path.relative_to(PACKAGE).as_posix().encode() + b"\0" + path.read_bytes()
        for path in sorted(PACKAGE.rglob("*.py"))
    ))
    try:

        def git(*args):
            return (
                subprocess.check_output(["git", *args], cwd=ROOT, stderr=subprocess.DEVNULL)
                .decode()
                .strip()
            )

        commit = (
            git("log", "-1", "--format=%H", "--", "vela")
            if not git("status", "--porcelain", "--", "vela")
            else None
        )
    except (OSError, subprocess.CalledProcessError):
        commit = None
    return {
        "compiler_commit": commit,
        "compiler_sha256": digest,
        "syntax": VERSION,
        "backend": BACKEND,
        "platform": platform.platform(),
    }


def lines(path):
    for line in path.read_text(encoding="utf-8").splitlines():
        if line.strip():
            yield json.loads(line)


def write(path, rows):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text("".join(json.dumps(r, ensure_ascii=False) + "\n" for r in rows), encoding="utf-8")


def summarize(rows):
    good = [r for r in rows if r["eligible"]]
    report = {
        "inputs": len(rows),
        "success": len(good),
        "failed": sum(bool(r["failure"]) for r in rows),
        "raw": sum(r["opaque"] for r in rows),
        "excluded": {r["case_id"]: r["exclusion"] for r in rows if not r["eligible"]},
        "render_pass": sum(r["render_status"] == "passed" for r in good),
    }
    if not good:
        return report
    report["guide_tokens"] = rows[0]["guide_tokens"]
    report["target_encoding"] = rows[0]["target_encoding"]
    report["sum_file_tokens"] = {v: sum(r["variants"][v]["tokens"] for r in good) for v in VARIANTS}
    report["savings"] = {}
    for variant in VARIANTS[1:]:
        totals = report["sum_file_tokens"]
        report["savings"][variant] = {
            "macro": sum(r["variants"][variant]["saving"] for r in good) / len(good),
            "overall": 1 - totals[variant] / totals["original"],
            "no_gain": [r["case_id"] for r in good if r["variants"][variant]["saving"] <= 0],
        }
    gains = Counter()
    for row in good:
        for change in row["passes"]:
            gains[change["pass"]] += change["saved"]
    report["pass_savings_in_target_encoding"] = dict(gains)
    return report


def projection_options(pair):
    """Match the reference SVG's projection precision and output encoding."""
    return {key: pair[key] for key in ("projection_digits", "optimization") if key in pair}


def verify(texts, doc, evidence, **options):
    expected = signature(doc)
    results = {}
    verified = set(evidence.get("outputs", {}).values())
    for name, text in texts.items():
        start = perf_counter()
        output = text.encode()
        compiled = name not in ("original", "canonical")
        if compiled:
            vm = Compiler(text, seed=BENCH_SEED, **options)
            output = vm.compile()
            if vm.opaque:
                raise VelaError(0, "opaque", "E_XML")
        elapsed = perf_counter() - start
        same = signature(read_xml(output)) == expected
        digest = sha(output)
        render = "not_run"
        if (
            evidence.get("max_rgb_difference") == 0
            and evidence.get("frames")
            and (digest in verified or digest == evidence.get("reference_sha256"))
        ):
            render = "passed"
        results[name] = {
            "source_sha256": sha(text.encode()),
            "characters": len(text),
            "utf8_bytes": len(text.encode()),
            "output_sha256": digest,
            "output_bytes": len(output),
            "compile_ok": True if compiled else None,
            "compile_ms": round(1000 * elapsed, 4) if compiled else None,
            "structure_equal": same,
            "render_status": render,
        }
    return results


def representations(args):
    guides = args.manifest.parent.parent / "docs" / "model-guide.md"
    if not guides.is_file():
        guides = ROOT / "docs" / "model-guide.md"
    guide = guides.read_text(encoding="utf-8").rstrip("\r\n")
    proof = json.loads(args.render_evidence.read_text()) if args.render_evidence else {}
    base = {
        **provenance(),
        "fidelity_mode": "exact",
        "compiler_seed": BENCH_SEED,
        "target_encoding": args.encoding,
        "guide_variant": "G1",
        "guide_sha256": sha(guide.encode()),
        "api_usage": None,
        "repair_count": None,
        "api_status": "not_run",
    }
    rows = []
    for pair in lines(args.manifest):
        name = pair["case_id"]
        if not name or Path(name).name != name:
            raise ValueError("invalid case_id")
        start = perf_counter()
        texts, results, changes = {}, {}, []
        options = projection_options(pair)
        row = {
            **base,
            **options,
            "case_id": name,
            "source_kind": "authored" if "program" in pair else "imported",
            "source_sha256": None,
            "failure": None,
            "opaque": False,
            "compile_ok": None,
            "structure_equal": None,
            "render_status": "not_run",
        }
        try:
            data = (args.manifest.parent / pair["svg"]).read_bytes()
            row["source_sha256"] = sha(data)
            texts["original"] = data.decode()
            doc = read_xml(data)
            texts["canonical"] = serialize(doc).decode()
            if "program" in pair:
                texts["pretty"] = (args.manifest.parent / pair["program"]).read_bytes().decode()
                program = Parser(texts["pretty"]).parse()
                if program.code and program.code[0].kind == "raw":
                    raise ValueError("opaque")
            else:
                texts["pretty"] = import_svg(data)
            if "pretty" in pair:
                stored = (args.manifest.parent / pair["pretty"]).read_bytes()
                if stored != texts["pretty"].encode():
                    raise ValueError("stored pretty source differs from verified import")
            texts["compact"] = format_source(texts["pretty"], compact=True)
            texts["optimized"] = optimize(texts["compact"], args.encoding, report=changes, seed=BENCH_SEED)
            evidence = proof.get("cases", {}).get(name, {})
            if evidence.get("reference_sha256") != row["source_sha256"]:
                evidence = {}
            results = verify(texts, doc, evidence, **options)
            if all(x["render_status"] == "passed" for x in results.values()):
                row.update(render_status="passed", frames=evidence["frames"], browser=proof["browser"])
            row["compile_ok"] = True
            row["structure_equal"] = all(x["structure_equal"] for x in results.values())
            if not row["structure_equal"]:
                raise ValueError("structure mismatch")
            if args.save_dir:
                args.save_dir.mkdir(parents=True, exist_ok=True)
                dest = args.save_dir / (name + ".vela")
                for field in ("pretty", "program", "svg"):
                    if (
                        field in pair
                        and dest.resolve() == (args.manifest.parent / pair[field]).resolve()
                    ):
                        raise ValueError("save-dir would overwrite source")
                dest.write_bytes(texts["optimized"].encode())
        except (ValueError, OSError, RecursionError) as error:
            row["opaque"] = str(error) == "opaque"
            row["failure"] = None if row["opaque"] else str(error)
            if isinstance(error, VelaError):
                row["compile_ok"] = False
                row["failure"] = f"{error.code} {error}"
        row["pipeline_ms"] = round((perf_counter() - start) * 1000, 4)
        for encoding in FILES:
            count, meta = tokenizer(encoding)
            original = count(texts.get("original", ""))
            variants = {}
            for variant, text in texts.items():
                n = count(text)
                variants[variant] = {
                    **results.get(variant, {}),
                    "tokens": n,
                    "saving": 1 - n / original
                    if original and not row["failure"] and not row["opaque"]
                    else None,
                }
            exclusion = (
                "opaque"
                if row["opaque"]
                else row["failure"] or (None if original else "empty reference")
            )
            rows.append(
                {
                    **row,
                    "tokenizer": meta,
                    "guide_tokens": count(guide),
                    "eligible": not exclusion,
                    "exclusion": exclusion,
                    "passes": changes,
                    "variants": variants,
                }
            )
    write(args.out, rows)
    summary = {enc: summarize([r for r in rows if r["tokenizer"]["name"] == enc]) for enc in FILES}
    args.out.with_suffix(".summary.json").write_text(json.dumps(summary, indent=2) + "\n")
    print(json.dumps(summary, indent=2))
    return int(any(r["failure"] for r in rows))


def run(args):
    if args.action == "prepare":
        prepare()
        for name in FILES:
            print(json.dumps(tokenizer(name)[1]))
        return 0
    if args.action == "generate":
        from .generation import generate

        return generate(args)
    return representations(args)
