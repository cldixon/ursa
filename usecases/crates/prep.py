"""Build the crate graph from the crates.io index and the RustSec advisory
database: ``--size mid`` writes all of crates.io to ``<cache>/mid/``;
``--size sample`` writes the committed ``sample/`` (the most depended-on
crates, by PageRank on ``mid``, and the edges among them), with a
``PROVENANCE.md``. Every size has the same files and columns.

What it writes:

- ``nodes.parquet``: one row per crate (``id``, ``name``, ``version``, the
  latest release, ``versions``, ``published``, ``first_published``, and from
  the database dump, if ``fetch.py --dump`` got it, ``downloads``, ``owners``
  and ``team_owners``; NULL without it).
- ``edges.parquet``: one row per dependent and dependency (``src`` depends on
  ``dst``), from the dependent's latest release: ``req`` (the requirement as
  written), ``resolved`` (the newest release of ``dst`` that meets it),
  ``kind`` (``normal`` or ``build``), ``optional``, ``target``.
- ``advisories.parquet``: one row per RustSec advisory on a crates.io crate
  (``advisory``, ``crate``, ``package``, ``date``, ``kind``, ``title``,
  ``cvss``, ``aliases``, ``withdrawn``, ``patched``, ``latest_affected``).
- ``exposures.parquet``: one row per advisory and edge whose ``resolved``
  version the advisory affects (``advisory``, ``src``, ``dst``, ``resolved``,
  ``fix_exists``: whether any live release is not affected).

Resolution is "fresh": what ``cargo`` would pick today with no lockfile, the
newest release that meets the requirement, not yanked, not a pre-release
unless the requirement names one. The README says what that simplifies.

The Python here reads the index and does the version arithmetic; ``ursa``
writes the Parquet files and picks the sample.

Usage::

    python3 usecases/crates/prep.py --size mid [--cache DIR] [--ursa PATH]
    python3 usecases/crates/prep.py --size sample [--cache DIR] [--top 3000]

Standard library only (Python 3.11 or later), plus the ``ursa`` binary.
"""

from __future__ import annotations

import argparse
import csv
import json
import os
import re
import shutil
import subprocess
import sys
import time
from collections import Counter
from pathlib import Path

import tomllib

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
sys.path.insert(0, str(HERE))

from semver_req import matches, parse_req, parse_version  # noqa: E402


def default_ursa() -> str:
    built = REPO / "target" / "release" / "ursa"
    return shutil.which("ursa") or (str(built) if built.exists() else "ursa")


def run_ursa(ursa: str, sql: str) -> str:
    p = subprocess.run(
        [ursa, "--no-init", "--format", "csv", f"--command={sql}"],
        capture_output=True,
        text=True,
    )
    if p.returncode != 0:
        sys.exit(f"prep.py: ursa failed:\n{p.stderr.strip()}\n--- SQL ---\n{sql}")
    return p.stdout


# --- the index ---------------------------------------------------------------


def index_files(root: Path):
    for dirpath, dirnames, filenames in os.walk(root):
        dirnames[:] = [d for d in dirnames if not d.startswith(".")]
        if dirpath == str(root):
            filenames = [f for f in filenames if f not in ("config.json", "README.md")]
        for f in filenames:
            yield Path(dirpath) / f


def read_index(root: Path) -> dict[str, dict]:
    """Every crate, keyed by name: ``releases``, a list of ``(key, vers,
    yanked)`` sorted by version; ``latest``, the release ``cargo add`` would
    pick (with its ``deps`` and ``pubtime``), or None if every release is
    yanked; ``first_published``. Only the latest release's dependencies are
    kept, which keeps all of crates.io within a few GB."""
    crates: dict[str, dict] = {}
    bad = 0
    for path in index_files(root):
        rows = []
        for line in path.read_text(encoding="utf-8").splitlines():
            if not line.strip():
                continue
            r = json.loads(line)
            key = parse_version(r["vers"])
            if key is None:
                bad += 1
                continue
            rows.append((key, r))
        if not rows:
            continue
        rows.sort(key=lambda kr: kr[0])
        live = [kr for kr in rows if not kr[1].get("yanked", False)]
        stable = [kr for kr in live if not kr[0][4]]
        pick = (stable or live or [None])[-1]
        pubs = [r["pubtime"] for _, r in rows if r.get("pubtime")]
        crates[rows[0][1]["name"]] = {
            "releases": [(k, r["vers"], r.get("yanked", False)) for k, r in rows],
            "latest": None
            if pick is None
            else {
                "vers": pick[1]["vers"],
                "key": pick[0],
                "pubtime": pick[1].get("pubtime"),
                "deps": pick[1].get("deps", []),
            },
            "first_published": min(pubs) if pubs else None,
        }
    if bad:
        print(f"skipped {bad} releases whose version does not parse", file=sys.stderr)
    return crates


