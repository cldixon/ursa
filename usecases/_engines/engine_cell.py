"""One measured cell: one engine answers one question, in a process of its own.

``engines.py`` starts it (with ``python -I``) under a time and a memory limit,
so its memory, CPU time and imports are its own, and a crash is a row of data.
Three kinds of cell:

- ``--algo pagerank --graph DIR``: a shared algorithm on a prepared graph;
  writes ``ids`` and ``values`` to ``--out`` as ``.npz``;
- ``--sql FILE [--setup FILE] --data DIR``: a use case's own SQL, for DuckDB
  and DuckPGQ; writes the rows as JSON;
- ``--call FILE.py:question --data DIR``: a use case's own code for a Python
  library: the file defines ``ingest(data, question)`` and
  ``kernel(handle, question)``, which returns a dict or rows; written as JSON.

Prints one JSON object: ``ingest_s`` (files to the engine's graph or tables),
``kernel_s`` (the first run, answer in hand), ``end_to_end_s`` (both), ``warm_s``
(a second run, or null). Imports are outside every clock. A cell the engine
cannot run prints ``{"status": "unsupported", "note": ...}`` and exits 0.
"""

from __future__ import annotations

import argparse
import json
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))  # `python -I` leaves it out

import adapters
import numpy as np


def timed(ingest, kernel, warm_limit: float) -> tuple[dict, object]:
    t0 = time.perf_counter()
    handle = ingest()
    t1 = time.perf_counter()
    answer = kernel(handle)
    t2 = time.perf_counter()
    rec = {"ingest_s": t1 - t0, "kernel_s": t2 - t1, "end_to_end_s": t2 - t0, "warm_s": None}
    if rec["kernel_s"] < warm_limit:
        kernel(handle)
        rec["warm_s"] = time.perf_counter() - t2
    return rec, answer


def algo_cell(mod, a) -> dict:
    graph = adapters.Graph(a.graph)
    rec, (ids, values) = timed(
        lambda: mod.ingest(graph, a.algo), lambda h: mod.kernel(h, graph, a.algo), a.warm_limit
    )
    np.savez(a.out, ids=np.asarray(ids), values=np.asarray(values))
    return rec


def sql_cell(mod, a) -> dict:
    data = a.data.as_posix()
    query = a.sql.read_text().replace("{data}", data)
    setup = a.setup.read_text().replace("{data}", data) if a.setup else ""

    def ingest():
        con = mod._con if a.engine == "duckpgq" else mod.connect()
        if setup:
            con.execute(setup)
        return con

    rec, rows = timed(ingest, lambda con: con.execute(query).fetchall(), a.warm_limit)
    a.out.write_text(json.dumps(rows, default=str))
    return rec


def call_cell(a) -> dict:
    import importlib.util

    file, _, question = a.call.rpartition(":")
    spec = importlib.util.spec_from_file_location("_usecase_questions", file)
    user = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(user)
    rec, answer = timed(
        lambda: user.ingest(a.data, question), lambda h: user.kernel(h, question), a.warm_limit
    )
    rows = list(answer.items()) if isinstance(answer, dict) else [list(r) for r in answer]
    a.out.write_text(json.dumps(rows, default=lambda v: v.item()))  # NumPy scalars
    return rec


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--engine", required=True, choices=[e for e in adapters.ENGINES if e != "gap"])
    what = ap.add_mutually_exclusive_group(required=True)
    what.add_argument("--algo", choices=adapters.ALGOS)
    what.add_argument("--sql", type=Path)
    what.add_argument("--call")
    what.add_argument("--install", action="store_true", help="only download the engine's parts")
    ap.add_argument("--graph", type=Path)
    ap.add_argument("--data", type=Path)
    ap.add_argument("--setup", type=Path)
    ap.add_argument("--out", type=Path)
    ap.add_argument("--warm-limit", type=float, default=60.0)
    a = ap.parse_args()
    mod = adapters.load(a.engine)
    rec = {"status": "ok"}
    try:
        if a.install:
            mod.install()
            print(json.dumps(rec))
            return 0
        mod.preload()
        rec["version"] = mod.version()
        rec.update(algo_cell(mod, a) if a.algo else sql_cell(mod, a) if a.sql else call_cell(a))
    except adapters.Unsupported as e:
        rec = {"status": "unsupported", "note": str(e)}
    except ModuleNotFoundError as e:
        if e.name != a.engine:
            raise
        rec = {"status": "unsupported", "note": f"{a.engine} is not installed in {sys.executable}"}
    print(json.dumps(rec))
    return 0


if __name__ == "__main__":
    sys.exit(main())
