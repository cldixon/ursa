"""Ursa, plain-SQL DuckDB, DuckPGQ and NetworkX on the LDBC SNB reads, each
answer checked against Ursa's.

Every cell (engine x question) is its own process with a time limit, so its
time is its own and a failure is recorded, not dropped. ``ursa`` is measured
end to end by the shared runner, with its views and graphs already defined;
the others are this same script with ``--cell``, which times the query and
leaves start-up, imports and loading outside the clock. DuckDB and DuckPGQ each
load the tables once, into a database file that every cell then opens.

- ``duckdb`` is the correctness oracle: ``duckdb/NN-*.sql``, no graph syntax,
  written from LDBC's own reference SQL. A difference fails the run.
- ``networkx`` answers the path questions (IC13, both IC14s and the five best
  paths) a third way. A difference fails the run.
- ``duckpgq`` runs ``duckpgq/NN-*.sql``. Its extension is installed from
  DuckDB's community repository. Where that cannot be reached its cells say
  ``unsupported here``. Its cells never fail the run, so that a new version of
  the extension cannot either; a difference is shown in the table.

Usage::

    python compare.py --out /tmp/snb-cmp --python .venv/bin/python \\
        [--data usecases/ldbc-snb/sample] [--ursa PATH] [--timeout 600] \\
        [--memory-limit 8GB] [--only 03-ic3-friends-in-two-countries,...]

Needs ``duckdb``, ``networkx`` and ``pyarrow`` in ``--python`` (the versions
pinned in ``usecase.toml``).
"""

from __future__ import annotations

import argparse
import csv
import datetime
import io
import json
import re
import resource
import shutil
import subprocess
import sys
import tempfile
import time
from itertools import pairwise
from pathlib import Path

HERE = Path(__file__).resolve().parent
USECASE = HERE.parent
sys.path.insert(0, str(USECASE.parent / "_runner"))

from ursa_runner import gb, host_info, host_name, run_ursa  # noqa: E402

QUERIES = {q.stem: q for q in sorted((USECASE / "queries").glob("*.sql"))}
# 29 is BI18 asked another way: the same answer is expected.
ORACLE = {"29-bi18-by-similarity": "25-bi18-friends-to-suggest"}
NETWORKX = (
    "13-ic13-shortest-path",
    "14-ic14-trusted-paths",
    "15-ic14v2-cheapest-path",
    "28-ic14-next-best-paths",
)
# Several paths can cost the same, and LDBC lets IC14 v2 return any of them, so
# these compare costs; Ursa's paths are then checked edge by edge.
COSTS_ONLY = ("15-ic14v2-cheapest-path", "28-ic14-next-best-paths")
REL_TOL = 1e-9


def text(v: object) -> str:
    """A value as Ursa's CSV writes it."""
    if v is None:
        return ""
    if isinstance(v, bool):
        return str(v).lower()
    if isinstance(v, datetime.datetime):
        ms = f".{v.microsecond // 1000:03d}" if v.microsecond else ""
        return v.strftime("%Y-%m-%dT%H:%M:%S") + ms
    return str(v)


def oracle_file(engine: str, question: str) -> Path:
    return HERE / engine / f"{ORACLE.get(question, question)}.sql"


def connect(engine: str, db: Path, memory: str | None):
    """A connection to the engine's database file; for DuckPGQ, with it loaded."""
    import duckdb

    con = duckdb.connect(str(db))
    if memory:
        con.execute(f"SET memory_limit = '{memory}'")
    if engine == "duckpgq":
        con.execute("INSTALL duckpgq FROM community")
        con.execute("LOAD duckpgq")
        con.execute("SET active_grammar_extensions = ['duckpgq']")
    return con


def load_cell(engine: str, db: Path, data: Path, memory: str | None) -> dict:
    """Load the tables, and for DuckPGQ define the graph, in a database file."""
    import duckdb

    try:
        con = connect(engine, db, memory)
    except duckdb.Error as e:
        return {"status": "unsupported here", "error": str(e).strip()}
    version = duckdb.__version__
    t0 = time.perf_counter()
    if engine == "duckpgq":
        setup = (HERE / "duckpgq" / "setup.sql").read_text().replace("{data}", data.as_posix())
        con.execute(setup)
        build = con.execute(
            "SELECT extension_version FROM duckdb_extensions() WHERE extension_name = 'duckpgq'"
        ).fetchone()
        version = f"{build[0]} on DuckDB {version}"
    else:
        for f in sorted(data.glob("*.parquet")):
            con.execute(f"CREATE TABLE {f.stem} AS FROM '{f.as_posix()}'")
    con.close()
    return {"status": "ok", "version": version, "load_s": time.perf_counter() - t0}


