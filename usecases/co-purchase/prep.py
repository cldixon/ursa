"""Build the tables every query reads, from files in SNAP's formats.

``--size mid`` reads SNAP's own files from ``<cache>/raw/`` (``fetch.py``
puts them there) and writes ``<cache>/mid/``. ``--size sample`` first writes a
GENERATED network in the same formats (``generate.py``) and reads that, with
the same code, into the committed ``sample/``, because SNAP states no licence
that allows a redistributed sample.

What it writes, the same columns at every size:

- ``nodes.parquet``: one row per product in the catalogue (``amazon-meta``):
  ``id``, ``asin``, ``title``, ``department`` (SNAP's ``group``: Book, Music,
  ...), ``category`` (department and store shelf, see ``shelf``),
  ``salesrank``, ``reviews`` and ``rating``. A discontinued product has only
  its ``id`` and ``asin``. ``id`` is the catalogue's own number.
- ``edges.parquet``: ``src``, ``dst``: the product page of ``src`` lists
  ``dst`` under "customers who bought this also bought" (the catalogue's
  ``similar`` line, with ASINs turned into ids).
- ``snapshots.parquet``: ``snapshot`` (a date), ``src``, ``dst``: every link
  of every snapshot edge list found (``amazon0302`` to ``amazon0601``). Each
  file numbers its products from 0 on its own: these are not the catalogue's
  ids (``queries/12-snapshot-links.sql``).

Review lines hold customer ids. They are skipped, never parsed or written.

    python3 usecases/co-purchase/prep.py --size sample [--ursa PATH]
    python3 usecases/co-purchase/prep.py --size mid [--cache DIR] [--raw DIR]

Standard library only, plus the ``ursa`` binary, which writes the Parquet.
"""

from __future__ import annotations

import argparse
import gzip
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
SNAPSHOTS = {
    "amazon0302": "2003-03-02",
    "amazon0312": "2003-03-12",
    "amazon0505": "2003-05-05",
    "amazon0601": "2003-06-01",
}
# Nodes of a category path that hold shelves, and are not shelves themselves.
CONTAINERS = ("Subjects", "Styles", "Genres")
SEGMENT = re.compile(r"^(.*)\[\d+\]$")


def default_ursa() -> str:
    built = REPO / "target" / "release" / "ursa"
    return shutil.which("ursa") or (str(built) if built.exists() else "ursa")


def open_text(raw: Path, name: str):
    """``name`` or ``name.gz`` under ``raw`` as text, or None if neither is there."""
    for path, opener in ((raw / f"{name}.gz", gzip.open), (raw / name, open)):
        if path.exists():
            return opener(path, "rt", encoding="utf-8", errors="replace", newline="\n")
    return None


def shelf(group: str, paths: list[str]) -> str | None:
    """The store shelf of a product: ``Book / Travel``.

    A product has several category paths, such as
    ``|Books[283155]|Subjects[1000]|Travel[27]|Europe[..]``. The shelf is the
    name after the first ``Subjects``, ``Styles`` or ``Genres`` on the first
    path that has one; failing that, the second name of the first path that
    has two; failing that, the department alone. None without any path: 22,903
    products in the real file have none.
    """
    if not paths:
        return None
    split = []
    for p in paths:
        names = [m[1].strip() for s in p.strip().split("|") if (m := SEGMENT.match(s))]
        split.append([n for n in names if n])
    for names in split:
        for i, n in enumerate(names[:-1]):
            if n in CONTAINERS:
                return f"{group} / {names[i + 1]}"
    for names in split:
        if len(names) > 1:
            return f"{group} / {names[1]}"
    return group


def read_meta(f):
    """Yield one dict per product record of an ``amazon-meta`` file."""
    rec: dict | None = None
    for line in f:
        s = line.strip()
        if s.startswith("Id:"):
            if rec:
                yield rec
            rec = {"id": int(s[3:]), "paths": [], "similar": []}
        elif rec is None or not s:
            continue
        elif s.startswith("|"):
            rec["paths"].append(s)
        elif s.startswith("ASIN:"):
            rec["asin"] = s[5:].strip()
        elif s.startswith("title:"):
            rec["title"] = s[6:].strip()
        elif s.startswith("group:"):
            rec["group"] = s[6:].strip()
        elif s.startswith("salesrank:"):
            rec["salesrank"] = int(s[10:])
        elif s.startswith("similar:"):
            rec["similar"] = s[8:].split()[1:]
        elif s.startswith("reviews:"):
            m = re.match(r"reviews: total: (\d+) .*avg rating: ([\d.]+)", s)
            if m:
                rec["reviews"], rec["rating"] = int(m[1]), float(m[2])
        # Everything else (review lines with customer ids) is skipped.
    if rec:
        yield rec


