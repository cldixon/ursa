"""One measured cell: NetworkX or igraph answers one question on one size.

Runs in its own process (``compare.py`` starts it), so its peak RSS, CPU time
and imports are its own, as in ``benchmarks/compare/cell.py``. The libraries
are imported before the clock starts. Two clocks:

- ``ingest_s``: read ``nodes.parquet`` and ``edges.parquet`` and build the
  library's graph (the routes as a directed graph, airport ids mapped to dense
  indices);
- ``kernel_s``: the algorithm alone, on the built graph.

Their sum is the end-to-end time, file to answer, which is what ``ursa``'s
time is (its process reads the files, builds the graph and answers).

Writes the answer to ``--out`` as JSON and prints one JSON object of
measurements to stdout. Usage (normally only from compare.py)::

    python cell.py --engine igraph --question pagerank --data DIR --out ans.json
"""

from __future__ import annotations

import argparse
import json
import resource
import sys
import time
from pathlib import Path

ENGINES = ("networkx", "igraph")
QUESTIONS = (
    "degree",
    "pagerank",
    "betweenness",
    "fewest_flights",
    "shortest_km",
    "denver_stranded",
    "louvain",
    "weighted_pagerank",
    "network_shape",
    "country_pagerank",
    "country_betweenness",
)
# The canonical parameters, the same for every engine.
DAMPING, MAX_ITER, TOL, SEED = 0.85, 100, 1e-6, 1
TRIP = ("USH", "LYR")
CLOSED = "DEN"


def preload(engine: str) -> None:
    import pyarrow.dataset  # read_table imports it lazily: 0.2 s, untimed here
    import pyarrow.parquet  # noqa: F401

    if engine == "networkx":
        import networkx
        import networkx.algorithms.community  # noqa: F401
        import scipy.sparse  # noqa: F401  (nx.pagerank imports it lazily)
    else:
        import igraph  # noqa: F401


def version(engine: str) -> str:
    return getattr(__import__(engine), "__version__", "unknown")


def load(data: Path, question: str):
    """The airports (ids, codes) and routes (dense src, dst, km, airlines).

    For the country questions, the country graph instead: countries as the
    vertices, and one edge per ordered pair of countries with a route
    between them, weighted by how many routes (as in ``setup.sql``)."""
    import pyarrow.parquet as pq

    cols = ["id", "code", "country"]
    nodes = pq.read_table(data / "nodes.parquet", columns=cols).to_pydict()
    cols = ["src", "dst", "distance_km", "airlines"]
    e = pq.read_table(data / "edges.parquet", columns=cols).to_pydict()
    if question.startswith("country_"):
        country = dict(zip(nodes["id"], nodes["country"], strict=True))
        ids = sorted(set(nodes["country"]))
        index = {v: i for i, v in enumerate(ids)}
        pairs: dict[tuple[int, int], int] = {}
        for s, t in zip(e["src"], e["dst"], strict=True):
            if country[s] != country[t]:
                k = (index[country[s]], index[country[t]])
                pairs[k] = pairs.get(k, 0) + 1
        src = [k[0] for k in pairs]
        dst = [k[1] for k in pairs]
        weight = list(pairs.values())
        return ids, ids, src, dst, [0.0] * len(src), weight
    ids = nodes["id"]
    index = {v: i for i, v in enumerate(ids)}
    src = [index[v] for v in e["src"]]
    dst = [index[v] for v in e["dst"]]
    return ids, nodes["code"], src, dst, e["distance_km"], e["airlines"]


def build(engine: str, n: int, src, dst, km, weight):
    if engine == "networkx":
        import networkx as nx

        g = nx.DiGraph()
        g.add_nodes_from(range(n))
        for s, t, k, w in zip(src, dst, km, weight, strict=True):
            g.add_edge(s, t, km=k, weight=w)
        return g
    import igraph as ig

    g = ig.Graph(n=n, edges=list(zip(src, dst, strict=True)), directed=True)
    g.es["km"] = km
    g.es["weight"] = weight
    return g


