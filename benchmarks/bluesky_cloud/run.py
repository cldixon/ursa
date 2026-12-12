"""Scale benchmark of the ``ursa`` binary on the Bluesky follows graph.

The same script runs on a laptop, on an EC2 instance and in a Fargate task (see
README.md). Every step is its own ``ursa`` process, so each step's wall time,
CPU time and memory are its own. Steps never share a process, but they share
one ``.ursa`` database, so a step after ``build_*`` loads the stored index the
way a user's second query would.

Data: the ICPSR 300499 files ``deidentified_follows_edgelist.parquet`` and
``deidentified_nodes.csv.gz``, in a local directory or under an ``s3://``
prefix (downloaded to ``--work`` first, and timed as ``download``).

Graphs (``--before DATE`` keeps the follows before DATE; without it, the whole
graph):

- ``g``: the follows with the users as a vertex table (every user is a node).
- ``ge``: the same follows with no vertex table (nodes are edge endpoints).

With ``--before 2024-01-01`` the graphs are the ones in the round-1 to round-3
reports (``bsky23`` and ``bsky23e``: 95,744,886 edges), and the ``check``
steps compare the results with the values those reports cross-checked against
plain SQL. For other cutoffs the values are recorded but not compared.

Memory is measured two ways. The main figure is the process's own memory,
without the pages of the memory-mapped stored index (clean file pages, which
the kernel can drop and read again): on macOS the lifetime peak
``phys_footprint`` from ``proc_pid_rusage``, on Linux the peak of ``RssAnon +
RssShmem`` sampled from ``/proc/<pid>/status`` while the step runs. Peak RSS
(``ru_maxrss`` from ``wait4``) is kept beside it; it also counts the mapped
index pages a step read, so it overstates what an index-reading step uses.

Output: ``results.json`` (one object per step, with the raw numbers) and
``summary.md`` (a table for people and GitHub's job summary) in ``--out``, and
under ``--results s3://...`` too when given. The exit status is 1 when a check
fails or a step errors, so a CI run goes red.

Usage::

    python3 run.py --data ~/Downloads/ICPSR_300499-V1.1 --work /tmp/bsky \\
        --before 2024-01-01 --out /tmp/bsky/out
    python3 run.py --help

The measuring, checking and reporting are the shared runner's
(``usecases/_runner/ursa_runner.py``, URSA-109); this file has the Bluesky steps.
Only the standard library is needed, plus ``boto3`` for ``s3://`` paths.
"""

from __future__ import annotations

import argparse
import shutil
import subprocess
import sys
import time
from pathlib import Path

# The shared runner (usecases/_runner/ursa_runner.py): beside this file where
# it is shipped alone (the image, EC2's data/tools/), else in the checkout.
_here = Path(__file__).resolve().parent
for _d in (_here, _here.parent.parent / "usecases" / "_runner"):
    if (_d / "ursa_runner.py").exists():
        sys.path.insert(0, str(_d))
        break
from ursa_runner import (  # noqa: E402
    Result,
    Step,
    fresh_db,
    gb,
    host_info,
    host_name,
    memory_measure,
    run_plan,
    s3_parts,
    select,
    step_table,
    stored_index_bytes,
    upload_results,
    write_results,
)
from ursa_runner import failures as _failures  # noqa: E402

FOLLOWS = "deidentified_follows_edgelist.parquet"
NODES = "deidentified_nodes.csv.gz"

# Node ids used by the traversal and pattern steps (all present before 2024).
HUB = 6987779  # the most-followed account before 2024
MID = 33127650  # 3,249 out-edges before 2024
SRC, DST = 7078889, 25003023  # two steps apart before 2024


