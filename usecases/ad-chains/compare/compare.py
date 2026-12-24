"""Ursa, DuckDB and NetworkX on the AD questions, each answer checked against
Ursa's.

Every cell (engine x question) is its own process with a time limit, so its
time is its own and a failure is recorded, not dropped. ``ursa`` is measured
end to end (file to answer) by the shared runner; the DuckDB and NetworkX
cells are this same script with ``--cell``, which times ingest and the kernel
apart and leaves imports outside the clock.

The questions, all on ``{data}``'s tables as ``prep.py`` wrote them:

- ``in_force``: every AD in force, with how many ADs stand behind it and how
  many steps back the furthest is (queries 01 and 02, whole).
- ``history``: the ADs behind the one with the most history, with the steps
  to each (query 03).
- ``exposure``: every (aircraft, AD in force) pair of the largest operator
  (query 05).
- ``longest_chain``: the number of steps in the longest chain (query 08).
- ``groups``: the connected groups of ADs that share models (query 09).
- ``families``: communities of the same graph, weighted. Ursa: Leiden;
  NetworkX: Louvain; DuckDB: ``unsupported``.

Checks: the same rows and numbers for the first four, the same partition for
``groups``, and for ``families`` a modularity no more than 0.02 from Ursa's.

Usage::

    python compare.py --out /tmp/ad-chains-cmp --python .venv/bin/python \\
        [--data usecases/ad-chains/sample] [--ursa PATH] [--timeout 600] [--skip families]

Needs ``duckdb``, ``networkx`` and ``pyarrow`` in ``--python`` (the versions
pinned in ``usecase.toml``); this script needs ``networkx`` and ``pyarrow``
too, for modularity.
"""

from __future__ import annotations

import argparse
import csv
import io
import json
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
USECASE = HERE.parent
sys.path.insert(0, str(USECASE.parent / "_runner"))

from ursa_runner import gb, host_info, host_name, run_ursa  # noqa: E402

# Every answer is a list of (key, value) rows, compared as a dict.
URSA_SQL = {
    "in_force": """
SELECT f.id, count(h.id) || '/' || coalesce(max(h.distance), 0)
FROM in_force f LEFT JOIN hop(chains, seeds => (SELECT id FROM in_force), steps => 1000) h
  ON h.seed = f.id
GROUP BY f.id""",
    "history": """
WITH newest_ad AS (SELECT id FROM chosen_ad)
SELECT ad, steps_back FROM GRAPH_TABLE (chains
  MATCH p = ANY SHORTEST (newest WHERE newest.id IN (SELECT id FROM newest_ad))
            -[s:supersedes]->{1,}(older)
  COLUMNS (older.id AS ad, path_length(p) AS steps_back))""",
    "exposure": """
SELECT x.aircraft || ' ' || f.id, 1
FROM GRAPH_TABLE (fleet
  MATCH (o:operator)<-[:operated_by]-(a:aircraft)-[:registered_as]->(m:model)<-[:applies_to]-(d:ad)
  COLUMNS (o.id AS operator, a.id AS aircraft, d.id AS ad)) x
JOIN chosen_operator c ON c.id = x.operator
JOIN in_force f ON f.id = x.ad""",
    "longest_chain": "SELECT 'steps', count(*) FROM longest_path(chains)",
    "groups": "SELECT id, connected_components FROM connected_components(related)",
    "families": "SELECT id, leiden FROM leiden(related, weight => weight, seed => 1)",
}
QUESTIONS = tuple(URSA_SQL)
ENGINES = ("duckdb", "networkx")
UNSUPPORTED = {("duckdb", "families")}
MODULARITY_GAP = 0.02

DUCKDB_BEHIND = """
WITH RECURSIVE behind(seed, id, steps) USING KEY (seed, id) AS (
  SELECT f.id, s.dst, 1 FROM in_force f JOIN supersedes s ON s.src = f.id
  UNION
  SELECT b.seed, s.dst, b.steps + 1 FROM behind b JOIN supersedes s ON s.src = b.id
  LEFT JOIN recurring.behind seen ON seen.seed = b.seed AND seen.id = s.dst
  WHERE seen.id IS NULL OR seen.steps > b.steps + 1)"""
