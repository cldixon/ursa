"""Ursa, GAP, NetworKit, igraph and NetworkX on one of the standard graphs,
through the shared engines in ``usecases/_engines/``: every cell its own process
with a time limit, every answer checked against Ursa's.

Writes to ``--out``:

- ``checks.md``: which engines ran and agreed, without a single time in it;
- ``summary.md``: a leaderboard, the kernel alone and files to answer, at each
  number of threads in ``--threads`` (``1,all`` shows who is faster per core);
- ``results.json``: every measurement.

On the sample it also runs ``validate.py`` against the Graphalytics reference
outputs there. An engine that is not installed is a row that says so and not a
failure. An error, a timeout or a different answer is a failure, and the exit
status is 1.

Left out, because it would not finish or would mean nothing: NetworkX above
2,000,000 stored edges, exact betweenness where nodes times edges is above
2,000,000,000, and shortest weighted paths on a graph without weights.

Usage::

    python usecases/standard-graphs/compare/compare.py --size com-Orkut \\
        --threads 1,all --out /tmp/com-Orkut --python .venv/bin/python

``--report`` also writes both tables to ``reports/``, to commit: from a quiet
machine only. ``--data`` takes any directory ``prep.py`` wrote, instead of ``--size``. GAP is
looked for where ``usecases/_engines/gap/build.sh`` puts it, or in ``$GAPBS_DIR``.
"""

from __future__ import annotations

import argparse
import importlib.util
import json
import multiprocessing
import os
import sys
import tempfile
import time
from concurrent.futures import ProcessPoolExecutor
from concurrent.futures.process import BrokenProcessPool
from pathlib import Path

import pyarrow.parquet as pq

USECASE = Path(__file__).resolve().parent.parent
ENGINES_DIR = USECASE.parent / "_engines"
sys.path.insert(0, str(USECASE))

# This use case's modules first: _engines/ has a prep.py too.
import validate  # noqa: E402
from fetch import CACHE  # noqa: E402
from prep import default_ursa  # noqa: E402

sys.path.insert(0, str(ENGINES_DIR))

import engines  # noqa: E402
from usecase import machine_label, release  # noqa: E402

_spec = importlib.util.spec_from_file_location("_engines_prep", ENGINES_DIR / "prep.py")
engines_prep = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(engines_prep)

ALGOS = ("pagerank", "wcc", "scc", "triangle_count", "louvain", "bfs", "sssp", "betweenness")
ENGINES = ("gap", "networkit", "igraph", "networkx")
NETWORKX_EDGES = 2_000_000
BETWEENNESS_WORK = 2_000_000_000


def prepare(data: Path, out: Path) -> tuple[dict, dict]:
    """The graph as every shared engine reads it, and its ``params`` row."""
    params = pq.read_table(data / "params.parquet").to_pylist()[0]
    roots = {r["n"]: r["id"] for r in pq.read_table(data / "roots.parquet").to_pylist()}
    cols = ["src", "dst"] + (["weight"] if params["weighted"] else [])
    e = pq.read_table(data / "edges.parquet", columns=cols)
    meta = engines_prep.prepare(
        e["src"].to_numpy(),
        e["dst"].to_numpy(),
        out,
        nodes=pq.read_table(data / "nodes.parquet")["id"].to_numpy(),
        weight=e["weight"].to_numpy() if params["weighted"] else None,
        source=roots[1],
        origin=params["name"],
    )
    return meta, params


def left_out(meta: dict) -> dict[tuple[str, str], str]:
    """``(engine or "", algorithm or "")`` to why it is not run on this graph."""
    out = {}
    if meta["m"] > NETWORKX_EDGES:
        out["networkx", ""] = f"NetworkX is run up to {NETWORKX_EDGES:,} stored edges"
    if meta["n"] * meta["m"] > BETWEENNESS_WORK:
        out["", "betweenness"] = "exact betweenness is run on small graphs only"
    if meta["weights"] == "none":
        out["", "sssp"] = "the graph has no weights"
    return out


