"""Optional paired generation study. Dry runs never access credentials or a model."""

from __future__ import annotations

import base64
import json
import mimetypes
import os
from time import perf_counter
from urllib.request import Request, urlopen

from vela import Compiler, VelaError
from vela.tools.importer import read_xml
from vela.tools.metadata import provenance
from vela.tools.token_count import sha, tokenizer

from .bench_repr import BENCH_SEED, lines


def request(config, messages):
    key = os.environ[config["api_key_env"]]
    data = json.dumps({**config["settings"], "model": config["model"], "messages": messages})
    req = Request(
        config["endpoint"],
        data=data.encode(),
        headers={"Content-Type": "application/json", "Authorization": "Bearer " + key},
    )
    with urlopen(req, timeout=120) as response:
        return json.load(response)


def validate(condition, text):
    if condition == "SVG":
        read_xml(text)
        return len(text.encode())
    vm = Compiler(text, strict_refs=True, seed=BENCH_SEED)
    output = vm.compile()
    if vm.opaque:
        raise VelaError(0, "opaque output excluded", "E_XML")
    return len(output)


def totals(records):
    attempts = [row for row in records if row["api_status"] != "not_run"]
    if not attempts:
        return {
            "status": "not_run",
            "first_success_rate": None,
            "final_success_rate": None,
            "total_usage": None,
            "elapsed_ms": None,
            "attempts": None,
            "tasks": len(records),
            "task_fulfillment": None,
            "quality": None,
        }
    first = [row for row in attempts if not row["repair_count"]]
    last = {r["case_id"]: r for r in attempts}
    usage = [r["api_usage"] for r in attempts if r["api_usage"] is not None]
    # prompt/completion include any cached/reasoning sub-counts.
    total = {
        k: sum(u[k] for u in usage)
        for k in ("prompt_tokens", "completion_tokens", "total_tokens")
        if usage and all(k in u for u in usage)
    }
    return {
        "status": "run",
        "attempts": len(attempts),
        "tasks": len(first),
        "first_success_rate": sum(bool(r["compile_ok"]) for r in first) / len(first),
        "final_success_rate": sum(bool(r["compile_ok"]) for r in last.values()) / len(last),
        "elapsed_ms": sum(r["elapsed_ms"] for r in attempts),
        "total_usage": total or None,
        "usage_missing": len(attempts) - len(usage),
        "task_fulfillment": None,
        "quality": None,
    }


def generate(args):
    config = json.loads(args.config.read_text())
    count, meta = tokenizer(config["encoding"])

    def read(key):
        return (args.config.parent / config[key]).read_text(encoding="utf-8").rstrip("\r\n")

    rules = read("rules")
    guides = {
        "SVG": "",
        "G0": "",
        "G1": rules,
        "G2": rules + "\n\n" + read("example"),
        "G3": read("spec"),
    }
    if args.live and not os.getenv(config["api_key_env"]):
        raise ValueError("missing " + config["api_key_env"])
    base = {
        **provenance(),
        "model": config["model"],
        "settings": config["settings"],
        "config_sha256": sha(args.config.read_bytes()),
        "tokenizer": meta,
        "fidelity_mode": "generation",
        "compiler_seed": BENCH_SEED,
        "structure_equal": None,
        "render_status": "not_run",
        "quality": None,
        "task_fulfillment": None,
    }
    rows = []
    args.out.parent.mkdir(exist_ok=True, parents=True)
    with args.out.open("w", encoding="utf-8") as output:
        for task in lines(args.tasks):
            parts = [{"type": "text", "text": task["prompt"]}]
            images = []
            for name in task.get("images", []):
                data = (args.tasks.parent / name).read_bytes()
                images.append({"name": name, "sha256": sha(data)})
                mime = mimetypes.guess_type(name)[0]
                uri = f"data:{mime};base64," + base64.b64encode(data).decode()
                parts.append({"type": "image_url", "image_url": {"url": uri}})
            for condition in config["conditions"]:
                target = "SVG" if condition == "SVG" else "VELA"
                guide = guides[condition]
                system = f"Output only {target} source code." + ("\n" + guide if guide else "")
                messages = [{"role": "system", "content": system}, {"role": "user", "content": parts}]
                for attempt in range(config["max_repairs"] + 1):
                    row = {
                        **base,
                        "case_id": task["case_id"],
                        "images": images,
                        "task_sha256": sha(task["prompt"].encode()),
                        "guide_variant": condition,
                        "guide_tokens": count(guide),
                        "guide_sha256": sha(guide.encode()),
                        "source_sha256": None,
                        "tokens": None,
                        "characters": None,
                        "utf8_bytes": None,
                        "request_sha256": sha(json.dumps(messages, sort_keys=True).encode()),
                        "api_status": "not_run",
                        "api_usage": None,
                        "repair_count": None,
                        "compile_ok": None,
                        "failure": None,
                        "elapsed_ms": None,
                    }
                    code = None
                    if args.live:
                        start = perf_counter()
                        row.update(api_status="attempted", repair_count=attempt)
                        try:
                            result = request(config, messages)
                            row.update(
                                api_usage=result.get("usage"),
                                api_status="responded",
                                response_model=result.get("model"),
                            )
                            code = result["choices"][0]["message"]["content"] or ""
                            row.update(
                                source_sha256=sha(code.encode()),
                                source=code,
                                tokens=count(code),
                                characters=len(code),
                                utf8_bytes=len(code.encode()),
                            )
                            row.update(output_bytes=validate(condition, code), compile_ok=True)
                        except VelaError as error:
                            row.update(
                                compile_ok=False, failure=f"{error.code} at {error.offset}: {error}"
                            )
                        except (
                            OSError,
                            ValueError,
                            KeyError,
                            TypeError,
                            IndexError,
                            RecursionError,
                        ) as error:
                            row["failure"] = str(error)
                        row["elapsed_ms"] = round((perf_counter() - start) * 1000, 4)
                    rows.append(row)
                    print(json.dumps(row, ensure_ascii=False), file=output, flush=True)
                    if not args.live or row["compile_ok"] or code is None:
                        break
                    messages.extend(
                        [
                            {"role": "assistant", "content": code},
                            {
                                "role": "user",
                                "content": "Return corrected code only. " + row["failure"],
                            },
                        ]
                    )
    summary = {c: totals([r for r in rows if r["guide_variant"] == c]) for c in config["conditions"]}
    args.out.with_suffix(".summary.json").write_text(json.dumps(summary, indent=2) + "\n")
    print(json.dumps(summary, indent=2))
    return 0