def duckdb_cell(engine: str, question: str, db: Path, memory: str | None) -> dict:
    con = connect(engine, db, memory)
    sql = oracle_file(engine, question).read_text()
    t0 = time.perf_counter()
    rows = con.execute(sql).fetchall()
    return {
        "status": "ok",
        "query_s": time.perf_counter() - t0,
        "rows": [[text(v) for v in r] for r in rows],
    }


def networkx_cell(question: str, data: Path) -> dict:
    from collections import Counter
    from itertools import islice

    import networkx as nx
    import pyarrow.parquet as pq

    def read(name: str, *cols: str) -> list[tuple]:
        t = pq.read_table(data / f"{name}.parquet", columns=list(cols)).to_pydict()
        return list(zip(*(t[c] for c in cols), strict=True))

    t0 = time.perf_counter()
    params = pq.read_table(data / "params.parquet").to_pylist()[0]
    g = nx.Graph()
    g.add_nodes_from(i for (i,) in read("person", "id"))
    g.add_edges_from(read("knows", "src", "dst"))
    writer = {i: (c, post) for i, c, post in read("message", "id", "creator_id", "is_post")}
    replies, talk = Counter(), Counter()
    for author, parent in read("message", "creator_id", "reply_of"):
        if parent is not None:
            other, post = writer[parent]
            pair = frozenset((author, other))
            replies[pair] += 1
            talk[pair] += 1.0 if post else 0.5
    trust = nx.Graph()
    for a, b in g.edges:
        if n := replies[frozenset((a, b))]:
            trust.add_edge(a, b, weight=max(round(40 - n**0.5), 1))
    t1 = time.perf_counter()
    p1, p2 = params["ic14_person1"], params["ic14_person2"]
    if question.startswith("13"):
        try:
            hops = nx.shortest_path_length(g, params["ic13_person1"], params["ic13_person2"])
        except nx.NetworkXNoPath:
            hops = -1
        rows = [[hops]]
    elif question.startswith("14"):
        paths = nx.all_shortest_paths(g, p1, p2) if nx.has_path(g, p1, p2) else []
        rows = [
            [";".join(map(str, p)), float(sum(talk[frozenset(e)] for e in pairwise(p)))]
            for p in paths
        ]
        rows.sort(key=lambda r: (-r[1], r[0]))
    elif p1 in trust and p2 in trust and nx.has_path(trust, p1, p2):
        k = 1 if question.startswith("15") else 5
        best = islice(nx.shortest_simple_paths(trust, p1, p2, weight="weight"), k)
        costed = [(";".join(map(str, p)), nx.path_weight(trust, p, "weight")) for p in best]
        rows = [[p, c] if k == 1 else [i, p, c] for i, (p, c) in enumerate(costed, 1)]
    else:
        rows = []
    t2 = time.perf_counter()
    return {
        "status": "ok",
        "version": nx.__version__,
        "load_s": t1 - t0,
        "query_s": t2 - t1,
        "rows": [[text(v) for v in r] for r in rows],
        "trust": {f"{a};{b}": w for a, b, w in trust.edges.data("weight")}
        if question in COSTS_ONLY
        else None,
    }


def run_cell(engine: str, question: str, source: Path, a: argparse.Namespace) -> dict:
    """``source`` is the data directory, or the engine's database file."""
    rec = {"engine": engine, "question": question}
    with tempfile.TemporaryDirectory() as work:
        ans = Path(work) / "answer.json"
        cmd = [a.python, __file__, "--cell", engine, question, "--source", str(source)]
        cmd += ["--data", str(a.data), "--answer", str(ans)]
        if a.memory_limit:
            cmd += ["--memory-limit", a.memory_limit]
        try:
            p = subprocess.run(cmd, capture_output=True, text=True, timeout=a.timeout)
        except subprocess.TimeoutExpired:
            return rec | {"status": "timeout"}
        if p.returncode != 0:
            said = p.stderr.splitlines()
            raised = [i for i, ln in enumerate(said) if re.match(r"[\w.]+(Error|Exception)\b", ln)]
            said = said[raised[-1] :][:3] if raised else said[-6:]
            return rec | {"status": "error", "error": "\n".join(said) or f"exit {p.returncode}"}
        return rec | json.loads(ans.read_text())


