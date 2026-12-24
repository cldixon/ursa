"""Ursa, NetworkX and igraph on the co-purchase questions, each answer checked
against Ursa's.

Every cell (engine x question) is its own process with a time limit, so its
time is its own and a failure is recorded, not dropped. ``ursa`` is measured
end to end (files to answer) by the shared runner; a library cell is this same
script with ``--cell``, which times ingest (Parquet to graph) and the kernel
apart and leaves imports outside the clock.
Checks: PageRank, clustering, Jaccard, betweenness and assortativity to a
tolerance; for communities, modularity within 0.02 of Ursa's, computed here
with numpy for every engine; for random walks, which are random in each
engine, the share of visits per product against the exact expected share
(``exact_visits``, powers of the transition matrix), for Ursa too. How far a
right sampler lands from it depends on how many products are in reach, so the
bar is measured: as many walks drawn here with numpy, and a fifth of slack.

    python compare.py --out /tmp/co-purchase-cmp --python .venv/bin/python \\
        [--data usecases/co-purchase/sample] [--ursa PATH] [--timeout 600]

Needs numpy, scipy, pyarrow, networkx and igraph (versions in usecase.toml).
"""

from __future__ import annotations

import argparse
import csv
import functools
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

WALKS, STEPS, PAIRS, ENDS = 20000, 8, 5000, 100
BEST = (
    "(SELECT id FROM products WHERE department = '{}' AND salesrank IS NOT NULL"
    f" ORDER BY salesrank, id LIMIT {ENDS})"
)
URSA_SQL = {
    "pagerank": "SELECT id, pagerank FROM pagerank(store, direction => 'out',"
    " tol => 1e-12, max_iter => 1000)",
    "clustering": "SELECT id, clustering_coefficient FROM clustering_coefficient(store)",
    "jaccard": "SELECT concat(id, ',', other), similarity FROM node_similarity(store,"
    " pairs => (SELECT src, dst FROM also_bought ORDER BY src, dst LIMIT"
    f" {PAIRS}), direction => 'both')",
    "between": "SELECT id, 2 * betweenness_subset FROM betweenness_subset(store,"
    f" source => {BEST.format('Book')}, target => {BEST.format('Music')},"
    " direction => 'both')",
    "assortativity": "SELECT 'shelf', assortativity FROM assortativity(store,"
    " attribute => category, direction => 'both')",
    "louvain": "SELECT id, louvain FROM louvain(store, seed => 1)",
    "leiden": "SELECT id, leiden FROM leiden(store, seed => 1)",
    "walk": "SELECT id, count(*) FROM random_walk(store,"
    " seeds => (SELECT id FROM shown ORDER BY salesrank, id LIMIT 1),"
    f" steps => {STEPS}, walks_per_node => {WALKS}, direction => 'both', random_seed => 7)"
    " WHERE step > 0 GROUP BY id",
}
QUESTIONS = tuple(URSA_SQL)
ENGINES = ("networkx", "igraph")
TOLERANCE = {
    "pagerank": 1e-6,
    "clustering": 1e-9,
    "jaccard": 1e-9,
    "between": 1e-6,
    "assortativity": 1e-9,
}
MODULARITY_GAP = 0.02
WALK_SLACK = 1.2


def tables(data: Path):
    import pyarrow.parquet as pq

    n = pq.read_table(data / "nodes.parquet", columns=["id", "department", "category", "salesrank"])
    e = pq.read_table(data / "edges.parquet")
    return n.to_pydict(), e.column("src").to_numpy(), e.column("dst").to_numpy()


def best(nodes: dict, department: str) -> list[int]:
    rows = zip(nodes["salesrank"], nodes["id"], nodes["department"], strict=True)
    return [i for _, i in sorted((r, i) for r, i, d in rows if d == department and r)[:ENDS]]


def shown(nodes: dict, src, dst) -> int:
    """The best seller in ``setup.sql``'s view of the same name."""
    from collections import Counter

    out, into = Counter(src.tolist()), Counter(dst.tolist())
    rows = zip(nodes["salesrank"], nodes["id"], strict=True)
    return min((r, i) for r, i in rows if r and out[i] >= 5 and into[i] >= 20)[1]


def pairs(src, dst) -> list[tuple[int, int]]:
    return sorted(zip(src.tolist(), dst.tolist(), strict=True))[:PAIRS]


