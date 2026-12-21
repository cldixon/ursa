"""Ursa, DuckDB and NetworkX on the supply-chain questions, each answer
checked against Ursa's.

Every cell (engine x question) is its own process with a time limit, so its
time is its own and a failure is recorded, not dropped. ``ursa`` is measured
end to end (file to answer) by the shared runner; the DuckDB and NetworkX
cells are this same script with ``--cell``, which times ingest and the kernel
apart and leaves imports outside the clock.

The questions:

- ``reach``: every crate that requires serde_json at any depth (required
  dependencies only, any version). DuckDB: a recursive CTE; NetworkX:
  ``nx.ancestors``.
- ``blast_radius``: the crates exposed to RUSTSEC-2026-0650, version-aware,
  with each one's hop (1 for a crate whose requirement resolves to an affected
  serde_json). DuckDB: a recursive CTE keyed on the crate (``USING KEY``), so
  each crate keeps its fewest hops; NetworkX: a multi-source BFS.
- ``pagerank``: on the whole dependency graph, directed. DuckDB:
  ``unsupported``. NetworkX: ``nx.pagerank``, with ``tol`` divided by the
  number of nodes so that it stops where Ursa does.
- ``louvain``: communities on the graph read as undirected. DuckDB:
  ``unsupported``. NetworkX: ``louvain_communities``.

Checks against ``ursa``: the same set and hops for the two traversals, a
tolerance for PageRank, and modularity within 0.02 for communities (Louvain
is randomised, so the partitions may differ).

Usage::

    python compare.py --out /tmp/crates-cmp --python .venv/bin/python \\
        [--data usecases/crates/sample] [--ursa PATH] [--timeout 600] [--skip louvain]

Needs ``duckdb``, ``networkx``, ``scipy`` and ``pyarrow`` in ``--python``
(the versions pinned in ``usecase.toml``); this script needs ``networkx``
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

ADVISORY = "RUSTSEC-2026-0650"
TARGET = "serde_json"

URSA_SQL = {
    "reach": f"""
SELECT id, 1 AS hop FROM hop(required,
    seeds => (SELECT id FROM crates WHERE name = '{TARGET}'), steps => 1000, direction => 'in')""",
    "blast_radius": f"""
WITH direct AS (
  SELECT DISTINCT e.src AS id FROM exposures e
  JOIN required_deps d ON d.src = e.src AND d.dst = e.dst
  WHERE e.advisory = '{ADVISORY}')
SELECT id, min(distance) AS hop FROM (
  SELECT id, 1 AS distance FROM direct
  UNION ALL
  SELECT id, distance + 1 FROM hop(required, seeds => (SELECT id FROM direct),
                                   steps => 1000, direction => 'in'))
GROUP BY id""",
    "pagerank": (
        "SELECT id, pagerank FROM pagerank(deps, direction => 'out',"
        " tol => 1e-12, max_iter => 1000)"
    ),
    "louvain": "SELECT id, louvain FROM louvain(deps, seed => 1)",
}
QUESTIONS = tuple(URSA_SQL)
ENGINES = ("duckdb", "networkx")
UNSUPPORTED = {("duckdb", "pagerank"), ("duckdb", "louvain")}
TOLERANCE = {"pagerank": 1e-6}
MODULARITY_GAP = 0.02

DUCKDB_SQL = {
    "reach": f"""
WITH RECURSIVE up(id) AS (
  SELECT src FROM required_deps WHERE dst = (SELECT id FROM crates WHERE name = '{TARGET}')
  UNION
  SELECT d.src FROM required_deps d JOIN up ON d.dst = up.id)
SELECT id, 1 AS hop FROM up
WHERE id <> (SELECT id FROM crates WHERE name = '{TARGET}')""",
    "blast_radius": f"""
WITH RECURSIVE direct AS (
  SELECT DISTINCT e.src AS id FROM exposures e
  JOIN required_deps d ON d.src = e.src AND d.dst = e.dst
  WHERE e.advisory = '{ADVISORY}'
), up(id, hop) USING KEY (id) AS (
  SELECT id, 1 FROM direct
  UNION
  SELECT d.src, up.hop + 1 FROM up JOIN required_deps d ON d.dst = up.id
  LEFT JOIN recurring.up seen ON seen.id = d.src
  WHERE seen.id IS NULL OR seen.hop > up.hop + 1)
