"""The shared comparison engines, each cell a process with a time and a memory
limit, each answer checked against Ursa's.

As a program: every engine on every algorithm of one prepared graph::

    python engines.py --graph /tmp/engines/karate --out /tmp/engines/karate-out \\
        --ursa target/release/ursa [--engines duckdb,networkit] [--algos bfs,wcc]

It writes ``results.json`` and ``summary.md`` and exits 1 if an engine failed or
disagreed with Ursa. An ``unsupported`` cell is a result, not a failure.

As a library, from a use case's ``compare.py`` (see README.md)::

    import engines
    limits = engines.Limits(python=a.python, ursa=a.ursa, timeout=600)
    rec, answer = engines.algorithm("networkit", "pagerank", graph_dir, limits)
    rec, rows = engines.sql("duckdb", QUERY, data, limits, setup=SETUP)
    rec, rows = engines.call("networkx", HERE / "questions.py", "blast_radius", data, limits)

Every record has ``status`` (``ok``, ``unsupported``, ``error``, ``timeout`` or
``memory``), and when ``ok`` the clocks ``end_to_end_s`` and ``kernel_s``.
``compare`` adds ``loaded_s`` (see ``loaded``).
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import signal
import statistics
import subprocess
import sys
import tempfile
import time
from dataclasses import dataclass
from pathlib import Path

import numpy as np

HERE = Path(__file__).resolve().parent
for p in (HERE, HERE.parent / "_runner"):
    if str(p) not in sys.path:
        sys.path.insert(0, str(p))

import adapters  # noqa: E402
import base  # noqa: E402
from adapters import ALGOS, ENGINES  # noqa: E402
from pins import PINS  # noqa: E402
from ursa_runner import gb, host_info, host_name  # noqa: E402

_compare = base.compare()
_cell = base.cell

Answer = tuple[np.ndarray, np.ndarray]

URSA_GRAPH = """
CREATE VIEW e AS SELECT * FROM '{graph}/edges.parquet';
CREATE VIEW n AS SELECT * FROM '{graph}/nodes.parquet';
CREATE PROPERTY GRAPH g VERTEX TABLES (n KEY (id)) EDGE TABLES (
  e SOURCE KEY (src) REFERENCES n (id) DESTINATION KEY (dst) REFERENCES n (id));
"""
URSA_HIERARCHY = """
CREATE VIEW f AS SELECT src, dst FROM e WHERE {keep};
CREATE PROPERTY GRAPH h VERTEX TABLES (n KEY (id)) EDGE TABLES (
  f SOURCE KEY (src) REFERENCES n (id) DESTINATION KEY (dst) REFERENCES n (id));
"""
URSA_SQL = {
    # The first six are benchmarks/compare/compare.py's calls.
    **{algo: f"SELECT id, {col} AS value FROM {fn}" for algo, (fn, col) in _compare.SQL.items()},
    "triangle_count": ("SELECT 0 AS id, sum(triangle_count) / 3 AS value FROM triangle_count(g)"),
    "bfs": "SELECT id, distance AS value FROM distances(g, source => {source})",
    "reach": ("SELECT id, 1 AS value FROM distances(g, source => {source}) WHERE id <> {source}"),
    "sssp": (
        "SELECT id, distance AS value FROM distances(g, source => {source}, weight => weight)"
    ),
    "betweenness": "SELECT id, betweenness AS value FROM betweenness(g)",
    "chains": (
        "SELECT id, count(*) AS value FROM GRAPH_TABLE (g"
        " MATCH (a)-[x]->(b)-[y]->(c) COLUMNS (a.id AS id)) GROUP BY id"
    ),
    "hierarchy": "SELECT id, layer AS value FROM topological_sort(h)",
}


@dataclass
class Limits:
    """How cells run: the interpreter with the engines, and each cell's limits."""

    python: str = sys.executable
    ursa: str = "ursa"
    timeout: float = 600
    mem_limit_gb: float = 0  # 0: none
    threads: int = os.cpu_count() or 1
    warm_limit: float = 60  # skip the second run when the first took longer
    source: int | None = None  # bfs, reach, sssp; None: the graph's own

    def env(self) -> dict[str, str]:
        env = dict(os.environ)
        for v in (*_compare.THREAD_VARS, "ENGINE_THREADS"):
            env[v] = str(self.threads)
        if self.source is not None:
            env["ENGINE_SOURCE"] = str(self.source)
        return env

    def run(self, cmd: list[str]) -> dict:
        return run_limited(cmd, self.env(), self.timeout, int(self.mem_limit_gb * 1e9))