def same(x: str, y: str) -> bool:
    if x == y:
        return True
    try:
        return abs(float(x) - float(y)) <= REL_TOL * max(1.0, abs(float(y)))
    except ValueError:
        return False


def check(question: str, want: list[list[str]], rec: dict) -> tuple[str, str]:
    """Compare a cell's whole answer, in order, with Ursa's."""
    got = rec["rows"]
    if question in COSTS_ONLY:
        trust = rec.get("trust")
        if trust:
            for *_, path, cost in want:
                stops = path.split(";")
                steps = [trust.get(f"{x};{y}", trust.get(f"{y};{x}")) for x, y in pairwise(stops)]
                if None in steps or sum(steps) != int(cost) or len(set(stops)) != len(stops):
                    return "fail", f"Ursa's path {path} does not cost {cost}"
        got, want = [r[-1:] for r in got], [r[-1:] for r in want]
    if len(got) != len(want):
        return "fail", f"{len(got)} rows, Ursa has {len(want)}"
    for i, (x, y) in enumerate(zip(got, want, strict=True), 1):
        if len(x) != len(y) or not all(map(same, x, y)):
            return "fail", f"row {i}: {x}, Ursa has {y}"
    return "pass", f"{len(want)} rows" + (", costs" if question in COSTS_ONLY else "")