def cell_networkx(q: str, data: Path):
    import itertools
    import random
    from collections import Counter

    import networkx as nx
    import scipy.sparse  # noqa: F401  (nx.pagerank imports it lazily)

    t0 = time.perf_counter()
    nodes, src, dst = tables(data)
    g = nx.DiGraph() if q == "pagerank" else nx.Graph()
    if q in ("louvain", "leiden", "walk"):
        # a link each way is two edges, as Ursa reads them: here, weight 2
        g.add_nodes_from(nodes["id"])
        for a, b in zip(src.tolist(), dst.tolist(), strict=True):
            w = g[a][b]["weight"] + 1 if g.has_edge(a, b) else 1
            g.add_edge(a, b, weight=w)
    else:
        g.add_nodes_from(nodes["id"])
        g.add_edges_from(zip(src.tolist(), dst.tolist(), strict=True))
    t1 = time.perf_counter()
    if q == "pagerank":
        ans = nx.pagerank(g, alpha=0.85, max_iter=1000, tol=1e-12 / len(g))
    elif q == "clustering":
        ans = nx.clustering(g)
    elif q == "jaccard":
        ans = {f"{a},{b}": s for a, b, s in nx.jaccard_coefficient(g, pairs(src, dst))}
    elif q == "between":
        ans = nx.betweenness_centrality_subset(g, best(nodes, "Book"), best(nodes, "Music"))
        ans = {k: 2 * v for k, v in ans.items()}
    elif q == "assortativity":
        cat = dict(zip(nodes["id"], nodes["category"], strict=True))
        g.remove_nodes_from([n for n, c in cat.items() if c is None])
        nx.set_node_attributes(g, {n: cat[n] for n in g}, "category")
        ans = {"shelf": nx.attribute_assortativity_coefficient(g, "category")}
    elif q == "walk":
        start, rng, ans = shown(nodes, src, dst), random.Random(1), Counter()
        for _ in range(WALKS):
            path = nx.random_walk(g, start=start, weight="weight", seed=rng)
            ans.update(itertools.islice(path, 1, STEPS + 1))
    else:
        if q == "louvain":
            groups = nx.community.louvain_communities(g, seed=1)
        else:  # its default metric is 'cpm', the constant Potts model
            groups = nx.community.leiden_communities(g, seed=1, metric="modularity")
        ans = {n: i for i, grp in enumerate(groups) for n in grp}
    return ans, t0, t1, time.perf_counter()


def cell_igraph(q: str, data: Path):
    import random

    import igraph as ig
    import numpy as np

    t0 = time.perf_counter()
    nodes, src, dst = tables(data)
    ids = np.array(nodes["id"])  # sorted by prep.py
    e = np.column_stack([np.searchsorted(ids, src), np.searchsorted(ids, dst)])
    g = ig.Graph(n=len(ids), edges=e, directed=q == "pagerank")
    if q in ("clustering", "jaccard", "between", "assortativity"):
        g.simplify()
    t1 = time.perf_counter()
    at = {int(v): i for i, v in enumerate(ids)}
    random.seed(1)
    if q == "pagerank":
        vals = g.pagerank(damping=0.85)
    elif q == "clustering":
        vals = g.transitivity_local_undirected(mode="zero")
    elif q == "jaccard":
        ps = pairs(src, dst)
        s = g.similarity_jaccard(pairs=[(at[a], at[b]) for a, b in ps], loops=False)
        return {f"{a},{b}": x for (a, b), x in zip(ps, s, strict=True)}, t0, t1, time.perf_counter()
    elif q == "between":
        s, t = ([at[i] for i in best(nodes, d)] for d in ("Book", "Music"))
        # like NetworkX, counts a pair of an undirected graph one half
        vals = [2 * v for v in g.betweenness(directed=False, sources=s, targets=t)]
    elif q == "assortativity":
        g.vs["category"] = nodes["category"]
        h = g.induced_subgraph([v.index for v in g.vs if v["category"] is not None])
        code = {c: i for i, c in enumerate(sorted(set(h.vs["category"])))}
        r = h.assortativity_nominal([code[c] for c in h.vs["category"]], directed=False)
        return {"shelf": r}, t0, t1, time.perf_counter()
    elif q == "walk":
        seed = at[shown(nodes, src, dst)]
        seen: dict[int, int] = {}
        for _ in range(WALKS):
            for v in g.random_walk(seed, STEPS)[1:]:
                seen[int(ids[v])] = seen.get(int(ids[v]), 0) + 1
        return seen, t0, t1, time.perf_counter()
    elif q == "louvain":
        vals = g.community_multilevel().membership
    else:
        vals = g.community_leiden(objective_function="modularity", n_iterations=-1).membership
    return dict(zip(ids.tolist(), vals, strict=True)), t0, t1, time.perf_counter()


