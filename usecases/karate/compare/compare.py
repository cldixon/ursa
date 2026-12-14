"""Ursa and NetworkX on the karate club questions, each answer checked
against Ursa's: the worked example of a use case's comparison.

Every cell (engine x question) is its own process with a time limit, so its
time is its own and a failure is recorded, not dropped. ``ursa`` is measured
end to end (file to answer) by the shared runner; the NetworkX cell is this
same script with ``--cell``, which times ingest (Parquet to graph) and the
kernel apart and leaves imports outside the clock.

Checks against ``ursa``: exact for degree and for the set of articulation
points; to a tolerance for PageRank and betweenness; for communities, the
modularity of each partition within 0.02 of Ursa's (Louvain is randomised, so
the partitions may differ).

Usage::

    python compare.py --out /tmp/karate-cmp --python .venv/bin/python \\
        [--data usecases/karate/sample] [--ursa PATH] [--timeout 600]

Needs ``networkx`` and ``pyarrow`` in ``--python`` (the versions pinned in
``usecase.toml``); this script needs ``networkx`` too, for modularity.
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

URSA_SQL = {
    "degree": "SELECT id, degree FROM degree(club, direction => 'both')",
    "pagerank": (
        "SELECT id, pagerank FROM pagerank(club, direction => 'both',"
        " tol => 1e-12, max_iter => 1000)"
    ),
    "betweenness": "SELECT id, betweenness FROM betweenness(club, direction => 'both')",
    "articulation_points": "SELECT id, articulation_point FROM articulation_points(club)",
    "louvain": "SELECT id, louvain FROM louvain(club, seed => 1)",
}
QUESTIONS = tuple(URSA_SQL)
TOLERANCE = {"pagerank": 1e-6, "betweenness": 1e-6}
MODULARITY_GAP = 0.02


def read_graph(data: Path):
    import networkx as nx
    import pyarrow.parquet as pq

    nodes = pq.read_table(data / "nodes.parquet", columns=["id"]).column("id").to_pylist()
    e = pq.read_table(data / "edges.parquet", columns=["src", "dst"]).to_pydict()
    g = nx.Graph()
    g.add_nodes_from(nodes)
    g.add_edges_from(zip(e["src"], e["dst"], strict=True))
    return g


def cell(question: str, data: Path, out: Path) -> None:
    """One NetworkX cell: print its timings as JSON, write its answer to ``out``."""
    import networkx as nx
    import pyarrow.parquet  # noqa: F401  (imported outside the clock)
    import scipy.sparse  # noqa: F401  (nx.pagerank imports it lazily)

    t0 = time.perf_counter()
    g = read_graph(data)
    t1 = time.perf_counter()
    if question == "degree":
        ans = dict(g.degree())
    elif question == "pagerank":
        # NetworkX stops when the L1 change is below n * tol, Ursa below tol;
        # at 1e-12 both are converged.
        ans = nx.pagerank(g, alpha=0.85, max_iter=1000, tol=1e-12)
    elif question == "betweenness":
        ans = nx.betweenness_centrality(g, normalized=False)
    elif question == "articulation_points":
        cut = set(nx.articulation_points(g))
        ans = {n: n in cut for n in g}
    elif question == "louvain":
        groups = nx.community.louvain_communities(g, seed=1)
        ans = {n: i for i, grp in enumerate(groups) for n in grp}
    t2 = time.perf_counter()
    out.write_text(json.dumps({str(k): v for k, v in ans.items()}))
    rec = {"engine": "networkx", "question": question, "version": nx.__version__}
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
    if question == "articulation_points":
        return rec, {k: v == "true" for k, v in rows}
    if question == "louvain":
        return rec, {k: int(v) for k, v in rows}
    return rec, {k: float(v) for k, v in rows}


def py_cell(python: str, data: Path, question: str, timeout: float) -> tuple[dict, dict | None]:
    with tempfile.TemporaryDirectory() as work:
        ans = Path(work) / "answer.json"
        cmd = [python, __file__, "--cell", question, "--data", str(data), "--answer", str(ans)]
        t0 = time.monotonic()
        try:
            p = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout)
        except subprocess.TimeoutExpired:
            return {"engine": "networkx", "question": question, "status": "timeout"}, None
        if p.returncode != 0:
            err = "\n".join(p.stderr.splitlines()[-10:])
            return {
                "engine": "networkx",
                "question": question,
                "status": "error",
                "error": err,
            }, None
        rec = json.loads(p.stdout.strip().splitlines()[-1])
        rec.update(status="ok", process_s=round(time.monotonic() - t0, 3))
        return rec, json.loads(ans.read_text())


def modularity(data: Path, labels: dict) -> float:
    import networkx as nx

    g = read_graph(data)
    groups: dict[object, set] = {}
    for n in g:
        groups.setdefault(labels[str(n)], set()).add(n)
    return nx.community.modularity(g, groups.values())


def check(question: str, want: dict | None, got: dict | None, data: Path) -> tuple[str, str]:
    if want is None or got is None:
        return "", ""
    if set(got) != set(want):
        return "fail", f"{len(set(got) ^ set(want))} members differ"
    if question == "louvain":
        mw, mg = modularity(data, want), modularity(data, got)
        ok = abs(mw - mg) <= MODULARITY_GAP
        return ("pass" if ok else "fail"), f"Q {mg:.4f} (ursa {mw:.4f})"
    if question in ("degree", "articulation_points"):
        bad = [k for k in want if got[k] != want[k]]
        return ("fail", f"{len(bad)} differ") if bad else ("pass", "exact")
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
    ap.add_argument("--cell", choices=QUESTIONS, help=argparse.SUPPRESS)
    ap.add_argument("--answer", type=Path, help=argparse.SUPPRESS)
    a = ap.parse_args()
    data = a.data.resolve()
    if a.cell:
        cell(a.cell, data, a.answer)
        return 0
    if not a.out:
        ap.error("--out is required")

    version = subprocess.check_output([a.ursa, "--version"], text=True).strip()
    cells, bad = [], []
    for q in QUESTIONS:
        rec, want = ursa_cell(a.ursa, data, q, a.timeout)
        cells.append(rec)
        print(f"{q:20} ursa      {fmt(rec)}", flush=True)
        if want is None:
            bad.append(f"ursa {q}")
        rec, got = py_cell(a.python, data, q, a.timeout)
        rec["check"], rec["detail"] = check(q, want, got, data)
        cells.append(rec)
        print(f"{q:20} networkx  {fmt(rec)}  {rec['check']} {rec['detail']}", flush=True)
        if rec["check"] != "pass":
            bad.append(f"networkx {q}")

    host = host_info()
    versions = {"ursa": version.removeprefix("ursa ")}
    versions.update({c["engine"]: c["version"] for c in cells if "version" in c})
    a.out.mkdir(parents=True, exist_ok=True)
    meta = {"data": str(a.data), "versions": versions, "host": host}
    (a.out / "results.json").write_text(json.dumps({"meta": meta, "cells": cells}, indent=2) + "\n")
    by = {(c["engine"], c["question"]): c for c in cells}
    lines = [
        "## Zachary's karate club: Ursa and NetworkX",
        "",
        f"- Data: `{a.data}`",
        f"- Host: {host_name(host)}, {host['cpus']} CPUs, {gb(host.get('mem_bytes', 0))} GB",
        "- Versions: " + ", ".join(f"{k} {v}" for k, v in versions.items()),
        "",
        "Seconds. Ursa: the whole process, file to answer. NetworkX: file to"
        " answer, kernel alone in brackets, imports not timed; then the whole"
        " process, Python's start and imports included.",
        "",
        "| Question | ursa | networkx | networkx, whole process | check |",
        "|---|---:|---:|---:|---|",
    ]
    for q in QUESTIONS:
        u, n = by[("ursa", q)], by[("networkx", q)]
        whole = f"{n['process_s']:.3f}" if n.get("status") == "ok" else fmt(n)
        check_s = n.get("check") or n.get("status", "")
        if n.get("detail"):
            check_s += f" ({n['detail']})"
        lines.append(f"| {q} | {fmt(u)} | {fmt(n)} | {whole} | {check_s} |")
    (a.out / "summary.md").write_text("\n".join(lines) + "\n")
    print(f"wrote {a.out / 'results.json'} and {a.out / 'summary.md'}")
    if bad:
        print(f"compare.py: failed or wrong: {', '.join(bad)}", file=sys.stderr)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
