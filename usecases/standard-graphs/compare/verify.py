"""Work out every answer in ``expected/`` again without Ursa.

NetworkX and plain Python, from the text files in ``sample/graphalytics/``, not
from Ursa's Parquet: so the conversion is checked too. Louvain is the one
answer another library cannot reproduce, since it depends on the order nodes
are visited in. There, Ursa's own communities are read and their number, the
largest one and the modularity are computed by NetworkX.

Usage (``networkx`` and ``scipy`` needed)::

    python usecases/standard-graphs/compare/verify.py [--ursa PATH]
"""

from __future__ import annotations

import argparse
import csv
import hashlib
import math
import sys
from collections import Counter
from pathlib import Path

HERE = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(HERE))

import networkx as nx  # noqa: E402
from fixture import reference  # noqa: E402
from prep import default_ursa, run_ursa  # noqa: E402

RAW = HERE / "sample" / "graphalytics" / "fixture" / "fixture"


def top(values: dict, n: int = 10) -> list[tuple]:
    return sorted(values.items(), key=lambda kv: (-kv[1], kv[0]))[:n]


def pieces(groups) -> list[tuple]:
    sizes = [len(c) for c in groups]
    return [(len(sizes), max(sizes), sizes.count(1))]


def answers(ursa: str) -> dict[str, list[tuple]]:
    nodes = [int(x) for x in RAW.with_suffix(".v").read_text().split()]
    edges = [
        (int(s), int(d), float(w))
        for s, d, w in (x.split() for x in RAW.with_suffix(".e").read_text().splitlines())
    ]
    g = nx.DiGraph()
    g.add_nodes_from(nodes)
    g.add_weighted_edges_from(edges)
    u = nx.Graph(g.to_undirected())
    outs, ins = dict(g.out_degree()), dict(g.in_degree())

    def by_hash(v: int) -> tuple[str, int]:
        return hashlib.md5(str(v).encode()).hexdigest(), v

    others = sorted((v for v in nodes if outs[v] and v != 1), key=by_hash)
    roots = [1, *others[:3]]
    ten = reference(nodes, edges, directed=True, root=1, pr_rounds=10, cdlp_rounds=0)["PR"]
    settled = nx.pagerank(g, alpha=0.85, max_iter=100, tol=1e-6 / len(g), weight=None)

    bfs, sssp = [], []
    for n, root in enumerate(roots, 1):
        hops = Counter(nx.single_source_shortest_path_length(g, root).values())
        bfs += [(n, k, hops[k]) for k in sorted(hops)]
        far = nx.single_source_dijkstra_path_length(g, root).values()
        sssp.append((n, len(far), max(far), sum(far) / len(far)))

    sql = (HERE / "setup.sql").read_text().replace("{data}", str(HERE / "sample"))
    labels = run_ursa(ursa, sql + "SELECT id, louvain FROM louvain(g, seed => 1)")
    groups: dict[str, set] = {}
    for v, c in labels:
        groups.setdefault(c, set()).add(int(v))
    # Ursa counts an edge stored both ways twice, so NetworkX has to as well.
    both = nx.Graph()
    both.add_nodes_from(nodes)
    for s, d in g.edges:
        both.add_edge(s, d, weight=both.get_edge_data(s, d, {"weight": 0})["weight"] + 1)
    many = [c for c in groups.values() if len(c) > 1]
    found = nx.community.modularity(both, groups.values())

    return {
        "01-shape": [
            ("sample", "true", "true", len(nodes), len(edges), max(outs.values()),
             max(ins.values()), sum(outs[v] == 0 for v in nodes), nx.number_of_isolates(g))
        ],
        "02-pagerank-ldbc": top(ten),
        "03-pagerank": top(settled),
        "04-weak-components": pieces(nx.weakly_connected_components(g)),
        "05-strong-components": pieces(nx.strongly_connected_components(g)),
        "06-triangles": [(sum(nx.triangles(u).values()) // 3, nx.transitivity(u))],
        "07-louvain": [(len(many), max(map(len, many)), found)],
        "08-bfs": bfs,
        "09-sssp": sssp,
        "10-betweenness": top(nx.betweenness_centrality(g, normalized=False)),
    }  # fmt: skip


def same(a: str, b: object) -> bool:
    if isinstance(b, str):
        return a == b
    return math.isclose(float(a), float(b), rel_tol=1e-6, abs_tol=1e-12)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--ursa", default=default_ursa())
    a = ap.parse_args()
    bad = 0
    want = answers(a.ursa)
    files = {p.stem for p in (HERE / "expected").glob("*.csv")}
    if files != set(want):
        sys.exit(f"verify.py: expected/ and this script differ: {files ^ set(want)}")
    for name, rows in want.items():
        with open(HERE / "expected" / f"{name}.csv", newline="") as f:
            have = list(csv.reader(f))[1:]
        ok = len(have) == len(rows) and all(
            len(x) == len(y) and all(map(same, x, y)) for x, y in zip(have, rows, strict=True)
        )
        bad += not ok
        print(f"{name:22} {'pass' if ok else 'FAIL'}  {len(rows)} rows")
        if not ok:
            print(f"  expected/: {have[:4]}\n  here:      {rows[:4]}")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
