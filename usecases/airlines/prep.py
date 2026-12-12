"""Build ``nodes.parquet`` and ``edges.parquet`` for a size, from the cache.

Both sizes have the same shape, so the same queries run on either:

- ``nodes.parquet``: one row per airport with at least one route. ``id``
  (BIGINT, the source's airport id), ``code`` (IATA, else ICAO), ``name``,
  ``city``, ``country``, ``lat``, ``lon`` (degrees; NULL where unknown).
- ``edges.parquet``: one row per directed airport pair with a nonstop route.
  ``src``, ``dst`` (airport ids), ``airlines`` (how many carriers fly it),
  ``carriers`` (their codes, space-separated, sorted), ``distance_km``, and,
  for ``mid`` only, ``passengers`` and ``seats`` (NULL in the sample).

``--size sample`` reads the three OpenFlights files and writes the committed
``sample/`` directory (about 1 MB). Routes with stops, routes whose airport is
not in ``airports.dat``, and self-loops are left out, and counted in
``sample/PROVENANCE.md``.

``--size mid`` reads one year of BTS T-100 Segment (all carriers) from
``<cache>/raw/t100/`` and writes ``<cache>/mid/``. Only scheduled passenger
service (``CLASS = 'F'``) with passengers carried is kept. T-100 has no
coordinates, so ``lat`` and ``lon`` are NULL and ``distance_km`` is BTS's own
``DISTANCE`` (miles) converted.

Usage::

    python3 usecases/airlines/prep.py --size sample [--cache DIR] [--ursa PATH]
    python3 usecases/airlines/prep.py --size mid

Standard library only, plus the ``ursa`` binary to write Parquet.
"""

from __future__ import annotations

import argparse
import csv
import math
import os
import shutil
import subprocess
import sys
import tempfile
from collections import defaultdict
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
NULL = "\\N"  # OpenFlights' NULL
EARTH_KM = 6371.0088  # mean radius
MILE_KM = 1.609344


def default_ursa() -> str:
    built = REPO / "target" / "release" / "ursa"
    return shutil.which("ursa") or (str(built) if built.exists() else "ursa")


def haversine_km(lat1: float, lon1: float, lat2: float, lon2: float) -> float:
    p1, p2 = math.radians(lat1), math.radians(lat2)
    dp, dl = p2 - p1, math.radians(lon2 - lon1)
    h = math.sin(dp / 2) ** 2 + math.cos(p1) * math.cos(p2) * math.sin(dl / 2) ** 2
    return 2 * EARTH_KM * math.asin(math.sqrt(h))


def ursa_sql(ursa: str, sql: str) -> None:
    subprocess.run([ursa, "--no-init", f"--command={sql}"], check=True, stdout=subprocess.DEVNULL)


def sample(raw: Path, out: Path, ursa: str) -> None:
    airports: dict[int, dict] = {}
    by_code: dict[str, int] = {}
    with open(raw / "airports.dat", newline="", encoding="utf-8") as f:
        for row in csv.reader(f):
            aid = int(row[0])
            iata, icao = row[4], row[5]
            code = iata if iata not in ("", NULL) else icao
            airports[aid] = {
                "id": aid,
                "code": code if code not in ("", NULL) else "",
                "name": row[1],
                "city": row[2] if row[2] != NULL else "",
                "country": row[3],
                "lat": float(row[6]),
                "lon": float(row[7]),
            }
            for c in (iata, icao):
                if c not in ("", NULL):
                    by_code.setdefault(c, aid)

    def resolve(aid: str, code: str) -> int | None:
        if aid != NULL and aid.isdigit() and int(aid) in airports:
            return int(aid)
        return by_code.get(code)

    carriers: dict[tuple[int, int], set[str]] = defaultdict(set)
    dropped = {"with stops": 0, "unknown airport": 0, "self-loop": 0}
    n_routes = 0
    with open(raw / "routes.dat", newline="", encoding="utf-8") as f:
        for row in csv.reader(f):
            n_routes += 1
            airline, s_code, s_id, d_code, d_id, stops = (
                row[0],
                row[2],
                row[3],
                row[4],
                row[5],
                row[7],
            )
            if stops != "0":
                dropped["with stops"] += 1
                continue
            s, d = resolve(s_id, s_code), resolve(d_id, d_code)
            if s is None or d is None:
                dropped["unknown airport"] += 1
                continue
            if s == d:
                dropped["self-loop"] += 1
                continue
            carriers[(s, d)].add(airline)

    used = sorted({a for pair in carriers for a in pair})
    out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as tmp:
        nodes_csv, edges_csv = Path(tmp) / "nodes.csv", Path(tmp) / "edges.csv"
        with open(nodes_csv, "w", newline="", encoding="utf-8") as f:
            w = csv.writer(f, lineterminator="\n")
            w.writerow(["id", "code", "name", "city", "country", "lat", "lon"])
            for aid in used:
                a = airports[aid]
                w.writerow([aid, a["code"], a["name"], a["city"], a["country"], a["lat"], a["lon"]])
        with open(edges_csv, "w", newline="", encoding="utf-8") as f:
            w = csv.writer(f, lineterminator="\n")
            w.writerow(["src", "dst", "airlines", "carriers", "distance_km"])
            for (s, d), cs in sorted(carriers.items()):
                a, b = airports[s], airports[d]
                km = haversine_km(a["lat"], a["lon"], b["lat"], b["lon"])
                w.writerow([s, d, len(cs), " ".join(sorted(cs)), f"{km:.1f}"])
        n, e = nodes_csv.as_posix(), edges_csv.as_posix()
        ursa_sql(
            ursa,
            f"""
COPY (SELECT CAST(id AS BIGINT) AS id, CAST(code AS VARCHAR) AS code,
             CAST(name AS VARCHAR) AS name, CAST(city AS VARCHAR) AS city,
             CAST(country AS VARCHAR) AS country,
             CAST(lat AS DOUBLE) AS lat, CAST(lon AS DOUBLE) AS lon
      FROM read_csv('{n}') ORDER BY id)
  TO '{(out / "nodes.parquet").as_posix()}';
COPY (SELECT CAST(src AS BIGINT) AS src, CAST(dst AS BIGINT) AS dst,
             CAST(airlines AS INT) AS airlines, CAST(carriers AS VARCHAR) AS carriers,
             CAST(distance_km AS DOUBLE) AS distance_km,
             CAST(NULL AS BIGINT) AS passengers, CAST(NULL AS BIGINT) AS seats
      FROM read_csv('{e}') ORDER BY src, dst)
  TO '{(out / "edges.parquet").as_posix()}';
""",
        )
    lines = [
        "# Provenance of this sample",
        "",
        "Built by `prep.py --size sample` from the OpenFlights files pinned in "
        "`usecase.toml` (commit 2e38b7b of `jpatokal/openflights`).",
        "",
        f"- Routes read: {n_routes:,}",
        *(f"- Left out, {k}: {v:,}" for k, v in dropped.items()),
        f"- Airport pairs (directed, nonstop): {len(carriers):,}",
        f"- Airports with at least one route: {len(used):,}",
        "",
        "## Licence",
        "",
        "This is a derived database of the OpenFlights Airport, Airline and Route "
        "databases, which are made available under the Open Database License (ODbL) "
        "1.0: https://opendatacommons.org/licenses/odbl/1-0/. Their contents are "
        "under the Database Contents License (DbCL) 1.0. This derived database is "
        "made available under the ODbL 1.0 too. Source: https://openflights.org/data, "
        "https://github.com/jpatokal/openflights/tree/master/data.",
        "",
    ]
    (out / "PROVENANCE.md").write_text("\n".join(lines))
    for k in ("nodes", "edges"):
        p = out / f"{k}.parquet"
        print(f"wrote {p} ({p.stat().st_size:,} bytes)")
    print(f"{len(used):,} airports, {len(carriers):,} routes; left out: {dropped}")


