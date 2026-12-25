"""Ursa, NetworKit, NetworkX and GAP on the web graph: PageRank, components,
breadth-first search, harmonic centrality and Louvain, each answer checked
against Ursa's.

Every cell (engine x question) is its own process with a time limit, so its
time is its own and a failure is recorded, not dropped. ``ursa`` is measured
end to end (file to answer) by the shared runner; a library cell is this same
script with ``--cell``, which times ingest (Parquet to graph) and the kernel
apart and leaves imports outside the clock. GAP reads a text edge list, which
is written once, outside every clock; its ingest is what it prints as read
plus build time, and its kernel is its trial time.

Checks against ``ursa``: a tolerance for PageRank and harmonic centrality; the
same partition for components; the same distance to the same domains for BFS;
modularity within 0.02 of Ursa's for Louvain, which is randomised. GAP prints
a summary, not an answer per node, so it is checked on what it prints (see
README.md), on top of its own ``-v`` verifier.

A library that is not installed is a row that says so, not a failure; an
answer that differs, an error or a timeout is one.

Usage::

    python compare.py --out /tmp/common-crawl-cmp --python .venv/bin/python \\
        [--data usecases/common-crawl/sample] [--gap DIR] [--ursa PATH] [--timeout 600]

Needs ``networkit``, ``networkx`` and ``pyarrow`` in ``--python`` (the versions
pinned in ``usecase.toml``); this script needs ``networkx`` and ``pyarrow``
too, for modularity. ``--gap`` is a built checkout of github.com/sbeamer/gapbs.
"""

from __future__ import annotations

import argparse
import csv
import importlib.util
import io
import json
import os
import re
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

FIRST = "(SELECT id FROM top_domains WHERE hc_pos = 1)"
URSA_SQL = {
    "pagerank": "SELECT id, pagerank FROM pagerank(web, tol => 1e-12, max_iter => 1000)",
    "components": "SELECT id, connected_components FROM connected_components(web)",
    "strong_components": (
        "SELECT id, connected_components FROM connected_components(web, mode => 'strong')"
    ),
    "bfs": f"SELECT id, CAST(distance AS BIGINT) FROM distances(web, source => {FIRST})",
    "harmonic_cut": "SELECT id, harmonic FROM harmonic(top_web, direction => 'in')",
    "louvain": "SELECT id, louvain FROM louvain(web, seed => 1)",
}
QUESTIONS = tuple(URSA_SQL)
ENGINES = ("networkit", "networkx", "gap")
UNSUPPORTED = {
    ("gap", "strong_components"),
    ("gap", "harmonic_cut"),
    ("gap", "louvain"),
}
TOLERANCE = {"pagerank": 1e-6, "harmonic_cut": 1e-9}
MODULARITY_GAP = 0.02


def read_links(data: Path, question: str):
    """The node ids in order, and an iterator over the links: batches of the
    two ends, as places in that order (32-bit numbers). The cut of the real
    graph has 93 million links, and its ids run to 126 million."""
    import numpy as np
    import pyarrow.parquet as pq

    top = "top_" if question == "harmonic_cut" else ""
    nodes = np.sort(pq.read_table(data / f"{top}nodes.parquet", columns=["id"])["id"].to_numpy())

    def links():
        f = pq.ParquetFile(data / f"{top}edges.parquet")
        for b in f.iter_batches(batch_size=1 << 21, columns=["src", "dst"], use_threads=False):
            yield tuple(
                np.searchsorted(nodes, b.column(i).to_numpy()).astype(np.uint32) for i in (0, 1)
            )

    return nodes, links()


def read_columns(data: Path, question: str):
    """The same, with all links at once: node ids, sources, targets."""
    import numpy as np

    nodes, links = read_links(data, question)
    src, dst = zip(*links, strict=True)
    return nodes, np.concatenate(src), np.concatenate(dst)


def first_domain(data: Path) -> int:
    import pyarrow.parquet as pq

    t = pq.read_table(data / "top_nodes.parquet", columns=["id", "hc_pos"]).to_pydict()
    return t["id"][t["hc_pos"].index(1)]


def groups_to_labels(groups) -> dict:
    return {n: i for i, g in enumerate(groups) for n in g}


