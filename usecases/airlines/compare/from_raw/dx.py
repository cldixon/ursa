"""The same task three ways, from the raw files: what it takes, not only how fast.

The task: from ``airports.dat`` and ``routes.dat`` as downloaded (one row per
airline per route, no header, ``\\N`` for NULL), aggregate the routes into a
weighted airport graph, then give (1) the ten airports with the highest
PageRank, each route weighted by its airlines, and (2) the airports that lose
every connection when Denver closes.

- ``ursa.sql``: Ursa SQL, run by the ``ursa`` binary.
- ``networkx_pandas.py``: pandas for the aggregation, NetworkX for the graph.
- ``igraph_pandas.py``: pandas for the aggregation, igraph for the graph.

Each is written the way an analyst would write it: plain, commented, not
golfed. For each, this script reports:

- **lines**: non-blank lines that are not comments (nor a docstring);
- **handoffs**: where the data changes representation (file to DataFrame,
  DataFrame to graph, graph result to DataFrame...), marked ``handoff:`` in a
  comment in each file, so anyone can check the count;
- **packages**: what must be installed besides the language runtime;
- **time to answer**: the whole process, cold (interpreter start, imports,
  reading, aggregating, building the graph, both answers), median of
  ``--runs``; and its peak RSS;
- **agrees**: whether both answers match Ursa's (the stranded set exactly,
  PageRank's top ten by code and to 1e-4 of the scores).

Usage::

    python dx.py --raw ~/.cache/ursa-usecases/airlines/raw --python .venv/bin/python \\
        --out /tmp/airlines-dx
"""

from __future__ import annotations

import argparse
import ast
import csv
import io
import json
import os
import platform
import re
import shutil
import statistics
import subprocess
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent

ENTRIES = {
    "ursa": {
        "file": "ursa.sql",
        "packages": "ursa (one binary)",
        "languages": "SQL",
    },
    "networkx": {
        "file": "networkx_pandas.py",
        "packages": "pandas, networkx, scipy",
        "languages": "Python",
    },
    "igraph": {
        "file": "igraph_pandas.py",
        "packages": "pandas, igraph",
        "languages": "Python",
    },
}


def code_lines(path: Path) -> int:
    text = path.read_text()
    if path.suffix == ".py":
        tree = ast.parse(text)
        doc = ast.get_docstring(tree, clean=False)
        skip: set[int] = set()
        if doc is not None:
            node = tree.body[0]
            skip = set(range(node.lineno, (node.end_lineno or node.lineno) + 1))
        return sum(
            1
            for i, ln in enumerate(text.splitlines(), 1)
            if ln.strip() and not ln.strip().startswith("#") and i not in skip
        )
    return sum(1 for ln in text.splitlines() if ln.strip() and not ln.strip().startswith("--"))


def handoffs(path: Path) -> int:
    """The ``handoff:`` markers, each ``a -> b`` arrow one change of form."""
    n = 0
    for ln in path.read_text().splitlines():
        m = re.search(r"handoff:\s*(.*)", ln)
        if m:
            n += m.group(1).count("->")
    return n


def answers(out: str) -> tuple[list[tuple[str, float]], list[str]]:
    """The PageRank top ten and the stranded codes from a program's output."""
    lines = [ln for ln in out.splitlines() if ln.strip()]
    second = [i for i, ln in enumerate(lines) if ln.strip() == "code"][-1]
    pr = [
        (r["code"], float(r["pagerank"]))
        for r in csv.DictReader(io.StringIO("\n".join(lines[:second])))
    ]
    return pr, lines[second + 1 :]