def _memory(pid: int) -> tuple[int, int]:
    """A process's memory now and at its peak (``VmRSS``, ``VmHWM``), in bytes."""
    now = peak = 0
    try:
        with open(f"/proc/{pid}/status") as f:
            for row in f:
                if row.startswith("VmRSS:"):
                    now = int(row.split()[1]) * 1024
                elif row.startswith("VmHWM:"):
                    peak = int(row.split()[1]) * 1024
    except (OSError, ValueError, IndexError):
        pass  # it has just ended, or this is not Linux
    return now, peak


def run_limited(cmd: list[str], env: dict, timeout: float, mem_limit: int) -> dict:
    """``benchmarks/compare/compare.py``'s function of this name, with the peak
    memory read from ``/proc``. On Linux ``ru_maxrss`` starts at the size of the
    process that started the cell, so once this driver has loaded a large answer
    every smaller cell would report the driver's memory as its own."""
    if not sys.platform.startswith("linux"):
        return _compare.run_limited(cmd, env, timeout, mem_limit)
    status, peak, t0 = "ok", 0, time.monotonic()
    with tempfile.TemporaryFile() as out, tempfile.TemporaryFile() as err:
        proc = subprocess.Popen(cmd, stdout=out, stderr=err, env=env, start_new_session=True)
        while True:
            pid, wait_status, usage = os.wait4(proc.pid, os.WNOHANG)
            if pid:
                break
            now, high = _memory(proc.pid)
            peak = max(peak, high)
            if mem_limit and now > mem_limit:
                status = "memory"
            elif time.monotonic() - t0 > timeout:
                status = "timeout"
            if status != "ok":
                os.killpg(proc.pid, signal.SIGKILL)
                _, wait_status, usage = os.wait4(proc.pid, 0)
                break
            time.sleep(0.01)
        wall = time.monotonic() - t0
        proc.returncode = code = os.waitstatus_to_exitcode(wait_status)
        out.seek(0)
        err.seek(0)
        stdout, stderr = (f.read().decode("utf-8", "replace") for f in (out, err))
    error = ""
    if status == "ok" and code != 0:
        status = "error"
        error = "\n".join(stderr.strip().splitlines()[-6:])
        if code < 0:
            error += f"\nkilled by {signal.Signals(-code).name}"
        error = error.strip() or f"exit status {code}"
    return {
        "status": status,
        "error": error,
        "wall_s": wall,
        "user_s": usage.ru_utime,
        "sys_s": usage.ru_stime,
        "peak_rss_bytes": peak,
        "stdout": stdout,
    }


def _record(base: dict, r: dict) -> dict:
    keep = ("status", "error", "user_s", "sys_s", "peak_rss_bytes")
    return {**base, **{k: r[k] for k in keep}, "process_s": r["wall_s"]}


def _engine_cell(rec: dict, args: list[str], limits: Limits) -> dict:
    """Run ``engine_cell.py`` and merge what it printed into the record."""
    cmd = [limits.python, "-I", str(HERE / "engine_cell.py"), "--engine", rec["engine"]]
    r = limits.run([*cmd, *args, "--warm-limit", str(limits.warm_limit)])
    rec = _record(rec, r)
    if r["status"] == "ok":
        rec.update(json.loads(r["stdout"].strip().splitlines()[-1]))
    return rec


_installed: dict[str, dict] = {}


def _missing(rec: dict, limits: Limits) -> dict | None:
    """The record of a cell whose engine could not be installed, else None.
    Only DuckPGQ is fetched at run time; it is tried once per Python and run."""
    if rec["engine"] != "duckpgq":
        return None
    if limits.python not in _installed:
        _installed[limits.python] = _engine_cell({"engine": "duckpgq"}, ["--install"], limits)
    tried = _installed[limits.python]
    if tried["status"] == "ok":
        return None
    return {**rec, **{k: tried[k] for k in ("status", "note", "error") if tried.get(k)}}


