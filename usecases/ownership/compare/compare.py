"""Ursa, DuckDB and NetworkX on the ownership questions, each answer checked
against Ursa's.

Every cell (engine x question) is its own process with a time limit, so its
time is its own and a failure is recorded, not dropped. ``ursa`` is measured
end to end (file to answer) by the shared runner; the DuckDB and NetworkX
cells are this same script with ``--cell``, which times ingest and the kernel
apart and leaves imports outside the clock.

The questions, each answered as rows of integers and compared as sets:

- ``ultimate_parent``: (entity, root, levels), walking GLEIF's direct parents.
- ``check``: (entity, outcome), 1 to 5 as in ``03-check-against-gleif.sql``.
- ``disagreements``: (entity, reason), 1 to 6 as in ``setup.sql``.
- ``cycles``: (entity, loop), the loop named by its lowest member.
- ``exposure``: (entity, steps), held within three steps by a sanctioned party.
- ``hidden_groups``: (first entity, GLEIF groups, LEI entities).

The last two are left out where the data was built without the source they need
(``sources.json``). ``--data usecases/ownership/sample`` also runs the real GLEIF
cut in ``sample/gleif``.

Usage::

    python compare.py --out /tmp/ownership-cmp --python .venv/bin/python \\
        [--data usecases/ownership/sample] [--ursa PATH] [--timeout 600] [--skip cycles]

Needs ``duckdb``, ``networkx`` and ``pyarrow`` in ``--python`` (the versions
pinned in ``usecase.toml``).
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

STEPS = 3
URSA_SQL = {
    "ultimate_parent": "SELECT id, root, levels FROM walked_tops",
    "check": """
WITH held AS (SELECT src AS id FROM direct_parents UNION SELECT id FROM recorded_tops)
SELECT h.id, CASE WHEN w.id IS NOT NULL AND r.id IS NOT NULL
                       THEN CASE WHEN d.id IS NULL THEN 1 ELSE 2 END
                  WHEN w.id IS NOT NULL THEN 3 WHEN p.src IS NOT NULL THEN 4 ELSE 5 END
FROM held h
LEFT JOIN (SELECT DISTINCT id FROM walked_tops) w ON w.id = h.id
LEFT JOIN (SELECT DISTINCT id FROM recorded_tops) r ON r.id = h.id
LEFT JOIN (SELECT DISTINCT id FROM disagreements) d ON d.id = h.id
LEFT JOIN (SELECT DISTINCT src FROM direct_parents) p ON p.src = h.id""",
    "disagreements": "SELECT id, CAST(substr(reason, 1, 1) AS INT) FROM disagreement_reasons",
    "cycles": """
WITH s AS (
  SELECT id, connected_components AS c FROM connected_components(control, mode => 'strong'))
SELECT s.id, l.loop FROM s
JOIN (SELECT c, min(id) AS loop FROM s GROUP BY c HAVING count(*) > 1) l ON l.c = s.c""",
    "exposure": f"""
SELECT near.id, near.distance
FROM hop(control, seeds => (SELECT id FROM entities WHERE sanctioned),
         steps => {STEPS}, direction => 'in', per_seed => false) near
JOIN entities e ON e.id = near.id WHERE NOT e.sanctioned""",
    "hidden_groups": """
WITH t AS (
  SELECT c.id, c.connected_components AS joined, g.connected_components AS alone
  FROM connected_components(control) c JOIN connected_components(gleif) g ON g.id = c.id)
