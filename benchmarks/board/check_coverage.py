"""Check coverage.toml's names against the pinned packages.

    python benchmarks/board/check_coverage.py

Needs networkx, igraph, networkit and duckdb at the versions in
usecases/_engines/pins.toml, and DuckDB's extension host for DuckPGQ. It proves
that a name listed exists; whether a tool really lacks what is left blank is for a
person to judge. GAP's names are its programs, and are not checked.
"""

from __future__ import annotations

import sys
from functools import reduce
from pathlib import Path

import duckdb
import igraph
import networkit
import networkx
import tomllib

SYNTAX = {"GRAPH_TABLE", "read_parquet"}
PACKAGES = {"networkx": networkx, "igraph": igraph, "networkit": networkit}


def main() -> int:
    con = duckdb.connect()
    con.execute("INSTALL duckpgq FROM community; LOAD duckpgq")
    names = con.execute("SELECT DISTINCT function_name FROM duckdb_functions()").fetchall()
    duck = {n for (n,) in names} | SYNTAX
    bad = []
    rows = tomllib.loads((Path(__file__).parent / "coverage.toml").read_text())["rows"]
    for row in rows:
        for tool, package in PACKAGES.items():
            if tool in row:
                try:
                    reduce(getattr, row[tool].split("."), package)
                except AttributeError:
                    bad.append((row["name"], tool, row[tool]))
        if "duckpgq" in row and row["duckpgq"] not in duck:
            bad.append((row["name"], "duckpgq", row["duckpgq"]))
    for b in bad:
        print("missing:", *b)
    print(f"{len(rows)} rows, {len(bad)} names missing")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
