"""Build the tables every query reads, from files in SNAP's formats.

``--size mid`` reads SNAP's own files from ``<cache>/raw/`` (``fetch.py`` puts
them there) and writes ``<cache>/mid/``. ``--size sample`` first writes a
GENERATED network in the same formats (``generate.py``) and reads that, with
the same code, into the committed ``sample/``, because SNAP states no licence
that allows a redistributed sample.

What it writes, the same columns at every size. The two networks number the
same people differently, so an id in one says nothing about the other:

- ``nodes.parquet``: ``id``, ``department``: every member of the institution.
- ``edges.parquet``: ``src``, ``dst``: ``src`` sent ``dst`` at least one email.
  Self-emails are kept here, as in the source; ``setup.sql`` leaves them out.
- ``timed_nodes.parquet``: ``id``: the people in the timed network.
- ``timed.parquet``: ``src``, ``dst``, ``second``: one row per email and
  recipient, ``second`` counted from the first email.
- ``inside.parquet``: ``dept``, ``src``, ``dst``, ``second``: the emails inside
  each of four departments (SNAP's Dept1 to Dept4). SNAP numbers the people of
  each file from 0, so an id here is ``dept * 1000`` plus the file's.

    python3 usecases/email/prep.py --size sample [--ursa PATH]
    python3 usecases/email/prep.py --size mid [--cache DIR] [--raw DIR]

Standard library only, plus the ``ursa`` binary, which writes the Parquet.
"""

from __future__ import annotations

import argparse
import gzip
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent


def default_ursa() -> str:
    built = REPO / "target" / "release" / "ursa"
    return shutil.which("ursa") or (str(built) if built.exists() else "ursa")


def rows(raw: Path, name: str, columns: int) -> list[tuple[int, ...]]:
    path = raw / f"{name}.txt.gz"
    if not path.exists():
        sys.exit(f"prep.py: no {path}; run fetch.py first")
    with gzip.open(path, "rt", encoding="ascii") as f:
        out = [tuple(map(int, line.split())) for line in f if line[:1] not in "#\n"]
    if any(len(r) != columns for r in out):
        sys.exit(f"prep.py: {path} has a row without {columns} numbers")
    return out


def convert(raw: Path, out: Path, ursa: str) -> dict:
    """Read ``raw`` and write the Parquet files to ``out``."""
    labels = rows(raw, "email-Eu-core-department-labels", 2)
    links = rows(raw, "email-Eu-core", 2)
    timed = rows(raw, "email-Eu-core-temporal", 3)
    inside = [
        (d, d * 1000 + u, d * 1000 + v, t)
        for d in range(1, 5)
        for u, v, t in rows(raw, f"email-Eu-core-temporal-Dept{d}", 3)
    ]
    ids = {i for i, _ in labels}
    if len(ids) != len(labels) or any(u not in ids or v not in ids for u, v in links):
        sys.exit("prep.py: a person has no department, or two")
    people = sorted({n for u, v, _ in timed for n in (u, v)})
    tables = {
        "nodes": ("id,department", "id", labels),
        "edges": ("src,dst", "src, dst", links),
        "timed_nodes": ("id", "id", [(i,) for i in people]),
        "timed": ("src,dst,second", "second, src, dst", timed),
        "inside": ("dept,src,dst,second", "dept, second, src, dst", inside),
    }
    out.mkdir(parents=True, exist_ok=True)
    sql = ""
    with tempfile.TemporaryDirectory(prefix="email-") as tmp:
        for name, (columns, order, data) in tables.items():
            path = Path(tmp) / f"{name}.csv"
            lines = "\n".join(",".join(map(str, r)) for r in data)
            path.write_text(f"{columns}\n{lines}\n")
            casts = ", ".join(f"CAST({c} AS BIGINT) AS {c}" for c in columns.split(","))
            sql += (
                f"COPY (SELECT {casts} FROM '{path.as_posix()}' ORDER BY {order})"
                f" TO '{(out / name).as_posix()}.parquet';\n"
            )
        p = subprocess.run(
            [ursa, "--no-init", "--format", "csv", f"--command={sql}"],
            capture_output=True,
            text=True,
        )
        if p.returncode != 0:
            sys.exit(f"prep.py: ursa failed:\n{p.stderr.strip()}")
    return {
        "people": len(labels),
        "departments": len({d for _, d in labels}),
        "links": len(links),
        "self_emails": sum(u == v for u, v in links),
        "timed_people": len(people),
        "timed_emails": len(timed),
        "timed_repeated_rows": len(timed) - len(set(timed)),
        "timed_links": len({(u, v) for u, v, _ in timed}),
        "timed_self_emails": sum(u == v for u, v, _ in timed),
        "inside_emails": len(inside),
    }


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--size", choices=("sample", "mid"), required=True)
    ap.add_argument(
        "--cache",
        type=Path,
        default=Path(os.environ.get("URSA_USECASE_CACHE", "~/.cache/ursa-usecases")).expanduser()
        / "email",
        help="default ~/.cache/ursa-usecases/email",
    )
    ap.add_argument("--raw", type=Path, help="mid: read these files, not <cache>/raw")
    ap.add_argument("--ursa", default=default_ursa(), help="the ursa binary")
    a = ap.parse_args()
    if a.size == "mid":
        counts = convert(a.raw or a.cache / "raw", a.cache / "mid", a.ursa)
        print(f"wrote {a.cache / 'mid'}: {counts}")
        return 0
    out = HERE / "sample"
    with tempfile.TemporaryDirectory(prefix="email-raw-") as tmp:
        subprocess.run([sys.executable, str(HERE / "generate.py"), "--out", tmp], check=True)
        counts = convert(Path(tmp), out, a.ursa)
        shutil.copy(Path(tmp) / "truth.json", out / "truth.json")
    print(f"wrote {out}: {counts}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