def agree(want, got) -> bool:
    (wp, ws), (gp, gs) = want, got
    if ws != gs or [c for c, _ in wp] != [c for c, _ in gp]:
        return False
    return all(abs(a - b) <= 1e-4 * abs(a) for (_, a), (_, b) in zip(wp, gp, strict=True))


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--raw", type=Path, required=True, help="the directory with the .dat files")
    ap.add_argument("--python", default=sys.executable, help="Python with pandas and the libraries")
    ap.add_argument("--ursa", default=shutil.which("ursa") or "ursa")
    ap.add_argument("--runs", type=int, default=5)
    ap.add_argument("--out", type=Path, required=True)
    a = ap.parse_args()
    # RUSAGE_CHILDREN keeps the largest child's peak, so each entry runs in a
    # process of its own: this script calls itself with --one.
    rows, ref = [], None
    for name, e in ENTRIES.items():
        path = HERE / e["file"]
        cmd = (
            [a.ursa, "--no-init", "--format", "csv", "-f", str(path)]
            if name == "ursa"
            else [a.python, "-I", str(path)]
        )
        walls, rss, out = [], 0, ""
        for _ in range(a.runs):
            probe = subprocess.run(
                [sys.executable, __file__, "--one", json.dumps({"cmd": cmd, "cwd": str(a.raw)})],
                capture_output=True,
                text=True,
                check=True,
            )
            r = json.loads(probe.stdout)
            walls.append(r["wall"])
            rss = max(rss, r["rss"])
            out = r["out"]
        got = answers(out)
        if ref is None:
            ref = got
        row = {
            "engine": name,
            "file": e["file"],
            "languages": e["languages"],
            "packages": e["packages"],
            "lines": code_lines(path),
            "handoffs": handoffs(path),
            "time_to_answer_s": round(statistics.median(walls), 3),
            "peak_rss_bytes": rss,
            "agrees": agree(ref, got),
        }
        rows.append(row)
        print(json.dumps(row), flush=True)

    versions = {"ursa": subprocess.check_output([a.ursa, "--version"], text=True).strip()}
    vs = subprocess.check_output(
        [
            a.python,
            "-c",
            "import pandas, networkx, igraph, sys; print(sys.version.split()[0],"
            " pandas.__version__, networkx.__version__, igraph.__version__)",
        ],
        text=True,
    ).split()
    versions.update(python=vs[0], pandas=vs[1], networkx=vs[2], igraph=vs[3])
    a.out.mkdir(parents=True, exist_ok=True)
    (a.out / "results.json").write_text(
        json.dumps({"versions": versions, "rows": rows}, indent=2) + "\n"
    )
    label = os.environ.get("BENCH_HOST_LABEL") or platform.platform()
    lines = [
        "## Airline networks from the raw files: Ursa, pandas + NetworkX, pandas + igraph",
        "",
        f"- Host: {label}, {os.cpu_count()} CPUs",
        "- Versions: " + ", ".join(f"{k} {v.removeprefix('ursa ')}" for k, v in versions.items()),
        f"- Time to answer: the whole process, cold, median of {a.runs} runs",
        "",
        "| | Ursa | pandas + NetworkX | pandas + igraph |",
        "|---|---|---|---|",
    ]
    by = {r["engine"]: r for r in rows}
    order = ["ursa", "networkx", "igraph"]

    def row(label: str, f) -> str:
        return f"| {label} | " + " | ".join(f(by[k]) for k in order) + " |"

    lines += [
        row("File", lambda r: f"`{r['file']}`"),
        row("Languages", lambda r: r["languages"]),
        row("Install", lambda r: r["packages"]),
        row("Lines (no blanks or comments)", lambda r: str(r["lines"])),
        row("Changes of form (handoffs)", lambda r: str(r["handoffs"])),
        row("Time to answer, s", lambda r: f"{r['time_to_answer_s']:.2f}"),
        row("Peak RSS, MB", lambda r: f"{r['peak_rss_bytes'] / 1e6:.0f}"),
        row("Same answers as Ursa", lambda r: "yes" if r["agrees"] else "**no**"),
    ]
    (a.out / "summary.md").write_text("\n".join(lines) + "\n")
    print(f"wrote {a.out / 'summary.md'}")
    return 0 if all(r["agrees"] for r in rows) else 1


def one(spec: str) -> int:
    """Run one command once; print its wall time, peak RSS and stdout as JSON."""
    import resource

    s = json.loads(spec)
    t0 = time.monotonic()
    p = subprocess.run(s["cmd"], cwd=s["cwd"], capture_output=True, text=True)
    wall = time.monotonic() - t0
    if p.returncode != 0:
        print(p.stderr, file=sys.stderr)
        return 1
    rss = resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss
    rss = rss if sys.platform == "darwin" else rss * 1024
    print(json.dumps({"wall": wall, "rss": rss, "out": p.stdout}))
    return 0


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--one":
        sys.exit(one(sys.argv[2]))
    sys.exit(main())