def cell_networkx(question: str, data: Path, source: int):
    import networkx as nx
    import scipy.sparse  # noqa: F401  (nx.pagerank imports it lazily)

    t0 = time.perf_counter()
    nodes, src, dst = read_columns(data, question)
    g = nx.DiGraph()
    g.add_nodes_from(nodes.tolist())
    g.add_edges_from(zip(nodes[src].tolist(), nodes[dst].tolist(), strict=True))
    t1 = time.perf_counter()
    if question == "pagerank":
        # NetworkX stops when the L1 change is below n * tol, Ursa below tol.
        ans = nx.pagerank(g, alpha=0.85, max_iter=1000, tol=1e-12 / len(g))
    elif question == "components":
        ans = groups_to_labels(nx.weakly_connected_components(g))
    elif question == "strong_components":
        ans = groups_to_labels(nx.strongly_connected_components(g))
    elif question == "bfs":
        ans = dict(nx.single_source_shortest_path_length(g, source))
    elif question == "harmonic_cut":
        ans = nx.harmonic_centrality(g)
    else:
        ans = groups_to_labels(nx.community.louvain_communities(g.to_undirected(), seed=1))
    return ans, t0, t1, time.perf_counter(), nx.__version__


def cell_networkit(question: str, data: Path, source: int):
    import networkit as nk
    import numpy as np

    t0 = time.perf_counter()
    nodes, links = read_links(data, question)
    g = nk.Graph(len(nodes), directed=question != "louvain")
    # A batch at a time: handing over every link at once needs far more memory.
    for src, dst in links:
        # It measures harmonic centrality from a node, not to it.
        g.addEdges((dst, src) if question == "harmonic_cut" else (src, dst))
    t1 = time.perf_counter()
    if question == "pagerank":
        sinks = nk.centrality.SinkHandling.DistributeSinks
        a = nk.centrality.PageRank(g, damp=0.85, tol=1e-12, distributeSinks=sinks)
        a.maxIterations = 1000
        values = a.run().scores()
    elif question == "components":
        values = nk.components.WeaklyConnectedComponents(g).run().getPartition().getVector()
    elif question == "strong_components":
        values = nk.components.StronglyConnectedComponents(g).run().getPartition().getVector()
    elif question == "bfs":
        d = nk.distance.BFS(g, int(np.searchsorted(nodes, source)), storePaths=False)
        values = [int(x) if x < len(nodes) else None for x in d.run().getDistances()]
    elif question == "harmonic_cut":
        values = nk.centrality.HarmonicCloseness(g, normalized=False).run().scores()
    else:
        nk.setSeed(1, False)
        g.removeMultiEdges()  # a pair linked both ways is one edge, as in NetworkX
        values = nk.community.PLM(g).run().getPartition().getVector()
    t2 = time.perf_counter()
    ans = {n: v for n, v in zip(nodes.tolist(), values, strict=True) if v is not None}
    return ans, t0, t1, t2, nk.__version__


def cell(engine: str, question: str, data: Path, out: Path) -> None:
    """One library cell: print its timings as JSON, write its answer to ``out``."""
    import pyarrow.parquet  # noqa: F401  (imported outside the clock)

    run = cell_networkx if engine == "networkx" else cell_networkit
    ans, t0, t1, t2, version = run(question, data, first_domain(data))
    out.write_text(json.dumps({str(k): v for k, v in ans.items()}))
    rec = {"engine": engine, "question": question, "version": version}
    rec.update(ingest_s=round(t1 - t0, 4), kernel_s=round(t2 - t1, 4))
    rec.update(end_to_end_s=round(t2 - t0, 4))
    print(json.dumps(rec))


def ursa_cell(
    ursa: str, data: Path, question: str, timeout: float, index_first: bool
) -> tuple[dict, dict | None]:
    setup = (USECASE / "setup.sql").read_text().replace("{data}", data.as_posix())
    with tempfile.TemporaryDirectory() as work:
        db, wall, peak = Path(work) / "cmp.ursa", 0.0, 0
        if index_first:
            graph = "top_web" if question == "harmonic_cut" else "web"
            count = f"SELECT max(degree) AS d FROM degree({graph}, direction => 'in')"
            r, _ = run_ursa(ursa, db, setup + "\n" + count, timeout)
            wall, peak, setup = r.wall_s, r.peak_rss_bytes or 0, ""
        r, out = run_ursa(ursa, db, setup + "\n" + URSA_SQL[question], timeout)
    rec = {"engine": "ursa", "question": question, "status": r.status}
    peak = max(peak, r.peak_rss_bytes or 0)
    rec.update(end_to_end_s=round(wall + r.wall_s, 3), peak_rss_bytes=peak, error=r.error)
    if r.status != "ok":
        return rec, None
    kind = float if question in TOLERANCE else int
    return rec, {k: kind(v) for k, v in list(csv.reader(io.StringIO(out)))[1:]}


