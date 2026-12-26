"""Build board.json, the one file the benchmark page reads.

    python3 benchmarks/board/build.py            # write board.json
    python3 benchmarks/board/build.py --check    # fail if it is out of date

board.toml says what is on the page and which committed report each part comes
from; coverage.toml says which tool offers what. This script copies the numbers
out of the reports and refuses:

- graphs that ran on different machines or versions of Ursa;
- a report with a task or a tool that board.toml leaves out, so no result can be
  dropped quietly;
- a function Ursa's reference does not have.

A tool that has no such algorithm, was not run, or gave another answer is shown
as that, never as a blank. Standard library only (Python 3.11 or later).
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

import tomllib

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
REFERENCE = "site/src/content/docs/docs/reference/functions.md"
SYNTAX = {"GRAPH_TABLE", "read_parquet"}


class BoardError(Exception):
    pass


def tables(text: str) -> list[list[dict[str, str]]]:
    """Every pipe table in a Markdown report, each row by its column names."""
    found, header, rows = [], None, []
    lines = [*text.splitlines(), ""]
    for i, line in enumerate(lines):
        if not line.startswith("|"):
            if header:
                found.append(rows)
            header, rows = None, []
            continue
        cells = [c.strip() for c in line.strip().strip("|").split("|")]
        if header is None:
            if re.match(r"^\|[\s:|-]+\|$", lines[i + 1]):
                header = cells
        elif not re.match(r"^\|[\s:|-]+\|$", line):
            rows.append(dict(zip(header, cells, strict=False)))
    return found


def one(pattern: str, text: str, what: str) -> str:
    m = re.search(pattern, text, re.M)
    if not m:
        raise BoardError(f"{what}: not in the report")
    return m[1]


def times(cell: str | None) -> dict:
    """One cell of a report: `loaded (files)` in seconds, or why there is none."""
    if cell is None:
        return {"status": "not run"}
    if m := re.fullmatch(r"([\d.]+)(?: \(([\d.]+)\))?", cell):
        found = {"status": "ok", "loaded": float(m[1])}
        # GAP reads a file format of its own, so it has no time from files.
        return found | ({"files": float(m[2])} if m[2] else {})
    status = cell.strip("*")
    if status not in {"unsupported", "timeout", "memory", "error"}:
        raise BoardError(f"cannot read {cell!r}")
    return {"status": status}


def speed(graph: dict, tasks: list[dict], tools: list[dict], text: str) -> dict:
    """One graph: every task and tool, on both clocks, each answer checked."""
    where = graph["id"]
    timed = checked = None
    for t in tables(text):
        if t and "Threads" in t[0]:
            timed = {r["Algorithm"]: r for r in t}
        elif t and "Algorithm" in t[0]:
            checked = {r["Algorithm"]: r for r in t}
    if not timed or not checked:
        raise BoardError(f"{where}: the report needs a table of times and one of checks")
    if odd := set(timed) - {t["id"] for t in tasks}:
        # A task that ran and is not shown would be a hidden result.
        raise BoardError(f"{where}: the report has tasks the board leaves out: {sorted(odd)}")
    ids = [t["id"] for t in tools]
    ran = {c for r in timed.values() for c in r} - {"Algorithm", "Threads"}
    if odd := ran - set(ids):
        raise BoardError(f"{where}: the report has tools the board leaves out: {sorted(odd)}")
    rows = {}
    for task in (t["id"] for t in tasks):
        rows[task] = {}
        for tool in ids:
            cell = times(timed.get(task, {}).get(tool))
            if cell["status"] == "ok" and tool != "ursa":
                verdict = checked.get(task, {}).get(tool, "no check")
                if not verdict.startswith("pass"):
                    cell = {"status": "disagreed"}
            rows[task][tool] = cell
    size = re.search(r"([\d,]+) nodes, ([\d,]+) stored edges \((directed|undirected)", text)
    if not size:
        raise BoardError(f"{where}: the graph's size is not in the report")
    nodes, stored = (int(n.replace(",", "")) for n in size.groups()[:2])
    return {
        **{k: graph[k] for k in ("id", "name", "report")},
        "nodes": nodes,
        # An undirected edge is stored both ways: count it once.
        "edges": stored if size[3] == "directed" else stored // 2,
        "directed": size[3] == "directed",
        "rows": rows,
    }


def runs_of(where: str, text: str) -> int:
    """How many times each cell of a report ran."""
    if not (m := re.search(r"^- Runs of each cell.*?: (\d+)", text, re.M)):
        raise BoardError(f"{where}: the report doesn't say how often each cell ran")
    return int(m[1])


def limits_of(where: str, text: str) -> tuple[int, int]:
    """The seconds and the gigabytes that each run of a report's cells had."""
    if not (m := re.search(r"^- Limits per run: (\d+) s, (\d+) GB", text, re.M)):
        raise BoardError(f"{where}: the report doesn't say its limits")
    return int(m[1]), int(m[2])


