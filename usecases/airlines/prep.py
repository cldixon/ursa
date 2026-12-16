"""Build ``nodes.parquet``, ``edges.parquet`` and ``freight.parquet`` for a size, from the cache.

The work is SQL, run by ``ursa``: ``prep_sample.sql`` and ``prep_mid.sql``.
Both sources have one row per airline (and, for T-100, per month) on a route,
so the edges are a ``GROUP BY`` of the airport pair. This script only fills in
the paths and writes ``sample/PROVENANCE.md``.

Both sizes have the same shape, so the same queries run on either:

- ``nodes.parquet``: one row per airport with at least one route. ``id``
  (BIGINT, the source's airport id), ``code`` (IATA, else ICAO), ``name``,
  ``city``, ``country``, ``lat``, ``lon`` (degrees; NULL where unknown).
- ``edges.parquet``: one row per directed airport pair with a nonstop route.
  ``src``, ``dst`` (airport ids), ``airlines`` (how many carriers fly it),
  ``carriers`` (their codes, space-separated, sorted), both counting every
  airline that sells the route (codeshares included); ``operators`` and
  ``operated_by``, the same without codeshares; ``distance_km``; and,
  for ``mid`` only, ``passengers`` and ``seats`` (NULL in the sample).
- ``freight.parquet``: one row per directed airport pair with freight flown,
  ``src``, ``dst``, ``freight`` and ``belly_freight`` (pounds); empty in the
  sample, which has no freight.

``--size sample`` reads the three OpenFlights files and writes the committed
``sample/`` directory (about 400 KB). Routes with stops, routes whose airport
is not in ``airports.dat``, and self-loops are left out, and counted in
``sample/PROVENANCE.md``.

``--size mid`` reads the BTS T-100 Domestic Segment months ``fetch.py``
downloaded to ``<cache>/raw/t100/segment/`` (the latest 12 by default), joins
the airports to OpenFlights for their ids and coordinates, and writes
``<cache>/mid/``.

Usage::

    python3 usecases/airlines/prep.py --size sample [--cache DIR] [--ursa PATH]
    python3 usecases/airlines/prep.py --size mid

Standard library only, plus the ``ursa`` binary.
"""

from __future__ import annotations

import argparse
import csv
import json
import os
import shutil
import subprocess
import sys
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
R2 = "https://data.ursagraph.dev/usecases/airlines/v1"
# Cloudflare turns away Python's default User-Agent.
USER_AGENT = "ursa-usecases (+https://ursagraph.dev)"
REPO = HERE.parent.parent

LICENCE = (
    "This is a derived database of the OpenFlights Airport, Airline and Route "
    "databases, which are made available under the Open Database License (ODbL) "
    "1.0: https://opendatacommons.org/licenses/odbl/1-0/. Their contents are "
    "under the Database Contents License (DbCL) 1.0. This derived database is "
    "made available under the ODbL 1.0 too. Source: https://openflights.org/data, "
    "https://github.com/jpatokal/openflights/tree/master/data."
)


def default_ursa() -> str:
    built = REPO / "target" / "release" / "ursa"
    return shutil.which("ursa") or (str(built) if built.exists() else "ursa")


def run_sql(ursa: str, sql: str) -> str:
    """Run ``sql`` in one ``ursa`` process; return what it printed, as CSV."""
    p = subprocess.run(
        [ursa, "--no-init", "--format", "csv", f"--command={sql}"],
        capture_output=True,
        text=True,
    )
    if p.returncode != 0:
        sys.exit(f"prep.py: ursa failed:\n{p.stderr.strip()}")
    return p.stdout


