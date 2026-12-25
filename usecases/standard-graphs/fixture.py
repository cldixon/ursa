"""A made-up graph, written in the exact formats the real ones come in, and an
independent answer to every LDBC Graphalytics algorithm.

The graph (seed 116, 1,200 nodes) has the shapes the real set was chosen for:

- 1 to 700: a "social" part, directed, with a few very popular nodes;
- 701 to 1100: a 20 by 20 street grid, every street both ways, which three arcs
  from the social part lead into and none leads out of;
- 1101 to 1160: twenty one-way chains of three nodes;
- 1161 to 1200: nodes on no edge.

``reference()`` computes the six Graphalytics algorithms from their definitions
in the specification: breadth-first search, components and shortest paths with
NetworkX, the other three in plain Python. None of it uses Ursa.
``test_standard_graphs.py`` checks it against LDBC's own reference outputs.

Needs ``networkx``. ``prep.py --size sample`` calls it.
"""

from __future__ import annotations

import gzip
import random
from collections import Counter
from pathlib import Path

SEED = 116
SOCIAL, SIDE, CHAINS, ALONE = 700, 20, 20, 40
NODES = SOCIAL + SIDE * SIDE + 3 * CHAINS + ALONE
UNREACHED = 9223372036854775807

Edges = list[tuple[int, int, float]]


def generate() -> tuple[list[int], Edges]:
    """The nodes, and directed edges with whole-number weights, sorted."""
    rng = random.Random(SEED)
    w: dict[tuple[int, int], int] = {}
    popular = [1, 2, 3]
    for v in range(4, SOCIAL + 1):
        for _ in range(rng.randint(1, 12)):
            u = rng.choice(popular) if rng.random() < 0.7 else rng.randint(1, v - 1)
            if u != v and (v, u) not in w:
                w[v, u] = rng.randint(1, 100)
                popular.append(u)
                if rng.random() < 0.3:
                    w.setdefault((u, v), rng.randint(1, 100))
    corner = SOCIAL + 1
    for r in range(SIDE):
        for c in range(SIDE):
            here = corner + r * SIDE + c
            for other in ([here + 1] if c + 1 < SIDE else []) + (
                [here + SIDE] if r + 1 < SIDE else []
            ):
                w[here, other] = w[other, here] = rng.randint(100, 1000)
    for v in (1, 50, 500):
        w[v, corner + rng.randrange(SIDE * SIDE)] = rng.randint(100, 1000)
    first = corner + SIDE * SIDE
    for i in range(CHAINS):
        a = first + 3 * i
        w[a, a + 1], w[a + 1, a + 2] = rng.randint(1, 100), rng.randint(1, 100)
    return list(range(1, NODES + 1)), [(s, d, float(x)) for (s, d), x in sorted(w.items())]


# --- the formats --------------------------------------------------------------


def write_snap(path: Path, edges: Edges, *, header: bool = True, sep: str = "\t") -> None:
    """SNAP's edge list: ``#`` lines, then two ids a line, gzipped."""
    n = len({x for s, d, _ in edges for x in (s, d)})
    lines = [
        f"# Directed graph (each unordered pair of nodes is saved once): {path.stem}",
        "# Made up; not SNAP data",
        f"# Nodes: {n} Edges: {len(edges)}",
        "# FromNodeId\tToNodeId",
    ]
    with gzip.open(path, "wt") as f:
        f.writelines(x + "\n" for x in (lines if header else []))
        f.writelines(f"{s}{sep}{d}\n" for s, d, _ in edges)


def write_dimacs(directory: Path, name: str, nodes: list[int], edges: Edges) -> None:
    """The 9th DIMACS challenge's ``.gr`` (arcs) and ``.co`` (coordinates)."""
    with gzip.open(directory / f"{name}.gr.gz", "wt") as f:
        f.write("c 9th DIMACS Implementation Challenge: Shortest Paths\nc made up\nc\n")
        f.write(f"p sp {len(nodes)} {len(edges)}\nc graph contains arcs\nc\n")
        f.writelines(f"a {s} {d} {w:.0f}\n" for s, d, w in edges)
    with gzip.open(directory / f"{name}.co.gz", "wt") as f:
        f.write(f"c made up\np aux sp co {len(nodes)}\nc\n")
        f.writelines(f"v {v} {-73_000_000 - 100 * v} {41_000_000 + 100 * v}\n" for v in nodes)