def algorithm(engine: str, algo: str, graph: Path, limits: Limits) -> tuple[dict, Answer | None]:
    """One shared algorithm on a graph from ``prep.py``: ``(record, (ids, values))``."""
    graph = Path(graph).resolve()
    if engine == "ursa":
        return _ursa(algo, graph, limits)
    rec: dict = {"engine": engine, "algo": algo}
    g = adapters.Graph(graph)
    why = adapters.why_unsupported(engine, algo, g.meta)
    if why:
        return {**rec, "status": "unsupported", "note": why}, None
    with tempfile.TemporaryDirectory(prefix="ursa-engines-") as work:
        if engine == "gap":
            return _gap(rec, algo, g, limits, Path(work) / "raw")
        if missing := _missing(rec, limits):
            return missing, None
        out = Path(work) / "answer.npz"
        args = ["--algo", algo, "--graph", str(graph), "--out", str(out)]
        rec = _engine_cell(rec, args, limits)
        if rec["status"] != "ok":
            return rec, None
        with np.load(out) as z:
            return rec, _by_id(z["ids"], z["values"])


def sql(
    engine: str, query: str, data: Path, limits: Limits, *, setup: str = ""
) -> tuple[dict, list | None]:
    """A use case's own SQL in DuckDB or DuckPGQ: ``(record, rows)``. ``{data}``
    in either text is the data directory. ``setup`` is on the ingest clock."""
    if engine not in ("duckdb", "duckpgq"):
        raise ValueError(f"{engine} does not run SQL")
    if missing := _missing({"engine": engine}, limits):
        return missing, None
    with tempfile.TemporaryDirectory(prefix="ursa-engines-") as work:
        w = Path(work)
        (w / "query.sql").write_text(query)
        (w / "setup.sql").write_text(setup)
        args = ["--sql", str(w / "query.sql"), "--setup", str(w / "setup.sql")]
        args += ["--data", str(Path(data).resolve()), "--out", str(w / "rows.json")]
        rec = _engine_cell({"engine": engine}, args, limits)
        ok = rec["status"] == "ok"
        return rec, json.loads((w / "rows.json").read_text()) if ok else None


def call(
    engine: str, file: Path, question: str, data: Path, limits: Limits
) -> tuple[dict, list | None]:
    """A use case's own Python for a library: ``(record, rows)``. ``file`` defines
    ``ingest(data, question)`` and ``kernel(handle, question)``."""
    with tempfile.TemporaryDirectory(prefix="ursa-engines-") as work:
        out = Path(work) / "rows.json"
        args = ["--call", f"{Path(file).resolve()}:{question}"]
        args += ["--data", str(Path(data).resolve()), "--out", str(out)]
        rec = _engine_cell({"engine": engine, "question": question}, args, limits)
        return rec, json.loads(out.read_text()) if rec["status"] == "ok" else None


def _by_id(ids: np.ndarray, values: np.ndarray) -> Answer:
    order = np.argsort(ids, kind="stable")
    return np.asarray(ids)[order], np.asarray(values)[order]


def _gap(rec: dict, algo: str, g, limits: Limits, raw: Path) -> tuple[dict, Answer | None]:
    from adapters import gap

    if limits.source is not None:
        os.environ["ENGINE_SOURCE"] = str(limits.source)
    try:
        t0 = time.perf_counter()
        cmd = gap.command(g, algo, raw, limits.warm_limit)
        convert_s = time.perf_counter() - t0
        rec["version"] = gap.version()
        r = limits.run(cmd)
        rec = _record(rec, r)
        if r["status"] != "ok":
            return rec, None
        rec.update(json.loads(r["stdout"].strip().splitlines()[-1]))
        rec.update(convert_s=convert_s, end_to_end_s=None)
        return rec, _by_id(*gap.collect(g, algo, raw))
    except adapters.Unsupported as e:
        return {**rec, "status": "unsupported", "note": str(e)}, None
    finally:
        if limits.source is not None:
            del os.environ["ENGINE_SOURCE"]