def py_cell(
    python: str, engine: str, data: Path, question: str, timeout: float
) -> tuple[dict, dict | None]:
    rec = {"engine": engine, "question": question}
    with tempfile.TemporaryDirectory() as work:
        ans = Path(work) / "answer.json"
        cmd = [python, __file__, "--cell", question, "--engine", engine]
        cmd += ["--data", str(data), "--answer", str(ans)]
        t0 = time.monotonic()
        try:
            p = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout)
        except subprocess.TimeoutExpired:
            return {**rec, "status": "timeout"}, None
        if p.returncode != 0:
            if f"No module named '{engine}'" in p.stderr:
                return {**rec, "status": "not installed"}, None
            err = "\n".join(p.stderr.splitlines()[-10:])
            return {**rec, "status": "error", "error": err}, None
        rec = json.loads(p.stdout.strip().splitlines()[-1])
        rec.update(status="ok", process_s=round(time.monotonic() - t0, 3))
        return rec, json.loads(ans.read_text())


def gap_cell(gap: Path, edges: Path, question: str, source: int, timeout: float):
    """GAP's own printed summary of its answer: the five best PageRank scores,
    the number of components and the largest, or how many nodes BFS reached."""
    rec = {"engine": "gap", "question": question}
    binary, extra = {
        "pagerank": ("pr", ["-i", "1000", "-t", "1e-12"]),
        "components": ("cc", []),
        "bfs": ("bfs", ["-r", str(source)]),
    }[question]
    cmd = [str(gap / binary), "-f", str(edges), "-n", "1", "-a", "-v", *extra]
    t0 = time.monotonic()
    try:
        p = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout)
    except subprocess.TimeoutExpired:
        return {**rec, "status": "timeout"}, None
    text = p.stdout
    if p.returncode != 0 or not re.search(r"Verification:\s+PASS", text):
        return {**rec, "status": "error", "error": (p.stderr or text)[-500:]}, None
    clock = {k: float(v) for k, v in re.findall(r"(Read|Build|Trial) Time:\s+([\d.]+)", text)}
    ingest = clock["Read"] + clock.get("Build", 0.0)
    rec.update(status="ok", process_s=round(time.monotonic() - t0, 3), ingest_s=round(ingest, 5))
    rec.update(kernel_s=clock["Trial"], end_to_end_s=round(ingest + clock["Trial"], 5))
    pairs = [(int(a), float(b)) for a, b in re.findall(r"^(\d+):([\d.e+-]+)$", text, re.M)]
    if question == "pagerank":
        return rec, {"top": pairs}
    if question == "components":
        n = int(re.search(r"There are (\d+) components", text)[1])
        return rec, {"components": n, "largest": int(pairs[0][1])}
    return rec, {"reached": int(re.search(r"BFS Tree has (\d+) nodes", text)[1])}


def check_gap(question: str, want: dict, got: dict) -> tuple[str, str]:
    if question == "pagerank":
        # GAP lets the score of a page with no links out leak away. What is
        # left is the same ranking times a constant, so compare the ratios.
        top = [n for n, _ in got["top"]]
        ours = sorted(want, key=lambda k: (-want[k], int(k)))[: len(top)]
        ratio = [want[str(n)] / v for n, v in got["top"]]
        spread = max(ratio) / min(ratio) - 1
        ok = [str(n) for n in top] == ours and spread < 1e-4
        return ("pass" if ok else "fail"), f"top {len(top)} in order, ratio spread {spread:.0e}"
    if question == "components":
        sizes: dict[int, int] = {}
        for v in want.values():
            sizes[v] = sizes.get(v, 0) + 1
        ok = (len(sizes), max(sizes.values())) == (got["components"], got["largest"])
        return ("pass" if ok else "fail"), f"{got['components']} components, as printed"
    ok = got["reached"] == len(want)
    return ("pass" if ok else "fail"), f"{got['reached']} reached, as printed"