SELECT id, hop FROM up""",
}


def duckdb_setup(con, data: Path) -> None:
    p = data.as_posix()
    con.execute(f"CREATE VIEW crates AS FROM '{p}/nodes.parquet'")
    con.execute(f"CREATE VIEW depends_on AS FROM '{p}/edges.parquet'")
    con.execute("CREATE VIEW required_deps AS SELECT * FROM depends_on WHERE NOT optional")
    con.execute(f"CREATE VIEW exposures AS FROM '{p}/exposures.parquet'")


def read_digraph(data: Path, required: bool):
    import networkx as nx
    import pyarrow.parquet as pq

    nodes = pq.read_table(data / "nodes.parquet", columns=["id"]).column("id").to_pylist()
    e = pq.read_table(data / "edges.parquet", columns=["src", "dst", "optional"]).to_pydict()
    g = nx.DiGraph()
    g.add_nodes_from(nodes)
    g.add_edges_from(
        (s, d)
        for s, d, o in zip(e["src"], e["dst"], e["optional"], strict=True)
        if not (required and o)
    )
    return g


def direct_exposed(data: Path) -> list[int]:
    import pyarrow.parquet as pq

    x = pq.read_table(data / "exposures.parquet", columns=["advisory", "src", "dst"]).to_pydict()
    e = pq.read_table(data / "edges.parquet", columns=["src", "dst", "optional"]).to_pydict()
    required = {(s, d) for s, d, o in zip(e["src"], e["dst"], e["optional"], strict=True) if not o}
    return sorted(
        {
            s
            for a, s, d in zip(x["advisory"], x["src"], x["dst"], strict=True)
            if a == ADVISORY and (s, d) in required
        }
    )


def target_id(data: Path) -> int:
    import pyarrow.parquet as pq

    t = pq.read_table(data / "nodes.parquet", columns=["id", "name"]).to_pydict()
    return next(i for i, n in zip(t["id"], t["name"], strict=True) if n == TARGET)


def cell(engine: str, question: str, data: Path, out: Path) -> None:
    """One cell: print its timings as JSON, write its answer to ``out``."""
    if engine == "duckdb":
        import duckdb

        t0 = time.perf_counter()
        con = duckdb.connect()
        duckdb_setup(con, data)
        t1 = time.perf_counter()
        rows = con.execute(DUCKDB_SQL[question]).fetchall()
        t2 = time.perf_counter()
        ans = {str(k): v for k, v in rows}
        version = duckdb.__version__
    else:
        import networkx as nx
        import pyarrow.parquet  # noqa: F401  (imported outside the clock)
        import scipy.sparse  # noqa: F401  (nx.pagerank imports it lazily)

        t0 = time.perf_counter()
        g = read_digraph(data, required=question in ("reach", "blast_radius"))
        if question == "blast_radius":
            seeds = direct_exposed(data)
        elif question == "reach":
            target = target_id(data)
        t1 = time.perf_counter()
        if question == "reach":
            ans = {str(n): 1 for n in nx.ancestors(g, target)}
        elif question == "blast_radius":
            # Multi-source BFS against the edges: a dependent of an exposed
            # crate is exposed, one hop further out.
            hops = {s: 1 for s in seeds}
            frontier = list(seeds)
            while frontier:
                nxt = []
                for n in frontier:
                    for p in g.predecessors(n):
                        if p not in hops:
                            hops[p] = hops[n] + 1
                            nxt.append(p)
                frontier = nxt
            ans = {str(k): v for k, v in hops.items()}
        elif question == "pagerank":
            # NetworkX stops when the L1 change is below n * tol, Ursa below
            # tol: pass tol / n for the same stop. With tol = 1e-12 on all of
            # crates.io (n = 418k), NetworkX stops early and its smallest
            # scores differ from converged ones by 0.7%.
            tol = 1e-12 / g.number_of_nodes()
            ans = {str(k): v for k, v in nx.pagerank(g, max_iter=1000, tol=tol).items()}
        elif question == "louvain":
            groups = nx.community.louvain_communities(g.to_undirected(), seed=1)
            ans = {str(n): i for i, grp in enumerate(groups) for n in grp}
        t2 = time.perf_counter()
        version = nx.__version__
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
    rows = list(csv.reader(io.StringIO(out)))[1:]
    if question == "pagerank":
        return rec, {k: float(v) for k, v in rows}
    return rec, {k: int(v) for k, v in rows}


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
        t0 = time.monotonic()
        try:
            p = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout)
        except subprocess.TimeoutExpired:
            return {**base, "status": "timeout"}, None
        if p.returncode != 0:
            err = "\n".join(p.stderr.splitlines()[-10:])
            return {**base, "status": "error", "error": err}, None
        rec = json.loads(p.stdout.strip().splitlines()[-1])
        rec.update(status="ok", process_s=round(time.monotonic() - t0, 3))
        return rec, json.loads(ans.read_text())


def modularity(data: Path, labels: dict) -> float:
    import networkx as nx

    g = read_digraph(data, required=False).to_undirected()
    groups: dict[object, set] = {}
    for n in g:
        groups.setdefault(labels[str(n)], set()).add(n)
    return nx.community.modularity(g, groups.values())


def check(question: str, want: dict | None, got: dict | None, data: Path) -> tuple[str, str]:
    if want is None or got is None:
        return "", ""
    if set(got) != set(want):
        return "fail", f"{len(set(got) ^ set(want))} crates differ"
    if question == "louvain":
        mw, mg = modularity(data, want), modularity(data, got)
        ok = abs(mw - mg) <= MODULARITY_GAP
        return ("pass" if ok else "fail"), f"Q {mg:.4f} (ursa {mw:.4f})"
    if question in ("reach", "blast_radius"):
        bad = [k for k in want if got[k] != want[k]]
        return ("fail", f"{len(bad)} hops differ") if bad else ("pass", f"{len(want):,} crates")
    worst = max(abs(got[k] - want[k]) / max(abs(want[k]), 1e-12) for k in want)
    return ("pass" if worst <= TOLERANCE[question] else "fail"), f"max rel diff {worst:.1e}"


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
    lines = [
        "## Supply chain on crates.io: Ursa, DuckDB and NetworkX",
        "",
        f"- Data: `{a.data}`",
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
        u = by[("ursa", q)]
        checks = []
        for engine in ENGINES:
            c = by[(engine, q)]
            if c.get("check"):
                checks.append(f"{engine} {c['check']} ({c['detail']})")
        row = [q, fmt(u)] + [fmt(by[(e, q)]) for e in ENGINES] + ["; ".join(checks)]
        lines.append("| " + " | ".join(row) + " |")
    (a.out / "summary.md").write_text("\n".join(lines) + "\n")
    print(f"wrote {a.out / 'results.json'} and {a.out / 'summary.md'}")
    if bad:
        print(f"compare.py: failed or wrong: {', '.join(bad)}", file=sys.stderr)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