def sample(raw: Path, out: Path, ursa: str) -> None:
    if not (raw / "routes.dat").exists():
        sys.exit(f"prep.py: no routes.dat in {raw}; run fetch.py first")
    out.mkdir(parents=True, exist_ok=True)
    sql = (
        (HERE / "prep_sample.sql")
        .read_text()
        .replace("{raw}", raw.resolve().as_posix())
        .replace("{out}", out.resolve().as_posix())
    )
    # The last statement is a one-row SELECT of the counts: the output's last two lines.
    last = run_sql(ursa, sql).strip().splitlines()[-2:]
    shutil.copyfile(HERE / "eas.csv", out / "eas.csv")
    c = {k: int(v) for k, v in next(csv.DictReader(last)).items()}
    lines = [
        "# Provenance of this sample",
        "",
        "Built by `prep.py --size sample` (the SQL in `prep_sample.sql`) from the "
        "OpenFlights files pinned in `usecase.toml` (commit 2e38b7b of "
        "`jpatokal/openflights`).",
        "",
        f"- Routes read: {c['routes_read']:,}",
        f"- Left out, with stops: {c['with_stops']:,}",
        f"- Left out, unknown airport: {c['unknown_airport']:,}",
        f"- Left out, self-loop: {c['self_loop']:,}",
        f"- Route rows kept: {c['kept']:,}, of which codeshares (another airline"
        f" operates the flight): {c['codeshare_rows']:,}"
        f" ({c['codeshare_rows'] / c['kept']:.0%})",
        f"- Airport pairs (directed, nonstop): {c['pairs']:,}",
        f"- Of which only codeshare rows (`operators` = 0): {c['codeshare_only']:,}",
        f"- Airports with at least one route: {c['airports']:,}",
        "",
        "## Licence",
        "",
        LICENCE,
        "",
    ]
    (out / "PROVENANCE.md").write_text("\n".join(lines))
    for k in ("nodes", "edges", "freight", "monthly"):
        p = out / f"{k}.parquet"
        print(f"wrote {p} ({p.stat().st_size:,} bytes)")
    print(f"{c['airports']:,} airports, {c['pairs']:,} routes")


def r2_files(months: str) -> tuple[list[str], str]:
    """The T-100 month URLs and the airports.dat URL, from the published manifest."""
    req = urllib.request.Request(f"{R2}/manifest.json", headers={"User-Agent": USER_AGENT})
    with urllib.request.urlopen(req, timeout=60) as resp:
        manifest = json.load(resp)
    entries = sorted(
        (f for f in manifest["files"] if f["path"].startswith("t100/segment/")),
        key=lambda f: (f["year"], f["month"]),
    )
    if months != "all":
        entries = entries[-int(months) :]
    return [f"{R2}/{f['path']}" for f in entries], f"{R2}/openflights/airports.dat"


def mid(raw: Path, out: Path, ursa: str, from_r2: bool, months: str) -> None:
    if from_r2:
        files, airports = r2_files(months)
    else:
        found = sorted((raw / "t100" / "segment").glob("year=*/month=*/data.parquet"))
        if not found:
            sys.exit(f"prep.py: no T-100 months in {raw / 't100/segment'}; run fetch.py first")
        if months != "all":
            found = found[-int(months) :]
        files = [p.resolve().as_posix() for p in found]
        airports = (raw / "airports.dat").resolve().as_posix()
        if not Path(airports).exists():
            sys.exit(f"prep.py: {airports} missing; run fetch.py first")
    build_mid(files, airports, out, ursa)


def build_mid(files: list[str], airports: str, out: Path, ursa: str) -> None:
    """Run prep_mid.sql on these T-100 month files (paths or URLs)."""
    print(
        f"T-100: {len(files)} months, {files[0].split('segment/')[1][:18]} to "
        f"{files[-1].split('segment/')[1][:18]}"
    )
    out.mkdir(parents=True, exist_ok=True)
    sql = (
        (HERE / "prep_mid.sql")
        .read_text()
        .replace("{t100}", "[" + ", ".join(f"'{f}'" for f in files) + "]")
        .replace("{airports}", airports)
        .replace("{code_changes}", (HERE / "code_changes.csv").as_posix())
        .replace("{out}", out.resolve().as_posix())
    )
    run_sql(ursa, sql)
    shutil.copyfile(HERE / "eas.csv", out / "eas.csv")
    for k in ("nodes", "edges", "freight", "monthly"):
        p = out / f"{k}.parquet"
        print(f"wrote {p} ({p.stat().st_size:,} bytes)")


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--size", choices=("sample", "mid"), default="sample")
    ap.add_argument(
        "--cache",
        type=Path,
        default=Path(os.environ.get("URSA_USECASE_CACHE", "~/.cache/ursa-usecases")).expanduser()
        / "airlines",
    )
    ap.add_argument("--out", type=Path, help="default: sample/ here, or <cache>/mid")
    ap.add_argument("--ursa", default=default_ursa())
    ap.add_argument(
        "--from-r2",
        action="store_true",
        help="mid: read the T-100 months straight from data.ursagraph.dev, not the cache",
    )
    ap.add_argument("--months", default="all", help="mid: the latest N months, or 'all' (default)")
    a = ap.parse_args()
    raw = a.cache / "raw"
    if a.size == "sample":
        sample(raw, a.out or HERE / "sample", a.ursa)
    else:
        mid(raw, a.out or a.cache / "mid", a.ursa, a.from_r2, a.months)
    return 0


if __name__ == "__main__":
    sys.exit(main())