def resolve(releases: list[tuple], req: tuple) -> tuple | None:
    """The newest release, not yanked, that meets ``req``: ``(key, vers, yanked)``."""
    for r in reversed(releases):
        if not r[2] and matches(req, r[0]):
            return r
    return None


# --- advisories --------------------------------------------------------------

_TOML_BLOCK = re.compile(r"```toml\s*\n(.*?)\n```", re.S)
_TITLE = re.compile(r"^#\s+(.+)$", re.M)


def read_advisories(root: Path) -> list[dict]:
    out = []
    for path in sorted((root / "crates").glob("*/*.md")):
        text = path.read_text(encoding="utf-8")
        m = _TOML_BLOCK.search(text)
        if not m:
            continue
        meta = tomllib.loads(m[1])
        adv = meta["advisory"]
        rest = text[m.end() :]
        t = _TITLE.search(rest)
        versions = meta.get("versions", {})
        out.append(
            {
                "advisory": adv["id"],
                "package": adv["package"],
                "date": str(adv["date"]),
                "kind": adv.get("informational") or "vulnerability",
                "title": t[1].strip() if t else None,
                "cvss": adv.get("cvss"),
                "aliases": ", ".join(adv.get("aliases", [])) or None,
                "withdrawn": "withdrawn" in adv,
                "patched": ", ".join(versions.get("patched", [])) or None,
                "_ranges": [
                    parse_req(r)
                    for r in versions.get("patched", []) + versions.get("unaffected", [])
                ],
            }
        )
    return out


def affected(adv: dict, key: tuple) -> bool:
    return not any(r is not None and matches(r, key) for r in adv["_ranges"])


# --- the database dump (optional) -------------------------------------------


def read_dump(root: Path) -> dict[str, dict] | None:
    """Downloads and owner counts per crate name from the crates.io database
    dump, if ``fetch.py --dump`` put it under ``root``; else None. Only counts
    are kept: who the owners are never leaves this function."""
    dirs = sorted(d for d in root.glob("*/data") if (d / "crates.csv").exists())
    if not dirs:
        return None
    data = dirs[-1]
    csv.field_size_limit(1 << 30)
    names: dict[str, str] = {}
    with open(data / "crates.csv", newline="", encoding="utf-8") as f:
        for row in csv.DictReader(f):
            names[row["id"]] = row["name"]
    out = {n: {"downloads": 0, "owners": 0, "team_owners": 0} for n in names.values()}
    with open(data / "crate_downloads.csv", newline="", encoding="utf-8") as f:
        for row in csv.DictReader(f):
            if row["crate_id"] in names:
                out[names[row["crate_id"]]]["downloads"] = int(row["downloads"])
    with open(data / "crate_owners.csv", newline="", encoding="utf-8") as f:
        for row in csv.DictReader(f):
            if row["crate_id"] in names:
                o = out[names[row["crate_id"]]]
                o["owners"] += 1
                o["team_owners"] += row["owner_kind"] == "1"
    print(f"read the database dump in {data.parent.name}: {len(out):,} crates", flush=True)
    return out


NO_DUMP = {"downloads": None, "owners": None, "team_owners": None}

# --- mid ---------------------------------------------------------------------


