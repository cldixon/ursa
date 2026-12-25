"""Turn the two Bluesky follow files into the tables every query reads.

It reads ``deidentified_follows_edgelist.parquet`` and
``deidentified_nodes.csv.gz``, the layout ``benchmarks/bluesky_cloud`` reads,
from ``<cache>/raw`` or ``--raw`` (a directory). ``--size sample`` first writes
a GENERATED pair in that format (``generate.py``) and reads it with the same
code. The sizes are the dated cuts of ``benchmarks/compare`` (``usecase.toml``).

What it writes to ``<cache>/<size>/``, the same columns at every size:

- ``edges.parquet``: ``src``, ``dst``, ``followed``: one row per pair, sorted,
  with the first date of a follow that the file repeats. An account following
  itself is left out. Without the date these are the rows
  ``benchmarks/compare/prep.py`` writes for the same cut.
- ``nodes.parquet``: ``id``, ``created``, ``active``, ``status``: the accounts
  at either end of a kept follow. (The benchmark keeps all 39.65M users.)
- ``cuts.parquet``: ``cut``, a date: the graph at a cut is the follows before it.
- ``interactions.parquet``, only when there is any (``--interactions``, a
  Parquet file or directory from ``collect_jetstream.py``): ``src``, ``dst``,
  ``kind``, ``at``. Its ids are its own and match nothing in the follow files.

    python3 usecases/bluesky/prep.py --size sample [--ursa PATH]
    python3 usecases/bluesky/prep.py --size bsky-5m [--cache DIR] [--raw DIR]

Standard library only, plus the ``ursa`` binary, which writes the Parquet.
"""

from __future__ import annotations

import argparse
import csv
import io
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

import tomllib

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
FOLLOWS = "deidentified_follows_edgelist.parquet"
NODES = "deidentified_nodes.csv.gz"
ALIASES = {"mid": "bsky-5m"}


def default_ursa() -> str:
    built = REPO / "target" / "release" / "ursa"
    return shutil.which("ursa") or (str(built) if built.exists() else "ursa")


def run(ursa: str, sql: str) -> list[list[str]]:
    """Run ``sql`` in one process; the rows of its last result, header first."""
    p = subprocess.run(
        [ursa, "--no-init", "--quiet", "--format", "csv", f"--command={sql}"],
        capture_output=True,
        text=True,
    )
    if p.returncode != 0:
        sys.exit(f"prep.py: ursa failed:\n{p.stderr.strip()}")
    return list(csv.reader(io.StringIO(p.stdout)))


def convert(raw: Path, out: Path, size: dict, ursa: str, interactions: Path | None) -> dict:
    for name in (FOLLOWS, NODES):
        if not (raw / name).exists():
            sys.exit(f"prep.py: {raw / name} not found; README.md says where the data comes from")
    out.mkdir(parents=True, exist_ok=True)
    o, r = out.as_posix(), raw.as_posix()
    before = f"AND date_followed < DATE '{size['before']}'" if size.get("before") else ""
    run(
        ursa,
        f"""COPY (SELECT "from" AS src, "to" AS dst, min(date_followed) AS followed
              FROM '{r}/{FOLLOWS}' WHERE "from" <> "to" {before}
              GROUP BY "from", "to" ORDER BY src, dst)
            TO '{o}/edges.parquet';""",
    )
    run(
        ursa,
        f"""COPY (SELECT e.id, u."date-created" AS created, u.active, u.status
              FROM (SELECT src AS id FROM '{o}/edges.parquet'
                    UNION SELECT dst FROM '{o}/edges.parquet') e
              LEFT JOIN read_csv('{r}/{NODES}') u ON u.id = e.id ORDER BY e.id)
            TO '{o}/nodes.parquet';""",
    )
    cuts = ", ".join(f"(DATE '{c}')" for c in size["cuts"])
    run(ursa, f"COPY (SELECT column1 AS cut FROM (VALUES {cuts})) TO '{o}/cuts.parquet';")
    target = out / "interactions.parquet"
    target.unlink(missing_ok=True)
    if interactions:
        # A collection's directory also holds its state.json.
        rows = interactions / "*.parquet" if interactions.is_dir() else interactions
        run(
            ursa,
            f"""COPY (SELECT CAST(src AS BIGINT) AS src, CAST(dst AS BIGINT) AS dst, kind,
                         CAST("at" AS TIMESTAMP) AS "at"
                  FROM '{rows.as_posix()}' ORDER BY src, dst, kind, "at")
                TO '{target.as_posix()}';""",
        )
    counts = {}
    for key, name in (("edges", "edges"), ("nodes", "nodes")):
        counts[key] = int(run(ursa, f"SELECT count(*) AS n FROM '{o}/{name}.parquet'")[1][0])
        want = size.get(key)
        if want and want != counts[key]:
            (out / "edges.parquet").unlink()  # so that no run uses it
            sys.exit(f"prep.py: {counts[key]:,} {key}; usecase.toml says this cut has {want:,}")
    return counts


def main() -> int:
    with open(HERE / "usecase.toml", "rb") as f:
        sizes = tomllib.load(f)["sizes"]
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--size", choices=(*sizes, *ALIASES), required=True)
    ap.add_argument(
        "--cache",
        type=Path,
        default=Path(os.environ.get("URSA_USECASE_CACHE", "~/.cache/ursa-usecases")).expanduser()
        / "bluesky",
        help="default ~/.cache/ursa-usecases/bluesky",
    )
    ap.add_argument("--raw", type=Path, help="the directory with the two files (<cache>/raw)")
    ap.add_argument("--interactions", type=Path, help="Parquet from collect_jetstream.py")
    ap.add_argument("--ursa", default=default_ursa(), help="the ursa binary")
    a = ap.parse_args()
    name = ALIASES.get(a.size, a.size)
    if name != "sample":
        out = a.cache / name
        counts = convert(a.raw or a.cache / "raw", out, sizes[name], a.ursa, a.interactions)
        print(f"wrote {out}: {counts}")
        return 0
    out = HERE / "sample"
    with tempfile.TemporaryDirectory(prefix="bluesky-raw-") as tmp:
        subprocess.run(
            [
                *(sys.executable, str(HERE / "generate.py"), "--interactions"),
                *("--out", tmp, "--ursa", a.ursa),
            ],
            check=True,
        )
        raw = Path(tmp)
        counts = convert(raw, out, sizes["sample"], a.ursa, raw / "interactions.csv")
        truth = json.loads((raw / "truth.json").read_text())
        (out / "truth.json").write_text(json.dumps(truth) + "\n")
    print(f"wrote {out}: {counts}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
