"""Independent oracle for cases.toml: recomputes every expected answer with NetworkX.

The expected values in cases.toml were written from this script, not from Ursa,
so the test set also catches Ursa returning a wrong answer. Run it after changing
a case or a dataset, and update cases.toml by hand if a value moves:

    uv venv /tmp/nx -p 3.12 && uv pip install -p /tmp/nx/bin/python networkx==3.4.2 scipy numpy
    /tmp/nx/bin/python evals/agent-usability/reference.py
"""

import csv
import json
from pathlib import Path

import networkx as nx

HERE = Path(__file__).resolve().parent
DATA = HERE.parent.parent / "datasets"


def rows(path, **kw):
    with open(path, newline="") as f:
        return list(csv.DictReader(f, **kw))


def undirected(name, weighted=False, intid=True):
    g = nx.Graph()
    for r in rows(DATA / name):
        s, d = r["src"], r["dst"]
        if intid:
            s, d = int(s), int(d)
        attrs = {"weight": float(r["weight"])} if weighted else {}
        g.add_edge(s, d, **attrs)
    return g


def main():
    out = {}
    k = undirected("karate_edges.csv")
    club = {int(r["id"]): r["club"] for r in rows(DATA / "karate_nodes.csv")}
    flor = undirected("florentine_edges.csv", intid=False)
    kite = undirected("kite_edges.csv")
    les = undirected("lesmis_edges.csv", weighted=True, intid=False)

    out["count-nodes-edges"] = {"nodes": k.number_of_nodes(), "edges": k.number_of_edges()}
    top = sorted(k.degree, key=lambda x: (-x[1], x[0]))[:5]
    out["top-degree"] = {"ids": [n for n, _ in top], "degrees": [d for _, d in top]}
    bc = nx.betweenness_centrality(flor)
    out["string-ids-betweenness"] = {
        "top3": [n for n, _ in sorted(bc.items(), key=lambda x: -x[1])[:3]]
    }

    out["graph-stats"] = {
        "triangles": sum(nx.triangles(k).values()) // 3,
        "diameter": nx.diameter(k),
        "avg_path_length": round(nx.average_shortest_path_length(k), 4),
        "density": round(nx.density(k), 4),
    }
    pr = nx.pagerank(k)
    out["pagerank-by-club"] = {
        c: round(sum(pr[n] for n in club if club[n] == c) / sum(1 for n in club if club[n] == c), 4)
        for c in sorted(set(club.values()))
    }
    out["cross-club-ties"] = {
        "cross_edges": sum(1 for u, v in k.edges if club[u] != club[v]),
        "majority_other_club": sorted(
            n for n in k if sum(club[m] != club[n] for m in k[n]) > k.degree(n) / 2
        ),
    }
    out["weak-points"] = {
        "articulation_points": sorted(nx.articulation_points(kite)),
        "bridges": sorted(sorted(e) for e in nx.bridges(kite)),
    }
    lbc = nx.betweenness_centrality(les)
    out["brokers"] = {"top3": [n for n, _ in sorted(lbc.items(), key=lambda x: -x[1])[:3]]}
    core = nx.core_number(les)
    kmax = max(core.values())
    out["dense-core"] = {"k": kmax, "members": sorted(n for n, c in core.items() if c == kmax)}

    out["common-friends-pgq"] = {"ids": sorted(nx.common_neighbors(k, 0, 33))}
    for _u, _v, d in les.edges(data=True):
        d["cost"] = 1 / d["weight"]
    path = nx.dijkstra_path(les, "Champtercier", "Gavroche", weight="cost")
    out["weighted-path"] = {
        "hops": nx.shortest_path_length(les, "Champtercier", "Gavroche"),
        "strong_path": path,
        "strong_cost": round(nx.path_weight(les, path, "cost"), 4),
    }
    out["max-flow"] = {"disjoint_chains": nx.edge_connectivity(k, 0, 33)}

    kd = nx.DiGraph()
    for r in rows(DATA / "karate_edges.csv"):
        kd.add_edge(int(r["src"]), int(r["dst"]))
    out["duckpgq-port"] = {
        "components": nx.number_weakly_connected_components(kd),
        "clustering_0": round(nx.clustering(k, 0), 4),
        "hops_0_33": nx.shortest_path_length(kd, 0, 33),
    }

    out["persist-db"] = {
        "nodes": 34,
        "top5": [n for n, _ in sorted(pr.items(), key=lambda x: -x[1])[:5]],
    }
    out["export-parquet"] = {"rows": les.number_of_nodes(), "valjean_degree": les.degree("Valjean")}

    r = nx.DiGraph()
    for row in rows(HERE / "fixtures" / "routes.csv", delimiter=";"):
        r.add_edge(row["origin"], row["dest"], miles=int(row["miles"]))
    best = sorted(r.out_degree, key=lambda x: (-x[1], x[0]))[0]
    out["messy-routes"] = {
        "most_departures": best[0],
        "unreachable_from_den": sorted(set(r) - nx.descendants(r, "DEN") - {"DEN"}),
        "den_sju_path": nx.dijkstra_path(r, "DEN", "SJU", weight="miles"),
        "den_sju_miles": nx.dijkstra_path_length(r, "DEN", "SJU", weight="miles"),
    }
    print(json.dumps(out, indent=2))


if __name__ == "__main__":
    main()