_RUN_TIME = re.compile(r"^Run Time \(s\): real ([0-9.]+)", re.M)


def _ursa(algo: str, graph: Path, limits: Limits) -> tuple[dict, Answer | None]:
    """Ursa, the reference: one process that defines the graph over the files and
    asks the question twice. The first answer includes building the index."""
    import pyarrow.parquet as pq

    g = adapters.Graph(graph)
    rec = {"engine": "ursa", "algo": algo, "version": ursa_version(limits.ursa)}
    if algo in adapters.NEEDS_WEIGHTS and g.meta.get("weights", "none") == "none":
        return {**rec, "status": "unsupported", "note": "the graph has no weights"}, None
    setup = URSA_GRAPH
    if algo == "hierarchy":
        keep = "true" if g.meta.get("hierarchy") == "all" else "src < dst"
        setup += URSA_HIERARCHY.replace("{keep}", keep)
    query = URSA_SQL[algo]
    if "{source}" in query:
        source = g.source_id if limits.source is None else limits.source
        query = query.replace("{source}", str(source))
    with tempfile.TemporaryDirectory(prefix="ursa-engines-") as work:
        w = Path(work)
        # Without the cache the second run would only read the first one's answer back.
        lines = [f"SET threads = {limits.threads};", "SET ursa.result_cache = false;"]
        lines += [".timer on", setup]
        lines += [f"COPY ({query}) TO '{(w / f'{i}.parquet').as_posix()}';" for i in (1, 2)]
        (w / "run.sql").write_text("\n".join(lines).replace("{graph}", graph.as_posix()))
        r = limits.run([limits.ursa, "--no-init", "--format", "csv", "-f", str(w / "run.sql")])
        rec = _record(rec, r)
        if r["status"] != "ok":
            return rec, None
        times = [float(t) for t in _RUN_TIME.findall(r["stdout"])]
        rec.update(end_to_end_s=sum(times[:-1]), kernel_s=times[-1], warm_s=times[-1])
        t = pq.read_table(w / "1.parquet")
        return rec, _by_id(t.column("id").to_numpy(), t.column("value").to_numpy())


def ursa_version(ursa: str) -> str:
    return subprocess.check_output([ursa, "--version"], text=True).strip().removeprefix("ursa ")


EXACT = {"triangle_count", "bfs", "reach", "chains", "hierarchy"}
REL_TOL = {"sssp": 1e-9, "betweenness": 1e-6}


class Checker:
    """Compares an engine's answer with Ursa's. The rules for the first six
    algorithms are ``benchmarks/compare/compare.py``'s."""

    def __init__(self, graph: Path):
        self.graph = Path(graph)
        self._modularity = None

    def __call__(self, algo: str, want: Answer, got: Answer) -> tuple[bool, str]:
        if algo not in EXACT and algo not in REL_TOL:
            if algo == "louvain" and self._modularity is None:
                self._modularity = _compare.Modularity(self.graph)
            ok, detail = _compare.check(algo, want, got, self._modularity)
            return bool(ok), detail
        (wi, wv), (gi, gv) = want, got
        if not np.array_equal(wi, gi):
            return False, f"{len(np.setxor1d(wi, gi)):,} nodes in one answer only"
        wv, gv = wv.astype(np.float64), gv.astype(np.float64)
        if algo in EXACT:
            bad = int((wv != gv).sum())
            same = (
                f"exact, {int(wv[0]):,}" if algo == "triangle_count" else f"exact, {len(wv):,} rows"
            )
            return bad == 0, f"{bad:,} values differ" if bad else same
        # Relative, but not finer than the tolerance of the typical value.
        scale = np.maximum(np.abs(wv), np.abs(wv).mean())
        worst = float((np.abs(wv - gv) / np.where(scale > 0, scale, 1)).max(initial=0))
        return worst <= REL_TOL[algo], f"max rel diff {worst:.1e}, {len(wv):,} rows"


def pin_note(rec: dict) -> str:
    """Says so when a cell ran a version other than the pinned one."""
    want = PINS["python"].get(rec["engine"])
    got = rec.get("version")
    return f"version {got}, pinned {want}" if want and got and got != want else ""


