"""One adapter per comparison engine.

An adapter that runs inside ``engine_cell.py`` (every engine but GAP) is a
module with:

- ``ALGOS``: the algorithms it runs; ``WHY``: for one it doesn't, the reason;
- ``preload()``: imports, outside the clock. May raise ``Unsupported``;
- ``version()``;
- ``ingest(graph, algo)``: files to the engine's own graph (the ingest clock);
- ``kernel(handle, graph, algo)``: ``(ids, values)`` as arrays, in any order
  (the kernel clock, which so includes handing the answer to NumPy).

``gap`` is a compiled program: ``engines.py`` runs it as the cell itself.
"""

from __future__ import annotations

import importlib
import json
import os
from dataclasses import dataclass
from functools import cached_property
from pathlib import Path

import numpy as np
import pyarrow as pa
import pyarrow.dataset  # read_table imports it on first use, which would be on a clock
import pyarrow.parquet as pq

# Engine name to module. The underscores keep `networkx_` apart from `networkx`.
MODULES = {
    "networkx": "networkx_",
    "igraph": "igraph_",
    "rustworkx": "rustworkx_",
    "networkit": "networkit_",
    "duckdb": "duckdb_",
    "duckpgq": "duckpgq_",
    "gap": "gap",
}
ENGINES = tuple(MODULES)

ALGOS = (
    "degree",  # out-degree of every node
    "pagerank",
    "wcc",  # weakly connected components
    "scc",  # strongly connected components
    "triangles",  # triangles through each node, edges read as undirected
    "triangle_count",  # triangles in the graph, one number
    "louvain",  # communities, edges read as undirected
    "bfs",  # fewest edges from the source to each node it reaches, itself at 0
    "reach",  # the nodes the source reaches, without itself
    "sssp",  # least total weight from the source to each node it reaches
    "betweenness",  # exact and not normalised, directed
    "chains",  # how many chains a -> b -> c start at each node that starts one
    "hierarchy",  # each node's layer in the acyclic edges: longest chain above it
)
NEEDS_WEIGHTS = {"sssp"}
UNDIRECTED = {"triangles", "triangle_count", "louvain"}


class Unsupported(Exception):
    """The engine cannot run this cell here; the message says why."""


def load(engine: str):
    return importlib.import_module(f"{__name__}.{MODULES[engine]}")


def why_unsupported(engine: str, algo: str, meta: dict) -> str:
    """Why ``engine`` cannot run ``algo`` on a graph with this ``meta``; "" if it can."""
    mod = load(engine)
    if algo not in mod.ALGOS:
        return mod.WHY.get(algo, "the engine has no such algorithm")
    if algo in NEEDS_WEIGHTS and meta.get("weights", "none") == "none":
        return "the graph has no weights"
    return ""


def threads() -> int:
    return int(os.environ.get("ENGINE_THREADS") or os.cpu_count() or 1)


def number(ids: np.ndarray, src: np.ndarray, dst: np.ndarray) -> dict[str, np.ndarray]:
    """``src`` and ``dst`` as positions in the sorted ``ids``, the fastest way the
    ids allow: as they are, by a lookup table, or by binary search."""
    low, span = int(ids[0]), int(ids[-1]) - int(ids[0]) + 1
    if span == len(ids):
        return {"src": (src - low).astype(np.int32), "dst": (dst - low).astype(np.int32)}
    if span <= 16 * len(ids):
        at = np.zeros(span, dtype=np.int32)
        at[ids - low] = np.arange(len(ids), dtype=np.int32)
        return {"src": at[src - low], "dst": at[dst - low]}
    return {c: np.searchsorted(ids, v).astype(np.int32) for c, v in (("src", src), ("dst", dst))}


@dataclass
class Graph:
    """A directory written by ``prep.py``: ``edges.parquet`` and ``nodes.parquet``."""

    path: Path

    @cached_property
    def meta(self) -> dict:
        return json.loads((self.path / "meta.json").read_text())

    @cached_property
    def dense(self) -> dict[str, np.ndarray]:
        """``src`` and ``dst`` numbered from 0, ``ids`` (the id of each number) and
        perhaps ``weight``, from the Parquet files Ursa and DuckDB read. The graph
        libraries need the numbering, so making it is on the ingest clock, as it
        would be for a user."""
        pa.set_cpu_count(threads())
        ids = pq.read_table(self.path / "nodes.parquet").column("id").to_numpy()
        table = pq.read_table(self.path / "edges.parquet")
        cols = {c: table.column(c).to_numpy() for c in table.column_names}
        return {**cols, **number(ids, cols["src"], cols["dst"]), "ids": ids}

    @property
    def ids(self) -> np.ndarray:
        return self.dense["ids"]

    @property
    def n(self) -> int:
        return len(self.ids)

    @property
    def source_id(self) -> int:
        """The start node of ``bfs``, ``reach`` and ``sssp``."""
        given = os.environ.get("ENGINE_SOURCE") or self.meta.get("source_id")
        if given is None:
            raise Unsupported("no source node: pass --source, or prepare with _engines/prep.py")
        return int(given)

    @property
    def source(self) -> int:
        """The dense index of ``source_id``."""
        return int(np.searchsorted(self.ids, self.source_id))

    def edges(self, algo: str) -> tuple[np.ndarray, np.ndarray]:
        """The dense edges ``algo`` runs on."""
        s, d = self.dense["src"], self.dense["dst"]
        if algo == "hierarchy" and self.meta.get("hierarchy") != "all":
            keep = s < d
            return s[keep], d[keep]
        return s, d


def reached(ids: np.ndarray, pairs: dict) -> tuple[np.ndarray, np.ndarray]:
    """``{dense index: value}`` as arrays."""
    k = np.fromiter(pairs.keys(), dtype=np.int64, count=len(pairs))
    v = np.fromiter(pairs.values(), dtype=np.float64, count=len(pairs))
    return ids[k], v


def ones(ids: np.ndarray, members, source: int) -> tuple[np.ndarray, np.ndarray]:
    """The answer of ``reach``: value 1 for every member but the source."""
    k = np.fromiter((i for i in members if i != source), dtype=np.int64)
    return ids[k], np.ones(len(k), dtype=np.int64)


def total(count) -> tuple[np.ndarray, np.ndarray]:
    """The answer of ``triangle_count``: one row, id 0."""
    return np.zeros(1, dtype=np.int64), np.array([count], dtype=np.int64)


def layers_of(ids: np.ndarray, generations) -> tuple[np.ndarray, np.ndarray]:
    v = np.empty(len(ids), dtype=np.int64)
    for layer, members in enumerate(generations):
        v[list(members)] = layer
    return ids, v
