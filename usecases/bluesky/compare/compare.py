"""Ursa beside igraph, NetworKit, NetworkX and DuckDB on the study's questions,
each answer checked against Ursa's.

Two parts, both through ``usecases/_engines``, every cell a process of its own
with a time and a memory limit:

- standard algorithms (weak components, triangles, Louvain), as that directory
  runs them for every use case;
- the study's own questions (``questions.py``, and SQL for DuckDB).

NetworkX is left out above a million follows, where it would only time out;
``--engines`` says otherwise. An engine that is not installed is ``unsupported``.

    python compare.py --out /tmp/bluesky-cmp --python .venv/bin/python \\
        [--data usecases/bluesky/sample] [--ursa PATH] [--timeout 600] [--mem-limit-gb 8]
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
from pathlib import Path

HERE = Path(__file__).resolve().parent
USECASE = HERE.parent
sys.path.insert(0, str(USECASE.parent / "_engines"))

import engines  # noqa: E402  (puts _runner on the path)
import numpy as np  # noqa: E402
import pyarrow.parquet as pq  # noqa: E402
from ursa_runner import gb, host_info, host_name, run_ursa  # noqa: E402

DRAWN = (
    "(SELECT id FROM (SELECT id, row_number() OVER (ORDER BY (id * 7919 + 13) % 1000003, id)"
    " AS r FROM accounts) WHERE r <= 400)"
)
PICKED = (
    "(SELECT id FROM (SELECT id, row_number() OVER (ORDER BY degree DESC, id) AS p,"
    " count(*) OVER () AS n FROM degree(bsky, direction => 'in'))"
    " WHERE p IN (1, 1 + n / 1000, 1 + n / 100, 1 + n / 10, n / 2))"
)
HOPS = " UNION ALL ".join(
    f"SELECT concat('{way} ', seed, ' ', h), count(*) FROM hop(bsky, seeds => {PICKED},"
    f" steps => 3, direction => '{d}') JOIN (VALUES (1), (2), (3)) v(h) ON distance <= h"
    " GROUP BY seed, h"
    for way, d in (("followers", "in"), ("follows", "out"))
)
# question: Ursa's SQL (key, value), the libraries that have it, the tolerance
QUESTIONS = {
    "returned": (
        "SELECT 'share', reciprocity FROM reciprocity(bsky)",
        ("igraph", "networkx", "duckdb"),
        1e-12,
    ),
    "triads": (
        "SELECT triad, triads FROM triad_census(bsky) WHERE triads IS NOT NULL",
        ("igraph", "networkx"),
        0,
    ),
    "reach": (HOPS, ("igraph",), 0),
    "core": (
        "SELECT id, core_number FROM core_number(bsky)",
        ("igraph", "networkit", "networkx"),
        0,
    ),
    "truss": (
        "SELECT concat(least(src, dst), ' ', greatest(src, dst)), truss_number"
        " FROM truss_number(bsky)",
        ("networkx",),
        0,
    ),
    "bridges": (
        "SELECT id, betweenness_subset FROM betweenness_subset(bsky,"
        f" source => {DRAWN}, target => (SELECT id FROM accounts))",
        ("igraph", "networkx"),
        1e-6,
    ),
    "constraint": (
        'SELECT id, "constraint" FROM "constraint"(bsky) WHERE "constraint" IS NOT NULL',
        ("igraph", "networkx"),
        1e-9,
    ),
    "leiden": (
        "SELECT id, leiden FROM leiden(bsky, seed => 1)",
        ("igraph", "networkit", "networkx"),
        0.02,  # of modularity
    ),
}
DUCKDB = {
    "returned": "SELECT 'share', count(b.src) / count(*) FROM '{data}/edges.parquet' a"
    " LEFT JOIN '{data}/edges.parquet' b ON b.src = a.dst AND b.dst = a.src"
}
STANDARD = ["wcc", "triangles", "louvain"]


def ursa_cell(ursa: str, data: Path, q: str, timeout: float) -> tuple[dict, dict | None]:
    setup = (USECASE / "setup.sql").read_text().replace("{data}", data.as_posix())
    with tempfile.TemporaryDirectory() as work:
        r, out = run_ursa(ursa, Path(work) / "cmp.ursa", f"{setup}\n{QUESTIONS[q][0]}", timeout)
    rec = {
        "engine": "ursa",
        "question": q,
        "status": r.status,
        "end_to_end_s": r.wall_s,
        "kernel_s": None,
    }
    rec |= {"peak_rss_bytes": r.peak_rss_bytes, "error": r.error}
    if r.status != "ok":
        return rec, None
    return rec, {k: float(v) for k, v in list(csv.reader(io.StringIO(out)))[1:]}


class Modularity:
    """Every follow one undirected edge, as each engine was given it."""

    def __init__(self, data: Path):
        self.ids = pq.read_table(data / "nodes.parquet", columns=["id"])["id"].to_numpy()
        e = pq.read_table(data / "edges.parquet", columns=["src", "dst"])
        self.s, self.d = (np.searchsorted(self.ids, e[c].to_numpy()) for c in ("src", "dst"))

    def __call__(self, labels: dict) -> float:
        lab = np.unique([labels[str(i)] for i in self.ids], return_inverse=True)[1]
        a, b, m = lab[self.s], lab[self.d], len(self.s)
        deg = np.bincount(np.concatenate([a, b]))
        return float((a == b).mean() - ((deg / (2 * m)) ** 2).sum())


def check(q: str, want: dict, got: dict, modularity: Modularity) -> tuple[bool, str]:
    tol = QUESTIONS[q][2]
    if set(got) != set(want):
        return False, f"{len(set(got) ^ set(want)):,} keys in one answer only"
    if q == "leiden":
        mw, mg = modularity(want), modularity(got)
        return mg >= mw - tol, f"modularity {mg:.4f} (ursa {mw:.4f})"
    mean = sum(abs(v) for v in want.values()) / len(want)
    worst = max(abs(got[k] - v) / (max(abs(v), mean) or 1) for k, v in want.items())
    word = "exact" if tol == 0 else f"max rel diff {worst:.0e}"
    return worst <= tol, f"{word if worst <= tol else f'max rel diff {worst:.0e}'}, {len(want):,}"


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--data", type=Path, default=USECASE / "sample")
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--python", default=sys.executable, help="Python with the libraries")
    ap.add_argument("--ursa", default=shutil.which("ursa") or "ursa")
    ap.add_argument("--timeout", type=float, default=600)
    ap.add_argument("--mem-limit-gb", type=float, default=0)
    ap.add_argument("--engines", help="comma-separated (default: all, NetworkX when small)")
    ap.add_argument("--questions", help="comma-separated (default: all)")
    a = ap.parse_args()
    data = a.data.resolve()
    m = pq.ParquetFile(data / "edges.parquet").metadata.num_rows
    default = "igraph,networkit,networkx,duckdb" if m <= 1_000_000 else "igraph,networkit,duckdb"
    names = (a.engines or default).split(",")
    asked = a.questions.split(",") if a.questions else [*QUESTIONS, *STANDARD]
    limits = engines.Limits(
        python=a.python, ursa=a.ursa, timeout=a.timeout, mem_limit_gb=a.mem_limit_gb
    )
    modularity, rows, bad = Modularity(data), [], []

    for q in [q for q in QUESTIONS if q in asked]:
        rec, want = ursa_cell(a.ursa, data, q, a.timeout)
        rows.append(rec | {"algo": q})
        print(engines.line(rows[-1]), flush=True)
        if want is None:
            bad.append(f"ursa {q}")
        for engine in [e for e in QUESTIONS[q][1] if e in names]:
            if engine == "duckdb":
                rec, got = engines.sql(engine, DUCKDB[q], data, limits)
            else:
                rec, got = engines.call(
                    engine, HERE / "questions.py", f"{engine}-{q}", data, limits
                )
            if got is not None and want is not None:
                rec["correct"], rec["check"] = check(
                    q, want, {str(k): v for k, v in got}, modularity
                )
            rows.append(rec | {"algo": q})
            print(engines.line(rows[-1]), flush=True)

    standard = [q for q in STANDARD if q in asked]
    if standard:
        with tempfile.TemporaryDirectory(prefix="bluesky-cmp-") as work:
            graph = Path(work) / "graph"
            subprocess.run(
                [
                    *(a.python, str(USECASE.parent / "_engines" / "prep.py"), "--out", str(graph)),
                    *("--edges", str(data / "edges.parquet")),
                    *("--nodes", str(data / "nodes.parquet")),
                ],
                check=True,
                stdout=subprocess.DEVNULL,
            )
            libs = [e for e in names if e != "duckdb"]
            rows += engines.compare(graph, libs, standard, limits)
    bad += engines.failed([r for r in rows if r["engine"] != "ursa"])

    host = host_info()
    versions = {"ursa": engines.ursa_version(a.ursa)}
    versions |= {r["engine"]: r["version"] for r in rows if r.get("version")}
    a.out.mkdir(parents=True, exist_ok=True)
    meta = {"data": data.name, "versions": versions, "host": host}
    (a.out / "results.json").write_text(json.dumps({"meta": meta, "cells": rows}, indent=2) + "\n")
    made_up = " (GENERATED, not Bluesky data)" if (data / "truth.json").exists() else ""
    lines = [
        "## Bluesky: Ursa and the graph libraries",
        "",
        f"- Data: `{data.name}`{made_up}, {m:,} follows",
        f"- Host: {host_name(host)}, {host['cpus']} CPUs, {gb(host.get('mem_bytes', 0))} GB",
        "- Versions: " + ", ".join(f"{k} {v}" for k, v in versions.items()),
        "",
        "Seconds. End to end: files to answer; for Ursa the whole process, for the others"
        " without imports and Python's start. Kernel: the graph already loaded.",
        "",
        "| Question | Engine | End to end | Kernel | Peak RSS (GB) | Against Ursa |",
        "|---|---|---:|---:|---:|---|",
    ]
    for r in rows:
        if r["status"] != "ok":
            why = (r.get("note") or r.get("error") or "").strip().splitlines() or [""]
            lines.append(f"| {r['algo']} | {r['engine']} | **{r['status']}** | | | {why[-1]} |")
            continue
        verdict = {True: "pass: ", False: "**FAIL**: ", None: ""}[r.get("correct")]
        verdict += r.get("check", "") or ("reference" if r["engine"] == "ursa" else "")
        kernel = engines.secs(r.get("kernel_s"))
        lines.append(
            f"| {r['algo']} | {r['engine']} | {engines.secs(r['end_to_end_s'])} | {kernel} |"
            f" {(r.get('peak_rss_bytes') or 0) / 1e9:.2f} | {verdict} |"
        )
    (a.out / "summary.md").write_text("\n".join(lines) + "\n")
    print(f"wrote {a.out / 'results.json'} and {a.out / 'summary.md'}")
    if bad:
        print(f"compare.py: failed or wrong: {', '.join(bad)}", file=sys.stderr)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