def steps(before: str | None) -> list[Step]:
    """Every step, in run order."""
    known = before == "2024-01-01"

    def exp(*values: object) -> list[str] | None:
        return [str(v) for v in values] if known else None

    s: list[Step] = []
    for g in ("g", "ge"):  # with the vertex table, and edges only
        s.append(
            Step(
                f"build_{g}",
                f"SELECT n_nodes, n_edges, n_components, n_dropped_edges "
                f"FROM describe({g}, full => true)",
                "build",
                g,
                exp(39650447, 95744886, 37177151, 0)
                if g == "g"
                else exp(2476178, 95744886, 2882, 0),
            )
        )
    s.append(Step("load_g", "SELECT count(*) FROM degree(g)", "build", "g", exp(39650447)))
    for g in ("g", "ge"):
        s += [
            Step(
                f"pagerank_{g}",
                f"SELECT count(*), max(pagerank) FROM pagerank({g})",
                "algorithm",
                g,
                exp(39650447, 0.003783540063674796)
                if g == "g"
                else exp(2476178, 0.015268822724612531),
                rel_tol=1e-9,
            ),
            Step(f"wcc_{g}", f"SELECT count(*) FROM connected_components({g})", "algorithm", g),
            Step(
                f"scc_{g}",
                f"SELECT count(*) FROM connected_components({g}, mode => 'strong')",
                "algorithm",
                g,
            ),
            Step(
                f"triangles_{g}",
                f"SELECT sum(triangle_count) FROM triangle_count({g})",
                "algorithm",
                g,
                exp(3 * 1229699618),
            ),
            # The serial run, as every round timed it: from 10M edges
            # `louvain` is parallel unless told not to.
            Step(
                f"louvain_{g}",
                f"SELECT count(*) FROM louvain({g}, seed => 1, parallel => false)",
                "algorithm",
                g,
            ),
        ]
    s += [
        Step(
            "hop_1",
            f"SELECT count(*) FROM hop(g, seeds => [{MID}], steps => 1)",
            "traversal",
            "g",
            exp(3216),
        ),
        Step(
            "hop_2",
            f"SELECT count(*) FROM hop(g, seeds => [{MID}], steps => 2)",
            "traversal",
            "g",
            exp(166664),
        ),
        Step(
            "shortest_path",
            f"SELECT count(*), max(cost) FROM shortest_path(g, source => {SRC}, target => {DST})",
            "traversal",
            "g",
            exp(2, 2.0),
        ),
        Step(
            "match_1edge_ge",
            f"SELECT count(*) FROM GRAPH_TABLE (ge MATCH (a WHERE a.id = {MID})"
            f"-[]->(b) COLUMNS (b.id AS b))",
            "pattern",
            "ge",
            exp(3249),
        ),
        Step(
            "match_1edge_g",
            f"SELECT count(*) FROM GRAPH_TABLE (g MATCH (a WHERE a.id = {MID})"
            f"-[]->(b) COLUMNS (b.id AS b))",
            "pattern",
            "g",
            exp(3249),
        ),
        Step(
            "match_2edge_g",
            f"SELECT count(*) FROM GRAPH_TABLE (g MATCH (a WHERE a.id = {MID})"
            f"-[]->(b)-[]->(c) COLUMNS (c.id AS c))",
            "pattern",
            "g",
            exp(708845),
        ),
        Step(
            "mutuals",
            f"SELECT count(*), count(DISTINCT b) FROM GRAPH_TABLE (g MATCH "
            f"(a WHERE a.id = {MID})-[]->(b)-[]->(a) COLUMNS (b.id AS b))",
            "pattern",
            "g",
            exp(2263, 2216),
        ),
        # The path as text: CSV output cannot hold a list column (0.9.0 report, N34).
        Step(
            "any_shortest",
            "SELECT steps, array_to_string(path, ' ') FROM GRAPH_TABLE "
            f"(g MATCH p = ANY SHORTEST (a WHERE a.id = {SRC})-[e]->*(b WHERE b.id = {DST}) "
            "COLUMNS (path_length(p) AS steps, vertices(p) AS path))",
            "pattern",
            "g",
            exp(2, f"{SRC} 36081159 {DST}"),
        ),
        Step(
            "hist_1_3",
            "SELECT string_agg(CAST(n AS VARCHAR), ' ' ORDER BY steps) FROM "
            "(SELECT steps, count(*) AS n FROM GRAPH_TABLE (g MATCH p = ANY SHORTEST "
            f"(a WHERE a.id = {MID})-[e]->{{1,3}}(b) COLUMNS (path_length(p) AS steps)) "
            "GROUP BY steps)",
            "pattern",
            "g",
            exp("3216 163449 1130480"),
        ),
        # Checks: values the timed steps above don't give, from the round-3 report.
        Step(
            "check_components_g",
            "SELECT count(DISTINCT connected_components) FROM connected_components(g)",
            "check",
            "g",
            exp(37177151),
        ),
        Step(
            "check_components_ge",
            "SELECT count(DISTINCT connected_components) FROM connected_components(ge)",
            "check",
            "ge",
            exp(2882),
        ),
        Step(
            "check_scc_g",
            "SELECT count(DISTINCT connected_components) FROM "
            "connected_components(g, mode => 'strong')",
            "check",
            "g",
            exp(37842653),
        ),
        Step(
            "check_scc_ge",
            "SELECT count(DISTINCT connected_components) FROM "
            "connected_components(ge, mode => 'strong')",
            "check",
            "ge",
            exp(668384),
        ),
        Step(
            "check_louvain_ge",
            "SELECT count(DISTINCT louvain) FROM louvain(ge, seed => 1, parallel => false)",
            "check",
            "ge",
            # Recorded before #172: since then the index numbers its nodes by
            # in-degree, and Louvain's visit order follows the numbering, so
            # the communities for a seed differ (of the same modularity).
            # Accept 5% either way until the next round re-records it.
            exp(3624),
            rel_tol=0.05,
        ),
        Step(
            "check_in_degree",
            f"SELECT degree FROM degree(g, direction => 'in') WHERE id = {HUB}",
            "check",
            "g",
            exp(565265),
        ),
        Step(
            "check_hop_in",
            f"SELECT count(*) FROM hop(g, seeds => [{HUB}], steps => 1, direction => 'in')",
            "check",
            "g",
            exp(562584),
        ),
    ]
    return s