def loaded(rec: dict) -> float:
    """Seconds with the graph loaded, by one rule for every engine: the second run
    in the process. Ursa's first run builds its index, and the others' first run
    starts their threads. A first run over ``warm_limit`` stands in for a second."""
    warm = rec.get("warm_s")
    return rec["kernel_s"] if warm is None else warm


def middle(runs: list[dict]) -> dict:
    """One record for a cell that ran several times: the median of each clock. A
    run that failed or gave a different answer is the cell's result."""
    for r in runs:
        if r["status"] != "ok":
            return {**r, "runs": len(runs)}
        if r.get("correct") is False:
            return {**r, "loaded_s": loaded(r), "runs": len(runs)}
    clocks = {}
    for k in ("ingest_s", "read_s", "kernel_s", "end_to_end_s", "warm_s", "process_s"):
        if None not in (seen := [r.get(k) for r in runs]):
            clocks[k] = statistics.median(seen)
    clocks["loaded_s"] = statistics.median(map(loaded, runs))
    peak = max(r["peak_rss_bytes"] for r in runs)
    each = [{"loaded_s": loaded(r), "end_to_end_s": r["end_to_end_s"]} for r in runs]
    return {**runs[0], **clocks, "peak_rss_bytes": peak, "runs": len(runs), "each": each}


def compare(
    graph: Path, engines: list[str], algos: list[str], limits: Limits, say=print, runs: int = 1
) -> list[dict]:
    """Every cell, one at a time; a record each, checked. With ``runs``, the engines
    take turns, so that a slow spell of the machine falls on all of them, and each
    turn is a new process. A cell that fails is not run again."""
    check, rows = Checker(graph), []
    for algo in algos:
        seen: dict[str, list[dict]] = {e: [] for e in ("ursa", *engines)}
        want = None
        for turn in range(runs):
            for engine, before in seen.items():
                if len(before) < turn or (before and before[-1]["status"] != "ok"):
                    continue
                rec = {"engine": engine, "algo": algo}
                try:
                    rec, got = algorithm(engine, algo, graph, limits)
                    if engine == "ursa":
                        want = want or got
                    elif got is not None and want is not None:
                        rec["correct"], rec["check"] = check(algo, want, got)
                except MemoryError as e:
                    # Making GAP's files and checking answers happen here, in NumPy.
                    why = "check" if rec.get("status") else "run"
                    note = f"no memory left to {why} it, outside the engine: {e}"
                    rec = {**rec, "status": "memory", "note": note}
                if note := pin_note(rec):
                    rec["note"] = note
                before.append(rec)
        for before in seen.values():
            rows.append(middle(before))
            say(line(rows[-1]))
    return rows


def failed(rows: list[dict]) -> list[str]:
    """Cells that broke or disagreed with Ursa, or could not be checked."""
    return [
        f"{r['engine']} {r['algo']}"
        for r in rows
        if r["status"] not in ("ok", "unsupported")
        or (r["status"] == "ok" and r["engine"] != "ursa" and r.get("correct") is not True)
    ]


def secs(v: float | None) -> str:
    if v is None:
        return ""
    return f"{v:.{6 if v < 0.001 else 4 if v < 0.1 else 3 if v < 10 else 1}f}"


def line(r: dict) -> str:
    head = f"{r['algo']:14} {r['engine']:10} {r['status']:11}"
    if r["status"] == "ok":
        verdict = {True: "pass ", False: "FAIL ", None: ""}[r.get("correct")] + r.get("check", "")
        return f"{head} {secs(r['end_to_end_s']):>8} {secs(r['loaded_s']):>8}  {verdict}"
    why = (r.get("note") or r.get("error") or "").splitlines()
    return f"{head} {why[-1][:150] if why else ''}"