def mid(raw: Path, out: Path, ursa: str) -> None:
    files = sorted((raw / "t100").glob("*.csv"))
    if not files:
        sys.exit(f"prep.py: no T-100 CSV in {raw / 't100'}; see README.md, 'mid'")
    src = "[" + ", ".join(f"'{p.as_posix()}'" for p in files) + "]"
    out.mkdir(parents=True, exist_ok=True)
    ursa_sql(
        ursa,
        f"""
CREATE VIEW seg AS SELECT * FROM read_csv({src})
  WHERE "CLASS" = 'F' AND "PASSENGERS" > 0 AND "ORIGIN_AIRPORT_ID" <> "DEST_AIRPORT_ID";
CREATE VIEW ends AS
  SELECT "ORIGIN_AIRPORT_ID" AS id, "ORIGIN" AS code, "ORIGIN_CITY_NAME" AS city,
         "ORIGIN_COUNTRY_NAME" AS country FROM seg
  UNION ALL
  SELECT "DEST_AIRPORT_ID", "DEST", "DEST_CITY_NAME", "DEST_COUNTRY_NAME" FROM seg;
COPY (SELECT CAST(id AS BIGINT) AS id, CAST(min(code) AS VARCHAR) AS code,
             CAST(min(city) AS VARCHAR) AS name, CAST(min(city) AS VARCHAR) AS city,
             CAST(min(country) AS VARCHAR) AS country,
             CAST(NULL AS DOUBLE) AS lat, CAST(NULL AS DOUBLE) AS lon
      FROM ends GROUP BY id ORDER BY id)
  TO '{(out / "nodes.parquet").as_posix()}';
COPY (SELECT CAST("ORIGIN_AIRPORT_ID" AS BIGINT) AS src,
             CAST("DEST_AIRPORT_ID" AS BIGINT) AS dst,
             CAST(count(DISTINCT "UNIQUE_CARRIER") AS INT) AS airlines,
             CAST(array_to_string(array_agg(DISTINCT "UNIQUE_CARRIER" ORDER BY
                  "UNIQUE_CARRIER"), ' ') AS VARCHAR) AS carriers,
             round(max("DISTANCE") * {MILE_KM}, 1) AS distance_km,
             CAST(sum("PASSENGERS") AS BIGINT) AS passengers,
             CAST(sum("SEATS") AS BIGINT) AS seats
      FROM seg GROUP BY 1, 2 ORDER BY 1, 2)
  TO '{(out / "edges.parquet").as_posix()}';
""",
    )
    for k in ("nodes", "edges"):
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
    a = ap.parse_args()
    raw = a.cache / "raw"
    if a.size == "sample":
        sample(raw, a.out or HERE / "sample", a.ursa)
    else:
        mid(raw, a.out or a.cache / "mid", a.ursa)
    return 0


if __name__ == "__main__":
    sys.exit(main())
