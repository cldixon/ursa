"""Build the database of the Console demo "Who really controls this company?".

``ownership.ursa`` beside its Parquet files, in ``out/`` here (not committed):
the tables ``companies``, ``parents`` and ``filed_heads``, and the property graph
``ownership``, each company joined to its direct parent. All of it is from the
committed cut of GLEIF in ``../sample/gleif``.

Usage::

    python3 usecases/ownership/console-demo/prepare.py [--out DIR] [--ursa PATH]

Nothing is downloaded. Standard library only, plus the ``ursa`` binary.
"""

from __future__ import annotations

import argparse
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
SAMPLE = HERE.parent / "sample" / "gleif"
REPO = HERE.parents[2]


def default_ursa() -> str:
    built = REPO / "target" / "release" / "ursa"
    return os.environ.get("URSA_BIN") or shutil.which("ursa") or str(built)


def run(ursa: str, cwd: Path, sql: str, database: str | None = None) -> str:
    args = [ursa, *([database] if database else []), "--no-init", "--format", "csv"]
    p = subprocess.run([*args, f"--command={sql}"], cwd=cwd, capture_output=True, text=True)
    if p.returncode != 0:
        sys.exit(f"prepare.py: ursa failed:\n{p.stderr.strip()}")
    return p.stdout


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--out", type=Path, default=HERE / "out", help="default: out, here")
    ap.add_argument("--ursa", default=default_ursa())
    a = ap.parse_args()
    out = a.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    # Only what an earlier run made here is replaced.
    (out / "ownership.ursa").unlink(missing_ok=True)
    shutil.rmtree(out / "ownership.ursa.d", ignore_errors=True)

    t0 = time.monotonic()
    run(a.ursa, out, (HERE / "prepare.sql").read_text().replace("{sample}", SAMPLE.as_posix()))
    # In the database's own directory, so its views keep relative paths and
    # the directory can be moved.
    run(a.ursa, out, (HERE / "setup.sql").read_text(), "ownership.ursa")
    counts = run(
        a.ursa,
        out,
        "SELECT (SELECT count(*) FROM companies) AS companies,"
        " (SELECT count(*) FROM direct_parents) AS direct,"
        " (SELECT count(*) FROM filed_heads) AS filed,"
        " (SELECT max(levels) FROM companies) AS deepest",
        "ownership.ursa",
    )
    companies, direct, filed, deepest = counts.strip().splitlines()[-1].split(",")
    took = time.monotonic() - t0
    size_kb = sum(f.stat().st_size for f in out.rglob("*") if f.is_file()) / 1024
    print(f"{companies} companies, {direct} direct parents, {filed} filed ultimate parents")
    print(f"the longest chain is {deepest} steps")
    print(f"wrote {out / 'ownership.ursa'} and its files ({size_kb:,.0f} KB) in {took:.1f} s")
    return 0


if __name__ == "__main__":
    sys.exit(main())