DUCKDB_SQL = {
    "in_force": DUCKDB_BEHIND
    + """
SELECT f.id, count(b.id) || '/' || coalesce(max(b.steps), 0)
FROM in_force f LEFT JOIN behind b ON b.seed = f.id GROUP BY f.id""",
    "history": DUCKDB_BEHIND
    + """
SELECT id, steps FROM behind WHERE seed = (
  SELECT seed FROM behind GROUP BY seed ORDER BY count(*) DESC, seed LIMIT 1)""",
    "exposure": """
SELECT DISTINCT o.src || ' ' || f.id, 1
FROM operated_by o
JOIN registered_as r ON r.src = o.src
JOIN applies_to t ON t.dst = r.dst
JOIN in_force f ON f.id = t.src
WHERE o.dst = (SELECT dst FROM operated_by GROUP BY dst ORDER BY count(*) DESC, dst LIMIT 1)""",
    "longest_chain": """
WITH RECURSIVE walk(id, steps) AS (
  SELECT src, 0 FROM supersedes WHERE src NOT IN (SELECT dst FROM supersedes)
  UNION
  SELECT s.dst, w.steps + 1 FROM walk w JOIN supersedes s ON s.src = w.id)
SELECT 'steps', max(steps) FROM walk""",
    # The smallest AD number each AD can reach, passed on through shared models.
    "groups": """
WITH RECURSIVE pairs AS (
  SELECT DISTINCT a.src AS x, b.src AS y FROM applies_to a JOIN applies_to b ON a.dst = b.dst
  WHERE a.src <> b.src
), low(id, label) USING KEY (id) AS (
  SELECT DISTINCT x, x FROM pairs
  UNION
  SELECT p.y, min(low.label) FROM low JOIN pairs p ON p.x = low.id
  JOIN recurring.low seen ON seen.id = p.y
  WHERE low.label < seen.label GROUP BY p.y)
SELECT id, label FROM low""",
}


def columns(data: Path, table: str, *names: str) -> list[tuple]:
    import pyarrow.parquet as pq

    t = pq.read_table(data / f"{table}.parquet", columns=list(names)).to_pydict()
    return list(zip(*(t[n] for n in names), strict=True))


def related_graph(data: Path):
    """ADs joined when they share a model, weighted by Jaccard similarity."""
    import networkx as nx

    pairs = columns(data, "applies_to", "src", "dst")
    b = nx.Graph()
    ads = {f"ad {a}" for a, _ in pairs}
    b.add_edges_from((f"ad {a}", f"model {m}") for a, m in pairs)
    g = nx.bipartite.overlap_weighted_projected_graph(b, ads, jaccard=True)
    g.remove_nodes_from([n for n in g if g.degree(n) == 0])
    return nx.relabel_nodes(g, {n: n[3:] for n in g})


def nx_answer(question: str, data: Path) -> tuple[float, dict]:
    """The answer, and the clock when the graph was built and the kernel began."""
    import networkx as nx

    if question in ("groups", "families"):
        g = related_graph(data)
        t1 = time.perf_counter()
        if question == "groups":
            groups = nx.connected_components(g)
        else:
            groups = nx.community.louvain_communities(g, weight="weight", seed=1)
        return t1, {n: i for i, grp in enumerate(groups) for n in grp}
    g = nx.DiGraph()
    known = {i for i, here in columns(data, "ads", "id", "in_data") if here}
    g.add_nodes_from(known)
    g.add_edges_from(columns(data, "supersedes", "src", "dst"))
    if question == "exposure":
        model = dict(columns(data, "registered_as", "src", "dst"))
        craft: dict[str, list[str]] = {}
        for n, operator in columns(data, "operated_by", "src", "dst"):
            craft.setdefault(operator, []).append(n)
        naming: dict[str, set[str]] = {}
        for ad, m in columns(data, "applies_to", "src", "dst"):
            naming.setdefault(m, set()).add(ad)
    t1 = time.perf_counter()
    if question == "longest_chain":
        return t1, {"steps": nx.dag_longest_path_length(g)}
    in_force = [n for n in g if g.in_degree(n) == 0 and n in known]
    if question == "exposure":
        operator = min(craft, key=lambda o: (-len(craft[o]), o))
        live = set(in_force)
        return t1, {
            f"{n} {ad}": 1
            for n in craft[operator]
            if n in model
            for ad in naming.get(model[n], set()) & live
        }
    behind = {a: nx.single_source_shortest_path_length(g, a) for a in in_force}
    if question == "in_force":
        return t1, {a: f"{len(b) - 1}/{max(b.values())}" for a, b in behind.items()}
    chosen = min(in_force, key=lambda a: (-len(behind[a]), a))
    return t1, {n: d for n, d in behind[chosen].items() if n != chosen}


