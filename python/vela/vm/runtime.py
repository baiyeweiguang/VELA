"""Public execution limits and diagnostic formatting."""

from dataclasses import dataclass

from ..common.errors import VelaError

# Only the CLI and human-readable diagnostics use the M suffix.
BUDGET_M = {"steps": 1_000_000, "allocation": 1024**2}


@dataclass(frozen=True)
class Limits:
    steps: int = 200 * BUDGET_M["steps"]
    depth: int = 256
    array: int = 1_000_000
    string: int = 8_000_000
    nodes: int = 100_000
    output: int = 32 * 1024**2
    allocation: int = 4096 * BUDGET_M["allocation"]
    audio_events: int = 100_000
    audio_samples: int = 48_000 * 600
    audio_frames: int = 48_000 * 300
    export_bytes: int = 128 * 1024**2
    modules: int = 256
    module_depth: int = 64
    source_bytes: int = 32 * 1024**2


RANDOM_ALGORITHM = "splitmix64-v1"


def validate_seed(seed):
    if type(seed) is not int or not 0 <= seed < 2**53:
        raise ValueError("seed must be an integer from 0 to 9007199254740991")
    return seed


def budget_text(metric, value):
    unit = BUDGET_M.get(metric)
    if unit and value >= unit and value % unit == 0:
        return f"{value // unit}M"
    return str(value)


def budget_error(at, metric, used, limit):
    flag = "--max-" + metric.replace("_", "-")
    counts = f"used {budget_text(metric, used)}, limit {budget_text(metric, limit)}"
    error = VelaError(at, f"Budget exceeded for {metric}, {counts} ({flag})", "E_BUDGET")
    error.details["budget"] = {"metric": metric, "used": used, "limit": limit, "option": flag}
    return error
