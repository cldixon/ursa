"""Run this use case: ``python3 usecases/standard-graphs/run.py --size sample``.

Every graph in ``usecase.toml`` is a size: ``--size com-Orkut``. Each has a list
of steps that make no sense on it (shortest weighted paths without weights) or
would not finish (exact betweenness on millions of nodes); those are left out
unless ``--steps`` or ``--skip`` says what to run. Everything else is the shared
runner (``usecases/_runner/``); ``--help`` lists the options.
"""

import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "_runner"))

import usecase  # noqa: E402

SIZES = usecase.load(HERE)["sizes"]
usecase.SIZES = tuple(SIZES)  # the runner's own list is sample, mid and full


def chosen(argv: list[str]) -> str:
    for i, arg in enumerate(argv):
        if arg == "--size" and i + 1 < len(argv):
            return argv[i + 1]
        if arg.startswith("--size="):
            return arg.partition("=")[2]
    return "sample"


def main() -> int:
    argv = sys.argv[1:]
    skip = SIZES.get(chosen(argv), {}).get("skip", [])
    asked = any(a.split("=")[0] in ("--steps", "--skip", "--list") for a in argv)
    if skip and not asked:
        print(f"leaving out {', '.join(skip)} (usecase.toml); --steps runs them")
        argv += ["--skip", ",".join(skip)]
    return usecase.main(HERE, argv)


if __name__ == "__main__":
    sys.exit(main())