def fmt(rec: dict | None) -> str:
    if rec is None:
        return "-"
    if rec["status"] != "ok":
        return rec["status"]
    peak = rec.get("peak_rss_bytes")
    return f"{rec['query_s']:.2f}" + (f" / {peak / 1e9:.2f}" if peak else "")


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--data", type=Path, default=USECASE / "sample")
    ap.add_argument("--out", type=Path)
    ap.add_argument("--python", default=sys.executable, help="Python with the libraries")
    ap.add_argument("--ursa", default=shutil.which("ursa") or "ursa")
    ap.add_argument("--timeout", type=float, default=600)
    ap.add_argument("--memory-limit", help="DuckDB's memory limit, such as 8GB (default: its own)")
    ap.add_argument("--only", help="comma-separated questions (default: all)")
    ap.add_argument("--source", type=Path, help=argparse.SUPPRESS)
    ap.add_argument("--cell", nargs=2, metavar=("ENGINE", "QUESTION"), help=argparse.SUPPRESS)
    ap.add_argument("--answer", type=Path, help=argparse.SUPPRESS)
    a = ap.parse_args()
    a.data = data = a.data.resolve()
    if a.cell:
        engine, question = a.cell
        if engine == "networkx":
            rec = networkx_cell(question, data)
        elif question == "load":
            rec = load_cell(engine, a.source, data, a.memory_limit)
        else:
            rec = duckdb_cell(engine, question, a.source, a.memory_limit)
        peak = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss
        rec["peak_rss_bytes"] = peak * (1 if sys.platform == "darwin" else 1024)
        a.answer.write_text(json.dumps(rec))
        return 0
    if not a.out:
        ap.error("--out is required")
    asked = {q: p for q, p in QUERIES.items() if not a.only or q in a.only.split(",")}

    version = subprocess.check_output([a.ursa, "--version"], text=True).strip()
    cells: dict[tuple[str, str], dict] = {}
    bad = []
    a.out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=a.out) as work:
        loads = {e: run_cell(e, "load", Path(work) / f"{e}.db", a) for e in ("duckdb", "duckpgq")}
        for engine, load in loads.items():
            print(f"load {engine}: {load['status']} {load.get('load_s', 0):.2f} s", flush=True)
        if loads["duckdb"]["status"] != "ok":
            sys.exit(f"compare.py: DuckDB could not load the tables:\n{loads['duckdb']}")
        db = Path(work) / "cmp.ursa"
        setup = (USECASE / "setup.sql").read_text().replace("{data}", data.as_posix())
        r, _ = run_ursa(a.ursa, db, setup, a.timeout)
        if r.status != "ok":
            sys.exit(f"compare.py: setup.sql failed:\n{r.error}")
        for q, path in asked.items():
            r, out = run_ursa(a.ursa, db, path.read_text(), a.timeout)
            rec = {"engine": "ursa", "question": q, "status": r.status, "query_s": r.wall_s}
            rec |= {"peak_rss_bytes": r.peak_rss_bytes, "error": r.error}
            cells["ursa", q] = rec
            print(f"{q:34} ursa      {fmt(rec)}", flush=True)
            if r.status != "ok":
                bad.append(f"ursa {q}")
            want = list(csv.reader(io.StringIO(out)))[1:] if r.status == "ok" else None
            engines = [e for e in ("duckdb", "duckpgq") if oracle_file(e, q).exists()]
            engines += ["networkx"] if q in NETWORKX else []
            for engine in engines:
                if engine in loads and loads[engine]["status"] != "ok":
                    c = {"engine": engine, "question": q, "status": loads[engine]["status"]}
                else:
                    c = run_cell(engine, q, Path(work) / f"{engine}.db", a)
                if c["status"] == "ok" and want is not None:
                    c["check"], c["detail"] = check(q, want, c)
                c.pop("rows", None)
                c.pop("trust", None)
                cells[engine, q] = c
                if engine != "duckpgq" and c.get("check") != "pass":
                    bad.append(f"{engine} {q}")
                note = f"{c.get('check', '')} {c.get('detail', c.get('error', ''))}".strip()
                print(f"{q:34} {engine:9} {fmt(c):18} {note}", flush=True)

    host = host_info()
    versions = {"ursa": version.removeprefix("ursa ")}
    versions |= {e: c["version"] for e, c in loads.items() if "version" in c}
    versions |= {c["engine"]: c["version"] for c in cells.values() if "version" in c}
    try:
        shown = str(data.relative_to(USECASE.parent.parent))
    except ValueError:
        shown = str(data)
    meta = {"data": shown, "versions": versions, "host": host}
    body = {"meta": meta, "loads": loads, "cells": list(cells.values())}
    (a.out / "results.json").write_text(json.dumps(body, indent=2) + "\n")
    lines = [
        "## LDBC SNB reads: Ursa, DuckDB, DuckPGQ and NetworkX",
        "",
        f"- Data: `{shown}`",
        f"- Host: {host_name(host)}, {host['cpus']} CPUs, {gb(host.get('mem_bytes', 0))} GB",
        "- Versions: " + ", ".join(f"{k} {v}" for k, v in versions.items()),
        "",
        "Seconds / peak memory in GB, rough: one run each on a shared machine."
        " Ursa: the whole process, reading Parquet, with the views and graphs"
        " already defined. DuckDB and DuckPGQ: the query alone, on tables already"
        " loaded in a database file. NetworkX: the algorithm alone, on a graph"
        " already in memory; its peak includes that graph. `-`: not asked.",
        "",
        "Loading took "
        + ", ".join(f"{e} {c['load_s']:.1f} s" for e, c in loads.items() if "load_s" in c)
        + f". Limit per question: {a.timeout:g} s"
        + (f"; DuckDB's memory limit: {a.memory_limit}." if a.memory_limit else "."),
        "",
        "| Question | ursa | duckdb | duckpgq | networkx | checked against Ursa |",
        "|---|---:|---:|---:|---:|---|",
    ]
    for q in asked:
        row = [cells.get((e, q)) for e in ("ursa", "duckdb", "duckpgq", "networkx")]
        notes = [f"{c['engine']} {c['check']} ({c['detail']})" for c in row if c and "check" in c]
        lines.append(f"| {q} | " + " | ".join(map(fmt, row)) + f" | {'; '.join(notes)} |")
    if loads["duckpgq"]["status"] != "ok":
        lines += ["", "DuckPGQ could not be installed or loaded on this machine:", "", "```text"]
        lines += [loads["duckpgq"].get("error", loads["duckpgq"]["status"]), "```"]
    failed = [c for c in cells.values() if c["status"] == "error"]
    if failed:
        lines += ["", "Errors:", ""]
        for c in failed:
            said = " ".join(str(c.get("error") or "none given").split())
            lines.append(f"- {c['engine']}, {c['question']}: `{said[-300:]}`")
    (a.out / "summary.md").write_text("\n".join(lines) + "\n")
    print(f"wrote {a.out / 'results.json'} and {a.out / 'summary.md'}")
    if bad:
        print(f"compare.py: failed or wrong: {', '.join(bad)}", file=sys.stderr)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
