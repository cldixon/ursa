"""Append every query's answer on a size to a report, so the numbers in
``README.md`` and ``post.md`` come from a committed file: the runner's
``summary.md`` keeps only each answer's first row.

Usage::

    python3 usecases/ad-chains/answers.py --size mid --cache DIR \\
        >> usecases/ad-chains/reports/<report>.md

Standard library only, plus the ``ursa`` binary.
"""

from __future__ import annotations

import argparse
import csv
import io
import os
import shutil
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent


def default_ursa() -> str:
    built = REPO / "target" / "release" / "ursa"
    return shutil.which("ursa") or (str(built) if built.exists() else "ursa")


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--size", choices=["sample", "mid"], default="mid")
    ap.add_argument(
        "--cache",
        type=Path,
        default=Path(os.environ.get("URSA_USECASE_CACHE", "~/.cache/ursa-usecases")).expanduser()
        / "ad-chains",
    )
    ap.add_argument("--ursa", default=default_ursa())
    ap.add_argument("--rows", type=int, default=60, help="the most rows of one answer to print")
    a = ap.parse_args()
    data = HERE / "sample" if a.size == "sample" else a.cache / a.size
    setup = (HERE / "setup.sql").read_text()
    print(f"\n## Answers ({a.size})\n")
    print(f"Every query's answer, up to {a.rows} rows of each, from `answers.py`.\n")
    if a.size == "sample":
        print("The sample is made up: no number here is about real aircraft.\n")
    for q in sorted((HERE / "queries").glob("*.sql")):
        sql = (setup + "\n" + q.read_text()).replace("{data}", data.resolve().as_posix())
        p = subprocess.run(
            [a.ursa, "--no-init", "--format", "csv", f"--command={sql}"],
            capture_output=True,
            text=True,
        )
        if p.returncode != 0:
            sys.exit(f"answers.py: {q.name} failed:\n{p.stderr.strip()}")
        rows = list(csv.reader(io.StringIO(p.stdout)))
        print(f"### {q.stem}\n")
        print("| " + " | ".join(rows[0]) + " |")
        print("|" + "---|" * len(rows[0]))
        for r in rows[1 : 1 + a.rows]:
            print("| " + " | ".join(c.replace("|", "\\|") for c in r) + " |")
        if len(rows) - 1 > a.rows:
            print(f"\n{len(rows) - 1:,} rows; the first {a.rows} shown.")
        print()
    return 0


if __name__ == "__main__":
    sys.exit(main())