def setup_sql(work: Path, before: str | None, vertex: str) -> str:
    follows = (work / "data" / FOLLOWS).as_posix()
    users = (
        (work / "data" / NODES).as_posix()
        if vertex == "csv"
        else (work / "users.parquet").as_posix()
    )
    users_from = f"read_csv('{users}')" if vertex == "csv" else f"'{users}'"
    where = f" WHERE date_followed < DATE '{before}'" if before else ""
    return f"""
CREATE VIEW follows AS FROM '{follows}'{where};
CREATE VIEW users AS FROM {users_from};
CREATE PROPERTY GRAPH g
  VERTEX TABLES (users)
  EDGE TABLES (follows SOURCE KEY (from) REFERENCES users (id)
                       DESTINATION KEY (to) REFERENCES users (id));
CREATE PROPERTY GRAPH ge
  EDGE TABLES (follows SOURCE KEY (from) DESTINATION KEY (to));
"""


# --- data in -----------------------------------------------------------------


def fetch_data(src: str, work: Path) -> float:
    """Put the two data files in ``work/data``; return the seconds it took."""
    dst = work / "data"
    dst.mkdir(parents=True, exist_ok=True)
    t0 = time.monotonic()
    for name in (FOLLOWS, NODES):
        target = dst / name
        if target.exists():
            continue
        if src.startswith("s3://"):
            import boto3  # only needed for s3:// paths

            bucket, prefix = s3_parts(src)
            key = f"{prefix}/{name}" if prefix else name
            print(f"downloading s3://{bucket}/{key}", flush=True)
            boto3.client("s3").download_file(bucket, key, str(target))
        else:
            path = Path(src).expanduser() / name
            if not path.exists():
                sys.exit(f"run.py: {path} not found")
            target.symlink_to(path.resolve())
    return time.monotonic() - t0


# --- report -----------------------------------------------------------------


