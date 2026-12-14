"""Run one use case (``usecases/<slug>/``) through the shared runner.

A use case's ``run.py`` is three lines that call ``main`` with its directory.
What runs, in order, each step in its own ``ursa`` process sharing one fresh
database:

1. ``define``: ``setup.sql``, which creates the views and property graphs.
2. One step per ``queries/NN-name.sql``, named ``NN-name``, in file order.

In ``setup.sql`` and the queries, ``{data}`` stands for the size's data
directory (absolute, with forward slashes). For ``sample`` that is the
committed ``sample/`` directory; for ``mid`` and ``full`` it is
``<cache>/<size>``, where ``prep.py`` wrote it, or ``--data``. ``--data`` can
also be a URL (``https://``, ``s3://``, ...): the queries then read the data
where it is, through Ursa's object store.

On ``sample``, each query's whole answer (header first, then every row in
order) is checked against ``expected/NN-name.csv``, floats to the relative
tolerance ``check.rel_tol`` in ``usecase.toml``. A query without an expected
file is run and not checked. ``--update-expected`` writes the files from this
run's answers instead of checking them: read the diff before committing it.

Output: ``results.json`` and ``summary.md`` in ``--out`` (default
``usecases/<slug>/out/<size>/``, not committed). ``--report`` also copies
``summary.md`` to ``reports/<date>-<machine>-<size>-<release>.md``.
"""

from __future__ import annotations

import argparse
import csv
import os
import platform
import re
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import tomllib
from ursa_runner import (
    Result,
    Step,
    failures,
    fresh_db,
    gb,
    host_info,
    host_name,
    memory_measure,
    run_plan,
    select,
    step_table,
    write_results,
)

REPO = Path(__file__).resolve().parent.parent.parent
SIZES = ("sample", "mid", "full")


def load(usecase: Path) -> dict:
    with open(usecase / "usecase.toml", "rb") as f:
        return tomllib.load(f)


def default_ursa() -> str:
    """``ursa`` on the PATH, else this checkout's release build."""
    found = shutil.which("ursa")
    if found:
        return found
    built = REPO / "target" / "release" / "ursa"
    return str(built) if built.exists() else "ursa"


def is_url(data: object) -> bool:
    return isinstance(data, str) and "://" in data


def data_dir(usecase: Path, size: str, data: str | None, cache: Path) -> Path | str:
    if data:
        return data.rstrip("/") if is_url(data) else Path(data).resolve()
    if size == "sample":
        return usecase / "sample"
    return (cache / size).resolve()


def fill(sql: str, data: Path | str) -> str:
    return sql.replace("{data}", data if isinstance(data, str) else data.as_posix())


def read_csv(path: Path) -> list[list[str]]:
    with open(path, newline="") as f:
        return list(csv.reader(f))


def plan_for(usecase: Path, size: str, data: Path | str, rel_tol: float) -> list[Step]:
    """``define``, then one step per query; on ``sample``, with its expected answer."""
    plan = [Step("define", fill((usecase / "setup.sql").read_text(), data), "setup")]
    for q in sorted((usecase / "queries").glob("*.sql")):
        step = Step(q.stem, fill(q.read_text(), data), "query", rel_tol=rel_tol)
        exp = usecase / "expected" / f"{q.stem}.csv"
        if size == "sample" and exp.exists():
            step.expect_rows = read_csv(exp)
        plan.append(step)
    return plan


def machine_label(host: dict) -> str:
    """A short name for the machine, for report file names."""
    label = host.get("label") or (host.get("ec2") or {}).get("instance_type")
    if not label:
        label = f"{platform.system()}-{platform.machine()}"
    return re.sub(r"[^A-Za-z0-9.]+", "-", label).strip("-").lower()


def release(version: str) -> str:
    """``ursa 0.16.0-dev (abc123)`` -> ``0.16.0-dev``."""
    m = re.search(r"\d+\.\d+\.\d+[^\s()]*", version)
    return m.group(0) if m else "unknown"


def summary_md(meta: dict, results: list[Result]) -> str:
    host = meta["host"]
    lines = [
        f"## {meta['name']}: {meta['size']}, {meta['ursa_version']}",
        "",
        f"- Data: `{meta['data']}`",
        f"- Host: {host_name(host)}, {host['cpus']} CPUs, {gb(host.get('mem_bytes', 0))} GB",
        f"- Started {meta['started']}; total {meta['total_s']:.1f} s",
        "",
        *step_table(results),
    ]
    return "\n".join(lines) + "\n"