def cell(engine: str, question: str, data: Path, out: Path) -> None:
    """One cell: print its timings as JSON, write its answer to ``out``."""
    if engine == "duckdb":
        import duckdb

        t0 = time.perf_counter()
        con = duckdb.connect()
        for table in ("supersedes", "applies_to", "registered_as", "operated_by"):
            con.execute(f"CREATE VIEW {table} AS FROM '{data.as_posix()}/{table}.parquet'")
        con.execute(
            f"CREATE VIEW in_force AS SELECT id FROM '{data.as_posix()}/ads.parquet'"
            " WHERE in_data AND id NOT IN (SELECT dst FROM supersedes)"
        )
        t1 = time.perf_counter()
        ans = dict(con.execute(DUCKDB_SQL[question]).fetchall())
        version = duckdb.__version__
    else:
        import networkx as nx
        import pyarrow.parquet  # noqa: F401  (imported outside the clock)

        t0 = time.perf_counter()
        t1, ans = nx_answer(question, data)
        version = nx.__version__
    t2 = time.perf_counter()
    out.write_text(json.dumps(ans))
    rec = {"engine": engine, "question": question, "version": version}
    rec.update(ingest_s=round(t1 - t0, 4), kernel_s=round(t2 - t1, 4))
    rec.update(end_to_end_s=round(t2 - t0, 4))
    print(json.dumps(rec))


def ursa_cell(ursa: str, data: Path, question: str, timeout: float) -> tuple[dict, dict | None]:
    setup = (USECASE / "setup.sql").read_text().replace("{data}", data.as_posix())
    with tempfile.TemporaryDirectory() as work:
        r, out = run_ursa(ursa, Path(work) / "cmp.ursa", setup + "\n" + URSA_SQL[question], timeout)
    rec = {"engine": "ursa", "question": question, "status": r.status}
    rec.update(end_to_end_s=r.wall_s, peak_rss_bytes=r.peak_rss_bytes, error=r.error)
    if r.status != "ok":
        return rec, None
    return rec, dict(list(csv.reader(io.StringIO(out)))[1:])


def py_cell(
    python: str, data: Path, engine: str, question: str, timeout: float
) -> tuple[dict, dict | None]:
    base = {"engine": engine, "question": question}
    if (engine, question) in UNSUPPORTED:
        return {**base, "status": "unsupported"}, None
    with tempfile.TemporaryDirectory() as work:
        ans = Path(work) / "answer.json"
        cmd = [python, __file__, "--cell", f"{engine}:{question}", "--data", str(data)]
        cmd += ["--answer", str(ans)]
        try:
            p = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout)
        except subprocess.TimeoutExpired:
            return {**base, "status": "timeout"}, None
        if p.returncode != 0:
            err = "\n".join(p.stderr.splitlines()[-10:])
            return {**base, "status": "error", "error": err}, None
        rec = json.loads(p.stdout.strip().splitlines()[-1])
        rec["status"] = "ok"
        return rec, json.loads(ans.read_text())


def partition(labels: dict) -> list[set]:
    groups: dict[object, set] = {}
    for node, label in labels.items():
        groups.setdefault(label, set()).add(node)
    return list(groups.values())


def check(question: str, want: dict | None, got: dict | None, data: Path) -> tuple[str, str]:
    if want is None or got is None:
        return "", ""
    if set(got) != set(want):
        return "fail", f"{len(set(got) ^ set(want))} rows differ"
    if question == "families":
        import networkx as nx

        g = related_graph(data)
        mw, mg = (nx.community.modularity(g, partition(x), weight="weight") for x in (want, got))
        ok = abs(mw - mg) <= MODULARITY_GAP
        return ("pass" if ok else "fail"), f"Q {mg:.4f} (ursa {mw:.4f})"
    if question == "groups":
        w, g = ({frozenset(s) for s in partition(x)} for x in (want, got))
        return ("pass" if w == g else "fail"), f"{len(w)} groups"
    bad = [k for k in want if str(got[k]) != want[k]]
    return ("fail", f"{len(bad)} values differ") if bad else ("pass", f"{len(want):,} rows")


