"""NetworKit: a C++ library with OpenMP, called from Python."""

from __future__ import annotations

import numpy as np
from base import cell

from . import UNDIRECTED, Graph, threads

ALGOS = {
    "degree",
    "pagerank",
    "wcc",
    "scc",
    "triangles",
    "triangle_count",
    "louvain",
    "bfs",
    "sssp",
    "betweenness",
}
WHY = {
    "reach": "no such call; its BFS answers it (see bfs)",
    "chains": "a pattern query, not a library call",
    "hierarchy": "a topological order, but no layers",
}


def preload() -> None:
    import networkit as nk

    nk.setNumberOfThreads(threads())
    nk.setSeed(cell.SEED, False)


def version() -> str:
    import networkit as nk

    return nk.__version__


def ingest(graph: Graph, algo: str):
    import networkit as nk

    s, d = graph.edges(algo)
    if algo in UNDIRECTED:
        # Edges both ways become one, as the other libraries build it.
        lo, hi = np.minimum(s, d).astype(np.int64), np.maximum(s, d).astype(np.int64)
        key = np.unique(lo * graph.n + hi)
        s, d = key // graph.n, key % graph.n
    coo = (s.astype(np.uint64), d.astype(np.uint64))
    if algo == "sssp":
        coo = (graph.dense["weight"].astype(np.float64), coo)
    g = nk.GraphFromCoo(coo, n=graph.n, weighted=algo == "sssp", directed=algo not in UNDIRECTED)
    if algo in ("triangles", "triangle_count"):
        g.indexEdges()
    return g


def _reached(graph: Graph, dist) -> tuple[np.ndarray, np.ndarray]:
    v = np.asarray(dist, dtype=np.float64)
    hit = v < 1e300  # unreached nodes hold the largest double
    return graph.ids[hit], v[hit]


def _edge_triangles(g) -> np.ndarray:
    import networkit as nk

    return np.asarray(nk.sparsification.TriangleEdgeScore(g).run().scores(), dtype=np.int64)


def kernel(g, graph: Graph, algo: str):
    import networkit as nk

    ids = graph.ids
    if algo == "degree":
        return ids, np.asarray(nk.centrality.DegreeCentrality(g).run().scores(), dtype=np.int64)
    if algo == "pagerank":
        # Its defaults leave the score of nodes without out-edges undistributed
        # and stop on the L2 norm; these are the settings the others use.
        pr = nk.centrality.PageRank(
            g,
            damp=cell.DAMPING,
            tol=cell.TOL,
            distributeSinks=nk.centrality.SinkHandling.DistributeSinks,
        )
        pr.norm = nk.centrality.Norm.L1_NORM
        pr.maxIterations = cell.MAX_ITER
        return ids, np.asarray(pr.run().scores())
    if algo in ("wcc", "scc"):
        c = nk.components
        cc = (c.WeaklyConnectedComponents if algo == "wcc" else c.StronglyConnectedComponents)(g)
        return ids, np.asarray(cc.run().getPartition().getVector(), dtype=np.int64)
    if algo == "triangle_count":
        return np.zeros(1, dtype=np.int64), np.array([_edge_triangles(g).sum() // 3])
    if algo == "triangles":
        # Each triangle through a node is on two of the node's edges.
        t = _edge_triangles(g)
        ends = np.empty((len(t), 2), dtype=np.int64)
        g.forEdges(lambda u, v, _w, e: ends.__setitem__(e, (u, v)))
        both = np.bincount(ends.ravel(), weights=np.repeat(t, 2), minlength=graph.n)
        return ids, (both / 2).astype(np.int64)
    if algo == "louvain":
        plm = nk.community.PLM(g, refine=False).run()
        return ids, np.asarray(plm.getPartition().getVector(), dtype=np.int64)
    if algo == "bfs":
        return _reached(
            graph, nk.distance.BFS(g, graph.source, storePaths=False).run().getDistances()
        )
    if algo == "sssp":
        sp = nk.distance.Dijkstra(g, graph.source, storePaths=False).run()
        return _reached(graph, sp.getDistances())
    if algo == "betweenness":
        return ids, np.asarray(nk.centrality.Betweenness(g, normalized=False).run().scores())
    raise ValueError(algo)