def build_mid(raw: Path, out: Path, ursa: str) -> None:
    t0 = time.time()
    crates = read_index(raw / "crates.io-index")
    dump = read_dump(raw / "db-dump")
    print(f"read {len(crates):,} crates in {time.time() - t0:.0f}s", flush=True)
    names = sorted(crates)
    ids = {n: i for i, n in enumerate(names)}
    advisories = read_advisories(raw / "advisory-db")
    by_crate: dict[str, list[dict]] = {}
    for a in advisories:
        if not a["withdrawn"] and a["package"] in crates:
            by_crate.setdefault(a["package"], []).append(a)

    tmp = out / "_json"
    tmp.mkdir(parents=True, exist_ok=True)
    counts: Counter = Counter()
    with (
        open(tmp / "nodes.jsonl", "w") as fn,
        open(tmp / "edges.jsonl", "w") as fe,
        open(tmp / "exposures.jsonl", "w") as fx,
    ):
        for name in names:
            c = crates[name]
            last = c["latest"]
            fn.write(
                json.dumps(
                    {
                        "id": ids[name],
                        "name": name,
                        "version": last["vers"] if last else None,
                        "versions": sum(not r[2] for r in c["releases"]),
                        "published": last["pubtime"] if last else None,
                        "first_published": c["first_published"],
                        **((dump or {}).get(name) or NO_DUMP),
                    }
                )
                + "\n"
            )
            if last is None:
                counts["crates with every release yanked"] += 1
                continue
            # One edge per dependency: of several rows for the same crate (a
            # normal and a build dependency, or one per target), keep the
            # strongest: required over optional, normal over build, any
            # target over a specific one.
            best: dict[str, dict] = {}
            for d in last["deps"]:
                if d.get("kind", "normal") == "dev":
                    counts["dev dependencies (left out)"] += 1
                    continue
                if d.get("registry"):
                    counts["dependencies on another registry (left out)"] += 1
                    continue
                dep = d.get("package") or d["name"]
                if dep not in crates:
                    counts["dependencies on a crate not in the index (left out)"] += 1
                    continue
                if dep == name:
                    counts["self-dependencies (left out)"] += 1
                    continue
                rank = (
                    bool(d.get("optional")),
                    d.get("kind", "normal") != "normal",
                    d.get("target") is not None,
                )
                if dep not in best or rank < best[dep]["_rank"]:
                    best[dep] = {**d, "_rank": rank, "_dep": dep}
            for dep, d in sorted(best.items()):
                req = parse_req(d["req"])
                if req is None:
                    counts["requirements that do not parse (resolved NULL)"] += 1
                hit = resolve(crates[dep]["releases"], req) if req is not None else None
                if req is not None and hit is None:
                    counts["requirements no live release meets (resolved NULL)"] += 1
                fe.write(
                    json.dumps(
                        {
                            "src": ids[name],
                            "dst": ids[dep],
                            "req": d["req"],
                            "resolved": hit[1] if hit else None,
                            "kind": d.get("kind", "normal"),
                            "optional": bool(d.get("optional")),
                            "target": d.get("target"),
                        }
                    )
                    + "\n"
                )
                counts["edges"] += 1
                if hit is None:
                    continue
                for a in by_crate.get(dep, []):
                    if not affected(a, hit[0]):
                        continue
                    live = [r for r in crates[dep]["releases"] if not r[2]]
                    fx.write(
                        json.dumps(
                            {
                                "advisory": a["advisory"],
                                "src": ids[name],
                                "dst": ids[dep],
                                "resolved": hit[1],
                                "fix_exists": any(not affected(a, r[0]) for r in live),
                            }
                        )
                        + "\n"
                    )
                    counts["exposures"] += 1
    with open(tmp / "advisories.jsonl", "w") as fa:
        for a in advisories:
            if a["package"] not in crates:
                counts["advisories on crates not in the index (left out)"] += 1
                continue
            last = crates[a["package"]]["latest"]
            row = {k: v for k, v in a.items() if not k.startswith("_")}
            row["crate"] = ids[a["package"]]
            row["latest_affected"] = (
                None if last is None or a["withdrawn"] else affected(a, last["key"])
            )
            fa.write(json.dumps(row) + "\n")
            counts["advisories"] += 1
    print(f"wrote JSON in {time.time() - t0:.0f}s: {dict(counts)}", flush=True)
    sql = MID_SQL.format(tmp=tmp.as_posix(), out=out.as_posix())
    print(run_ursa(ursa, sql).strip())
    (out / "counts.json").write_text(json.dumps(dict(sorted(counts.items())), indent=2) + "\n")
    shutil.rmtree(tmp)


