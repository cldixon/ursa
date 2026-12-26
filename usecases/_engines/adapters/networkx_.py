"""NetworkX. The first six algorithms are ``benchmarks/compare/cell.py``'s."""

from __future__ import annotations

from base import cell

from . import Graph, layers_of, ones, reached, total

ALGOS = {*cell.ALGOS, "triangle_count", "bfs", "reach", "sssp", "betweenness", "hierarchy"}
WHY = {"chains": "a pattern query, not a library call"}


def preload() -> None:
    cell.preload("networkx")


def version() -> str:
    return cell.version("networkx")


def ingest(graph: Graph, algo: str):
    if algo in cell.ALGOS:
        return cell.ingest("networkx", graph.path, algo, graph.dense)[0]
    if algo == "triangle_count":
        return cell.ingest("networkx", graph.path, "triangles", graph.dense)[0]
    import networkx as nx

    s, d = graph.edges(algo)
    g = nx.DiGraph()
    g.add_nodes_from(range(graph.n))
    if algo == "sssp":
        w = graph.dense["weight"].tolist()
        g.add_weighted_edges_from(zip(s.tolist(), d.tolist(), w, strict=True))
    else:
        g.add_edges_from(zip(s.tolist(), d.tolist(), strict=True))
    return g


def kernel(g, graph: Graph, algo: str):
    if algo in cell.ALGOS:
        return cell.run("networkx", g, graph.n, graph.ids, algo)
    import networkx as nx

    if algo == "triangle_count":
        return total(sum(nx.triangles(g).values()) // 3)
    if algo == "bfs":
        return reached(graph.ids, nx.single_source_shortest_path_length(g, graph.source))
    if algo == "reach":
        return ones(graph.ids, nx.descendants(g, graph.source), graph.source)
    if algo == "sssp":
        return reached(graph.ids, nx.single_source_dijkstra_path_length(g, graph.source))
    if algo == "betweenness":
        return reached(graph.ids, nx.betweenness_centrality(g, normalized=False))
    if algo == "hierarchy":
        return layers_of(graph.ids, nx.topological_generations(g))
    raise ValueError(algo)
