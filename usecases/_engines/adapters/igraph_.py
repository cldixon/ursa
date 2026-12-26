"""python-igraph. The first algorithms are ``benchmarks/compare/cell.py``'s."""

from __future__ import annotations

import numpy as np
from base import cell

from . import Graph, ones

ALGOS = {
    *(a for a in cell.ALGOS if cell.supports("igraph", a)),
    "bfs",
    "reach",
    "sssp",
    "betweenness",
}
WHY = {
    "triangles": "no per-node triangle count",
    "triangle_count": "only a list of every triangle, no count",
    "chains": "a pattern query, not a library call",
    "hierarchy": "a topological order, but no layers",
}


def preload() -> None:
    cell.preload("igraph")


def version() -> str:
    return cell.version("igraph")


def ingest(graph: Graph, algo: str):
    if algo in cell.ALGOS:
        return cell.ingest("igraph", graph.path, algo, graph.dense)[0]
    g = cell.ingest("igraph", graph.path, "degree", graph.dense)[0]
    if algo == "sssp":
        g.es["weight"] = graph.dense["weight"].tolist()
    return g


def kernel(g, graph: Graph, algo: str):
    if algo in cell.ALGOS:
        return cell.run("igraph", g, graph.n, graph.ids, algo)
    if algo in ("bfs", "sssp"):
        weights = "weight" if algo == "sssp" else None
        v = np.asarray(g.distances(graph.source, weights=weights, mode="out")[0], dtype=float)
        hit = np.isfinite(v)
        return graph.ids[hit], v[hit]
    if algo == "reach":
        return ones(graph.ids, g.subcomponent(graph.source, mode="out"), graph.source)
    if algo == "betweenness":
        return graph.ids, np.asarray(g.betweenness(directed=True), dtype=float)
    raise ValueError(algo)
