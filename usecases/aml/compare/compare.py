"""Ursa, DuckDB, NetworkX and plain Python on the laundering patterns, each
answer checked against Ursa's.

Every cell (engine x question) is its own process with a time limit, so its
time is its own and a failure is recorded, not dropped. ``ursa`` is measured
end to end (file to answer) by the shared runner; the others are this same
script with ``--cell``, which times ingest and the kernel apart and leaves
imports outside the clock.

The questions, with the definitions of ``queries/02``, ``05``, ``06`` and
``07`` (the Ursa SQL is cut from those files, before they judge the answers):

- ``cycles``: rings of 2 to 6 accounts, each transfer later than the last,
  within 72 hours. An answer is the ring's transfers in order.
- ``scatter_gather``: payer and collector pairs with 4 or more accounts in
  between, within 72 hours.
- ``gather_scatter``: hubs with 4 or more payers in 24 hours, then 4 or more
  payees in the next 24.
- ``pass_through``: whole chains of 3 or more hand-overs within 2 hours each,
  90% to 100% of the money kept.

The engines:

- DuckDB: joins, and a recursive query for the chains.
- NetworkX: ``simple_cycles(length_bound=6)`` on the accounts, then the times
  of each cycle's transfers. It has no function for the other three:
  ``unsupported``.
- Python: loops over the definitions, sharing no code or SQL with the others.
  It is there to check the answers.
- DuckPGQ (only with ``--duckpgq``): the same patterns in ``GRAPH_TABLE``. When
  the extension cannot be installed the cell is ``unavailable``, with the error,
  and does not fail the run.

Usage::

    python compare.py --out /tmp/aml-cmp --python .venv/bin/python \\
        [--data usecases/aml/sample] [--ursa PATH] [--timeout 600]
        [--skip cycles] [--duckpgq]

Needs ``duckdb``, ``networkx`` and ``pyarrow`` in ``--python`` (the versions
pinned in ``usecase.toml``).
"""

from __future__ import annotations

import argparse
import bisect
import csv
import io
import json
import shutil
import subprocess
import sys
import tempfile
import time
from collections import defaultdict
from pathlib import Path

HERE = Path(__file__).resolve().parent
USECASE = HERE.parent
sys.path.insert(0, str(USECASE.parent / "_runner"))

from ursa_runner import gb, host_info, host_name, run_ursa  # noqa: E402

HOUR = 60  # times are handled in minutes
QUESTIONS = ("cycles", "scatter_gather", "gather_scatter", "pass_through")
ENGINES = ("duckdb", "networkx", "python")

# question: (query file, the CTE to cut before, what to select instead)
CUT = {
    "cycles": ("02-cycles", "numbered", "SELECT array_to_string(txs, '-') AS k FROM rings"),
    "scatter_gather": (
        "05-scatter-gather",
        "judged",
        "SELECT DISTINCT concat(payer, '>', collector) AS k FROM hits",
    ),
    "gather_scatter": (
        "06-gather-scatter",
        "steps",
        "SELECT DISTINCT concat(hub, '') AS k FROM hits",
    ),
    "pass_through": (
        "07-pass-through",
        "steps",
        "SELECT array_to_string(txs, '-') AS k FROM chains",
    ),
}


def ursa_sql(question: str) -> str:
    file, cte, select = CUT[question]
    text = (USECASE / "queries" / f"{file}.sql").read_text()
    head, found, _ = text.partition(f"\n), {cte} AS (")
    if not found:
        sys.exit(f"compare.py: queries/{file}.sql no longer has a CTE named {cte}")
    return f"{head}\n)\n{select}"


# --- DuckDB ----------------------------------------------------------------------


def duckdb_cycles() -> str:
    parts = []
    for k in range(2, 7):
        sql = f"SELECT concat_ws('-', {', '.join(f'e{i}.tx' for i in range(1, k + 1))}) AS k\n"
        sql += "FROM transfers e1"
        for i in range(2, k + 1):
            sql += (
                f"\nJOIN transfers e{i} ON e{i}.src = e{i - 1}.dst AND e{i}.ts > e{i - 1}.ts"
                f" AND e{i}.ts <= e1.ts + INTERVAL 72 HOUR"
            )
            if i == k:
                sql += f" AND e{i}.dst = e1.src"
            else:
                sql += "".join(f" AND e{i}.dst <> e{j}.src" for j in range(1, i))
        parts.append(sql)
    return "\nUNION ALL\n".join(parts)