MID_SQL = """
COPY (SELECT CAST(id AS BIGINT) AS id, CAST(name AS VARCHAR) AS name,
             CAST(version AS VARCHAR) AS version, CAST(versions AS BIGINT) AS versions,
             CAST(published AS TIMESTAMP) AS published,
             CAST(first_published AS TIMESTAMP) AS first_published,
             CAST(downloads AS BIGINT) AS downloads, CAST(owners AS BIGINT) AS owners,
             CAST(team_owners AS BIGINT) AS team_owners
      FROM read_json('{tmp}/nodes.jsonl') ORDER BY id)
  TO '{out}/nodes.parquet';
COPY (SELECT CAST(src AS BIGINT) AS src, CAST(dst AS BIGINT) AS dst,
             CAST(req AS VARCHAR) AS req, CAST(resolved AS VARCHAR) AS resolved,
             CAST(kind AS VARCHAR) AS kind, CAST(optional AS BOOLEAN) AS optional,
             CAST(target AS VARCHAR) AS target
      FROM read_json('{tmp}/edges.jsonl') ORDER BY src, dst)
  TO '{out}/edges.parquet';
COPY (SELECT CAST(advisory AS VARCHAR) AS advisory, CAST(crate AS BIGINT) AS crate,
             CAST(package AS VARCHAR) AS package, CAST(date AS DATE) AS date,
             CAST(kind AS VARCHAR) AS kind, CAST(title AS VARCHAR) AS title,
             CAST(cvss AS VARCHAR) AS cvss, CAST(aliases AS VARCHAR) AS aliases,
             CAST(withdrawn AS BOOLEAN) AS withdrawn, CAST(patched AS VARCHAR) AS patched,
             CAST(latest_affected AS BOOLEAN) AS latest_affected
      FROM read_json('{tmp}/advisories.jsonl') ORDER BY advisory)
  TO '{out}/advisories.parquet';
COPY (SELECT CAST(advisory AS VARCHAR) AS advisory, CAST(src AS BIGINT) AS src,
             CAST(dst AS BIGINT) AS dst, CAST(resolved AS VARCHAR) AS resolved,
             CAST(fix_exists AS BOOLEAN) AS fix_exists
      FROM read_json('{tmp}/exposures.jsonl') ORDER BY advisory, src, dst)
  TO '{out}/exposures.parquet';
SELECT (SELECT count(*) FROM '{out}/nodes.parquet') AS crates,
       (SELECT count(*) FROM '{out}/edges.parquet') AS edges,
       (SELECT count(*) FROM '{out}/advisories.parquet') AS advisories,
       (SELECT count(*) FROM '{out}/exposures.parquet') AS exposures;
"""

# --- sample ------------------------------------------------------------------

# The sample: the `top` crates by PageRank on all of crates.io (rank flows
# from a crate to its dependencies, so these are the most depended-on), with
# the edges, advisories and exposures among them. Ids are kept from `mid`.
SAMPLE_SQL = """
CREATE VIEW mid_nodes AS FROM '{mid}/nodes.parquet';
CREATE VIEW mid_edges AS FROM '{mid}/edges.parquet';
CREATE PROPERTY GRAPH mid_deps
  VERTEX TABLES (mid_nodes)
  EDGE TABLES (mid_edges SOURCE KEY (src) REFERENCES mid_nodes (id)
                         DESTINATION KEY (dst) REFERENCES mid_nodes (id));
CREATE TABLE keep AS
  SELECT p.id FROM pagerank(mid_deps, direction => 'out', tol => 1e-12, max_iter => 1000) p
  JOIN mid_nodes n ON n.id = p.id
  ORDER BY p.pagerank DESC, n.name LIMIT {top};
COPY (SELECT * FROM mid_nodes WHERE id IN (SELECT id FROM keep) ORDER BY id)
  TO '{out}/nodes.parquet';
COPY (SELECT * FROM mid_edges
      WHERE src IN (SELECT id FROM keep) AND dst IN (SELECT id FROM keep)
      ORDER BY src, dst)
  TO '{out}/edges.parquet';
COPY (SELECT * FROM '{mid}/advisories.parquet'
      WHERE crate IN (SELECT id FROM keep) ORDER BY advisory)
  TO '{out}/advisories.parquet';
COPY (SELECT * FROM '{mid}/exposures.parquet'
      WHERE src IN (SELECT id FROM keep) AND dst IN (SELECT id FROM keep)
      ORDER BY advisory, src, dst)
  TO '{out}/exposures.parquet';
SELECT (SELECT count(*) FROM '{out}/nodes.parquet') AS crates,
       (SELECT count(*) FROM '{out}/edges.parquet') AS edges,
       (SELECT count(*) FROM '{out}/advisories.parquet') AS advisories,
       (SELECT count(*) FROM '{out}/exposures.parquet') AS exposures;
"""

