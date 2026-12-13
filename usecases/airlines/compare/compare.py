"""Ursa, NetworkX and igraph on the airline questions, each answer checked
against Ursa's.

Every cell (engine x question) is its own process with a time limit, so its
time and memory are its own; a failure or a timeout is recorded, not dropped.

- ``ursa``: the ``ursa`` binary, measured by the shared runner. One process
  reads the Parquet files, builds the graph and answers: end to end only.
- ``networkx``, ``igraph``: ``cell.py``, which times ingest (Parquet to graph)
  and the kernel apart.

Checks against ``ursa``: exact for degree, trip lengths in flights and the
set of stranded airports; to a tolerance for PageRank (plain, weighted by
airlines, and on the country graph), betweenness (airports and countries),
kilometres and the network's shape (components, density, exact diameter,
average trip length, average clustering); for communities, the modularity of
each engine's partition, on the same undirected graph, within 0.02 of Ursa's
(Louvain is randomised, so the partitions differ).

Usage::

    python compare.py --data usecases/airlines/sample --out /tmp/airlines-cmp \\
        --python .venv/bin/python [--timeout 600] [--engines networkx,igraph]

Needs ``networkx``, ``igraph``, ``pyarrow`` and ``scipy`` in ``--python`` (the
versions pinned in ``usecase.toml``); this script itself needs ``networkx`` for
modularity, so run it with that Python too.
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

QUESTIONS = (
    "degree",
    "pagerank",
    "betweenness",
    "fewest_flights",
    "shortest_km",
    "denver_stranded",
    "louvain",
    "weighted_pagerank",
    "network_shape",
    "country_pagerank",
    "country_betweenness",
)
TRIP = (
    "source => (SELECT id FROM airports WHERE code = 'USH'), "
    "target => (SELECT id FROM airports WHERE code = 'LYR')"
)
URSA_SQL = {
    "degree": "SELECT id, degree FROM degree(flights, direction => 'both')",
    "pagerank": "SELECT id, pagerank FROM pagerank(flights, max_iter => 1000, tol => 1e-12)",
    "betweenness": "SELECT id, betweenness FROM betweenness(flights)",
    "fewest_flights": f"SELECT count(*) FROM shortest_path(flights, {TRIP})",
    "shortest_km": f"SELECT max(cost) FROM shortest_path(flights, {TRIP}, weight => distance_km)",
    "denver_stranded": None,  # queries/05-denver-stranded.sql
    "louvain": "SELECT id, louvain FROM louvain(flights, seed => 1)",
    "weighted_pagerank": (
        "SELECT id, pagerank FROM pagerank(flights, weight => airlines,"
        " max_iter => 1000, tol => 1e-12)"
    ),
    "network_shape": (
        "SELECT d.n_components AS components, d.density,"
        " (SELECT diameter FROM diameter(flights, approximate => false)) AS diameter,"
        " (SELECT avg_path_length FROM avg_path_length(flights)) AS avg_flights,"
        " (SELECT avg(clustering_coefficient) FROM clustering_coefficient(flights))"
        " AS avg_clustering FROM describe(flights, full => true) d"
    ),
    "country_pagerank": (
        "SELECT id, pagerank FROM pagerank(country_flights, weight => routes,"
        " max_iter => 1000, tol => 1e-12)"
    ),
    "country_betweenness": "SELECT id, betweenness FROM betweenness(country_flights)",
}
TOLERANCE = {
    "pagerank": 1e-4,
    "weighted_pagerank": 1e-4,
    "country_pagerank": 1e-4,
    "betweenness": 1e-6,
    "country_betweenness": 1e-6,
    "shortest_km": 1e-6,
    "network_shape": 1e-6,
}
MODULARITY_GAP = 0.02


def ursa_cell(ursa: str, data: Path, question: str, timeout: float) -> tuple[dict, object]:
    setup = (USECASE / "setup.sql").read_text().replace("{data}", data.as_posix())
    sql = URSA_SQL[question] or (USECASE / "queries" / "05-denver-stranded.sql").read_text()
    with tempfile.TemporaryDirectory() as work:
        r, out = run_ursa(ursa, Path(work) / "cmp.ursa", setup + "\n" + sql, timeout)
    rec = {
        "engine": "ursa",
        "question": question,
        "status": r.status,
        "end_to_end_s": r.wall_s,
        "peak_rss_bytes": r.peak_rss_bytes,
        "peak_footprint_bytes": r.peak_footprint_bytes,
        "error": r.error,
    }
    if r.status != "ok":
        return rec, None
    # The setup's statements print nothing; the last statement's CSV is the answer.
    rows = list(csv.reader(io.StringIO(out)))[1:]
    if question in ("fewest_flights",):
        return rec, int(rows[0][0])
    if question == "shortest_km":
        return rec, float(rows[0][0])
    if question == "denver_stranded":
        return rec, sorted(r[0] for r in rows)
    if question == "network_shape":
        head = next(csv.reader(io.StringIO(out)))
        return rec, {k: float(v) for k, v in zip(head, rows[0], strict=True)}
    return rec, {r[0]: float(r[1]) for r in rows}


def py_cell(
    python: str, engine: str, data: Path, question: str, timeout: float
) -> tuple[dict, object]:
    with tempfile.TemporaryDirectory() as work:
        ans_path = Path(work) / "answer.json"
        cmd = [
            python,
            str(HERE / "cell.py"),
            "--engine",
            engine,
            "--question",
            question,
            "--data",
            str(data),
            "--out",
            str(ans_path),
        ]
        t0 = time.monotonic()
        try:
            p = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout)
        except subprocess.TimeoutExpired:
            return {"engine": engine, "question": question, "status": "timeout"}, None
        wall = time.monotonic() - t0
        if p.returncode != 0:
            err = "\n".join(p.stderr.splitlines()[-10:])
            return {"engine": engine, "question": question, "status": "error", "error": err}, None
        rec = json.loads(p.stdout.strip().splitlines()[-1])
        rec.update(status="ok", process_s=round(wall, 3))
        return rec, json.loads(ans_path.read_text())


def modularity(data: Path, labels: dict) -> float:
    """The modularity of ``labels`` on the routes as an undirected simple graph."""
    import networkx as nx
    import pyarrow.parquet as pq

    e = pq.read_table(data / "edges.parquet", columns=["src", "dst"]).to_pydict()
    u = nx.Graph()
    u.add_edges_from(zip(map(str, e["src"]), map(str, e["dst"]), strict=True))
    groups: dict[object, set[str]] = {}
    for node in u:
        groups.setdefault(labels[node], set()).add(node)
    return nx.community.modularity(u, groups.values())


def check(question: str, want, got, data: Path) -> tuple[str, str]:
    """``(pass | fail, detail)`` for an engine's answer against Ursa's."""
    if got is None or want is None:
        return "", ""
    if question in ("fewest_flights", "denver_stranded"):
        ok = got == want
        return ("pass" if ok else "fail"), "" if ok else f"got {got}"
    if question == "shortest_km":
        ok = abs(got - want) <= TOLERANCE[question] * abs(want)
        return ("pass" if ok else "fail"), f"{got:.1f} km"
    if question == "louvain":
        mw, mg = modularity(data, want), modularity(data, got)
        ok = abs(mw - mg) <= MODULARITY_GAP
        n = len(set(got.values()))
        return ("pass" if ok else "fail"), f"Q {mg:.4f} (ursa {mw:.4f}), {n} groups"
    if question == "network_shape":
        bad = [
            f"{k} {got[k]:.6g} (ursa {v:.6g})"
            for k, v in want.items()
            if abs(got[k] - v) > TOLERANCE[question] * max(abs(v), 1.0)
        ]
        detail = ", ".join(f"{k} {v:.6g}" for k, v in want.items())
        return ("fail", "; ".join(bad)) if bad else ("pass", detail)
    if set(got) != set(want):
        return "fail", f"{len(set(got) ^ set(want))} airports differ"
    if question == "degree":
        bad = [k for k in want if int(got[k]) != int(want[k])]
        return ("fail", f"{len(bad)} differ") if bad else ("pass", "exact")
    tol = TOLERANCE[question]
    if question.endswith("pagerank"):
        # Absolute, relative to the largest score: iterative solvers differ
        # in their last digits, and igraph solves exactly (PRPACK).
        scale = max(abs(v) for v in want.values())
        worst = max(abs(got[k] - want[k]) for k in want) / scale
    else:
        worst = max(abs(got[k] - want[k]) / max(abs(want[k]), 1.0) for k in want)
    return ("pass" if worst <= tol else "fail"), f"max rel diff {worst:.1e}"


def fmt(rec: dict) -> str:
    if rec.get("status") != "ok":
        return f"**{rec.get('status', '?')}**"
    if "kernel_s" in rec:
        return f"{rec['end_to_end_s']:.3f} ({rec['kernel_s']:.3f})"
    return f"{rec['end_to_end_s']:.3f}"


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--data", type=Path, default=USECASE / "sample")
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--python", default=sys.executable, help="Python with the libraries")
    ap.add_argument("--ursa", default=shutil.which("ursa") or "ursa")
    ap.add_argument("--engines", default="networkx,igraph")
    ap.add_argument("--questions", default=",".join(QUESTIONS))
    ap.add_argument("--timeout", type=float, default=600)
    a = ap.parse_args()
    data = a.data.resolve()
    engines = [e for e in a.engines.split(",") if e]
    version = subprocess.check_output([a.ursa, "--version"], text=True).strip()
    cells, bad = [], []
    for q in a.questions.split(","):
        rec, want = ursa_cell(a.ursa, data, q, a.timeout)
        rec.update(check="reference")
        cells.append(rec)
        print(f"{q:16} ursa      {fmt(rec)}", flush=True)
        if want is None:
            bad.append(f"ursa {q}")
        for e in engines:
            rec, got = py_cell(a.python, e, data, q, a.timeout)
            rec["check"], rec["detail"] = check(q, want, got, data)
            cells.append(rec)
            print(f"{q:16} {e:9} {fmt(rec)}  {rec['check']} {rec['detail']}", flush=True)
            if rec["check"] == "fail" or rec.get("status") != "ok":
                bad.append(f"{e} {q}")

    host = host_info()
    versions = {"ursa": version.removeprefix("ursa ")}
    versions.update({c["engine"]: c["version"] for c in cells if "version" in c})
    a.out.mkdir(parents=True, exist_ok=True)
    meta = {"data": str(a.data), "versions": versions, "host": host}
    (a.out / "results.json").write_text(json.dumps({"meta": meta, "cells": cells}, indent=2) + "\n")
    lines = [
        "## Airline networks: Ursa, NetworkX and igraph",
        "",
        f"- Data: `{a.data}`",
        f"- Host: {host_name(host)}, {host['cpus']} CPUs, {gb(host.get('mem_bytes', 0))} GB",
        "- Versions: " + ", ".join(f"{k} {v}" for k, v in versions.items()),
        "",
        "Seconds, end to end (file to answer); in brackets, the kernel alone. "
        "Each cell is its own process; library imports are not timed.",
        "",
        "| Question | ursa | " + " | ".join(engines) + " |",
        "|---|---:|" + "---:|" * len(engines),
    ]
    by = {(c["engine"], c["question"]): c for c in cells}
    for q in a.questions.split(","):
        row = [q, fmt(by[("ursa", q)])]
        for e in engines:
            c = by[(e, q)]
            mark = {"pass": "", "fail": " **wrong**"}.get(c.get("check", ""), "")
            row.append(fmt(c) + mark)
        lines.append("| " + " | ".join(row) + " |")
    lines += [
        "",
        "Seconds, whole process: for the libraries, Python's start and imports"
        " too, as Ursa's time always includes its own start.",
        "",
        "| Question | ursa | " + " | ".join(engines) + " |",
        "|---|---:|" + "---:|" * len(engines),
    ]
    for q in a.questions.split(","):
        row = [q, fmt(by[("ursa", q)])]
        for e in engines:
            c = by[(e, q)]
            row.append(f"{c['process_s']:.3f}" if c.get("status") == "ok" else fmt(c))
        lines.append("| " + " | ".join(row) + " |")
    lines += ["", "Checks against Ursa's answers:", ""]
    lines += [
        f"- {c['engine']} {c['question']}: {c.get('check') or c.get('status')}"
        + (f" ({c['detail']})" if c.get("detail") else "")
        for c in cells
        if c["engine"] != "ursa"
    ]
    (a.out / "summary.md").write_text("\n".join(lines) + "\n")
    print(f"wrote {a.out / 'results.json'} and {a.out / 'summary.md'}")
    if bad:
        print(f"compare.py: failed or wrong: {', '.join(bad)}", file=sys.stderr)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
