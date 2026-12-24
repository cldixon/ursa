"""Build the database of the Console demo, "What if this airport closed?".

``airlines.ursa`` beside its two Parquet files, in ``out/sample/`` or
``out/full/`` here (not committed): the tables ``airports`` and ``routes`` and
the property graph ``flights``, keyed by airport code.

Usage::

    python3 usecases/airlines/console-demo/prepare.py                       # the in-repo sample
    python3 usecases/airlines/console-demo/prepare.py --t100 FILE.asc       # a year of T-100
        [--out DIR] [--ursa PATH]

``FILE.asc`` is a BTS T-100 Domestic Segment export of twelve months
(``db28seg.dd.wac.202510.202609.asc``, 55 MB): from
https://data.ursagraph.dev/usecases/airlines/v1/t100/raw/, or from BTS. Nothing
is downloaded here. Standard library only, plus the ``ursa`` binary.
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
AIRLINES = HERE.parent
REPO = AIRLINES.parent.parent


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
    ap.add_argument("--t100", type=Path, help="a db28seg*.asc export; without it, the sample")
    ap.add_argument("--out", type=Path, help="default: out/sample or out/full, here")
    ap.add_argument("--ursa", default=default_ursa())
    a = ap.parse_args()
    if a.t100 and not a.t100.is_file():
        sys.exit(f"prepare.py: no file {a.t100}")
    size = "full" if a.t100 else "sample"
    out = (a.out or HERE / "out" / size).resolve()
    out.mkdir(parents=True, exist_ok=True)
    # Only what an earlier run made here is replaced.
    (out / "airlines.ursa").unlink(missing_ok=True)
    shutil.rmtree(out / "airlines.ursa.d", ignore_errors=True)

    t0 = time.monotonic()
    fill = {
        "{sample}": AIRLINES / "sample",
        "{code_changes}": AIRLINES / "code_changes.csv",
        "{t100}": a.t100.resolve() if a.t100 else "",
        "{out}": out,
    }
    sql = (HERE / f"prepare_{size}.sql").read_text()
    for name, path in fill.items():
        sql = sql.replace(name, Path(path).as_posix() if path else "")
    run(a.ursa, out, sql)
    # In the database's own directory, so its views keep relative paths and
    # the directory can be moved.
    run(a.ursa, out, (HERE / "setup.sql").read_text(), "airlines.ursa")
    counts = run(
        a.ursa,
        out,
        "SELECT (SELECT count(*) FROM airports) AS airports,"
        " (SELECT count(*) FROM routes) AS routes,"
        " (SELECT sum(passengers) FROM routes) AS passengers",
        "airlines.ursa",
    )
    airports, routes, passengers = counts.strip().splitlines()[-1].split(",")
    took = time.monotonic() - t0
    size_kb = sum(f.stat().st_size for f in out.rglob("*") if f.is_file()) / 1024
    print(f"{int(airports):,} airports, {int(routes):,} routes, {passengers or 'no'} passengers")
    print(f"wrote {out / 'airlines.ursa'} and its files ({size_kb:,.0f} KB) in {took:.1f} s")
    return 0


if __name__ == "__main__":
    sys.exit(main())
