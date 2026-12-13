"""Compile example pairs with the same settings as the representation benchmark."""

from pathlib import Path

from vela.bench import lines, projection_options

EXAMPLES = Path(__file__).resolve().parents[1] / "examples"
EXAMPLE_OPTIONS = {
    row["case_id"]: projection_options(row)
    for row in lines(EXAMPLES.parent / "benchmarks" / "programs.jsonl")
}
