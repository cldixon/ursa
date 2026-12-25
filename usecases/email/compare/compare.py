"""Ursa, NetworkX, igraph and plain Python on the email questions, each answer
checked against Ursa's.

Every cell (engine x question) is its own process with a time limit, so its
time is its own and a failure is recorded, not dropped. ``ursa`` is measured
end to end (files to answer) by the shared runner; a library cell is this same
script with ``--cell``, which times ingest (Parquet to graph) and the kernel
apart and leaves imports outside the clock. An engine without the function is
``unsupported``.

Checks: exact for counts and arrival times, a relative tolerance for scores,
modularity within 0.02 for Leiden (computed here for both), and for the two
random questions (the spread and the rewired copies) the means within four
standard errors of each other, as each engine draws its own numbers.

    python compare.py --out /tmp/email-cmp --python .venv/bin/python \\
        [--data usecases/email/sample] [--ursa PATH] [--timeout 600]

Needs pyarrow, networkx (with numpy and scipy) and igraph (usecase.toml has
the versions).
"""

from __future__ import annotations

import argparse
import csv
import io
import json
import math
import random
import shutil
import subprocess
import sys
import tempfile
import time
from collections import Counter, defaultdict
from pathlib import Path

HERE = Path(__file__).resolve().parent
USECASE = HERE.parent
sys.path.insert(0, str(USECASE.parent / "_runner"))

from ursa_runner import gb, host_info, host_name, run_ursa  # noqa: E402

RUNS, COPIES, CHANCES = 2000, 20, (0.01, 0.05)
TOP = "(SELECT id FROM degree(office) ORDER BY degree DESC, id LIMIT 10)"
URSA_SQL = {
    "mixing": "SELECT concat(source_value, ' ', target_value), edges"
    " FROM mixing_matrix(office, attribute => department)",
    "assortativity": "SELECT 'department', assortativity FROM assortativity(office,"
    " attribute => department, kind => 'categorical')",
    "constraint": 'SELECT id, "constraint" FROM constraint(office) WHERE "constraint" IS NOT NULL',
    "effective size": "SELECT id, effective_size FROM effective_size(office)"
    " WHERE effective_size IS NOT NULL",
    "betweenness": "SELECT id, betweenness FROM betweenness(office)",
    "reciprocity": "SELECT 'office', reciprocity FROM reciprocity(office)",
    "triad census": "SELECT triad, triads FROM triad_census(office)",
    "rewired copies": "WITH a AS (SELECT copy, reciprocity AS v FROM reciprocity(rewired,"
    " partition => copy)), b AS (SELECT copy, sum(cycles) / 3.0 AS v FROM"
    " directed_triangles(rewired, partition => copy) GROUP BY copy)"
    " SELECT 'reciprocity mean', avg(v) FROM a UNION ALL SELECT 'reciprocity sd', stddev(v) FROM a"
    " UNION ALL SELECT 'cycles mean', avg(v) FROM b UNION ALL SELECT 'cycles sd', stddev(v) FROM b",
    "leiden": "SELECT id, leiden FROM leiden(office, seed => 1)",
    "voterank": "SELECT id, rank FROM voterank(office, k => 10)",
    "news in time": "SELECT concat(s.id, ' ', r.id), r.arrival FROM senders s,"
    " LATERAL temporal_reach(post, seeds => s.id, time => second) r WHERE r.hops > 0",
    "spread": " UNION ALL ".join(
        f"SELECT concat('{p} ', k), v FROM (SELECT unnest(['mean', 'sd']) AS k,"
        f" unnest([mean_size, stddev_size]) AS v FROM cascade_size(office, seeds => {TOP},"
        f" probability => {p}, runs => {RUNS}, seed => 2))"
        for p in CHANCES
    ),
}
QUESTIONS = tuple(URSA_SQL)
ENGINES = ("networkx", "igraph", "python")
TOLERANCE = dict.fromkeys(QUESTIONS, 1e-9) | {"news in time": 0, "mixing": 0, "triad census": 0}
RANDOM = ("rewired copies", "spread")
MODULARITY_GAP = 0.02
TRIADS = ["003", "012", "102", "021D", "021U", "021C", "111D", "111U", "030T", "030C", "201"]
TRIADS += ["120D", "120U", "120C", "210", "300"]


class Unsupported(Exception):
    pass


def tables(data: Path) -> tuple[dict[int, int], list[tuple[int, int]]]:
    import pyarrow.parquet as pq

    n = pq.read_table(data / "nodes.parquet").to_pydict()
    e = pq.read_table(data / "edges.parquet").to_pydict()
    links = [(a, b) for a, b in zip(e["src"], e["dst"], strict=True) if a != b]
    return dict(zip(n["id"], n["department"], strict=True)), links


