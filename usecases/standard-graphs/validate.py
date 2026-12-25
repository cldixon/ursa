"""Check Ursa against LDBC Graphalytics reference outputs, by its own rules.

For a graph in Graphalytics' layout (``<name>.v``, ``.e``, ``.properties`` and
one reference file per algorithm, ``<name>-BFS`` and so on), this runs each
algorithm with the parameters the properties file sets, writes Ursa's answer in
the reference files' layout, and compares the two files as LDBC's validator
does (``graphalytics-core/.../validation`` at commit
``7b8bde76cf7aab5e90b25ecd4b38829e2f98b292``):

- the same number of rows and the same vertices;
- BFS: equal, with 9223372036854775807 for a vertex that is not reached;
- CDLP: equal, label by label;
- WCC: equivalent, the same groups under any labels;
- PR, LCC, SSSP: ``|expected - actual| <= 0.0001 * expected``; unreached is
  ``Infinity`` on both sides.

Two of them have no function in Ursa and are written in SQL here, which the
detail says: CDLP, because ``label_propagation`` is another variant
(Graphalytics' votes all at once and takes the smallest label on a tie), and LCC
on a directed graph, because ``clustering_coefficient`` ignores direction.

Usage::

    python3 usecases/standard-graphs/validate.py                    # the graphs in sample/
    python3 usecases/standard-graphs/validate.py --size wiki-Talk --report
        # after fetch.py and prep.py; --report writes the table to reports/

Standard library only, plus ``ursa``.
"""

from __future__ import annotations

import argparse
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

from fetch import CACHE, load, pick  # noqa: E402
from prep import (  # noqa: E402
    convert,
    default_ursa,
    graphalytics,
    lines_of,
    part,
    properties,
    quoted,
    run_ursa,
)

sys.path.insert(0, str(HERE.parent / "_runner"))

from ursa_runner import host_info  # noqa: E402
from usecase import machine_label, release  # noqa: E402

RULES = {
    "BFS": "exact",
    "CDLP": "exact",
    "WCC": "equivalence",
    "PR": "epsilon",
    "LCC": "epsilon",
    "SSSP": "epsilon",
}
EPSILON = 0.0001

# Directed LCC: of the ordered pairs of a node's neighbours (either direction),
# the share joined by an edge. Every triangle is found once, from its corner
# with the fewest neighbours, and gives each corner the edges between the other two.
LCC_DIRECTED = """
CREATE TABLE pairs AS SELECT least(src, dst) AS a, greatest(src, dst) AS b, count(*) AS m
  FROM edges GROUP BY least(src, dst), greatest(src, dst);
CREATE TABLE near AS SELECT id, count(*) AS d
  FROM (SELECT a AS id FROM pairs UNION ALL SELECT b FROM pairs) GROUP BY id;
CREATE TABLE up AS
  SELECT CASE WHEN p.d < q.d OR (p.d = q.d AND a < b) THEN a ELSE b END AS x,
         CASE WHEN p.d < q.d OR (p.d = q.d AND a < b) THEN b ELSE a END AS y, m
  FROM pairs JOIN near p ON p.id = a JOIN near q ON q.id = b;
CREATE TABLE triangles AS
  SELECT p.x AS x, p.y AS y, q.y AS z, r.m AS mx, q.m AS my, p.m AS mz
  FROM up p JOIN up q ON q.x = p.x JOIN up r ON r.x = p.y AND r.y = q.y;
CREATE TABLE inside AS SELECT id, sum(m) AS m FROM (
    SELECT x AS id, mx AS m FROM triangles
    UNION ALL SELECT y, my FROM triangles
    UNION ALL SELECT z, mz FROM triangles) GROUP BY id;
"""

# One round of CDLP: everybody takes the label most of its neighbours had in the
# round before, the smallest on a tie. A pair linked both ways votes twice. The
# nodes go in slices, because counting votes for all at once does not fit in
# memory on a large graph.
CDLP_SLICE = """
  SELECT o.id, coalesce(w.label, o.label) AS label
  FROM (SELECT * FROM labels{before} WHERE id % {slices} = {slice}) o LEFT JOIN (
    SELECT id, label FROM (
      SELECT id, label, row_number() OVER (PARTITION BY id ORDER BY votes DESC, label) AS place
      FROM (SELECT t.id, l.label, count(*) AS votes
            FROM ties t JOIN labels{before} l ON l.id = t.other
            WHERE t.id % {slices} = {slice} GROUP BY t.id, l.label))
    WHERE place = 1) w ON w.id = o.id;
"""
VOTES_A_SLICE = 16_000_000


def in_sql(algo: str, p: dict[str, str]) -> bool:
    """Whether Ursa has no function for this and it is written out in SQL."""
    return algo == "CDLP" or (algo == "LCC" and p["directed"] == "true")