def patterns(spec: dict, text: str) -> dict:
    """The pattern queries: both clocks for each tool that was asked."""
    rows = [r for t in tables(text) for r in t if "Question" in r and "duckpgq" in r]
    found = {}
    for r in rows:
        cells = {}
        for tool in spec["tools"]:
            cell = r[tool].split(" / ")[0]
            cells[tool] = times(None if cell == "-" else cell)
            if cells[tool]["status"] != "ok" or tool == "ursa":
                continue
            if f"{tool} pass" not in r["checked against Ursa"]:
                cells[tool] = {"status": "disagreed"}
        # A query only one of the tools ran compares nothing.
        if sum(c["status"] == "ok" for c in cells.values()) > 1:
            found[r["Question"]] = cells
    return {"report": spec["report"], "queries": found}


def files(spec: dict, text: str) -> dict:
    (table,) = tables(text)
    first, *names = table[0]
    names.sort(key=str.lower)  # by name, like every table on the page
    by = {r[first]: r for r in table}
    if set(list(by["Same answers as Ursa"].values())[1:]) != {"yes"}:
        raise BoardError("files: the tools' answers differ")
    rows = [
        {"label": r["label"], "values": [by[r["column"]][n] for n in names]} for r in spec["rows"]
    ]
    return {"task": spec["task"], "report": spec["report"], "tools": names, "rows": rows}


def coverage(rows: list[dict], tools: list[dict], reference: str) -> list[dict]:
    known = set(re.findall(r"^### (\w+)$", reference, re.M)) | SYNTAX
    ids = [t["id"] for t in tools]
    for row in rows:
        if odd := set(row) - {"name", *ids}:
            raise BoardError(f"coverage, {row['name']}: unknown tool {sorted(odd)}")
        if "ursa" in row and row["ursa"] not in known:
            raise BoardError(f"coverage, {row['name']}: Ursa has no {row['ursa']!r}")
    return [{"name": r["name"], "tools": {i: r.get(i) for i in ids}} for r in rows]


def build(root: Path = ROOT) -> dict:
    spec = tomllib.loads((HERE / "board.toml").read_text())
    read = lambda path: (root / path).read_text()  # noqa: E731
    graphs, runs, limits = [], set(), set()
    for part in (*spec["graphs"], spec["patterns"]):
        text = read(part["report"])
        if "id" in part:
            graphs.append(speed(part, spec["tasks"], spec["tools"], text))
            limits.add(limits_of(part["report"], text))
        host = one(r"^- Host: ([^;\n]+)", text, "host")
        versions = one(r"^- Versions: (.+)$", text, "versions")
        # Two graphs may have run different sets of tools, never different versions.
        ursa = one(r"(ursa [^,]+)", versions, "ursa's version")
        runs.add((host, ursa, runs_of(part["report"], text)))
    if len(runs) != 1:
        raise BoardError(f"the reports differ in machine, version or runs: {sorted(runs)}")
    if len(limits) != 1:
        raise BoardError(f"the graphs' reports differ in limits: {sorted(limits)}")
    ((host, ursa, times_run),) = runs
    ((seconds, memory),) = limits
    if spec["status"] == "published" and times_run < 3:
        raise BoardError(f"to publish, each cell has to run at least 3 times, not {times_run}")
    cover = tomllib.loads((HERE / "coverage.toml").read_text())["rows"]
    return {
        "status": spec["status"],
        "note": spec["note"],
        "host": host,
        "runs": times_run,
        "limit": seconds,
        "memory": memory,
        "ursa": ursa,
        "date": re.search(r"/(\d{4}-\d\d-\d\d)-", spec["graphs"][0]["report"])[1],
        "tools": spec["tools"],
        "tasks": spec["tasks"],
        "graphs": graphs,
        "coverage": coverage(cover, spec["tools"], read(REFERENCE)),
        "patterns": patterns(spec["patterns"], read(spec["patterns"]["report"])),
        "files": files(spec["files"], read(spec["files"]["report"])),
    }


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--check", action="store_true", help="fail if board.json is out of date")
    a = ap.parse_args()
    out = HERE / "board.json"
    try:
        text = json.dumps(build(), indent=2) + "\n"
    except BoardError as e:
        print(f"board: {e}", file=sys.stderr)
        return 1
    if a.check:
        if not out.exists() or out.read_text() != text:
            print("board.json is out of date: run benchmarks/board/build.py", file=sys.stderr)
            return 1
        return 0
    out.write_text(text)
    print(f"wrote {out.relative_to(ROOT)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