SELECT min(id), count(DISTINCT alone), count(*) FROM t
GROUP BY joined HAVING count(DISTINCT alone) > 1""",
}
QUESTIONS = tuple(URSA_SQL)
NEEDS = {"exposure": "opensanctions", "hidden_groups": "psc"}
ENGINES = ("duckdb", "networkx")

# DuckDB's label propagation to a component's lowest id: one row per node,
# replaced whenever a neighbour has a lower label.
COMPONENTS = """{name}_pairs AS (
  SELECT src AS a, dst AS b FROM {edges} UNION SELECT dst, src FROM {edges}),
{name}(id, label) USING KEY (id) AS (
  SELECT id, id FROM {nodes}
  UNION
  SELECT p.b, min({name}.label) FROM {name} JOIN {name}_pairs p ON p.a = {name}.id
  JOIN recurring.{name} seen ON seen.id = p.b
  WHERE {name}.label < seen.label GROUP BY p.b)"""

DUCKDB_WALK = """
WITH RECURSIVE walk(id, root, levels) AS (
  SELECT e.src, e.dst, 1 FROM direct_parents e
  WHERE e.dst NOT IN (SELECT src FROM direct_parents)
  UNION
  SELECT e.src, w.root, w.levels + 1 FROM walk w JOIN direct_parents e ON e.dst = w.id),
tops AS (SELECT DISTINCT id, root FROM walk),
rec AS (SELECT src AS id, dst AS root FROM links WHERE relation = 'ultimate'),
"""

DUCKDB_SQL = {
    # UNION, not UNION ALL, still loops for ever on a cycle here, as `levels`
    # keeps growing. Starting from the tops and walking down never enters one.
    "ultimate_parent": """
WITH RECURSIVE walk(id, root, levels) AS (
  SELECT e.src, e.dst, 1 FROM direct_parents e
  WHERE e.dst NOT IN (SELECT src FROM direct_parents)
  UNION
  SELECT e.src, w.root, w.levels + 1 FROM walk w JOIN direct_parents e ON e.dst = w.id)
SELECT id, root, min(levels) FROM walk GROUP BY id, root""",
    # An entity has one walked top and one recorded top in GLEIF's rules, and in
    # the data; both queries still allow for more.
    "check": DUCKDB_WALK
    + """agree AS (SELECT id FROM tops JOIN rec USING (id, root))
SELECT id, CASE WHEN id IN (SELECT id FROM agree) THEN 1
                WHEN id IN (SELECT id FROM tops) AND id IN (SELECT id FROM rec) THEN 2
                WHEN id IN (SELECT id FROM tops) THEN 3
                WHEN id IN (SELECT src FROM direct_parents) THEN 4 ELSE 5 END
FROM (SELECT src AS id FROM direct_parents UNION SELECT id FROM rec)""",
    "disagreements": DUCKDB_WALK
    + """dis AS (
  SELECT t.id, t.root AS walked, r.root AS recorded FROM tops t JOIN rec r USING (id)
  WHERE t.id NOT IN (SELECT id FROM tops JOIN rec USING (id, root))),
up(id, owner) AS (
  SELECT src, dst FROM direct_parents WHERE src IN (SELECT id FROM dis)
  UNION
  SELECT u.id, e.dst FROM up u JOIN direct_parents e ON e.src = u.owner)
SELECT d.id, CASE
    WHEN EXISTS (FROM up WHERE up.id = d.id AND up.owner = d.recorded) THEN 1
    WHEN s.root = d.recorded THEN 2 WHEN s.root IS NOT NULL THEN 3
    WHEN t.root = d.walked THEN 4 WHEN t.root IS NOT NULL THEN 5 ELSE 6 END
FROM dis d LEFT JOIN rec s ON s.id = d.walked LEFT JOIN tops t ON t.id = d.recorded""",
    # Every pair (a, b) where a reaches b; two that reach each other share a loop.
    "cycles": """
WITH RECURSIVE reach(a, b) AS (
  SELECT src, dst FROM holdings
  UNION
  SELECT r.a, h.dst FROM reach r JOIN holdings h ON h.src = r.b)
SELECT x.a, min(x.b) FROM reach x JOIN reach y ON y.a = x.b AND y.b = x.a GROUP BY x.a
HAVING count(DISTINCT x.b) > 1""",
    "exposure": f"""