def before(algo: str, p: dict[str, str]) -> str:
    """The statements that ``question`` needs first."""
    if not in_sql(algo, p):
        return ""
    if algo == "LCC":
        return LCC_DIRECTED
    ties = "SELECT src AS id, dst AS other FROM edges"
    if p["directed"] == "true":  # an undirected graph has each edge both ways already
        ties += " UNION ALL SELECT dst, src FROM edges"
    first = (
        f"CREATE VIEW ties AS {ties}; CREATE TABLE labels0 AS SELECT id, id AS label FROM nodes;"
    )
    slices = 1 + 2 * int(p["meta.edges"]) // VOTES_A_SLICE
    out = [first]
    for i in range(1, int(p["cdlp.max-iterations"]) + 1):
        for s in range(slices):
            out.append(f"CREATE TABLE labels{i} AS" if s == 0 else f"INSERT INTO labels{i}")
            out.append(CDLP_SLICE.format(before=i - 1, slices=slices, slice=s))
        out.append(f"DROP TABLE labels{i - 1};")
    return "\n".join(out)


def question(algo: str, p: dict[str, str]) -> str:
    """Ursa's SQL for an algorithm: ``v`` and ``x``, a row for every vertex."""
    if algo == "CDLP":
        return f"SELECT id AS v, label AS x FROM labels{int(p['cdlp.max-iterations'])}"
    if algo == "LCC" and p["directed"] == "true":
        return (
            "SELECT n.id AS v, coalesce(CAST(i.m AS DOUBLE) / (d.d * (d.d - 1)), 0.0) AS x"
            " FROM nodes n LEFT JOIN near d ON d.id = n.id LEFT JOIN inside i ON i.id = n.id"
        )
    if algo == "BFS":
        return (
            "SELECT n.id AS v, coalesce(CAST(d.distance AS BIGINT), 9223372036854775807) AS x"
            f" FROM nodes n LEFT JOIN distances(g, source => {int(p['bfs.source-vertex'])}) d"
            " ON d.id = n.id"
        )
    if algo == "SSSP":
        return (
            "SELECT n.id AS v, coalesce(d.distance, CAST('Infinity' AS DOUBLE)) AS x"
            f" FROM nodes n LEFT JOIN distances(g, source => {int(p['sssp.source-vertex'])},"
            " weight => weight) d ON d.id = n.id"
        )
    if algo == "PR":
        return (
            "SELECT id AS v, pagerank AS x FROM pagerank(g,"
            f" damping => {float(p['pr.damping-factor'])},"
            f" max_iter => {int(p['pr.num-iterations'])}, tol => 0)"
        )
    if algo == "LCC":
        return "SELECT id AS v, clustering_coefficient AS x FROM clustering_coefficient(g)"
    return "SELECT id AS v, connected_components AS x FROM connected_components(g)"


def answer(ursa: str, data: Path, algo: str, p: dict[str, str], out: Path) -> None:
    """Ursa's answer as a Graphalytics output file: ``vertex value`` lines."""
    d = data.as_posix().replace("'", "''")
    run_ursa(
        ursa,
        (HERE / "setup.sql").read_text().replace("{data}", d)
        + before(algo, p)
        + f"COPY ({question(algo, p)} ORDER BY v) TO {quoted(out)}"
        " (FORMAT csv, HEADER false, DELIMITER ' ')",
    )


def compare(ursa: str, expected: Path, actual: Path, rule: str) -> tuple[bool, str]:
    """LDBC's checks on two output files: whether they pass, and in words."""
    kind = "DOUBLE" if rule == "epsilon" else "BIGINT"
    view = "CREATE VIEW {} AS SELECT {} AS v, {} AS x FROM {};"
    setup = "".join(
        view.format(name, part(1), part(2, kind), lines_of(path))
        for name, path in (("expected", expected), ("actual", actual))
    )
    differ = {
        "exact": "sum(CASE WHEN e.x <> a.x THEN 1 ELSE 0 END)",
        # Two labellings are the same partition when pairing them up makes no
        # more groups than either has. LDBC looks for a counterexample instead.
        "equivalence": "count(DISTINCT CAST(e.x AS VARCHAR) || ' ' || CAST(a.x AS VARCHAR)) * 2"
        " - count(DISTINCT e.x) - count(DISTINCT a.x)",
        "epsilon": "sum(CASE WHEN e.x = CAST('Infinity' AS DOUBLE) OR a.x = CAST('Infinity' AS"
        " DOUBLE) THEN CASE WHEN e.x = a.x THEN 0 ELSE 1 END"
        f" WHEN abs(e.x - a.x) <= {EPSILON} * e.x THEN 0 ELSE 1 END)",
    }[rule]
    counts = (
        "SELECT (SELECT count(*) FROM expected) AS want, (SELECT count(*) FROM actual) AS got,"
        f" count(*) AS both, count(DISTINCT e.v) AS vertices, {differ} AS bad"
        " FROM expected e JOIN actual a ON a.v = e.v"
    )
    want, got, both, vertices, bad = (int(x or 0) for x in run_ursa(ursa, setup + counts)[0])
    if want != got:
        return False, f"{got:,} rows, expected {want:,}"
    if not want == both == vertices:
        return False, f"only {vertices:,} of {want:,} vertices are in both"
    if bad:
        return False, f"{bad:,} " + ("groups" if rule == "equivalence" else "values") + " differ"
    return True, f"{rule} match, {want:,} vertices"


