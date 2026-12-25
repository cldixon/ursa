"""Build the database of the Console demos: the airport closure and the seasons.

``airlines.ursa`` beside its Parquet files, in ``out/sample/`` or ``out/full/``
here (not committed): the tables ``airports`` and ``routes`` and the property
graph ``flights``, keyed by airport code (demo 1), and ``routes_monthly``,
``airports_monthly`` and ``places``, the network month by month and where it is
on the map (demos 2 and 3).

Usage::

    python3 usecases/airlines/console-demo/prepare.py                       # the in-repo sample
    python3 usecases/airlines/console-demo/prepare.py --t100 FILE.asc ...   # T-100
        [--out DIR] [--ursa PATH]

Each ``FILE.asc`` is a BTS T-100 Domestic Segment export of twelve months
(``db28seg.dd.wac.202510.202609.asc``, 55 MB): from
https://data.ursagraph.dev/usecases/airlines/v1/t100/raw/, or from BTS. The
newest is the year of demo 1. The months are all of theirs, each read from the
newest export that has it (the exports overlap, and later ones are revised).
Nothing is downloaded here. Standard library only, plus the ``ursa`` binary.

``--extract`` (with ``--t100``) writes ``months_sample.parquet``, the sample's
months, from what it made: the busier routes between 86 airports.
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
    ap.add_argument("--t100", type=Path, nargs="+", help="db28seg*.asc exports, not the sample")
    ap.add_argument("--out", type=Path, help="default: out/sample or out/full, here")
    ap.add_argument("--ursa", default=default_ursa())
    ap.add_argument("--extract", action="store_true", help="write months_sample.parquet too")
    a = ap.parse_args()
    if a.extract and not a.t100:
        sys.exit("prepare.py: --extract needs --t100")
    # Their names end in the months they cover: the last is the newest.
    exports = sorted((p.resolve() for p in a.t100 or []), key=lambda p: p.name)
    for p in exports:
        if not p.is_file():
            sys.exit(f"prepare.py: no file {p}")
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
        "{t100}": exports[-1] if exports else "",
        "{out}": out,
    }

    def script(name: str, **more: str) -> str:
        sql = (HERE / name).read_text()
        for slot, words in more.items():
            sql = sql.replace(f"{{{slot}}}", words)
        for slot, path in fill.items():
            sql = sql.replace(slot, Path(path).as_posix() if path else "")
        return sql

    run(a.ursa, out, script(f"prepare_{size}.sql"))
    if exports:
        rows = " UNION ALL ".join(
            f"SELECT {i} AS export, * FROM"
            f" read_csv('{p.as_posix()}', header => false, delim => '|')"
            for i, p in enumerate(exports)
        )
        months = (HERE / "t100_months.sql").read_text().replace("{exports}", rows)
    else:
        months = f"SELECT * FROM '{(HERE / 'months_sample.parquet').as_posix()}'"
    run(a.ursa, out, script("prepare_months.sql", months=months))
    # In the database's own directory, so its views keep relative paths and
    # the directory can be moved.
    run(a.ursa, out, (HERE / "setup.sql").read_text(), "airlines.ursa")
    counts = run(
        a.ursa,
        out,
        "SELECT (SELECT count(*) FROM airports) AS airports,"
        " (SELECT count(*) FROM routes) AS routes,"
        " (SELECT sum(passengers) FROM routes) AS passengers,"
        " (SELECT count(*) FROM routes_monthly) AS monthly,"
        " (SELECT count(DISTINCT month) FROM routes_monthly) AS months",
        "airlines.ursa",
    )
    airports, routes, passengers, monthly, months = counts.strip().splitlines()[-1].split(",")
    if a.extract:
        to = (HERE / "months_sample.parquet").as_posix()
        run(a.ursa, out, script("extract_months.sql", to=to))
    took = time.monotonic() - t0
    size_kb = sum(f.stat().st_size for f in out.rglob("*") if f.is_file()) / 1024
    print(f"{int(airports):,} airports, {int(routes):,} routes, {passengers or 'no'} passengers")
    print(f"{int(monthly):,} routes in {months} months")
    print(f"wrote {out / 'airlines.ursa'} and its files ({size_kb:,.0f} KB) in {took:.1f} s")
    return 0


if __name__ == "__main__":
    sys.exit(main())