DUCKDB_SQL = {
    "cycles": duckdb_cycles(),
    "scatter_gather": """
WITH legs AS (
  SELECT i.src AS payer, i.dst AS middle, o.dst AS collector, i.ts AS t1, o.ts AS t2
  FROM transfers i JOIN transfers o ON o.src = i.dst AND o.dst <> i.src
   AND o.ts > i.ts AND o.ts <= i.ts + INTERVAL 72 HOUR)
SELECT DISTINCT concat(f.payer, '>', f.collector) AS k
FROM legs f JOIN legs l ON l.payer = f.payer AND l.collector = f.collector
 AND l.t1 >= f.t1 AND l.t2 <= f.t1 + INTERVAL 72 HOUR
GROUP BY f.payer, f.collector, f.t1 HAVING count(DISTINCT l.middle) >= 4""",
    "gather_scatter": """
SELECT DISTINCT p.dst::VARCHAR AS k FROM transfers p
WHERE (SELECT count(DISTINCT i.src) FROM transfers i
       WHERE i.dst = p.dst AND i.ts <= p.ts AND i.ts > p.ts - INTERVAL 24 HOUR) >= 4
  AND (SELECT count(DISTINCT o.dst) FROM transfers o
       WHERE o.src = p.dst AND o.ts > p.ts AND o.ts <= p.ts + INTERVAL 24 HOUR) >= 4""",
    "pass_through": """
WITH RECURSIVE passed_on AS (
  SELECT i.tx AS earlier, o.tx AS later FROM transfers i JOIN transfers o ON o.src = i.dst
   AND o.ts > i.ts AND o.ts <= i.ts + INTERVAL 2 HOUR
  WHERE o.paid / i.received BETWEEN 0.9 AND 1.0
), chain(txs, last) AS (
  SELECT [earlier, later], later FROM passed_on
  WHERE earlier NOT IN (SELECT later FROM passed_on)
  UNION ALL
  SELECT list_append(c.txs, p.later), p.later FROM chain c JOIN passed_on p ON p.earlier = c.last)
SELECT array_to_string(txs, '-') AS k FROM chain
WHERE len(txs) >= 3 AND last NOT IN (SELECT earlier FROM passed_on)""",
}


def duckdb_open(data: Path):
    import duckdb

    con = duckdb.connect()
    p = data.as_posix()
    con.execute(f"CREATE TABLE transfers AS FROM '{p}/edges.parquet' WHERE src <> dst")
    con.execute(f"CREATE TABLE accounts AS FROM '{p}/nodes.parquet'")
    return con


def duckpgq_sql(question: str) -> list[str]:
    """The patterns in DuckPGQ's GRAPH_TABLE; only ``cycles`` is written. Not
    run anywhere yet: the extension could not be installed where this was made."""
    graph = (
        "CREATE PROPERTY GRAPH ledger VERTEX TABLES (accounts) EDGE TABLES (transfers"
        " SOURCE KEY (src) REFERENCES accounts (id) DESTINATION KEY (dst) REFERENCES accounts (id))"
    )
    parts = []
    for k in range(2, 7):
        n = "abcdef"[:k]
        path = "(a:accounts)" + "".join(
            f"-[e{i + 1}:transfers]->({n[(i + 1) % k]}:accounts)" for i in range(k)
        )
        where = [
            f"e{i}.ts < e{i + 1}.ts AND e{i + 1}.ts <= e1.ts + INTERVAL 72 HOUR"
            for i in range(1, k)
        ]
        where += [f"{n[i]}.id <> {n[j]}.id" for j in range(k) for i in range(j)]
        cols = ", ".join(f"e{i}.tx AS t{i}" for i in range(1, k + 1))
        key = ", ".join(f"t{i}" for i in range(1, k + 1))
        parts.append(
            f"SELECT concat_ws('-', {key}) AS k FROM GRAPH_TABLE (ledger MATCH {path}"
            f" WHERE {' AND '.join(where)} COLUMNS ({cols}))"
        )
    return [graph, "\nUNION ALL\n".join(parts)]


# --- NetworkX and plain Python -----------------------------------------------------


def read_transfers(data: Path) -> list[tuple]:
    """``(minute, src, dst, tx, paid, received)``, in time order."""
    import pyarrow.compute as pc
    import pyarrow.parquet as pq

    t = pq.read_table(
        data / "edges.parquet", columns=["ts", "src", "dst", "tx", "paid", "received"]
    )
    t = t.filter(pc.not_equal(t["src"], t["dst"]))
    minute = pc.divide(pc.cast(pc.cast(t["ts"], "timestamp[s]"), "int64"), 60)
    cols = [minute] + [t[c] for c in ("src", "dst", "tx", "paid", "received")]
    return sorted(zip(*(c.to_pylist() for c in cols), strict=True), key=lambda r: (r[0], r[3]))