def summary_md(meta: dict, rows: list[dict]) -> str:
    host = meta["host"]
    out = [
        f"## Shared engines on {meta['graph']} ({meta['m']:,} edges, {meta['n']:,} nodes)",
        "",
        f"- Host: {host_name(host)}, {host['cpus']} CPUs, {gb(host.get('mem_bytes', 0))} GB",
        f"- Threads per engine: {meta['threads']}; limits per cell: {meta['timeout']:.0f} s"
        + (f", {meta['mem_limit_gb']} GB" if meta["mem_limit_gb"] else ""),
        "- Versions: " + ", ".join(f"{k} {v}" for k, v in meta["versions"].items()),
        "",
        "Seconds. End to end: files to answer. Loaded: a second run, with the graph in memory."
        + (f" The middle of {meta['runs']} runs." if meta["runs"] > 1 else ""),
        "",
        "| Algorithm | Engine | End to end | Loaded | Peak RSS (GB) | Against Ursa |",
        "|---|---|---:|---:|---:|---|",
    ]
    notes: dict[str, list[str]] = {}
    for r in rows:
        name = f"| {r['algo']} | {r['engine']} |"
        if r["status"] == "ok":
            mem = f"{r['peak_rss_bytes'] / 1e9:.2f}"
            verdict = {True: "pass: ", False: "**FAIL**: ", None: ""}[r.get("correct")]
            verdict += r.get("check", "") or ("reference" if r["engine"] == "ursa" else "")
            clocks = f" {secs(r['end_to_end_s'])} | {secs(r['loaded_s'])} | {mem} |"
            out.append(f"{name}{clocks} {verdict} |")
        else:
            out.append(f"{name} **{r['status']}** | | | |")
        note = r.get("note") or r.get("error")
        if note:
            notes.setdefault(f"{r['engine']}, {r['status']}: {note}", []).append(r["algo"])
    if notes:
        out += ["", "Notes:", ""]
        out += [f"- {', '.join(a)}: {' '.join(n.split())}" for n, a in notes.items()]
    return "\n".join(out) + "\n"


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--graph", required=True, type=Path, help="a directory from prep.py")
    ap.add_argument("--out", required=True, type=Path)
    ap.add_argument("--engines", default=",".join(ENGINES))
    ap.add_argument("--algos", default=",".join(ALGOS))
    ap.add_argument("--skip", default="", help="algorithms to leave out, comma-separated")
    ap.add_argument("--ursa", default=shutil.which("ursa") or "ursa")
    ap.add_argument("--python", default=sys.executable, help="Python with the engines")
    ap.add_argument("--timeout", type=float, default=600, help="seconds per cell")
    ap.add_argument("--mem-limit-gb", type=float, default=0, help="per cell (0: none)")
    ap.add_argument("--threads", type=int, default=os.cpu_count())
    ap.add_argument("--warm-limit", type=float, default=60)
    ap.add_argument("--runs", type=int, default=1, help="of each cell; the middle one counts")
    ap.add_argument("--source", type=int, help="start node of bfs, reach and sssp")
    a = ap.parse_args()
    engines = [e for e in a.engines.split(",") if e]
    algos = [x for x in a.algos.split(",") if x and x not in a.skip.split(",")]
    for given, known in ((engines, ENGINES), (algos, ALGOS)):
        if bad := set(given) - set(known):
            ap.error(f"unknown: {', '.join(sorted(bad))}; one of {', '.join(known)}")
    limits = Limits(
        python=a.python,
        ursa=a.ursa,
        timeout=a.timeout,
        mem_limit_gb=a.mem_limit_gb,
        threads=a.threads,
        warm_limit=a.warm_limit,
        source=a.source,
    )
    started = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
    say = lambda s: print(s, flush=True)  # noqa: E731
    rows = compare(a.graph, engines, algos, limits, say, a.runs)
    meta = json.loads((a.graph / "meta.json").read_text())
    meta.update(graph=a.graph.name, started=started, host=host_info())
    meta.update(threads=a.threads, timeout=a.timeout, mem_limit_gb=a.mem_limit_gb, runs=a.runs)
    meta["versions"] = {r["engine"]: r["version"] for r in rows if r.get("version")}
    a.out.mkdir(parents=True, exist_ok=True)
    (a.out / "results.json").write_text(json.dumps({"meta": meta, "cells": rows}, indent=2) + "\n")
    (a.out / "summary.md").write_text(summary_md(meta, rows))
    print(f"wrote {a.out / 'results.json'} and {a.out / 'summary.md'}")
    bad = failed(rows)
    if bad:
        print(f"engines.py: failed or wrong: {', '.join(bad)}", file=sys.stderr)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
