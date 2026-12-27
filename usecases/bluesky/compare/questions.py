"""The study's questions for igraph, NetworKit and NetworkX, one process a cell
(``usecases/_engines/engines.py``, ``call``). ``kernel`` answers with
``[key, value]`` rows, which ``compare.py`` checks against Ursa's."""

import contextlib
import sys

import numpy as np
import pyarrow.parquet as pq

# Imported outside the clock; an engine that is not there fails in its own cell only.
igraph = networkit = networkx = None
with contextlib.suppress(ImportError):
    import igraph
with contextlib.suppress(ImportError):
    import networkit
with contextlib.suppress(ImportError):
    import networkx

# igraph's order
TRIADS = ("003", "012", "102", "021D", "021U", "021C", "111D", "111U", "030T", "030C", "201")
TRIADS += ("120D", "120U", "120C", "210", "300")
UNDIRECTED = ("core", "leiden")


def ingest(data, question):
    engine, _, q = question.partition("-")
    ids = pq.read_table(f"{data}/nodes.parquet", columns=["id"])["id"].to_numpy()  # sorted
    e = pq.read_table(f"{data}/edges.parquet", columns=["src", "dst"])
    s, d = (np.searchsorted(ids, e[c].to_numpy()) for c in ("src", "dst"))
    n = len(ids)
    if engine == "igraph":
        g = igraph.Graph(n=n, edges=np.column_stack([s, d]), directed=q not in UNDIRECTED)
        if q == "core":
            g.simplify()
    elif engine == "networkit":
        coo = (np.ones(len(s)), (s.astype(np.uint64), d.astype(np.uint64)))
        g = networkit.GraphFromCoo(coo, n=n, directed=q not in UNDIRECTED)
        if q == "core":
            g.removeMultiEdges()
    else:
        g = networkx.Graph() if q in UNDIRECTED else networkx.DiGraph()
        g.add_nodes_from(range(n))
        if q == "leiden":  # a follow each way is one edge of weight 2
            for a, b in zip(s.tolist(), d.tolist(), strict=True):
                g.add_edge(a, b, weight=g[a][b]["weight"] + 1 if g.has_edge(a, b) else 1)
        else:
            g.add_edges_from(zip(s.tolist(), d.tolist(), strict=True))
    followers = np.bincount(d, minlength=n)
    return engine, q, g, ids, followers


def picked(ids, followers):
    """The five accounts of queries/04-reach.sql."""
    order, n = np.lexsort((ids, -followers)), len(ids)
    return [int(order[p - 1]) for p in (1, 1 + n // 1000, 1 + n // 100, 1 + n // 10, n // 2)]


def drawn(ids):
    """The 400 accounts queries/08-bridges.sql starts from, and every account."""
    order = np.lexsort((ids, (ids * 7919 + 13) % 1000003))
    return order[:400].tolist(), list(range(len(ids)))


def by_id(ids, values):
    return [[int(i), float(v)] for i, v in zip(ids, values, strict=True)]


def kernel(handle, question):
    engine, q, g, ids, followers = handle
    if engine == "igraph":
        if q == "returned":
            return [["share", g.reciprocity()]]
        if q == "triads":
            return [[t, float(v)] for t, v in zip(TRIADS, g.triad_census(), strict=True) if v == v]
        if q == "core":
            return by_id(ids, g.coreness())
        if q == "reach":
            seeds = picked(ids, followers)
            return [
                [f"{way} {ids[s]} {h}", c - 1]
                for way, mode in (("followers", "in"), ("follows", "out"))
                for h in (1, 2, 3)
                for s, c in zip(seeds, g.neighborhood_size(seeds, h, mode=mode), strict=True)
            ]
        if q == "bridges":
            a, b = drawn(ids)
            return by_id(ids, g.betweenness(sources=a, targets=b))
        if q == "constraint":
            v = g.constraint()
            return [r for r in by_id(ids, v) if r[1] == r[1]]
        if q == "leiden":
            return by_id(
                ids, g.community_leiden(objective_function="modularity", n_iterations=-1).membership
            )
    if engine == "networkit":
        if q == "core":
            c = networkit.centrality.CoreDecomposition(g)
            return by_id(ids, c.run().scores())
        if q == "leiden":
            # Its default resolution is 1; randomize off for a repeatable order.
            c = networkit.community.ParallelLeiden(g, iterations=10, randomize=False)
            return by_id(ids, c.run().getPartition().getVector())
    if engine == "networkx":
        nx = networkx
        if q == "returned":
            return [["share", nx.overall_reciprocity(g)]]
        if q == "triads":
            return [[k, float(v)] for k, v in nx.triadic_census(g).items()]
        if q == "core":
            v = nx.core_number(g)
            return by_id(ids, [v[i] for i in range(len(ids))])
        if q == "bridges":
            a, b = drawn(ids)
            v = nx.betweenness_centrality_subset(g, a, b)
            return by_id(ids, [v[i] for i in range(len(ids))])
        if q == "constraint":
            v = nx.constraint(g)
            return [r for r in by_id(ids, [v[i] for i in range(len(ids))]) if r[1] == r[1]]
        if q == "truss":
            u, k = g.to_undirected(), 2
            out = {}
            while u.number_of_edges():
                nextu = nx.k_truss(u, k + 1)
                for a, b in u.edges:
                    if not nextu.has_edge(a, b):
                        out[min(ids[a], ids[b]), max(ids[a], ids[b])] = k
                u, k = nextu, k + 1
            return [[f"{a} {b}", v] for (a, b), v in out.items()]
        if q == "leiden":
            groups = nx.community.leiden_communities(g, seed=1, metric="modularity")
            return [[int(ids[i]), c] for c, grp in enumerate(groups) for i in grp]
    print(f"{engine} does not answer {q}", file=sys.stderr)
    raise SystemExit(1)