def fmt(rec: dict) -> str:
    if rec.get("status") != "ok":
        return f"**{rec.get('status', '?')}**"
    if "kernel_s" in rec:
        return f"{rec['end_to_end_s']:.3f} ({rec['kernel_s']:.3f})"
    return f"{rec['end_to_end_s']:.3f}"


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--data", type=Path, default=USECASE / "sample")
    ap.add_argument("--out", type=Path)
    ap.add_argument("--python", default=sys.executable, help="Python with the libraries")
    ap.add_argument("--ursa", default=shutil.which("ursa") or "ursa")
    ap.add_argument("--timeout", type=float, default=600)
    ap.add_argument("--skip", default="", help="comma-separated questions to leave out")
    ap.add_argument("--cell", help=argparse.SUPPRESS)
    ap.add_argument("--answer", type=Path, help=argparse.SUPPRESS)
    a = ap.parse_args()
    data = a.data.resolve()
    if a.cell:
        engine, question = a.cell.split(":")
        cell(engine, question, data, a.answer)
        return 0
    if not a.out:
        ap.error("--out is required")
    questions = [q for q in QUESTIONS if q not in a.skip.split(",")]

    version = subprocess.check_output([a.ursa, "--version"], text=True).strip()
    cells, bad = [], []
    for q in questions:
        rec, want = ursa_cell(a.ursa, data, q, a.timeout)
        cells.append(rec)
        print(f"{q:14} ursa      {fmt(rec)}", flush=True)
        if want is None:
            bad.append(f"ursa {q}")
        for engine in ENGINES:
            rec, got = py_cell(a.python, data, engine, q, a.timeout)
            rec["check"], rec["detail"] = check(q, want, got, data)
            cells.append(rec)
            print(f"{q:14} {engine:9} {fmt(rec)}  {rec['check']} {rec['detail']}", flush=True)
            status = rec.get("status")
            if status not in ("ok", "unsupported") or (status == "ok" and rec["check"] != "pass"):
                bad.append(f"{engine} {q}")

    host = host_info()
    versions = {"ursa": version.removeprefix("ursa ")}
    versions.update({c["engine"]: c["version"] for c in cells if "version" in c})
    a.out.mkdir(parents=True, exist_ok=True)
    meta = {"data": str(a.data), "versions": versions, "host": host}
    (a.out / "results.json").write_text(json.dumps({"meta": meta, "cells": cells}, indent=2) + "\n")
    by = {(c["engine"], c["question"]): c for c in cells}
    made_up = " (made up: see the README)" if data == USECASE / "sample" else ""
    lines = [
        "## AD chains and fleet exposure: Ursa, DuckDB and NetworkX",
        "",
        f"- Data: `{a.data}`{made_up}",
        f"- Host: {host_name(host)}, {host['cpus']} CPUs, {gb(host.get('mem_bytes', 0))} GB",
        "- Versions: " + ", ".join(f"{k} {v}" for k, v in versions.items()),
        "",
        "Seconds. Ursa: the whole process, file to answer. DuckDB and NetworkX:"
        " file to answer, kernel alone in brackets, imports not timed.",
        "",
        "| Question | ursa | duckdb | networkx | check |",
        "|---|---:|---:|---:|---|",
    ]
    for q in questions:
        checks = []
        for engine in ENGINES:
            c = by[(engine, q)]
            if c.get("check"):
                checks.append(f"{engine} {c['check']} ({c['detail']})")
        row = [q, fmt(by[("ursa", q)])] + [fmt(by[(e, q)]) for e in ENGINES] + ["; ".join(checks)]
        lines.append("| " + " | ".join(row) + " |")
    (a.out / "summary.md").write_text("\n".join(lines) + "\n")
    print(f"wrote {a.out / 'results.json'} and {a.out / 'summary.md'}")
    if bad:
        print(f"compare.py: failed or wrong: {', '.join(bad)}", file=sys.stderr)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
