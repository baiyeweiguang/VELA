"""Export one CSV row per complete program, reference file and tokenizer."""

import argparse
import csv
import json
from pathlib import Path

RESULTS = Path(__file__).with_name("results")


def records(results=RESULTS):
    for group in ("repr", "programs"):
        for line in (results / f"{group}.jsonl").read_text(encoding="utf-8").splitlines():
            record = json.loads(line)
            tokens = record["tokenizer"]
            for variant, data in record["variants"].items():
                yield {
                    "group": group,
                    "case_id": record["case_id"],
                    "tokenizer": tokens["name"],
                    "variant": variant,
                    "characters": data.get("characters"),
                    "utf8_bytes": data.get("utf8_bytes"),
                    "tokens": data["tokens"],
                    "saving_fraction": data["saving"],
                    "guide_tokens": record["guide_tokens"],
                    "compile_ms": data.get("compile_ms"),
                    "output_bytes": data.get("output_bytes"),
                    "structure_equal": data.get("structure_equal"),
                    "render_status": data.get("render_status"),
                    "exclusion": record["exclusion"],
                    "source_sha256": data.get("source_sha256"),
                    "compiler_commit": record["compiler_commit"],
                    "tokenizer_sha256": tokens["sha256"],
                }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "results",
        nargs="?",
        type=Path,
        default=RESULTS,
        help="Directory with repr.jsonl and programs.jsonl",
    )
    directory = parser.parse_args().results
    rows = list(records(directory))
    with (directory / "tokens.csv").open("w", newline="", encoding="utf-8") as stream:
        writer = csv.DictWriter(stream, rows[0].keys(), lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)
