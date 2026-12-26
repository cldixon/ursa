"""Build board.json, the one file the benchmark page reads.

    python3 benchmarks/board/build.py            # write board.json
    python3 benchmarks/board/build.py --check    # fail if it is out of date

board.toml says what is on the page and which committed report each part comes
from; coverage.toml says which tool offers what. This script copies the numbers
out of the reports and refuses:

- a speed table whose graphs ran on different machines or versions;
- an answer that was not checked, or did not agree with Ursa's;
- a function Ursa's reference does not have.

A tool that has no such algorithm, or was not run, is shown as that, never as a
blank. Standard library only (Python 3.11 or later).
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


def speed(graph: dict, tasks: list[dict], tools: list[dict], text: str) -> dict:
    """One graph's table: seconds from files to answer, each answer checked."""
    where = graph["id"]
    timed = checked = None
    for t in tables(text):
        if t and "Threads" in t[0]:
            timed = {r["Algorithm"]: r for r in t}
        elif t and "Algorithm" in t[0]:
            checked = {r["Algorithm"]: r for r in t}
    if not timed or not checked:
        raise BoardError(f"{where}: the report needs a table of times and one of checks")
    rows = {}
    for task in (t["id"] for t in tasks):
        rows[task] = {}
        for tool in (t["id"] for t in tools):
            cell = timed.get(task, {}).get(tool)
            if cell is None:
                rows[task][tool] = {"status": "not run"}
                continue
            m = re.fullmatch(r"[\d.]+ \(([\d.]+)\)", cell)
            if not m:
                status = cell.strip("*")
                if status not in {"unsupported", "timeout", "memory", "error"}:
                    raise BoardError(f"{where}, {task}, {tool}: cannot read {cell!r}")
                rows[task][tool] = {"status": status}
                continue
            if tool != "ursa":
                verdict = checked.get(task, {}).get(tool, "missing")
                if not verdict.startswith("pass"):
                    raise BoardError(f"{where}, {task}, {tool}: the answer's check is {verdict!r}")
            rows[task][tool] = {"status": "ok", "seconds": float(m[1])}
    nodes, edges = re.search(r"\(([\d,]+) nodes, ([\d,]+) stored edges\)", text).groups()
    return {
        "id": where,
        "what": graph["what"],
        "nodes": int(nodes.replace(",", "")),
        "edges": int(edges.replace(",", "")),
        "report": graph["report"],
        "rows": rows,
    }


def files(spec: dict, text: str) -> dict:
    (table,) = tables(text)
    first, *names = table[0]
    by = {r[first]: r for r in table}
    if set(list(by["Same answers as Ursa"].values())[1:]) != {"yes"}:
        raise BoardError("files: the tools' answers differ")
    rows = [
        {"label": r["label"], "values": [by[r["column"]][n] for n in names]} for r in spec["rows"]
    ]
    return {"task": spec["task"], "report": spec["report"], "tools": names, "rows": rows}


def scale(spec: dict, text: str) -> dict:
    section = text.split(spec["section"], 1)[1].split("\n### ", 1)[0]
    steps = {r["Step"]: r for t in tables(section) for r in t if "Step" in r}
    build, rank = steps["build_g"], steps["pagerank_g"]
    if build["Check"] != "pass":
        raise BoardError("scale: the index build's check did not pass")
    return {
        "graph": spec["graph"],
        "edges": int(build["Answer"].strip("`").split(",")[1]),
        "machine": one(r"^\| Machine \| ([\w.]+):", text, "machine"),
        "build_seconds": float(build["Round 10 s"]),
        "pagerank_seconds": float(rank["Round 10 s"]),
        "report": spec["report"],
    }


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
    graphs, runs = [], set()
    for graph in spec["graphs"]:
        text = read(graph["report"])
        graphs.append(speed(graph, spec["tasks"], spec["tools"], text))
        host = one(r"^- Host: ([^;\n]+)", text, "host")
        versions = one(r"^- Versions: (.+)$", text, "versions")
        # Two graphs may have run different sets of tools, never different versions.
        runs.add((host, one(r"(ursa [^,]+)", versions, "ursa's version")))
    if len(runs) != 1:
        raise BoardError(f"the graphs ran on different machines or versions: {sorted(runs)}")
    ((host, ursa),) = runs
    cover = tomllib.loads((HERE / "coverage.toml").read_text())["rows"]
    return {
        "status": spec["status"],
        "note": spec["note"],
        "host": host,
        "ursa": ursa,
        "date": re.search(r"/(\d{4}-\d\d-\d\d)-", spec["graphs"][0]["report"])[1],
        "tools": spec["tools"],
        "tasks": spec["tasks"],
        "graphs": graphs,
        "coverage": coverage(cover, spec["tools"], read(REFERENCE)),
        "files": files(spec["files"], read(spec["files"]["report"])),
        "scale": scale(spec["scale"], read(spec["scale"]["report"])),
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