def summary_md(meta: dict, results: list[Result]) -> str:
    lines = [
        f"## Bluesky benchmark: {meta['ursa_version']}",
        "",
        f"- Graph: follows {'before ' + meta['before'] if meta['before'] else '(whole graph)'}, "
        f"vertex table as {meta['vertex']}",
        f"- Host: {host_name(meta['host'])}, "
        f"{meta['host']['cpus']} CPUs, {gb(meta['host'].get('mem_bytes', 0))} GB",
        f"- Download: {meta['download_s']:.1f} s; total: {meta['total_s']:.1f} s",
        "",
        *step_table(results),
    ]
    return "\n".join(lines) + "\n"


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--data", help="directory or s3:// prefix holding the data files")
    ap.add_argument("--work", type=Path, help="local working directory (database, data)")
    ap.add_argument(
        "--out", type=Path, help="where results.json and summary.md go (default: WORK/out)"
    )
    ap.add_argument("--results", help="also upload the results under this s3:// prefix")
    ap.add_argument(
        "--before", help="keep follows before this date, e.g. 2024-01-01 (default: all)"
    )
    ap.add_argument(
        "--vertex",
        choices=("parquet", "csv"),
        default="parquet",
        help="read the users from a Parquet copy (default) or the .csv.gz",
    )
    ap.add_argument("--steps", help="comma-separated step names or groups to run (default: all)")
    ap.add_argument("--skip", help="comma-separated step names or groups to leave out")
    ap.add_argument("--ursa", default=shutil.which("ursa") or "ursa", help="the ursa binary")
    ap.add_argument("--timeout", type=float, default=3600, help="seconds per step (default 3600)")
    ap.add_argument(
        "--storage-limit",
        default="512GiB",
        help="ursa.index_storage_limit for the database (default 512GiB)",
    )
    ap.add_argument("--list", action="store_true", help="list the steps and exit")
    a = ap.parse_args()

    plan = steps(a.before)
    if a.list:
        for s in plan:
            print(f"{s.name:22} {s.group:10} {s.sql}")
        return 0
    if not a.data or not a.work:
        ap.error("--data and --work are required")
    plan = select(plan, a.steps, a.skip)

    a.work.mkdir(parents=True, exist_ok=True)
    out = a.out or a.work / "out"
    out.mkdir(parents=True, exist_ok=True)
    version = subprocess.check_output([a.ursa, "--version"], text=True).strip()
    print(version, flush=True)
    t_start = time.monotonic()
    started = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
    download_s = fetch_data(a.data, a.work)

    db = a.work / "bench.ursa"
    # Setup steps: the Parquet copy of the users, then the catalog. A fresh
    # database every run, so no index from an earlier run is reused.
    fresh_db(db)
    setup: list[Step] = []
    if a.vertex == "parquet" and not (a.work / "users.parquet").exists():
        nodes = (a.work / "data" / NODES).as_posix()
        users = (a.work / "users.parquet").as_posix()
        setup.append(
            Step("vertex_parquet", f"COPY (FROM read_csv('{nodes}')) TO '{users}'", "setup")
        )
    setup.append(
        Step(
            "define",
            f"SET ursa.index_storage_limit = '{a.storage_limit}';"
            + setup_sql(a.work, a.before, a.vertex),
            "setup",
        )
    )
    results = run_plan(a.ursa, db, setup + plan, a.timeout)

    meta = {
        "ursa_version": version,
        "before": a.before or "",
        "vertex": a.vertex,
        "host": host_info(),
        "memory_measure": memory_measure(),
        "download_s": round(download_s, 3),
        "total_s": round(time.monotonic() - t_start, 3),
        "stored_index_bytes": stored_index_bytes(db),
        "started": started,
    }
    write_results(out, meta, results, summary_md(meta, results))
    if a.results:
        upload_results(out, a.results.rstrip("/"))

    bad = _failures(results)
    if bad:
        print(f"run.py: failed or wrong: {', '.join(bad)}", file=sys.stderr)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
