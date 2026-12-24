"""The GAP Benchmark Suite's kernels, compiled from its unmodified sources.

GAP reads its own binary graph files, so there is a converter here
(``edges.parquet`` to ``.sg`` and ``.wsg``) and only the kernel clock is
comparable: ``end_to_end_s`` is left empty. ``gap/gap_cell.cc`` includes each
kernel's source file as it is, times the call, and writes its answer.
"""

from __future__ import annotations

import os
from pathlib import Path

import numpy as np
from base import cell
from pins import PINS

from . import Graph, Unsupported, total

ALGOS = {"pagerank", "wcc", "triangle_count", "bfs", "sssp"}
WHY = {
    "triangles": "it counts the graph's triangles, not each node's (see triangle_count)",
    "betweenness": "its kernel samples source nodes; it has no exact betweenness",
}
KERNEL = {"pagerank": "pr", "wcc": "cc", "triangle_count": "tc", "bfs": "bfs", "sssp": "sssp"}
RAW = {
    "pagerank": np.float32,
    "wcc": np.int32,
    "triangle_count": np.int64,
    "bfs": np.int32,
    "sssp": np.int32,
}
UNREACHED = np.iinfo(np.int32).max // 2  # kDistInf in sssp.cc


def bin_dir() -> Path:
    default = Path("~/.cache/ursa-usecases/_engines/gapbs").expanduser()
    return Path(os.environ.get("GAPBS_DIR") or default)


def version() -> str:
    return PINS["gap"]["describe"]


def dense_from_parquet(path: Path) -> dict[str, np.ndarray]:
    """The dense arrays, from ``dense.npz`` or else from ``edges.parquet`` itself."""
    if (path / "dense.npz").exists():
        return Graph(path).dense
    import pyarrow.parquet as pq

    t = pq.read_table(path / "edges.parquet")
    cols = {c: t.column(c).to_numpy() for c in t.column_names}
    if (path / "nodes.parquet").exists():
        ids = np.unique(pq.read_table(path / "nodes.parquet").column("id").to_numpy())
    else:
        ids = np.unique(np.concatenate([cols["src"], cols["dst"]]))
    cols["src"], cols["dst"] = np.searchsorted(ids, cols["src"]), np.searchsorted(ids, cols["dst"])
    return {**cols, "ids": ids}


def _csr(n: int, a: np.ndarray, b: np.ndarray, w: np.ndarray | None) -> list[bytes]:
    """The offsets and sorted neighbours of ``a``, as GAP lays them out."""
    order = np.lexsort((b, a))
    offsets = np.zeros(n + 1, dtype=np.int64)
    np.cumsum(np.bincount(a, minlength=n), out=offsets[1:])
    if w is None:
        neighs = b[order].astype(np.int32)
    else:
        neighs = np.column_stack([b[order], w[order]]).astype(np.int32)
    return [offsets.tobytes(), neighs.tobytes()]


def convert(graph: Graph, algo: str) -> Path:
    """Write the GAP file ``algo`` needs beside the graph, once; returns its path."""
    kind = {"triangle_count": "undirected.sg", "sssp": "wsg"}.get(algo, "sg")
    out = graph.path / f"gap.{kind}"
    if out.exists():
        return out
    z = dense_from_parquet(graph.path)
    s, d, n, w = z["src"].astype(np.int64), z["dst"].astype(np.int64), len(z["ids"]), None
    directed = True
    if algo == "sssp":
        w = z["weight"]
        if (w != np.floor(w)).any() or (w < 1).any() or float(w.max()) * n >= UNREACHED:
            raise Unsupported("GAP takes positive 32-bit integer weights only")
    if algo == "triangle_count":
        key = np.unique(np.concatenate([s * n + d, d * n + s]))
        s, d, directed = key // n, key % n, False
    # WriteSerializedGraph in GAP's writer.h: directed, edges, nodes, then the
    # out-edges and, for a directed graph, the in-edges.
    parts = [bytes([directed]), np.array([len(s), n], dtype=np.int64).tobytes()]
    parts += _csr(n, s, d, w)
    if directed:
        parts += _csr(n, d, s, w)
    tmp = out.with_suffix(".tmp")
    with open(tmp, "wb") as f:
        f.writelines(parts)
    tmp.rename(out)
    return out


def command(graph: Graph, algo: str, raw: Path, warm_limit: float) -> list[str]:
    exe = bin_dir() / f"gap_cell_{KERNEL[algo]}"
    if not exe.exists():
        raise Unsupported(f"{exe} is not built: run usecases/_engines/gap/build.sh")
    file = convert(graph, algo)
    source = graph.source if algo in ("bfs", "sssp") else 0
    delta = max(1, int(graph.dense["weight"].mean())) if algo == "sssp" else 1
    args = [source, delta, cell.MAX_ITER, cell.TOL, warm_limit]
    return [str(exe), str(file), str(raw), *map(str, args)]


def _depths(parent: np.ndarray, source: int) -> np.ndarray:
    """Each node's depth in GAP's BFS tree, -1 where unreached."""
    depth = np.full(len(parent), -1, dtype=np.int64)
    depth[source] = 0
    todo = np.flatnonzero(parent >= 0)
    todo = todo[todo != source]
    while len(todo):
        up = depth[parent[todo]]
        ready = up >= 0
        if not ready.any():
            raise ValueError("GAP's BFS parents do not form a tree")
        depth[todo[ready]] = up[ready] + 1
        todo = todo[~ready]
    return depth


def collect(graph: Graph, algo: str, raw: Path) -> tuple[np.ndarray, np.ndarray]:
    """GAP's raw answer as ``(ids, values)``. Not timed."""
    v = np.fromfile(raw, dtype=RAW[algo])
    ids = graph.ids
    if algo == "triangle_count":
        return total(v[0])
    if len(v) != len(ids):
        raise ValueError(f"GAP answered for {len(v)} nodes of {len(ids)}")
    if algo == "pagerank":
        # GAP drops the score that nodes without out-edges would pass on. Every
        # node would get an equal share, which scales all the scores alike, so
        # rescaling them to sum to 1 gives the usual PageRank.
        v = v.astype(np.float64)
        return ids, v / v.sum()
    if algo == "bfs":
        v = _depths(v, graph.source)
        return ids[v >= 0], v[v >= 0]
    if algo == "sssp":
        return ids[v != UNREACHED], v[v != UNREACHED].astype(np.float64)
    return ids, v.astype(np.int64)
