"""Reference sources and compile options for the SVG pairs."""

from pathlib import Path

EXAMPLES = Path(__file__).resolve().parents[1] / "examples"
FIXTURES = Path(__file__).resolve().parent / "fixtures"
EXAMPLE_OPTIONS = {
    "west-lake": {"projection_digits": 2},
    "summit": {"projection_digits": 2, "optimization": 1},
    "crane-lantern": {"projection_digits": 2, "optimization": 1},
}