def summary(name: str, values: list[float]) -> dict[str, float]:
    mean = sum(values) / len(values)
    sd = math.sqrt(sum((v - mean) ** 2 for v in values) / (len(values) - 1))
    return {f"{name} mean": mean, f"{name} sd": sd}


def cell_networkx(q: str, data: Path):
    import networkx as nx

    t0 = time.perf_counter()
    dept, links = tables(data)
    g = nx.Graph() if q == "leiden" else nx.DiGraph()
    g.add_nodes_from((i, {"department": d}) for i, d in dept.items())
    if q == "leiden":  # a link each way is two edges, as Ursa reads them
        for (a, b), w in Counter(tuple(sorted(e)) for e in links).items():
            g.add_edge(a, b, weight=w)
    else:
        g.add_edges_from(links)
    t1 = time.perf_counter()
    if q == "mixing":
        m = nx.attribute_mixing_dict(g, "department")
        ans = {f"{a} {b}": n for a, row in m.items() for b, n in row.items()}
    elif q == "assortativity":
        ans = {"department": nx.attribute_assortativity_coefficient(g, "department")}
    elif q == "constraint":
        ans = {k: v for k, v in nx.constraint(g).items() if v == v}
    elif q == "effective size":
        # Without nodes=, NetworkX 3.7 with SciPy 1.18 gives wrong sizes; with it,
        # about two seconds a person at mid, so 25 or so people spread over the ids. A
        # digraph makes someone who only receives NaN, so the ties go in undirected.
        h = nx.Graph()
        h.add_nodes_from(g)
        h.add_edges_from((a, b, {"tie": 1 + g.has_edge(b, a)}) for a, b in links)
        some = sorted(h)[:: max(1, len(h) // 25)]
        ans = {k: v for k, v in nx.effective_size(h, nodes=some, weight="tie").items() if v == v}
    elif q == "betweenness":
        ans = nx.betweenness_centrality(g, normalized=False)
    elif q == "reciprocity":
        ans = {"office": nx.overall_reciprocity(g)}
    elif q == "triad census":
        ans = nx.triadic_census(g)
    elif q == "leiden":
        groups = nx.community.leiden_communities(g, seed=1, metric="modularity")
        ans = {n: i for i, grp in enumerate(groups) for n in grp}
    elif q == "voterank":
        ans = {n: i for i, n in enumerate(nx.voterank(g, 10), 1)}
    else:
        raise Unsupported(q)
    return ans, t0, t1, time.perf_counter()


def cell_igraph(q: str, data: Path):
    import igraph as ig

    t0 = time.perf_counter()
    dept, links = tables(data)
    ids = sorted(dept)
    at = {v: i for i, v in enumerate(ids)}
    edges = [(at[a], at[b]) for a, b in links]
    g = ig.Graph(n=len(ids), edges=edges, directed=q != "leiden")
    t1 = time.perf_counter()
    random.seed(1)
    if q == "assortativity":
        code = {d: i for i, d in enumerate(sorted(set(dept.values())))}
        ans = {"department": g.assortativity_nominal([code[dept[i]] for i in ids], directed=True)}
    elif q == "constraint":
        ans = {i: v for i, v in zip(ids, g.constraint(), strict=True) if v == v}
    elif q == "betweenness":
        ans = dict(zip(ids, g.betweenness(), strict=True))
    elif q == "reciprocity":
        ans = {"office": g.reciprocity()}
    elif q == "triad census":
        c = g.triad_census()
        ans = {k: getattr(c, f"t{k}") for k in TRIADS}
    elif q == "rewired copies":
        rec, cyc = [], []
        for _ in range(COPIES):
            h = g.copy()
            h.rewire(n=10 * h.ecount())
            c = h.triad_census()
            # cycles of three in each shape, as Ursa counts them
            cyc.append(c.t030C + c.t120C + c.t210 + 2 * c.t300)
            rec.append(h.reciprocity())
        ans = summary("reciprocity", rec) | summary("cycles", cyc)
    elif q == "leiden":
        found = g.community_leiden(objective_function="modularity", n_iterations=-1)
        ans = dict(zip(ids, found.membership, strict=True))
    else:
        raise Unsupported(q)
    return ans, t0, t1, time.perf_counter()


def earliest(groups: list, source: int) -> dict[int, int]:
    """When each person could first have heard: one pass over the emails in time
    order. Emails of one second may follow each other, whatever their order in
    the file, so a second with several is repeated until nothing changes."""
    heard = {source: None}
    for second, emails in groups:
        more = True
        while more:
            more = False
            for a, b in emails:
                if a in heard and b not in heard:
                    heard[b] = second
                    more = len(emails) > 1
    del heard[source]
    return heard


def cell_python(q: str, data: Path):
    import pyarrow.parquet as pq

    t0 = time.perf_counter()
    if q == "news in time":
        t = pq.read_table(data / "timed.parquet").to_pydict()
        by = defaultdict(list)
        for a, b, s in zip(t["src"], t["dst"], t["second"], strict=True):
            by[s].append((a, b))
        groups = sorted(by.items())
        t1 = time.perf_counter()
        ans = {}
        for s in sorted({*t["src"], *t["dst"]}):
            ans |= {f"{s} {v}": at for v, at in earliest(groups, s).items()}
    elif q == "spread":
        dept, links = tables(data)
        out = defaultdict(list)
        for a, b in links:
            out[a].append(b)
        t1 = time.perf_counter()
        seeds = sorted(dept, key=lambda i: (-len(out[i]), i))[:10]
        rng, ans = random.Random(5), {}
        for p in CHANCES:
            sizes = []
            for _ in range(RUNS):
                told, new = set(seeds), list(seeds)
                while new:
                    new = {v for u in new for v in out[u] if rng.random() < p} - told
                    told |= new
                sizes.append(len(told))
            ans |= summary(str(p), sizes)
    elif q == "effective size":  # the definition, on dense matrices, for everyone
        import numpy as np

        dept, links = tables(data)
        ids = sorted(dept)
        at = {v: i for i, v in enumerate(ids)}
        ties = np.zeros((len(ids), len(ids)))
        for a, b in links:
            ties[at[a], at[b]] += 1
            ties[at[b], at[a]] += 1
        t1 = time.perf_counter()
        p = ties / np.maximum(ties.sum(axis=1, keepdims=True), 1)
        m = ties / np.maximum(ties.max(axis=1, keepdims=True), 1)
        size = ((ties > 0) * (1 - p @ m.T)).sum(axis=1)
        ans = {i: size[at[i]] for i in ids if ties[at[i]].any()}
    else:
        raise Unsupported(q)
    return ans, t0, t1, time.perf_counter()


def cell(engine: str, q: str, data: Path, out: Path) -> None:
    import platform
    from importlib.metadata import version

    import pyarrow.parquet  # noqa: F401  (imported outside the clock)

    if engine != "python":
        __import__(engine)
        import scipy.sparse  # noqa: F401  (NetworkX imports it lazily)
    kernel = {"networkx": cell_networkx, "igraph": cell_igraph, "python": cell_python}[engine]
    rec = {"version": platform.python_version() if engine == "python" else version(engine)}
    try:
        ans, t0, t1, t2 = kernel(q, data)
    except Unsupported:
        print(json.dumps(rec | {"status": "unsupported"}))
        return
    out.write_text(json.dumps({str(k): float(v) for k, v in ans.items()}))
    times = {"ingest_s": t1 - t0, "kernel_s": t2 - t1, "end_to_end_s": t2 - t0}
    print(json.dumps(rec | {"status": "ok"} | {k: round(v, 4) for k, v in times.items()}))


def ursa_cell(ursa: str, data: Path, q: str, timeout: float) -> tuple[dict, dict | None]:
    setup = (USECASE / "setup.sql").read_text().replace("{data}", data.as_posix())
    with tempfile.TemporaryDirectory() as work:
        r, out = run_ursa(ursa, Path(work) / "cmp.ursa", setup + "\n" + URSA_SQL[q], timeout)
    rec = {"engine": "ursa", "question": q, "status": r.status, "end_to_end_s": r.wall_s,
           "peak_rss_bytes": r.peak_rss_bytes, "error": r.error}  # fmt: skip
    if r.status != "ok":
        return rec, None
    return rec, {k: float(v) for k, v in list(csv.reader(io.StringIO(out)))[1:]}


def lib_cell(
    python: str, engine: str, data: Path, q: str, timeout: float
) -> tuple[dict, dict | None]:
    rec = {"engine": engine, "question": q}
    with tempfile.TemporaryDirectory() as work:
        ans = Path(work) / "answer.json"
        cmd = [python, __file__, "--cell", f"{engine}:{q}", "--data", str(data)]
        try:
            p = subprocess.run(
                [*cmd, "--answer", str(ans)], capture_output=True, text=True, timeout=timeout
            )
        except subprocess.TimeoutExpired:
            return rec | {"status": "timeout"}, None
        if p.returncode != 0:
            return rec | {"status": "error", "error": "\n".join(p.stderr.splitlines()[-10:])}, None
        rec |= json.loads(p.stdout.strip().splitlines()[-1])
        return rec, json.loads(ans.read_text()) if rec["status"] == "ok" else None


def modularity(data: Path, labels: dict[str, float]) -> float:
    """Every link one undirected edge, as each engine was given it."""
    _, links = tables(data)
    inside, degree = 0, Counter()
    for a, b in links:
        x, y = labels[str(a)], labels[str(b)]
        inside += x == y
        degree[x] += 1
        degree[y] += 1
    m = len(links)
    return inside / m - sum((d / (2 * m)) ** 2 for d in degree.values())


def check(q: str, want: dict | None, got: dict | None, data: Path) -> tuple[str, str]:
    if want is None or got is None:
        return "", ""
    if q == "mixing":  # NetworkX lists some empty pairs
        want, got = ({k: v for k, v in d.items() if v} for d in (want, got))
    if q == "effective size" and got and set(got) < set(want):  # NetworkX: some people
        want = {k: want[k] for k in got}
    if set(got) != set(want):
        return "fail", f"{len(set(got) ^ set(want))} members differ"
    if q == "leiden":
        mw, mg = modularity(data, want), modularity(data, got)
        return ("pass" if abs(mw - mg) <= MODULARITY_GAP else "fail"), f"Q {mg:.4f} (ursa {mw:.4f})"
    if q in RANDOM:
        n, worst = COPIES if q == "rewired copies" else RUNS, 0.0
        for k in [k for k in want if k.endswith(" mean")]:
            sd = k.removesuffix("mean") + "sd"
            error = math.sqrt((want[sd] ** 2 + got[sd] ** 2) / n)
            worst = max(worst, abs(want[k] - got[k]) / error)
        return ("pass" if worst <= 4 else "fail"), f"{worst:.1f} standard errors apart"
    # A score that is 0 in one engine is a rounding error in another.
    worst = max(abs(got[k] - want[k]) / max(abs(want[k]), 1e-3) for k in want)
    ok = worst <= TOLERANCE[q]
    return ("pass" if ok else "fail"), f"{len(want)} compared, max rel diff {worst:.0e}"


def fmt(rec: dict) -> str:
    if rec.get("status") == "unsupported":
        return "unsupported"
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
    ap.add_argument("--cell", help=argparse.SUPPRESS)
    ap.add_argument("--answer", type=Path, help=argparse.SUPPRESS)
    a = ap.parse_args()
    data = a.data.resolve()
    if a.cell:
        cell(*a.cell.split(":"), data, a.answer)
        return 0
    if not a.out:
        ap.error("--out is required")

    version = subprocess.check_output([a.ursa, "--version"], text=True).strip()
    versions = {"ursa": version.removeprefix("ursa ")}
    cells, bad = [], []
    for q in QUESTIONS:
        rec, want = ursa_cell(a.ursa, data, q, a.timeout)
        cells.append(rec)
        print(f"{q:14} ursa      {fmt(rec)} {rec['error'] or ''}", flush=True)
        if want is None:
            bad.append(f"ursa {q}")
        for engine in ENGINES:
            rec, got = lib_cell(a.python, engine, data, q, a.timeout)
            versions.setdefault(engine, rec.get("version", "?"))
            rec["check"], rec["detail"] = check(q, want, got, data)
            cells.append(rec)
            print(f"{q:14} {engine:9} {fmt(rec)} {rec['check']} {rec['detail']}", flush=True)
            if rec["check"] != "pass" and rec["status"] not in ("timeout", "unsupported"):
                print(rec.get("error", ""), file=sys.stderr)
                bad.append(f"{engine} {q}")

    host = host_info()
    a.out.mkdir(parents=True, exist_ok=True)
    meta = {"data": str(a.data), "versions": versions, "host": host}
    (a.out / "results.json").write_text(json.dumps({"meta": meta, "cells": cells}, indent=2) + "\n")
    by = {(c["engine"], c["question"]): c for c in cells}
    made_up = (data / "truth.json").exists()
    lines = [
        "## An organisation's email: Ursa, NetworkX, igraph and plain Python",
        "",
        f"- Data: `{a.data.name}`" + (" (GENERATED, not SNAP's data)" if made_up else ""),
        f"- Host: {host_name(host)}, {host['cpus']} CPUs, {gb(host.get('mem_bytes', 0))} GB",
        "- Versions: " + ", ".join(f"{k} {v}" for k, v in versions.items()),
        "",
        "Seconds. Ursa: the whole process, files to answer. The others: files to"
        " answer, kernel alone in brackets, imports and Python's start not timed.",
        "",
        "| Question | ursa | networkx | igraph | python | checks |",
        "|---|---:|---:|---:|---:|---|",
    ]
    for q in QUESTIONS:
        row = [by[(e, q)] for e in ENGINES]
        notes = "; ".join(f"{c['engine']} {c['check']} ({c['detail']})" for c in row if c["check"])
        times = " | ".join(fmt(c) for c in (by[("ursa", q)], *row))
        lines.append(f"| {q} | {times} | {notes} |")
    (a.out / "summary.md").write_text("\n".join(lines) + "\n")
    print(f"wrote {a.out / 'results.json'} and {a.out / 'summary.md'}")
    if bad:
        print(f"compare.py: failed or wrong: {', '.join(bad)}", file=sys.stderr)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