def cells(graph: Path, names: list[str], algo: str, limits: engines.Limits) -> list[dict]:
    """``engines.compare`` for one algorithm, except that running out of memory
    outside a cell (making GAP's files and checking answers happen here, in NumPy)
    is a row that says so and not the end of the run."""
    check = engines.Checker(graph)
    rec, want = engines.algorithm("ursa", algo, graph, limits)
    rows = [rec]
    print(engines.line(rec), flush=True)
    for engine in names:
        rec = {"engine": engine, "algo": algo}
        try:
            rec, got = engines.algorithm(engine, algo, graph, limits)
            if got is not None and want is not None:
                rec["correct"], rec["check"] = check(algo, want, got)
        except MemoryError as e:
            why = "no memory left to check it" if rec.get("status") else "no memory left to run it"
            rec = {**rec, "status": "memory", "note": f"{why}, outside the engine: {e}"}
        if note := engines.pin_note(rec):
            rec["note"] = note
        rows.append(rec)
        print(engines.line(rec), flush=True)
    return rows


def alone(fn, *args):
    """``fn`` in a process of its own, so that its memory is given back."""
    ctx = multiprocessing.get_context("spawn")
    with ProcessPoolExecutor(max_workers=1, mp_context=ctx) as pool:
        return pool.submit(fn, *args).result()


def state(r: dict) -> str:
    """What to call a cell: ``unsupported`` covers an engine that is not here."""
    note = r.get("note", "")
    if r["status"] == "unsupported" and ("not installed" in note or "is not built" in note):
        return "not installed"
    return r["status"]


def checks_md(meta: dict, rows: list[dict], refs: list[dict]) -> str:
    out = [
        f"## The standard graphs: do the answers agree? ({meta['name']})",
        "",
        f"- Graph: {meta['n']:,} nodes, {meta['m']:,} stored edges"
        f" ({'directed' if meta['directed'] else 'undirected, each edge both ways'})",
        "- Versions: " + ", ".join(f"{k} {v}" for k, v in meta["versions"].items()),
        "",
        "Each answer is compared with Ursa's by the rules in `usecases/_engines/README.md`.",
        "There are no timings here on purpose.",
        "",
        "| Algorithm | " + " | ".join(meta["engines"]) + " |",
        "|---" * (len(meta["engines"]) + 1) + "|",
    ]
    for algo in meta["algos"]:
        cells = []
        for engine in meta["engines"]:
            r = next(r for r in rows if (r["engine"], r["algo"]) == (engine, algo))
            verdict = {True: "pass: ", False: "**FAIL**: "}.get(r.get("correct"), "")
            cells.append(verdict + r["check"] if verdict else state(r))
        out.append(f"| {algo} | " + " | ".join(cells) + " |")
    if meta["left_out"]:
        out += ["", *(f"- Left out: {why}." for why in meta["left_out"])]
    if refs:
        out += [
            "",
            "### Against Graphalytics reference outputs, by LDBC's rules",
            "",
            "| Graph | Algorithm | Result | |",
            "|---|---|---|---|",
            *(f"| {r['graph']} | {r['algorithm']} | {r['status']} | {r['detail']} |" for r in refs),
        ]
    return "\n".join(out) + "\n"