def validate(ursa: str, raw: Path, data: Path | None = None) -> list[dict]:
    """Every algorithm of the graph under ``raw``: a record each. ``data`` is the
    graph as ``prep.py`` wrote it; without it, it is converted here."""
    props = sorted(raw.rglob("*.properties"))
    if len(props) != 1:
        sys.exit(f"validate.py: {len(props)} .properties files under {raw}, expected one")
    p, name, base, rows = properties(props[0]), props[0].stem, props[0].parent, []
    with tempfile.TemporaryDirectory(prefix="ursa-graphalytics-") as work:
        if data is None:
            data = Path(work) / "data"
            convert(ursa, name, graphalytics(raw), data, quiet=True)
        for algo in sorted(x.strip().upper() for x in p["algorithms"].split(",")):
            rec = {"graph": name, "algorithm": algo}
            reference = base / f"{name}-{algo}"
            if algo not in RULES:
                rec.update(status="not covered", detail="not an algorithm this script knows")
            elif not reference.exists():
                rec.update(status="no reference", detail=f"{reference.name} is not in the data")
            else:
                # Without an extension, COPY writes a directory of parts.
                out = Path(work) / f"{reference.name}.csv"
                try:
                    answer(ursa, data, algo, p, out)
                except SystemExit as e:  # one that does not fit must not hide the others
                    why = str(e).partition("--- SQL ---")[0].strip().replace("\n", " ")
                    rec.update(status="error", detail=why[:300])
                    rows.append(rec)
                    continue
                ok, detail = compare(ursa, reference, out, RULES[algo])
                detail += "; written in SQL" if in_sql(algo, p) else ""
                rec.update(status="pass" if ok else "FAIL", detail=detail)
                out.unlink()
            rows.append(rec)
    return rows


def line(r: dict) -> str:
    return f"{r['graph']:20} {r['algorithm']:5} {r['status']:12} {r['detail']}"


def report_md(version: str, rows: list[dict]) -> str:
    """The table alone: no times, they would only say how busy the machine was."""
    out = [
        f"## Against LDBC Graphalytics' reference outputs: {rows[0]['graph']}, {version}",
        "",
        "The rules are LDBC's own: see `validate.py`. Pass or fail only, no timings.",
        "",
        "| Algorithm | Result | |",
        "|---|---|---|",
        *(f"| {r['algorithm']} | {r['status']} | {r['detail']} |" for r in rows),
    ]
    return "\n".join(out) + "\n"


def samples() -> list[Path]:
    return sorted(d for d in (HERE / "sample" / "graphalytics").iterdir() if d.is_dir())


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--size", help="a Graphalytics graph in the cache; default: those in sample/")
    ap.add_argument("--cache", type=Path, default=CACHE, help=f"default {CACHE}")
    ap.add_argument("--ursa", default=default_ursa())
    ap.add_argument("--report", action="store_true", help="also write a table to reports/")
    a = ap.parse_args()
    jobs: list[tuple[Path, Path | None]] = [(d, None) for d in samples()]
    if a.size:
        spec = load()
        jobs = []
        for size in pick(spec, a.size):
            if spec["sizes"][size]["format"] != "graphalytics":
                ap.error(f"{size} does not come with Graphalytics reference outputs")
            jobs.append((a.cache / "raw" / size / "unpacked", a.cache / size))
    version = subprocess.check_output([a.ursa, "--version"], text=True).strip()
    print(version)
    rows = []
    for raw, data in jobs:
        got = validate(a.ursa, raw, data)
        rows += got
        print("\n".join(map(line, got)), flush=True)
        if a.report:
            label = machine_label(host_info())
            name = f"{time.strftime('%Y-%m-%d', time.gmtime())}-{label}-{got[0]['graph']}"
            path = HERE / "reports" / f"{name}-{release(version)}-validate.md"
            path.write_text(report_md(version, got))
            print(f"wrote reports/{path.name}", flush=True)
    bad = [r for r in rows if r["status"] in ("FAIL", "error", "no reference")]
    print(
        f"{sum(r['status'] == 'pass' for r in rows)} pass, {len(bad)} fail, stop or have no"
        f" reference, {sum(r['status'] == 'not covered' for r in rows)} not covered"
    )
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
