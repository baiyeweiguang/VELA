"""Developer evaluations. Run from the repository with python -m tests.bench."""

import argparse
from pathlib import Path

from .bench_generation import generate
from .bench_repr import representations


def main(argv=None):
    cli = argparse.ArgumentParser(prog="python -m tests.bench")
    commands = cli.add_subparsers(required=True)
    p = commands.add_parser("repr", help="Compare representation costs across tokenizers")
    p.add_argument("--manifest", type=Path, required=True)
    p.add_argument("--out", type=Path, required=True)
    p.add_argument("--encoding", default="o200k_base")
    p.add_argument("--save-dir", type=Path)
    p.add_argument("--render-evidence", type=Path)
    p.set_defaults(run=representations)
    p = commands.add_parser("generate", help="Evaluate paired generation prompts", allow_abbrev=False)
    p.add_argument("--config", type=Path, required=True)
    p.add_argument("--tasks", type=Path, required=True)
    p.add_argument("--out", type=Path, required=True)
    p.add_argument("--live", action="store_true", help="Send API requests. The default is a dry run")
    p.set_defaults(run=generate)
    args = cli.parse_args(argv)
    try:
        outputs = (args.out.resolve(), args.out.with_suffix(".summary.json").resolve())
        inputs = (getattr(args, name, None) for name in ("manifest", "render_evidence", "config", "tasks"))
        if outputs[0] == outputs[1] or any(p and p.resolve() in outputs for p in inputs):
            cli.error("Input, output and summary files must be distinct")
        return args.run(args)
    except (OSError, ValueError, ImportError, KeyError) as error:
        cli.error(str(error))


if __name__ == "__main__":
    raise SystemExit(main())