def modularity(data: Path, labels: dict) -> float:
    """Newman's modularity on the simple undirected graph, as NetworkX defines
    it, in NumPy: NetworkX cannot hold the real cut."""
    import numpy as np

    nodes, src, dst = read_columns(data, "louvain")
    n = len(nodes)
    pairs = np.minimum(src, dst).astype(np.int64)
    pairs *= n
    pairs += np.maximum(src, dst)
    del src, dst
    pairs.sort()  # a pair linked both ways is one edge
    group = np.unique([labels[str(v)] for v in nodes.tolist()], return_inverse=True)[1]
    links = inside = 0
    ends = np.zeros(int(group.max()) + 1, dtype=np.int64)
    last = -1
    for i in range(0, len(pairs), 1 << 22):
        part = pairs[i : i + (1 << 22)]
        new = np.diff(part, prepend=last) != 0
        last, part = part[-1], part[new]
        a, b = group[part // n], group[part % n]
        links += len(part)
        inside += int((a == b).sum())
        ends += np.bincount(a, minlength=len(ends)) + np.bincount(b, minlength=len(ends))
    return inside / links - float(((ends / (2 * links)) ** 2).sum())


def check(question: str, want: dict, got: dict, data: Path) -> tuple[str, str]:
    if set(got) != set(want):
        return "fail", f"{len(set(got) ^ set(want))} nodes differ"
    if question == "louvain":
        mw, mg = modularity(data, want), modularity(data, got)
        ok = abs(mw - mg) <= MODULARITY_GAP
        return ("pass" if ok else "fail"), f"Q {mg:.4f} (ursa {mw:.4f})"
    if question.endswith("components"):
        pairs = {(want[k], got[k]) for k in want}
        n = len(set(want.values()))
        ok = len(pairs) == n == len(set(got.values()))
        return ("pass" if ok else "fail"), f"{n} components, the same"
    if question == "bfs":
        bad = sum(got[k] != want[k] for k in want)
        return ("fail", f"{bad} differ") if bad else ("pass", f"{len(want)} distances, exact")
    worst = max(abs(got[k] - want[k]) / max(abs(want[k]), 1e-12) for k in want)
    return ("pass" if worst <= TOLERANCE[question] else "fail"), f"max rel diff {worst:.0e}"


def fmt(rec: dict) -> str:
    if rec.get("status") != "ok":
        return rec.get("status", "?")
    if "kernel_s" in rec:
        return f"{rec['end_to_end_s']:.4f} ({rec['kernel_s']:.4f})"
    return f"{rec['end_to_end_s']:.3f}"


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--data", type=Path, default=USECASE / "sample")
    ap.add_argument("--out", type=Path)
    ap.add_argument("--python", default=sys.executable, help="Python with the libraries")
    ap.add_argument("--gap", type=Path, help="a built gapbs checkout (default: leave GAP out)")
    built = USECASE.parent.parent / "target" / "release" / "ursa"
    ap.add_argument(
        "--ursa", default=shutil.which("ursa") or (str(built) if built.exists() else "ursa")
    )
    ap.add_argument("--timeout", type=float, default=600)
    ap.add_argument(
        "--index-first",
        action="store_true",
        help="ursa: build the stored index in a process of its own (its time is counted),"
        " which needs less memory at once",
    )
    ap.add_argument("--engines", default=",".join(ENGINES), help="default: %(default)s")
    ap.add_argument("--questions", default=",".join(QUESTIONS), help="default: all")
    ap.add_argument("--cell", choices=QUESTIONS, help=argparse.SUPPRESS)
    ap.add_argument("--engine", choices=ENGINES, help=argparse.SUPPRESS)
    ap.add_argument("--answer", type=Path, help=argparse.SUPPRESS)
    a = ap.parse_args()
    questions, engines = a.questions.split(","), a.engines.split(",")
    if not set(questions) <= set(QUESTIONS) or not set(engines) <= set(ENGINES):
        ap.error(f"--questions are {', '.join(QUESTIONS)}; --engines are {', '.join(ENGINES)}")
    data = a.data.resolve()
    repo = USECASE.parent.parent
    shown = data.relative_to(repo) if data.is_relative_to(repo) else data
    if a.cell:
        cell(a.engine, a.cell, data, a.answer)
        return 0
    if not a.out:
        ap.error("--out is required")
    missing = [m for m in ("networkx", "pyarrow") if not importlib.util.find_spec(m)]
    if missing:
        ap.error(f"this Python needs {' and '.join(missing)}, for the checks")
    a.out.mkdir(parents=True, exist_ok=True)

    source = first_domain(data)
    edges = a.out.resolve() / "edges.el"
    if a.gap:
        # GAP makes a node of every number up to the largest, so number them.
        import numpy as np

        ids, src, dst = read_columns(data, "bfs")
        gap_source = int(np.searchsorted(ids, source))
        with open(edges, "w") as f:
            for i in range(0, len(src), 1 << 20):
                ends = (x[i : i + (1 << 20)].tolist() for x in (src, dst))
                f.writelines(f"{s} {d}\n" for s, d in zip(*ends, strict=True))
        del src, dst

    version = subprocess.check_output([a.ursa, "--version"], text=True).strip()
    cells, bad = [], []
    for q in questions:
        rec, want = ursa_cell(a.ursa, data, q, a.timeout, a.index_first)
        cells.append(rec)
        print(f"{q:18} ursa       {fmt(rec)}", flush=True)
        if want is None:
            bad.append(f"ursa {q}")
        for engine in ENGINES:
            got = None
            if engine not in engines:
                rec = {"engine": engine, "question": q, "status": "not run"}
            elif (engine, q) in UNSUPPORTED:
                rec = {"engine": engine, "question": q, "status": "unsupported"}
            elif engine != "gap":
                rec, got = py_cell(a.python, engine, data, q, a.timeout)
            elif a.gap:
                rec, got = gap_cell(a.gap.resolve(), edges, q, gap_source, a.timeout)
                if got and "top" in got:
                    got["top"] = [(int(ids[n]), v) for n, v in got["top"]]
            else:
                rec = {"engine": engine, "question": q, "status": "not installed"}
            if want is not None and got is not None:
                rec["check"], rec["detail"] = (
                    check_gap(q, want, got) if engine == "gap" else check(q, want, got, data)
                )
            cells.append(rec)
            print(
                f"{q:18} {engine:10} {fmt(rec)}  {rec.get('check', '')} {rec.get('detail', '')}",
                flush=True,
            )
            fine = rec.get("status") in ("unsupported", "not installed", "not run")
            if rec.get("check") != "pass" and not fine:
                bad.append(f"{engine} {q}")
    edges.unlink(missing_ok=True)

    host = host_info()
    versions = {"ursa": version.removeprefix("ursa ")}
    versions.update({c["engine"]: c["version"] for c in cells if "version" in c})
    if a.gap:
        rev = subprocess.run(
            ["git", "-C", str(a.gap), "rev-parse", "--short", "HEAD"],
            capture_output=True,
            text=True,
        ).stdout.strip()
        versions["gap"] = f"commit {rev or 'unknown'}"
    threads = os.environ.get("OMP_NUM_THREADS")
    meta = {"data": str(shown), "versions": versions, "host": host, "omp_num_threads": threads}
    (a.out / "results.json").write_text(json.dumps({"meta": meta, "cells": cells}, indent=2) + "\n")
    by = {(c["engine"], c["question"]): c for c in cells}
    lines = [
        "## The web graph: Ursa, NetworKit, NetworkX and GAP",
        "",
        f"- Data: `{shown}`",
        f"- Host: {host_name(host)}, {host['cpus']} CPUs, {gb(host.get('mem_bytes', 0))} GB",
        "- Versions: " + ", ".join(f"{k} {v}" for k, v in versions.items()),
        f"- Threads: OMP_NUM_THREADS={threads or 'unset'} for NetworKit and GAP; Ursa's default",
        "",
        "Seconds. Ursa: the whole process, file to answer. The others: file to answer"
        " with the kernel alone in brackets; Python's start and imports are not in it."
        + (" Ursa's index was built in a process of its own, counted in its time." * a.index_first),
        "",
        "| Question | ursa | networkit | networkx | gap |",
        "|---|---:|---:|---:|---:|",
    ]
    for q in questions:
        lines.append(f"| {q} | " + " | ".join(fmt(by[(e, q)]) for e in ("ursa", *ENGINES)) + " |")
    lines += ["", "| Question | networkit | networkx | gap |", "|---|---|---|---|"]
    for q in questions:
        got = [by[(e, q)] for e in ENGINES]
        said = [f"{c['check']}: {c['detail']}" if "check" in c else c["status"] for c in got]
        lines.append(f"| {q}, checked | " + " | ".join(said) + " |")
    (a.out / "summary.md").write_text("\n".join(lines) + "\n")
    print(f"wrote {a.out / 'results.json'} and {a.out / 'summary.md'}")
    if bad:
        print(f"compare.py: failed or wrong: {', '.join(bad)}", file=sys.stderr)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