def convert(raw: Path, out: Path, ursa: str) -> dict:
    """Read ``raw`` and write the three Parquet files to ``out``."""
    counts: dict[str, object] = {}
    out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="co-purchase-") as tmp:
        t = Path(tmp)
        ids: dict[str, int] = {}
        links: list[tuple[int, list[str]]] = []
        f = open_text(raw, "amazon-meta.txt")
        if f is None:
            sys.exit(f"prep.py: no amazon-meta.txt(.gz) in {raw}; run fetch.py first")
        bare = unshelved = several = 0
        with f, open(t / "nodes.ndjson", "w", encoding="utf-8") as o:
            # JSON, not CSV: most ASINs are digits, and a CSV reader would guess
            # a number and drop their leading zeros.
            for r in read_meta(f):
                ids[r["asin"]] = r["id"]
                links.append((r["id"], r["similar"]))
                group = r.get("group")
                bare += group is None
                if group:
                    unshelved += not r["paths"]
                    several += len({shelf(group, [p]) for p in r["paths"]}) > 1
                rank = r.get("salesrank", 0)
                row = {
                    "id": r["id"],
                    "asin": r["asin"],
                    "title": r.get("title"),
                    "department": group,
                    "category": shelf(group, r["paths"]) if group else None,
                    "salesrank": rank if rank > 0 else None,
                    "reviews": r.get("reviews"),
                    "rating": r.get("rating") if r.get("reviews") else None,
                }
                o.write(json.dumps(row) + "\n")
        outside = loops = kept = 0
        with open(t / "edges.csv", "w", newline="") as o:
            o.write("src,dst\n")
            for src, asins in links:
                for dst in dict.fromkeys(ids.get(x) for x in asins):
                    if dst == src:
                        loops += 1
                    elif dst is not None:
                        o.write(f"{src},{dst}\n")
                        kept += 1
                outside += sum(x not in ids for x in asins)
        counts |= {
            "products": len(links),
            "products_without_metadata": bare,
            "products_without_shelf": unshelved,
            "products_on_several_shelves": several,
            "links": kept,
            "links_outside_catalogue": outside,
            "self_links": loops,
        }
        with open(t / "snapshots.csv", "w", newline="") as o:
            o.write("snapshot,src,dst\n")
            for name, date in SNAPSHOTS.items():
                f = open_text(raw, f"{name}.txt")
                if f is None:
                    print(f"prep.py: no {name}.txt, skipped")
                    continue
                n, said = 0, None
                with f:
                    for line in f:
                        if line.startswith("#"):
                            m = re.search(r"Nodes:\s*(\d+)\s+Edges:\s*(\d+)", line)
                            said = int(m[2]) if m else said
                            continue
                        src, dst = line.split()
                        o.write(f"{date},{src},{dst}\n")
                        n += 1
                if said is not None and said != n:
                    sys.exit(f"prep.py: {name} has {n} links; its header says {said}")
                counts[f"{name}_links"] = n
        sql = f"""
        COPY (SELECT CAST(id AS BIGINT) AS id, CAST(asin AS VARCHAR) AS asin,
                     CAST(title AS VARCHAR) AS title, department, category,
                     CAST(salesrank AS BIGINT) AS salesrank,
                     CAST(reviews AS BIGINT) AS reviews, CAST(rating AS DOUBLE) AS rating
              FROM '{t.as_posix()}/nodes.ndjson' ORDER BY id)
          TO '{out.as_posix()}/nodes.parquet';
        COPY (SELECT CAST(src AS BIGINT) AS src, CAST(dst AS BIGINT) AS dst
              FROM '{t.as_posix()}/edges.csv' ORDER BY src, dst)
          TO '{out.as_posix()}/edges.parquet';
        COPY (SELECT CAST(snapshot AS DATE) AS snapshot, CAST(src AS BIGINT) AS src,
                     CAST(dst AS BIGINT) AS dst
              FROM '{t.as_posix()}/snapshots.csv' ORDER BY snapshot, src, dst)
          TO '{out.as_posix()}/snapshots.parquet';"""
        p = subprocess.run(
            [ursa, "--no-init", "--format", "csv", f"--command={sql}"],
            capture_output=True,
            text=True,
        )
        if p.returncode != 0:
            sys.exit(f"prep.py: ursa failed:\n{p.stderr.strip()}")
    return counts


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--size", choices=("sample", "mid"), required=True)
    ap.add_argument(
        "--cache",
        type=Path,
        default=Path(os.environ.get("URSA_USECASE_CACHE", "~/.cache/ursa-usecases")).expanduser()
        / "co-purchase",
        help="default ~/.cache/ursa-usecases/co-purchase",
    )
    ap.add_argument("--raw", type=Path, help="mid: read these files, not <cache>/raw")
    ap.add_argument("--ursa", default=default_ursa(), help="the ursa binary")
    a = ap.parse_args()
    if a.size == "mid":
        counts = convert(a.raw or a.cache / "raw", a.cache / "mid", a.ursa)
        print(f"wrote {a.cache / 'mid'}: {counts}")
        return 0
    out = HERE / "sample"
    with tempfile.TemporaryDirectory(prefix="co-purchase-raw-") as tmp:
        subprocess.run([sys.executable, str(HERE / "generate.py"), "--out", tmp], check=True)
        counts = convert(Path(tmp), out, a.ursa)
        for name in ("truth.csv", "truth.json"):
            shutil.copy(Path(tmp) / name, out / name)
    print(f"wrote {out}: {counts}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