def answer(engine: str, g, question: str, ids, codes):
    """The answer: ``{id: value}`` for per-airport questions, a number for a
    trip, a sorted list of codes for a set."""
    at = {c: i for i, c in enumerate(codes)}
    if question == "network_shape":
        return _shape_nx(g) if engine == "networkx" else _shape_ig(g)
    if question.startswith("country_"):
        question = question.removeprefix("country_")
        weighted = question == "pagerank"
        question = "weighted_pagerank" if weighted else question
    if TRIP[0] in at:
        s, t = at[TRIP[0]], at[TRIP[1]]
    if engine == "networkx":
        import networkx as nx

        if question == "weighted_pagerank":
            n = g.number_of_nodes()
            vals = nx.pagerank(g, alpha=DAMPING, max_iter=MAX_ITER, tol=TOL / n, weight="weight")
        elif question == "degree":
            vals = dict(g.degree())
        elif question == "pagerank":
            # NetworkX stops when the L1 change is below n * tol (Ursa: below
            # tol); tol / n asks for the same convergence.
            n = g.number_of_nodes()
            vals = nx.pagerank(g, alpha=DAMPING, max_iter=MAX_ITER, tol=TOL / n, weight=None)
        elif question == "betweenness":
            vals = nx.betweenness_centrality(g, normalized=False)
        elif question == "fewest_flights":
            return nx.shortest_path_length(g, s, t)
        elif question == "shortest_km":
            return nx.dijkstra_path_length(g, s, t, weight="km")
        elif question == "denver_stranded":
            return sorted(codes[i] for i in _stranded_nx(g, at[CLOSED]))
        elif question == "louvain":
            u = g.to_undirected(as_view=False)
            comms = nx.community.louvain_communities(u, weight=None, seed=SEED)
            vals = {v: k for k, c in enumerate(comms) for v in c}
        else:
            raise ValueError(question)
        return {str(ids[i]): v for i, v in vals.items()}

    if question == "weighted_pagerank":
        vals = g.pagerank(damping=DAMPING, directed=True, weights="weight")
    elif question == "degree":
        vals = g.degree(mode="all")
    elif question == "pagerank":
        vals = g.pagerank(damping=DAMPING, directed=True)
    elif question == "betweenness":
        vals = g.betweenness(directed=True)
    elif question == "fewest_flights":
        return g.distances(s, t, mode="out")[0][0]
    elif question == "shortest_km":
        return g.distances(s, t, weights="km", mode="out")[0][0]
    elif question == "denver_stranded":
        return sorted(codes[i] for i in _stranded_ig(g, at[CLOSED]))
    elif question == "louvain":
        import random

        random.seed(SEED)  # igraph's default RNG is Python's
        u = g.as_undirected(mode="collapse")
        vals = u.community_multilevel().membership
    else:
        raise ValueError(question)
    return {str(ids[i]): v for i, v in enumerate(vals)}


def _shape_nx(g) -> dict:
    """Weak components, density, and over the ordered pairs (s, t) with a
    path from s to t: the longest and the mean fewest-flights trip; the mean
    local clustering of the undirected simple graph (0 below degree 2)."""
    import networkx as nx

    longest = total = pairs = 0
    for s, lengths in nx.all_pairs_shortest_path_length(g):
        for t, d in lengths.items():
            if t != s:
                longest, total, pairs = max(longest, d), total + d, pairs + 1
    return {
        "components": nx.number_weakly_connected_components(g),
        "density": nx.density(g),
        "diameter": longest,
        "avg_flights": total / pairs,
        "avg_clustering": nx.average_clustering(g.to_undirected(as_view=True)),
    }


def _shape_ig(g) -> dict:
    u = g.as_undirected(mode="collapse")
    local = u.transitivity_local_undirected(mode="zero")
    return {
        "components": len(g.connected_components(mode="weak")),
        "density": g.density(loops=False),
        "diameter": g.diameter(directed=True, unconn=True),
        "avg_flights": g.average_path_length(directed=True, unconn=True),
        "avg_clustering": sum(local) / len(local),
    }


def _stranded_nx(g, closed: int) -> set[int]:
    import networkx as nx

    main = max(nx.weakly_connected_components(g), key=len)
    h = g.subgraph(set(g) - {closed})
    after = max(nx.weakly_connected_components(h), key=len)
    return set(main) - {closed} - set(after)


def _stranded_ig(g, closed: int) -> set[int]:
    def main(graph) -> set[int]:
        return set(max(graph.connected_components(mode="weak"), key=len))

    before = main(g)
    h = g.copy()
    h.delete_vertices([closed])  # indices above `closed` shift down by one
    after = {i if i < closed else i + 1 for i in main(h)}
    return before - {closed} - after


def _rss_bytes() -> int:
    v = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss
    return v if sys.platform == "darwin" else v * 1024


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--engine", required=True, choices=ENGINES)
    ap.add_argument("--question", required=True, choices=QUESTIONS)
    ap.add_argument("--data", required=True, type=Path)
    ap.add_argument("--out", required=True, type=Path)
    a = ap.parse_args()
    preload(a.engine)
    rec = {"engine": a.engine, "question": a.question, "version": version(a.engine)}
    t0 = time.perf_counter()
    ids, codes, src, dst, km, weight = load(a.data, a.question)
    g = build(a.engine, len(ids), src, dst, km, weight)
    t1 = time.perf_counter()
    ans = answer(a.engine, g, a.question, ids, codes)
    t2 = time.perf_counter()
    rec.update(ingest_s=t1 - t0, kernel_s=t2 - t1, end_to_end_s=t2 - t0)
    a.out.write_text(json.dumps(ans))
    rec["peak_rss_bytes"] = _rss_bytes()
    print(json.dumps(rec))
    return 0


if __name__ == "__main__":
    sys.exit(main())
