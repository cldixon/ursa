"""rustworkx. The first algorithms are ``benchmarks/compare/cell.py``'s."""

from __future__ import annotations

from base import cell

from . import Graph, layers_of, ones, reached

ALGOS = {
    *(a for a in cell.ALGOS if cell.supports("rustworkx", a)),
    "bfs",
    "reach",
    "sssp",
    "betweenness",
    "hierarchy",
}
WHY = {
    "triangles": "no per-node triangle count",
    "triangle_count": "only the transitivity ratio, no count",
    "louvain": "no Louvain",
    "chains": "a pattern query, not a library call",
}


def preload() -> None:
    cell.preload("rustworkx")


def version() -> str:
    return cell.version("rustworkx")


def ingest(graph: Graph, algo: str):
    if algo in cell.ALGOS:
        return cell.ingest("rustworkx", graph.path, algo, graph.dense)[0]
    import rustworkx as rx

    s, d = graph.edges(algo)
    g = rx.PyDiGraph()
    g.add_nodes_from(range(graph.n))
    if algo == "sssp":
        w = graph.dense["weight"].astype(float).tolist()
        g.extend_from_weighted_edge_list(list(zip(s.tolist(), d.tolist(), w, strict=True)))
    else:
        g.extend_from_edge_list(list(zip(s.tolist(), d.tolist(), strict=True)))
    return g


def kernel(g, graph: Graph, algo: str):
    if algo in cell.ALGOS:
        return cell.run("rustworkx", g, graph.n, graph.ids, algo)
    import rustworkx as rx

    if algo == "bfs":
        layers = rx.bfs_layers(g, [graph.source])
        return reached(graph.ids, {i: hop for hop, layer in enumerate(layers) for i in layer})
    if algo == "reach":
        return ones(graph.ids, rx.descendants(g, graph.source), graph.source)
    if algo == "sssp":
        dist = dict(rx.dijkstra_shortest_path_lengths(g, graph.source, edge_cost_fn=float))
        dist[graph.source] = 0.0  # left out of rustworkx's answer
        return reached(graph.ids, dist)
    if algo == "betweenness":
        return reached(graph.ids, dict(rx.betweenness_centrality(g, normalized=False)))
    if algo == "hierarchy":
        return layers_of(graph.ids, rx.topological_generations(g))
    raise ValueError(algo)