def summary_md(meta: dict, rows: list[dict]) -> str:
    host = meta["host"]
    names = ["ursa", *meta["engines"]]
    out = [
        f"## The standard graphs: {meta['name']} ({meta['n']:,} nodes, {meta['m']:,} stored edges)",
        "",
        f"- Host: {engines.host_name(host)}, {host['cpus']} CPUs,"
        f" {engines.gb(host.get('mem_bytes', 0))} GB; load when it started: {meta['load']}",
        "- Versions: " + ", ".join(f"{k} {v}" for k, v in meta["versions"].items()),
        "",
        "Seconds: the kernel alone, with the graph loaded, then files to answer in brackets."
        " GAP has no second figure: it reads files of its own. The two clocks do not cover"
        " quite the same work in every engine: see `usecases/_engines/README.md`.",
        "",
        "| Algorithm | Threads | " + " | ".join(names) + " |",
        "|---|---:" + "|---:" * len(names) + "|",
    ]
    for algo in meta["algos"]:
        for t in meta["threads"]:
            cells = []
            for name in names:
                r = next(
                    r for r in rows if (r["engine"], r["algo"], r["threads"]) == (name, algo, t)
                )
                if r["status"] != "ok":
                    cells.append(state(r))
                    continue
                whole = f" ({engines.secs(r['end_to_end_s'])})" if r.get("end_to_end_s") else ""
                wrong = " **WRONG**" if r.get("correct") is False else ""
                cells.append(engines.secs(r["kernel_s"]) + whole + wrong)
            out.append(f"| {algo} | {t} | " + " | ".join(cells) + " |")
    if meta["left_out"]:
        out += ["", *(f"- Left out: {why}." for why in meta["left_out"])]
    return "\n".join(out) + "\n"


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    where = ap.add_mutually_exclusive_group()
    where.add_argument("--data", type=Path, help="a directory from prep.py; default: the sample")
    where.add_argument("--size", help="a graph in the cache")
    ap.add_argument("--cache", type=Path, default=CACHE, help=f"default {CACHE}")
    ap.add_argument("--out", required=True, type=Path)
    ap.add_argument("--python", default=sys.executable, help="Python with the engines")
    ap.add_argument("--ursa", default=default_ursa())
    ap.add_argument("--timeout", type=float, default=600, help="seconds per cell")
    ap.add_argument("--mem-limit-gb", type=float, default=0, help="per cell (0: none)")
    ap.add_argument("--threads", default="all", help="comma-separated counts; all: every CPU")
    ap.add_argument("--engines", default=",".join(ENGINES))
    ap.add_argument("--algos", default=",".join(ALGOS))
    ap.add_argument("--report", action="store_true", help="also write the tables to reports/")
    a = ap.parse_args()
    cached = a.size and a.size != "sample"
    data = (a.cache / a.size if cached else a.data or USECASE / "sample").resolve()
    cpus = os.cpu_count() or 1
    threads = list(dict.fromkeys(cpus if t == "all" else int(t) for t in a.threads.split(",")))
    a.out.mkdir(parents=True, exist_ok=True)
    load = os.getloadavg()[0] if hasattr(os, "getloadavg") else 0.0

    refs: list[dict] = []
    rows: list[dict] = []
    if data == USECASE / "sample":
        for raw in validate.samples():
            refs += validate.validate(a.ursa, raw)
        print("\n".join(map(validate.line, refs)), flush=True)
    with tempfile.TemporaryDirectory(prefix="standard-graphs-", dir=a.out) as work:
        graph = Path(work) / "graph"
        try:
            meta, params = alone(prepare, data, graph)
        except (MemoryError, BrokenProcessPool) as e:
            sys.exit(f"compare.py: preparing {data.name} for the libraries ran out of memory: {e}")
        skip = left_out(meta)
        names = [e for e in a.engines.split(",") if e and (e, "") not in skip]
        algos = [x for x in a.algos.split(",") if x and ("", x) not in skip]
        for t in threads:
            limits = engines.Limits(
                python=a.python,
                ursa=a.ursa,
                timeout=a.timeout,
                mem_limit_gb=a.mem_limit_gb,
                threads=t,
            )
            print(f"-- {params['name']}, {t} thread(s)", flush=True)
            for algo in algos:
                rows += [{**r, "threads": t} for r in alone(cells, graph, names, algo, limits)]
    meta.update(
        name=params["name"],
        directed=params["directed"],
        engines=names,
        algos=algos,
        threads=threads,
        load=f"{load:.1f}",
        left_out=list(skip.values()),
        timeout=a.timeout,
        mem_limit_gb=a.mem_limit_gb,
        host=engines.host_info(),
        finished=time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        versions={
            r["engine"]: r["version"]
            for r in rows
            if r.get("version") and r["status"] != "unsupported"
        },
    )
    (a.out / "results.json").write_text(
        json.dumps({"meta": meta, "cells": rows, "references": refs}, indent=2) + "\n"
    )
    checks, summary = checks_md(meta, rows, refs), summary_md(meta, rows)
    (a.out / "checks.md").write_text(checks)
    (a.out / "summary.md").write_text(summary)
    print(f"wrote checks.md, summary.md and results.json to {a.out}")
    if a.report:
        label, version = machine_label(meta["host"]), release(meta["versions"]["ursa"])
        name = f"{meta['finished'][:10]}-{label}-{meta['name']}-{version}-compare.md"
        (USECASE / "reports").mkdir(exist_ok=True)
        (USECASE / "reports" / name).write_text(summary + "\n" + checks)
        print(f"wrote reports/{name}")
    bad = engines.failed(rows) + [
        f"{r['graph']} {r['algorithm']}" for r in refs if r["status"] in ("FAIL", "no reference")
    ]
    if bad:
        print(f"compare.py: failed or wrong: {', '.join(bad)}", file=sys.stderr)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