WITH RECURSIVE near(id, steps) AS (
  SELECT id, 0 FROM entities WHERE sanctioned
  UNION
  SELECT h.src, n.steps + 1 FROM near n JOIN holdings h ON h.dst = n.id
  WHERE n.steps < {STEPS})
SELECT id, min(steps) FROM near
WHERE id NOT IN (SELECT id FROM entities WHERE sanctioned) GROUP BY id""",
    "hidden_groups": "WITH RECURSIVE "
    + COMPONENTS.format(name="joined", nodes="entities", edges="holdings")
    + ", "
    + COMPONENTS.format(name="alone", nodes="lei_entities", edges="direct_parents")
    + """
SELECT min(a.id), count(DISTINCT a.label), count(*)
FROM alone a JOIN joined j ON j.id = a.id
GROUP BY j.label HAVING count(DISTINCT a.label) > 1""",
}


def duckdb_answer(question: str, data: Path) -> tuple[str, float, float, list]:
    import duckdb

    t0 = time.perf_counter()
    con = duckdb.connect()
    p = data.as_posix()
    con.execute(f"CREATE VIEW entities AS FROM '{p}/nodes.parquet'")
    con.execute(f"CREATE VIEW links AS FROM '{p}/edges.parquet'")
    con.execute("CREATE VIEW lei_entities AS SELECT * FROM entities WHERE key LIKE 'lei:%'")
    con.execute("CREATE VIEW direct_parents AS SELECT * FROM links WHERE relation = 'direct'")
    con.execute(
        "CREATE VIEW holdings AS SELECT * FROM links"
        " WHERE relation IN ('direct', 'branch', 'psc', 'owner')"
    )
    t1 = time.perf_counter()
    rows = con.execute(DUCKDB_SQL[question]).fetchall()
    return duckdb.__version__, t1 - t0, time.perf_counter() - t1, rows


def networkx_answer(question: str, data: Path) -> tuple[str, float, float, list]:
    import networkx as nx
    import pyarrow.parquet as pq

    t0 = time.perf_counter()
    n = pq.read_table(data / "nodes.parquet", columns=["id", "key", "sanctioned"]).to_pydict()
    e = pq.read_table(data / "edges.parquet", columns=["src", "dst", "relation"]).to_pydict()
    links = list(zip(e["src"], e["dst"], e["relation"], strict=True))
    bad = {i for i, s in zip(n["id"], n["sanctioned"], strict=True) if s}
    gleif = nx.DiGraph()
    gleif.add_nodes_from(i for i, k in zip(n["id"], n["key"], strict=True) if k.startswith("lei:"))
    gleif.add_edges_from((s, d) for s, d, r in links if r == "direct")
    control = nx.DiGraph()
    control.add_nodes_from(n["id"])
    held = ("direct", "branch", "psc", "owner")
    control.add_edges_from((s, d) for s, d, r in links if r in held)
    t1 = time.perf_counter()
    rows: list = []
    if question == "ultimate_parent":
        down = gleif.reverse(copy=False)
        for top in (i for i in gleif if not gleif.out_degree(i) and gleif.in_degree(i)):
            levels = nx.single_source_shortest_path_length(down, top)
            rows += [(i, top, d) for i, d in levels.items() if d]
    elif question in ("check", "disagreements"):
        # Climb from each entity, by its own parent, until there is none.
        recorded = {s: d for s, d, r in links if r == "ultimate"}
        for i in {s for s, _, r in links if r in ("direct", "ultimate")}:
            path, at = [], i
            while at not in path and (above := next(gleif.successors(at), None)) is not None:
                path.append(at)
                at = above
            loops, top, rec = at in path, at, recorded.get(i)
            if loops:
                outcome = 4
            elif not path:
                outcome = 5
            elif rec is None:
                outcome = 3
            else:
                outcome = 1 if rec == top else 2
            if question == "check":
                rows.append((i, outcome))
            elif outcome == 2:
                own = recorded.get(top)
                far = set() if not gleif.out_degree(rec) else nx.descendants(gleif, rec)
                ends = {x for x in far if not gleif.out_degree(x)}
                if rec in path:
                    why = 1
                elif own is not None:
                    why = 2 if own == rec else 3
                elif ends:
                    why = 4 if top in ends else 5
                else:
                    why = 6
                rows.append((i, why))
    elif question == "cycles":
        for loop in nx.strongly_connected_components(control):
            if len(loop) > 1:
                rows += [(i, min(loop)) for i in loop]
    elif question == "exposure":
        near = nx.multi_source_dijkstra_path_length(
            control.reverse(copy=False), bad, cutoff=STEPS, weight=None
        )
        rows = [(i, d) for i, d in near.items() if i not in bad]
    else:
        alone = {i: c for c, g in enumerate(nx.weakly_connected_components(gleif)) for i in g}
        for group in nx.weakly_connected_components(control):
            leis = [i for i in group if i in alone]
            if (k := len({alone[i] for i in leis})) > 1:
                rows.append((min(leis), k, len(leis)))
    return nx.__version__, t1 - t0, time.perf_counter() - t1, rows


def cell(engine: str, question: str, data: Path, out: Path) -> None:
    """One cell: print its timings as JSON, write its answer to ``out``."""
    if engine == "duckdb":
        import duckdb  # noqa: F401  (imported outside the clock)

        version, ingest, kernel, rows = duckdb_answer(question, data)
    else:
        import networkx  # noqa: F401
        import pyarrow.parquet  # noqa: F401

        version, ingest, kernel, rows = networkx_answer(question, data)
    out.write_text(json.dumps([[int(x) for x in r] for r in rows]))
    rec = {"engine": engine, "question": question, "version": version}
    rec.update(ingest_s=round(ingest, 4), kernel_s=round(kernel, 4))
    rec.update(end_to_end_s=round(ingest + kernel, 4))
    print(json.dumps(rec))


def ursa_cell(ursa: str, data: Path, question: str, timeout: float) -> tuple[dict, set | None]:
    setup = (USECASE / "setup.sql").read_text().replace("{data}", data.as_posix())
    with tempfile.TemporaryDirectory() as work:
        r, out = run_ursa(ursa, Path(work) / "cmp.ursa", setup + "\n" + URSA_SQL[question], timeout)
    rec = {"engine": "ursa", "question": question, "status": r.status}
    rec.update(end_to_end_s=r.wall_s, peak_rss_bytes=r.peak_rss_bytes, error=r.error)
    if r.status != "ok":
        return rec, None
    return rec, {tuple(int(x) for x in row) for row in list(csv.reader(io.StringIO(out)))[1:]}


def py_cell(
    python: str, data: Path, engine: str, question: str, timeout: float
) -> tuple[dict, set | None]:
    base = {"engine": engine, "question": question}
    with tempfile.TemporaryDirectory() as work:
        ans = Path(work) / "answer.json"
        cmd = [python, __file__, "--cell", f"{engine}:{question}", "--data", str(data)]
        cmd += ["--answer", str(ans)]
        try:
            p = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout)
        except subprocess.TimeoutExpired:
            return {**base, "status": "timeout"}, None
        if p.returncode != 0:
            err = "\n".join(p.stderr.splitlines()[-10:])
            return {**base, "status": "error", "error": err}, None
        rec = json.loads(p.stdout.strip().splitlines()[-1])
        rec["status"] = "ok"
        return rec, {tuple(r) for r in json.loads(ans.read_text())}


def fmt(rec: dict) -> str:
    if rec["status"] != "ok":
        return f"**{rec['status']}**"
    if "kernel_s" in rec:
        return f"{rec['end_to_end_s']:.3f} ({rec['kernel_s']:.3f})"
    return f"{rec['end_to_end_s']:.3f}"


def compare(a: argparse.Namespace, data: Path, versions: dict, cells: list, bad: list) -> list[str]:
    """Every question on one data directory: fills ``cells`` and ``bad``, returns the table."""
    listed = data / "sources.json"
    have = json.loads(listed.read_text()) if listed.exists() else list(NEEDS.values())
    table = ["| Question | ursa | duckdb | networkx | check |", "|---|---:|---:|---:|---|"]
    print(data, flush=True)
    for q in [q for q in QUESTIONS if q not in a.skip.split(",")]:
        if q in NEEDS and NEEDS[q] not in have:
            print(f"{q:16} skipped: this data has no {NEEDS[q]}")
            table.append(f"| {q} | | | | skipped: this data has no {NEEDS[q]} |")
            continue
        rec, want = ursa_cell(a.ursa, data, q, a.timeout)
        rec["data"] = str(data)
        cells.append(rec)
        print(f"{q:16} ursa      {fmt(rec)}", flush=True)
        if want is None:
            bad.append(f"ursa {q}")
        row, checks = [q, fmt(rec)], []
        for engine in ENGINES:
            rec, got = py_cell(a.python, data, engine, q, a.timeout)
            rec["data"] = str(data)
            if want is not None and got is not None:
                rec["check"] = "pass" if got == want else "fail"
                rec["detail"] = (
                    f"{len(want):,} rows" if got == want else f"{len(got ^ want)} differ"
                )
                checks.append(f"{engine} {rec['check']} ({rec['detail']})")
                versions[engine] = rec["version"]
            if rec.get("check") != "pass":
                bad.append(f"{engine} {q}")
            cells.append(rec)
            row.append(fmt(rec))
            print(
                f"{q:16} {engine:9} {fmt(rec)}  {rec.get('check', rec.get('error', ''))}",
                flush=True,
            )
        table.append("| " + " | ".join([*row, "; ".join(checks)]) + " |")
    return table


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--data", type=Path, default=USECASE / "sample")
    ap.add_argument("--out", type=Path)
    ap.add_argument("--python", default=sys.executable, help="Python with the libraries")
    ap.add_argument("--ursa", default=shutil.which("ursa") or "ursa")
    ap.add_argument("--timeout", type=float, default=600)
    ap.add_argument("--skip", default="", help="comma-separated questions to leave out")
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

    datas = [data]
    if (data / "gleif" / "nodes.parquet").exists():
        datas.append(data / "gleif")
    version = subprocess.check_output([a.ursa, "--version"], text=True).strip()
    versions = {"ursa": version.removeprefix("ursa ")}
    cells, tables, bad = [], [], []
    for d in datas:
        table = compare(a, d, versions, cells, bad)
        shown = d.relative_to(USECASE) if d.is_relative_to(USECASE) else d
        tables += [f"### `{shown}`", "", *table, ""]

    host = host_info()
    a.out.mkdir(parents=True, exist_ok=True)
    meta = {"data": str(a.data), "versions": versions, "host": host}
    (a.out / "results.json").write_text(json.dumps({"meta": meta, "cells": cells}, indent=2) + "\n")
    lines = [
        "## Corporate ownership: Ursa, DuckDB and NetworkX",
        "",
        f"- Host: {host_name(host)}, {host['cpus']} CPUs, {gb(host.get('mem_bytes', 0))} GB",
        "- Versions: " + ", ".join(f"{k} {v}" for k, v in versions.items()),
        "",
        "Seconds. Ursa: the whole process, file to answer. DuckDB and NetworkX:"
        " file to answer, kernel alone in brackets, imports not timed.",
        "",
        *tables,
    ]
    (a.out / "summary.md").write_text("\n".join(lines).rstrip("\n") + "\n")
    print(f"wrote {a.out / 'results.json'} and {a.out / 'summary.md'}")
    if bad:
        print(f"compare.py: failed or wrong: {', '.join(bad)}", file=sys.stderr)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