def main(usecase: Path, argv: list[str] | None = None) -> int:
    usecase = usecase.resolve()
    spec = load(usecase)
    ap = argparse.ArgumentParser(
        prog=f"usecases/{usecase.name}/run.py",
        description=f"{spec['name']}: {spec['story']}",
    )
    ap.add_argument("--size", choices=SIZES, default="sample", help="default: sample")
    ap.add_argument(
        "--data", help="the size's data directory, or a URL to read it from (overrides --cache)"
    )
    ap.add_argument(
        "--cache",
        type=Path,
        default=Path(os.environ.get("URSA_USECASE_CACHE", "~/.cache/ursa-usecases")).expanduser()
        / usecase.name,
        help="where fetch.py and prep.py put data (default ~/.cache/ursa-usecases/<slug>)",
    )
    ap.add_argument("--out", type=Path, help="default: usecases/<slug>/out/<size>")
    ap.add_argument("--ursa", default=default_ursa(), help="the ursa binary")
    ap.add_argument("--steps", help="comma-separated step names or groups to run (default: all)")
    ap.add_argument("--skip", help="comma-separated step names or groups to leave out")
    ap.add_argument("--timeout", type=float, default=3600, help="seconds per step (default 3600)")
    ap.add_argument("--list", action="store_true", help="list the steps and exit")
    ap.add_argument(
        "--update-expected",
        action="store_true",
        help="write expected/ from this run's answers (sample only) instead of checking",
    )
    ap.add_argument(
        "--report",
        action="store_true",
        help="also copy summary.md to reports/<date>-<machine>-<size>-<release>.md",
    )
    a = ap.parse_args(argv)
    if a.update_expected and a.size != "sample":
        ap.error("--update-expected is for --size sample only")

    data = data_dir(usecase, a.size, a.data, a.cache)
    rel_tol = float(spec.get("check", {}).get("rel_tol", 0.0))
    plan = plan_for(usecase, a.size, data, rel_tol)
    if a.list:
        for s in plan:
            first = next((ln for ln in s.sql.splitlines() if ln.startswith("--")), "")
            print(f"{s.name:28} {s.group:8} {first.lstrip('- ')}")
        return 0
    if not is_url(data) and not data.is_dir():
        sys.exit(f"run.py: no data at {data}; run fetch.py and prep.py --size {a.size} first")
    setup, queries = plan[:1], select(plan[1:], a.steps, a.skip)
    if a.update_expected:
        for s in queries:
            s.expect_rows = None

    out = (a.out or usecase / "out" / a.size).resolve()
    version = subprocess.check_output([a.ursa, "--version"], text=True).strip()
    print(f"{spec['name']} ({a.size}) with {version}", flush=True)
    t0 = time.monotonic()
    started = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
    with tempfile.TemporaryDirectory(prefix=f"ursa-{usecase.name}-") as work:
        db = Path(work) / "usecase.ursa"
        fresh_db(db)
        results = run_plan(a.ursa, db, setup + queries, a.timeout)

    meta = {
        "usecase": usecase.name,
        "name": spec["name"],
        "size": a.size,
        "data": str(data.relative_to(REPO))
        if not is_url(data) and data.is_relative_to(REPO)
        else str(data),
        "ursa_version": version,
        "host": host_info(),
        "memory_measure": memory_measure(),
        "total_s": round(time.monotonic() - t0, 3),
        "started": started,
    }
    summary = summary_md(meta, results)
    write_results(out, meta, results, summary)

    if a.update_expected:
        exp_dir = usecase / "expected"
        exp_dir.mkdir(exist_ok=True)
        for r in results:
            if r.group == "query" and r.status == "ok":
                with open(exp_dir / f"{r.name}.csv", "w", newline="") as f:
                    csv.writer(f, lineterminator="\n").writerows([r.columns, *r.all_rows])
                print(f"wrote expected/{r.name}.csv ({len(r.all_rows)} rows)", flush=True)

    if a.report:
        name = f"{started[:10]}-{machine_label(meta['host'])}-{a.size}-{release(version)}.md"
        reports = usecase / "reports"
        reports.mkdir(exist_ok=True)
        (reports / name).write_text(summary)
        print(f"wrote reports/{name}", flush=True)

    bad = failures(results)
    if bad:
        print(f"run.py: failed or wrong: {', '.join(bad)}", file=sys.stderr)
    return 1 if bad else 0