PROVENANCE = """# Provenance

- Sources, from `usecase.toml`:
{sources}
- Built by `prep.py --size sample --top {top}` from the `mid` size (all of
  crates.io, {mid_crates} crates and {mid_edges} dependency edges): the {top}
  crates with the highest PageRank on that graph (rank flows from a crate to
  its dependencies, so these are the most depended-on crates), the
  dependency edges among them, the RustSec advisories on them, and the
  exposures among them. Ids are the `mid` ids.
- {crates} crates, {edges} edges, {advisories} advisories, {exposures} exposures.
- Edges come from each crate's latest release (newest not yanked, not a
  pre-release): normal and build dependencies, optional ones included
  (`optional`), dev dependencies left out. On `mid`, `prep.py` left out:
{left_out}
- Licences: the RustSec advisory database is CC0 1.0. The crates.io index
  states no licence; it is the public metadata `cargo` downloads to resolve
  dependencies (crate names, versions and requirements). The sample holds
  names, versions, requirements, publish times, downloads and owner counts
  only: no people (owner names and ids are never read past the count).
"""


def build_sample(mid: Path, out: Path, ursa: str, top: int) -> None:
    if not (mid / "nodes.parquet").exists():
        sys.exit(f"prep.py: {mid} has no nodes.parquet; run prep.py --size mid first")
    out.mkdir(parents=True, exist_ok=True)
    sql = SAMPLE_SQL.format(mid=mid.as_posix(), out=out.resolve().as_posix(), top=top)
    crates, edges, advisories, exposures = run_ursa(ursa, sql).strip().splitlines()[-1].split(",")
    mid_counts = (
        run_ursa(
            ursa,
            f"SELECT (SELECT count(*) FROM '{mid}/nodes.parquet') AS crates, "
            f"(SELECT count(*) FROM '{mid}/edges.parquet') AS edges",
        )
        .strip()
        .splitlines()[-1]
        .split(",")
    )
    left = json.loads((mid / "counts.json").read_text())
    with open(HERE / "usecase.toml", "rb") as f:
        spec = tomllib.load(f)
    sources = "\n".join(
        f"  - {s['name']}: {s['git']} at `{s['commit']}` ({s['snapshot']})"
        if "git" in s
        else f"  - {s['name']}: {s['url']} ({s['snapshot']}; download and owner counts only)"
        for s in spec["sources"]
    )

    (out / "PROVENANCE.md").write_text(
        PROVENANCE.format(
            sources=sources,
            top=top,
            mid_crates=f"{int(mid_counts[0]):,}",
            mid_edges=f"{int(mid_counts[1]):,}",
            crates=f"{int(crates):,}",
            edges=f"{int(edges):,}",
            advisories=f"{int(advisories):,}",
            exposures=f"{int(exposures):,}",
            left_out="\n".join(
                f"  - {k}: {v:,}" for k, v in left.items() if "left out" in k or "NULL" in k
            ),
        )
    )
    print(
        f"wrote {out}: {crates} crates, {edges} edges, "
        f"{advisories} advisories, {exposures} exposures"
    )


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--size", choices=["sample", "mid"], required=True)
    ap.add_argument(
        "--cache",
        type=Path,
        default=Path(os.environ.get("URSA_USECASE_CACHE", "~/.cache/ursa-usecases")).expanduser()
        / "crates",
    )
    ap.add_argument("--ursa", default=default_ursa())
    ap.add_argument("--top", type=int, default=3000, help="sample: how many crates (default 3000)")
    a = ap.parse_args()
    if a.size == "mid":
        out = a.cache / "mid"
        out.mkdir(parents=True, exist_ok=True)
        build_mid(a.cache / "raw", out, a.ursa)
    else:
        build_sample(a.cache / "mid", HERE / "sample", a.ursa, a.top)
    return 0


if __name__ == "__main__":
    sys.exit(main())