def cell(engine: str, q: str, data: Path, out: Path) -> None:
    from importlib.metadata import version

    import pyarrow.parquet  # noqa: F401  (imported outside the clock)

    __import__(engine)
    ans, t0, t1, t2 = (cell_networkx if engine == "networkx" else cell_igraph)(q, data)
    out.write_text(json.dumps({str(k): float(v) for k, v in ans.items()}))
    print(
        json.dumps(
            {
                "status": "ok",
                "version": version(engine),
                "ingest_s": round(t1 - t0, 4),
                "kernel_s": round(t2 - t1, 4),
                "end_to_end_s": round(t2 - t0, 4),
            }
        )
    )


def ursa_cell(ursa: str, data: Path, q: str, timeout: float) -> tuple[dict, dict | None]:
    setup = (USECASE / "setup.sql").read_text().replace("{data}", data.as_posix())
    with tempfile.TemporaryDirectory() as work:
        r, out = run_ursa(ursa, Path(work) / "cmp.ursa", setup + "\n" + URSA_SQL[q], timeout)
    rec = {
        "engine": "ursa",
        "question": q,
        "status": r.status,
        "end_to_end_s": r.wall_s,
        "peak_rss_bytes": r.peak_rss_bytes,
        "error": r.error,
    }
    if r.status != "ok":
        return rec, None
    return rec, {k: float(v) for k, v in list(csv.reader(io.StringIO(out)))[1:]}


def lib_cell(
    python: str, engine: str, data: Path, q: str, timeout: float
) -> tuple[dict, dict | None]:
    rec = {"engine": engine, "question": q}
    with tempfile.TemporaryDirectory() as work:
        ans = Path(work) / "answer.json"
        cmd = [
            python,
            __file__,
            "--cell",
            f"{engine}:{q}",
            "--data",
            str(data),
            "--answer",
            str(ans),
        ]
        t0 = time.monotonic()
        try:
            p = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout)
        except subprocess.TimeoutExpired:
            return rec | {"status": "timeout"}, None
        if p.returncode != 0:
            return rec | {"status": "error", "error": "\n".join(p.stderr.splitlines()[-10:])}, None
        rec |= json.loads(p.stdout.strip().splitlines()[-1])
        rec["process_s"] = round(time.monotonic() - t0, 3)
        return rec, json.loads(ans.read_text()) if rec["status"] == "ok" else None


def modularity(data: Path, labels: dict) -> float:
    """Every link one undirected edge, as each engine was given it."""
    import numpy as np

    nodes, src, dst = tables(data)
    ids = np.array(nodes["id"])
    lab = np.array([labels[str(i)] for i in ids])
    _, lab = np.unique(lab, return_inverse=True)
    a, b = lab[np.searchsorted(ids, src)], lab[np.searchsorted(ids, dst)]
    m = len(src)
    deg = np.bincount(np.concatenate([a, b]), minlength=lab.max() + 1)
    return float((a == b).sum() / m - ((deg / (2 * m)) ** 2).sum())


@functools.cache
def exact_visits(data: Path) -> tuple[dict[str, float], float]:
    """The expected share of visits per product over steps 1 to ``STEPS``, and
    the total variation distance from it of ``WALKS`` walks drawn here."""
    import numpy as np
    import scipy.sparse as sp

    nodes, src, dst = tables(data)
    ids = np.array(nodes["id"])
    a, b = np.searchsorted(ids, src), np.searchsorted(ids, dst)
    n = len(ids)
    adj = sp.csr_matrix((np.ones(2 * len(a)), (np.r_[a, b], np.r_[b, a])), shape=(n, n))
    deg = np.asarray(adj.sum(axis=1)).ravel()
    step = sp.diags(1 / np.maximum(deg, 1)) @ adj
    at = np.zeros(n)
    at[np.searchsorted(ids, shown(nodes, src, dst))] = 1
    total = np.zeros(n)
    for _ in range(STEPS):
        at = at @ step
        total += at
    exact = total / STEPS
    # The same walks by a plain sampler: every row of adj, one entry an edge.
    order = np.argsort(np.r_[a, b], kind="stable")
    ends, start = np.r_[b, a][order], np.r_[0, np.cumsum(deg).astype(np.int64)]
    rng, visits = np.random.default_rng(1), np.zeros(n)
    here = np.full(WALKS, np.searchsorted(ids, shown(nodes, src, dst)))
    for _ in range(STEPS):
        here = ends[start[here] + rng.integers(0, deg[here].astype(np.int64))]
        visits += np.bincount(here, minlength=n)
    noise = float(np.abs(visits / visits.sum() - exact).sum() / 2)
    return {str(ids[i]): float(exact[i]) for i in np.nonzero(exact)[0]}, noise


