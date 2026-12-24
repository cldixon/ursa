"""Prepare a graph once, so that every engine reads the same input.

From an edge list (Parquet or CSV, integer ids) and optionally a node list,
drop NULL ends, self-loops and duplicate edges (keeping the smallest weight),
and edges to ids missing from the node list, and write to ``--out``:

- ``edges.parquet``: ``src``, ``dst`` (int64), sorted, and ``weight`` if any.
  Read by Ursa, DuckDB and DuckPGQ.
- ``nodes.parquet``: ``id`` (int64), sorted.
- ``dense.npz``: ``src``, ``dst`` as int32 indices into ``ids``, and ``weight``.
  Read by the graph libraries; GAP's own files are made from it.
- ``meta.json``: counts, what was dropped, the source node, the options.

The first and third files are what ``benchmarks/compare/prep.py`` writes, so
that directory's ``compare.py`` can read the result too. The time this takes is
charged to no engine. Usage::

    python prep.py --edges datasets/karate_edges.csv --undirected --weights synthetic \\
        --out /tmp/engines/karate

``--undirected`` writes every edge both ways, and every engine then runs its
directed algorithm. Betweenness counts each pair from both ends that way, so it
is twice the undirected value, for every engine alike.

``--weights synthetic`` is for testing shortest paths on data without weights:
an integer from 1 to 255 computed from the two ends. It means nothing.
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

import numpy as np
import pyarrow as pa
import pyarrow.compute
import pyarrow.csv as pc
import pyarrow.parquet as pq


def _read(path: Path) -> pa.Table:
    return pc.read_csv(path) if path.suffix == ".csv" else pq.read_table(path)


def _ids(table: pa.Table, col: str) -> pa.ChunkedArray:
    c = table.column(col)
    if not pa.types.is_integer(c.type):
        raise SystemExit(f"prep.py: {col} is {c.type}; give nodes integer ids first")
    return c.cast(pa.int64())


def prepare(
    src: np.ndarray,
    dst: np.ndarray,
    out: Path,
    *,
    nodes: np.ndarray | None = None,
    weight: np.ndarray | None = None,
    synthetic_weights: bool = False,
    undirected: bool = False,
    acyclic: bool = False,
    source: int | None = None,
    origin: str = "",
) -> dict:
    """Write a prepared graph from arrays; returns its ``meta.json``."""
    out.mkdir(parents=True, exist_ok=True)
    for stale in out.glob("gap*"):
        stale.unlink()
    given = len(src)
    keep = src != dst
    n_loops = int((~keep).sum())
    if nodes is not None:
        ids = np.unique(np.asarray(nodes, dtype=np.int64))
        known = np.isin(src, ids) & np.isin(dst, ids)
        keep &= known
        n_unknown = int((~known).sum())
    else:
        ids, n_unknown = np.unique(np.concatenate([src[keep], dst[keep]])), 0
    src, dst = src[keep], dst[keep]
    w = weight[keep] if weight is not None else None
    if len(ids) == 0 or len(src) == 0:
        raise SystemExit("prep.py: no edges left")
    if len(ids) >= 2**31:
        raise SystemExit("prep.py: more than 2^31 nodes; dense ids need int64")
    s, d = np.searchsorted(ids, src), np.searchsorted(ids, dst)
    if undirected:
        s, d = np.concatenate([s, d]), np.concatenate([d, s])
        w = np.concatenate([w, w]) if w is not None else None
    order = np.lexsort((d, s) if w is None else (w, d, s))
    s, d = s[order], d[order]
    first = np.ones(len(s), dtype=bool)
    first[1:] = (s[1:] != s[:-1]) | (d[1:] != d[:-1])
    s, d = s[first], d[first]
    if w is not None:
        w = w[order][first]
        if np.isnan(w.astype(np.float64)).any() or (w < 0).any():
            raise SystemExit("prep.py: weights must be non-negative and not null")
    elif synthetic_weights:
        lo, hi = np.minimum(s, d).astype(np.uint64), np.maximum(s, d).astype(np.uint64)
        mix = (lo * np.uint64(2654435761)) ^ (hi * np.uint64(40503))
        w = ((mix >> np.uint64(3)) % np.uint64(255)).astype(np.int64) + 1

    if source is None:  # the node with the most outgoing edges, the lowest id on a tie
        source = int(ids[np.bincount(s, minlength=len(ids)).argmax()])
    elif source not in ids:
        raise SystemExit(f"prep.py: --source {source} is not a node")

    cols = {"src": ids[s], "dst": ids[d]}
    dense = {"src": s.astype(np.int32), "dst": d.astype(np.int32), "ids": ids}
    if w is not None:
        cols["weight"] = dense["weight"] = w
    pq.write_table(pa.table(cols), out / "edges.parquet")
    pq.write_table(pa.table({"id": ids}), out / "nodes.parquet")
    np.savez(out / "dense.npz", **dense)
    meta = {
        "source": origin,
        "n": len(ids),
        "m": len(s),
        "rows_given": given,
        "self_loops_dropped": n_loops,
        "unknown_ends_dropped": n_unknown,
        "undirected": undirected,
        "weights": "none" if w is None else "synthetic" if weight is None else "data",
        "hierarchy": "all" if acyclic else "forward",
        "source_id": source,
    }
    (out / "meta.json").write_text(json.dumps(meta, indent=2) + "\n")
    return meta


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--edges", required=True, type=Path, help="Parquet or CSV")
    ap.add_argument("--nodes", type=Path, help="Parquet or CSV; without it, the edges' ends")
    ap.add_argument("--out", required=True, type=Path)
    ap.add_argument("--src-col", default="src")
    ap.add_argument("--dst-col", default="dst")
    ap.add_argument("--id-col", default="id")
    ap.add_argument("--weights", help="a column, or 'synthetic' (1 to 255, for tests only)")
    ap.add_argument("--undirected", action="store_true", help="read every edge both ways")
    ap.add_argument(
        "--acyclic",
        action="store_true",
        help="the edges have no cycle: `hierarchy` uses them all (default: those with src < dst)",
    )
    ap.add_argument("--source", type=int, help="the start node of bfs, reach and sssp")
    a = ap.parse_args()
    if a.undirected and a.acyclic:
        ap.error("an undirected graph is not acyclic")
    t = _read(a.edges)
    ends = pa.table({"s": _ids(t, a.src_col), "d": _ids(t, a.dst_col)})
    weight = None
    if a.weights and a.weights != "synthetic":
        ends = ends.append_column("w", t.column(a.weights))
    ends = ends.filter(
        pa.compute.and_(
            pa.compute.is_valid(ends.column("s")), pa.compute.is_valid(ends.column("d"))
        )
    )
    if "w" in ends.column_names:
        if ends.column("w").null_count:
            sys.exit("prep.py: weights must be non-negative and not null")
        weight = ends.column("w").to_numpy()
    nodes = _ids(_read(a.nodes), a.id_col).to_numpy() if a.nodes else None
    meta = prepare(
        ends.column("s").to_numpy(),
        ends.column("d").to_numpy(),
        a.out,
        nodes=nodes,
        weight=weight,
        synthetic_weights=a.weights == "synthetic",
        undirected=a.undirected,
        acyclic=a.acyclic,
        source=a.source,
        origin=str(a.edges),
    )
    print(json.dumps(meta))
    return 0


if __name__ == "__main__":
    sys.exit(main())