def write_graphalytics(
    directory: Path, name: str, nodes: list[int], edges: Edges, root: int, *, rounds: int = 10
) -> None:
    """LDBC Graphalytics' files: vertices, edges, properties, and one reference
    output per algorithm, ``<name>-BFS`` and so on. The graph is directed."""
    directory.mkdir(parents=True, exist_ok=True)
    (directory / f"{name}.v").write_text("".join(f"{v}\n" for v in nodes))
    (directory / f"{name}.e").write_text("".join(f"{s} {d} {w}\n" for s, d, w in edges))
    p = f"graph.{name}"
    (directory / f"{name}.properties").write_text(
        f"""# Properties file describing the {name} dataset (made up, not LDBC's)

# Filenames of graph on local filesystem
{p}.vertex-file = {name}.v
{p}.edge-file = {name}.e

# Graph metadata for reporting purposes
{p}.meta.vertices = {len(nodes)}
{p}.meta.edges = {len(edges)}

# Properties describing the graph format
{p}.directed = true

# Description of graph properties
{p}.edge-properties.names = weight
{p}.edge-properties.types = real

# List of supported algorithms on the graph
{p}.algorithms = bfs, cdlp, lcc, pr, sssp, wcc

# Parameters
{p}.bfs.source-vertex = {root}
{p}.cdlp.max-iterations = {rounds}
{p}.pr.damping-factor = 0.85
{p}.pr.num-iterations = {rounds}
{p}.sssp.weight-property = weight
{p}.sssp.source-vertex = {root}
"""
    )
    answers = reference(
        nodes, edges, directed=True, root=root, pr_rounds=rounds, cdlp_rounds=rounds
    )
    for algo, values in answers.items():
        (directory / f"{name}-{algo}").write_text(
            "".join(f"{v} {text(values[v])}\n" for v in nodes)
        )


def text(value: float | int) -> str:
    """A value as LDBC's reference files write it."""
    if isinstance(value, int):
        return str(value)
    return "Infinity" if value == float("inf") else f"{value:.15e}"


# --- the answers ----------------------------------------------------------------


def reference(
    nodes: list[int], edges: Edges, *, directed: bool, root: int, pr_rounds: int, cdlp_rounds: int
) -> dict[str, dict[int, float | int]]:
    """Every Graphalytics algorithm's answer, by algorithm and node."""
    import networkx as nx

    g = nx.DiGraph()
    g.add_nodes_from(nodes)
    g.add_weighted_edges_from(edges)
    if not directed:
        g.add_weighted_edges_from((d, s, w) for s, d, w in edges)

    hops = nx.single_source_shortest_path_length(g, root)
    far = nx.single_source_dijkstra_path_length(g, root)

    rank = dict.fromkeys(nodes, 1 / len(nodes))
    for _ in range(pr_rounds):
        sinks = sum(rank[v] for v in nodes if not g.out_degree(v))
        base = 0.15 / len(nodes) + 0.85 * sinks / len(nodes)
        rank = {v: base + 0.85 * sum(rank[u] / g.out_degree(u) for u in g.pred[v]) for v in nodes}

    label = {v: v for v in nodes}
    for _ in range(cdlp_rounds):
        new = {}
        for v in nodes:
            # A neighbour linked both ways votes twice in a directed graph.
            votes = Counter(label[u] for u in g.succ[v])
            if directed:
                votes.update(label[u] for u in g.pred[v])
            new[v] = min(votes, key=lambda x: (-votes[x], x)) if votes else label[v]
        label = new

    lcc = {}
    for v in nodes:
        near = set(g.succ[v]) | set(g.pred[v])
        arcs = sum(1 for u in near for x in g.succ[u] if x in near)
        lcc[v] = arcs / (len(near) * (len(near) - 1)) if len(near) > 1 else 0.0

    return {
        "BFS": {v: hops.get(v, UNREACHED) for v in nodes},
        "CDLP": label,
        "LCC": lcc,
        "PR": rank,
        "SSSP": {v: float(far.get(v, float("inf"))) for v in nodes},
        "WCC": {v: min(c) for c in nx.weakly_connected_components(g) for v in c},
    }