def check(q: str, want: dict | None, got: dict | None, data: Path) -> tuple[str, str]:
    if want is None or got is None:
        return "", ""
    if q == "walk":
        (exact, noise), n = exact_visits(data), sum(got.values())
        tv = sum(abs(got.get(k, 0) / n - exact.get(k, 0)) for k in set(got) | set(exact)) / 2
        ok = tv <= WALK_SLACK * noise
        return ("pass" if ok else "fail"), f"{tv:.3f} from the exact shares, noise {noise:.3f}"
    if set(got) != set(want):
        return "fail", f"{len(set(got) ^ set(want))} members differ"
    if q in ("louvain", "leiden"):
        mw, mg = modularity(data, want), modularity(data, got)
        return ("pass" if abs(mw - mg) <= MODULARITY_GAP else "fail"), f"Q {mg:.4f} (ursa {mw:.4f})"
    worst = max(abs(got[k] - want[k]) / max(abs(want[k]), 1e-9) for k in want)
    return ("pass" if worst <= TOLERANCE[q] else "fail"), f"max rel diff {worst:.1e}"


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
        rec["check"] = ""
        if q == "walk":
            rec["check"], rec["detail"] = check(q, want, want, data)
        cells.append(rec)
        print(f"{q:14} ursa      {fmt(rec)} {rec['check']} {rec.get('detail', '')}", flush=True)
        if want is None or rec["check"] == "fail":
            bad.append(f"ursa {q}")
        for engine in ENGINES:
            rec, got = lib_cell(a.python, engine, data, q, a.timeout)
            versions.setdefault(engine, rec.get("version", "?"))
            rec["check"], rec["detail"] = check(q, want, got, data)
            cells.append(rec)
            print(f"{q:14} {engine:9} {fmt(rec)} {rec['check']} {rec['detail']}", flush=True)
            if rec["check"] != "pass" and rec["status"] != "timeout":
                bad.append(f"{engine} {q}")

    host = host_info()
    a.out.mkdir(parents=True, exist_ok=True)
    meta = {"data": str(a.data), "versions": versions, "host": host}
    (a.out / "results.json").write_text(json.dumps({"meta": meta, "cells": cells}, indent=2) + "\n")
    by = {(c["engine"], c["question"]): c for c in cells}
    lines = [
        "## Product co-purchase: Ursa, NetworkX and igraph",
        "",
        f"- Data: `{a.data.name}`"
        + (" (GENERATED, not Amazon data)" if (data / "truth.json").exists() else ""),
        f"- Host: {host_name(host)}, {host['cpus']} CPUs, {gb(host.get('mem_bytes', 0))} GB",
        "- Versions: " + ", ".join(f"{k} {v}" for k, v in versions.items()),
        "",
        "Seconds. Ursa: the whole process, files to answer. The libraries: files to"
        " answer, kernel alone in brackets, imports and Python's start not timed.",
        "",
        "| Question | ursa | networkx | igraph | networkx check | igraph check |",
        "|---|---:|---:|---:|---|---|",
    ]
    for q in QUESTIONS:
        notes = []
        for e in ENGINES:
            c = by[(e, q)]
            notes.append(f"{c['check']} ({c['detail']})" if c["check"] else c["status"])
        times = " | ".join(fmt(by[(e, q)]) for e in ("ursa", *ENGINES))
        lines.append(f"| {q} | {times} | {' | '.join(notes)} |")
    lines += ["", f"Ursa's own walk: {by[('ursa', 'walk')].get('detail', 'no answer')}."]
    (a.out / "summary.md").write_text("\n".join(lines) + "\n")
    print(f"wrote {a.out / 'results.json'} and {a.out / 'summary.md'}")
    if bad:
        print(f"compare.py: failed or wrong: {', '.join(bad)}", file=sys.stderr)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