def networkx_cycles(g, between: dict) -> set[str]:
    import networkx as nx

    found = set()
    for ring in nx.simple_cycles(g, length_bound=6):
        n = len(ring)
        hops = [between[ring[i], ring[(i + 1) % n]] for i in range(n)]
        for start in range(n):
            order = hops[start:] + hops[:start]
            paths = [[h] for h in order[0]]
            for hop in order[1:]:
                paths = [
                    [*p, h] for p in paths for h in hop if p[-1][0] < h[0] <= p[0][0] + 72 * HOUR
                ]
            found.update("-".join(str(tx) for _, tx in p) for p in paths)
    return found


def python_answer(question: str, rows: list[tuple]) -> set[str]:
    out, into = defaultdict(list), defaultdict(list)
    for r in rows:
        out[r[1]].append(r)
        into[r[2]].append(r)
    times = {a: [r[0] for r in rs] for a, rs in out.items()}

    def after(account, t, until):
        """The account's payments in (t, until]."""
        ts = times.get(account, [])
        return out[account][bisect.bisect_right(ts, t) : bisect.bisect_right(ts, until)]

    found: set[str] = set()
    if question == "cycles":

        def walk(path, seen):
            for r in after(path[-1][2], path[-1][0], path[0][0] + 72 * HOUR):
                if r[2] == path[0][1]:
                    found.add("-".join(str(p[3]) for p in [*path, r]))
                elif r[2] not in seen and len(path) < 5:
                    walk([*path, r], seen | {r[2]})

        for r in rows:
            walk([r], {r[1], r[2]})
    elif question == "scatter_gather":
        for payer in list(out):
            for i, first in enumerate(out[payer]):
                middles = defaultdict(set)
                for leg in out[payer][i:]:
                    for r in after(leg[2], leg[0], first[0] + 72 * HOUR):
                        if r[2] != payer:
                            middles[r[2]].add(leg[2])
                found.update(f"{payer}>{c}" for c, ms in middles.items() if len(ms) >= 4)
    elif question == "gather_scatter":
        for hub, rs in into.items():
            for pivot in rs:
                t = pivot[0]
                payers = {r[1] for r in rs if t - 24 * HOUR < r[0] <= t}
                payees = {r[2] for r in after(hub, t, t + 24 * HOUR)}
                if len(payers) >= 4 and len(payees) >= 4:
                    found.add(str(hub))
    elif question == "pass_through":
        nxt = {
            r[3]: [o for o in after(r[2], r[0], r[0] + 2 * HOUR) if 0.9 <= o[4] / r[5] <= 1.0]
            for r in rows
        }
        later = {o[3] for os in nxt.values() for o in os}

        def follow(path):
            if not nxt[path[-1]] and len(path) >= 3:
                found.add("-".join(map(str, path)))
            for o in nxt[path[-1]]:
                follow([*path, o[3]])

        for tx, os in nxt.items():
            if os and tx not in later:
                follow([tx])
    return found


# --- cells -------------------------------------------------------------------------


def cell(engine: str, question: str, data: Path, out: Path) -> None:
    """One cell: print its timings as JSON, write its answer to ``out``."""
    if engine in ("duckdb", "duckpgq"):
        import duckdb

        t0 = time.perf_counter()
        con = duckdb_open(data)
        if engine == "duckpgq":
            con.execute("INSTALL duckpgq FROM community")
            con.execute("LOAD duckpgq")
            graph, sql = duckpgq_sql(question)
            con.execute(graph)
        else:
            sql = DUCKDB_SQL[question]
        t1 = time.perf_counter()
        ans = [r[0] for r in con.execute(sql).fetchall()]
        version = duckdb.__version__
    elif engine == "networkx":
        import networkx as nx
        import pyarrow.parquet  # (imported outside the clock)

        t0 = time.perf_counter()
        between = defaultdict(list)
        for r in read_transfers(data):
            between[r[1], r[2]].append((r[0], r[3]))
        g = nx.DiGraph(between.keys())
        t1 = time.perf_counter()
        ans = list(networkx_cycles(g, between))
        version = nx.__version__
    else:
        import pyarrow.parquet  # noqa: F401

        t0 = time.perf_counter()
        rows = read_transfers(data)
        t1 = time.perf_counter()
        ans = list(python_answer(question, rows))
        version = sys.version.split()[0]
    t2 = time.perf_counter()
    out.write_text(json.dumps(sorted(ans)))
    rec = {"engine": engine, "question": question, "version": version}
    rec.update(ingest_s=round(t1 - t0, 4), kernel_s=round(t2 - t1, 4))
    rec.update(end_to_end_s=round(t2 - t0, 4))
    print(json.dumps(rec))


def ursa_cell(ursa: str, data: Path, question: str, timeout: float) -> tuple[dict, list | None]:
    setup = (USECASE / "setup.sql").read_text().replace("{data}", data.as_posix())
    with tempfile.TemporaryDirectory() as work:
        sql = setup + "\n" + ursa_sql(question)
        r, out = run_ursa(ursa, Path(work) / "cmp.ursa", sql, timeout)
    rec = {"engine": "ursa", "question": question, "status": r.status}
    rec.update(end_to_end_s=r.wall_s, peak_rss_bytes=r.peak_rss_bytes, error=r.error)
    if r.status != "ok":
        return rec, None
    return rec, sorted(row[0] for row in list(csv.reader(io.StringIO(out)))[1:])


