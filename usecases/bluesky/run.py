"""Run this use case: ``python3 usecases/bluesky/run.py --size sample``.

The sizes are the benchmark's dated cuts (``usecase.toml``); ``mid`` is
``bsky-5m``. The questions about engagement read ``interactions.parquet``,
which only a collection by ``collect_jetstream.py`` gives: without it they are
left out, and a line says so. Everything else is the shared runner
(``usecases/_runner/``); ``--help`` lists the options.
"""

import argparse
import os
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "_runner"))

import usecase  # noqa: E402

usecase.SIZES = tuple(usecase.load(HERE)["sizes"])  # the runner's own: sample, mid, full
CACHE = (
    Path(os.environ.get("URSA_USECASE_CACHE", "~/.cache/ursa-usecases")).expanduser() / HERE.name
)
ENGAGEMENT = ("10-follow-or-engage", "11-engagement-kinds")


def main() -> int:
    ap = argparse.ArgumentParser(add_help=False, allow_abbrev=False)
    ap.add_argument("--size", default="sample")
    ap.add_argument("--skip", default="")
    ap.add_argument("--data")
    ap.add_argument("--cache", type=Path, default=CACHE)
    known, argv = ap.parse_known_args()
    size = "bsky-5m" if known.size == "mid" else known.size
    argv += ["--size", size, "--cache", str(known.cache)]
    if known.data:
        argv += ["--data", known.data]
    data = usecase.data_dir(HERE, size, known.data, known.cache)
    skip = [known.skip] if known.skip else []
    if usecase.is_url(data) or not (data / "interactions.parquet").exists():
        print(f"no interactions.parquet in {data}: leaving out {', '.join(ENGAGEMENT)}")
        skip += ENGAGEMENT
    if skip:
        argv += ["--skip", ",".join(skip)]
    return usecase.main(HERE, argv)


if __name__ == "__main__":
    sys.exit(main())