def py_cell(
    python: str, data: Path, engine: str, question: str, timeout: float
) -> tuple[dict, list | None]:
    base = {"engine": engine, "question": question}
    if engine in ("networkx", "duckpgq") and question != "cycles":
        return {**base, "status": "unsupported" if engine == "networkx" else "not written"}, None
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
            blocked = engine == "duckpgq" and "Failed to download extension" in err
            return {**base, "status": "unavailable" if blocked else "error", "error": err}, None
        rec = json.loads(p.stdout.strip().splitlines()[-1])
        rec.update(status="ok", process_s=round(time.monotonic() - t0, 3))
        return rec, json.loads(ans.read_text())


def check(want: list | None, got: list | None) -> tuple[str, str]:
    if want is None or got is None:
        return "", ""
    # Lists, not sets: an engine that returns a match twice is wrong.
    if want == got:
        return "pass", f"{len(want):,} matches"
    return "fail", f"{len(set(want) ^ set(got))} matches differ ({len(got)} rows, ursa {len(want)})"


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
    built = USECASE.parent.parent / "target" / "release" / "ursa"
    ap.add_argument(
        "--ursa", default=shutil.which("ursa") or (str(built) if built.exists() else "ursa")
    )
    ap.add_argument("--timeout", type=float, default=600)
    ap.add_argument("--skip", default="", help="comma-separated questions to leave out")
    ap.add_argument("--duckpgq", action="store_true", help="also try DuckPGQ (downloads it)")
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
    engines = ENGINES + (("duckpgq",) if a.duckpgq else ())

    version = subprocess.check_output([a.ursa, "--version"], text=True).strip()
    cells, bad = [], []
    for q in questions:
        rec, want = ursa_cell(a.ursa, data, q, a.timeout)
        cells.append(rec)
        print(f"{q:15} ursa      {fmt(rec)}", flush=True)
        if want is None:
            bad.append(f"ursa {q}")
        for engine in engines:
            rec, got = py_cell(a.python, data, engine, q, a.timeout)
            rec["check"], rec["detail"] = check(want, got)
            cells.append(rec)
            print(f"{q:15} {engine:9} {fmt(rec)}  {rec['check']} {rec['detail']}", flush=True)
            status = rec.get("status")
            if status in ("error", "timeout") or (status == "ok" and rec["check"] != "pass"):
                bad.append(f"{engine} {q}")
            if status in ("error", "unavailable"):
                print(rec["error"], flush=True)

    host = host_info()
    versions = {"ursa": version.removeprefix("ursa ")}
    versions.update({c["engine"]: c["version"] for c in cells if "version" in c})
    a.out.mkdir(parents=True, exist_ok=True)
    meta = {"data": str(a.data), "versions": versions, "host": host}
    (a.out / "results.json").write_text(json.dumps({"meta": meta, "cells": cells}, indent=2) + "\n")
    by = {(c["engine"], c["question"]): c for c in cells}
    lines = [
        "## Laundering patterns: Ursa, " + ", ".join(engines),
        "",
        f"- Data: `{a.data}`",
        f"- Host: {host_name(host)}, {host['cpus']} CPUs, {gb(host.get('mem_bytes', 0))} GB",
        "- Versions: " + ", ".join(f"{k} {v}" for k, v in versions.items()),
        "",
        "Seconds. Ursa: the whole process, file to answer. The others: file to"
        " answer, kernel alone in brackets, imports not timed.",
        "",
        "| Question | ursa | " + " | ".join(engines) + " | check |",
        "|---|---:|" + "---:|" * len(engines) + "---|",
    ]
    for q in questions:
        u = by[("ursa", q)]
        checks = [
            f"{e} {by[(e, q)]['check']} ({by[(e, q)]['detail']})"
            for e in engines
            if by[(e, q)].get("check")
        ]
        row = [q, fmt(u)] + [fmt(by[(e, q)]) for e in engines] + ["; ".join(checks)]
        lines.append("| " + " | ".join(row) + " |")
    errors = [c for c in cells if c.get("status") in ("error", "unavailable")]
    for c in errors:
        lines += ["", f"{c['engine']}, {c['question']}:", "", "```text", c["error"], "```"]
    (a.out / "summary.md").write_text("\n".join(lines) + "\n")
    print(f"wrote {a.out / 'results.json'} and {a.out / 'summary.md'}")
    if bad:
        print(f"compare.py: failed or wrong: {', '.join(bad)}", file=sys.stderr)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
