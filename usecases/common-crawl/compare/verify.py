"""Work out every answer in ``expected/`` again without Ursa, and compare.

``expected/`` was written by Ursa, so on its own it only shows that Ursa has
not changed. This recomputes each answer from ``sample/`` with NetworkX and
plain Python: the counts, both PageRanks, the harmonic centralities, the reach
of each site and the links between top-level domains. Communities have no one
right answer, so ``05`` is checked against what ``fixture.py`` planted: the
topic is in each domain's name.

Usage (needs ``networkx``, ``scipy``, ``numpy`` and ``pyarrow``)::

    python usecases/common-crawl/compare/verify.py
"""

from __future__ import annotations

import csv
import sys
from collections import Counter
from pathlib import Path

import networkx as nx
import numpy as np
import pyarrow.parquet as pq

HERE = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(HERE))

from fixture import TOPICS  # noqa: E402


def table(name: str) -> list[dict]:
    return pq.read_table(HERE / "sample" / f"{name}.parquet").to_pylist()


def expected(name: str) -> list[dict]:
    with open(next((HERE / "expected").glob(f"{name}-*.csv")), newline="") as f:
        return list(csv.DictReader(f))


def close(a: float, b: float) -> bool:
    return abs(a - b) <= 1e-6 * max(1e-6, abs(b))


def ranked(score: dict) -> list:
    """Best first; equal scores (to 12 digits) in id order."""
    return sorted(score, key=lambda n: (-float(f"{score[n]:.12g}"), n))


def spearman(ours: list, theirs: dict, k: int) -> tuple[int, int, float]:
    """compared, in_both, rank correlation over the published top k."""
    top = [n for n in ours if theirs[n] <= k]
    r = np.corrcoef(range(len(top)), [theirs[n] for n in top])[0, 1]
    return len(top), len(set(ours[:k]) & set(top)), round(float(r), 6)


def topic(name: str) -> str:
    return name.split(".")[1].rsplit("-", 1)[0]


def main() -> int:
    nodes, ranks, top = table("nodes"), table("ranks"), table("top_nodes")
    name = {n["id"]: n["name"] for n in nodes}
    tld = {n["id"]: n["tld"] for n in nodes}
    pub = {r["name"]: r for r in ranks}
    pr_pos = {i: pub[n]["pr_pos"] for i, n in name.items()}
    hc_pos = {i: pub[n]["hc_pos"] for i, n in name.items()}
    g = nx.DiGraph()
    g.add_nodes_from(name)
    g.add_edges_from((e["src"], e["dst"]) for e in table("edges"))
    cut = nx.DiGraph()
    cut.add_nodes_from(t["id"] for t in top)
    cut.add_edges_from((e["src"], e["dst"]) for e in table("top_edges"))
    pagerank = nx.pagerank(g, tol=1e-12 / len(g), max_iter=1000)
    order = ranked(pagerank)
    results = {}

    [row] = expected("01")
    weak = [len(c) for c in nx.weakly_connected_components(g)]
    strong = [len(c) for c in nx.strongly_connected_components(g)]
    want = [
        len(g),
        g.number_of_edges(),
        sum(d == 0 for _, d in g.out_degree()),
        sum(d == 0 for _, d in g.in_degree()),
        max(d for _, d in g.in_degree()),
        len(weak),
        max(weak),
        len(strong),
        max(strong),
    ]
    results["01-shape"] = [int(v) for v in row.values()] == want

    rows = expected("02")
    results["02-pagerank"] = len(rows) == 20 and all(
        r["name"] == name[n]
        and close(float(r["pagerank"]), pagerank[n])
        and (int(r["published_position"]), int(r["harmonic_position"])) == (pr_pos[n], hc_pos[n])
        for r, n in zip(rows, order, strict=False)
    )

    def checks(rows: list[dict], ours: list, theirs: dict) -> bool:
        ok = True
        for r in rows:
            compared, in_both, rho = spearman(ours, theirs, int(r["k"]))
            ok &= (int(r["compared"]), int(r["in_both"])) == (compared, in_both)
            ok &= abs(float(r["rank_correlation"]) - rho) <= 2e-6
        return ok

    rows = expected("03")
    results["03-pagerank-check"] = checks(rows, order, pr_pos) and all(
        float(r["worst_gap"]) == 0 for r in rows
    )
    results["04-harmonic-check"] = checks(
        expected("04"), ranked(nx.harmonic_centrality(cut)), hc_pos
    )

    rows = expected("05")
    planted = {t: n for t, (_, n) in TOPICS.items()}
    fronts = [Counter(topic(n) for n in r["top_domains"].split(", ")) for r in rows]
    found = {}
    for r, front in zip(rows, fronts, strict=True):
        front.pop("platform", None)  # platforms belong to no topic
        main_topic = front.most_common(1)[0][0]
        if main_topic in planted and len(front) == 1:
            found[main_topic] = int(r["domains"])
    results["05-communities"] = set(found) == set(planted) and all(
        abs(found[t] - planted[t]) <= 0.06 * planted[t] for t in planted
    )

    rows = expected("06")
    by_name = {n: i for i, n in name.items()}
    linking = [t["id"] for t in sorted(top, key=lambda t: t["hc_pos"]) if g.out_degree(t["id"])]
    ok = [r["name"] for r in rows] == [name[linking[i]] for i in (0, 9, 99)]
    for r in rows:
        d = nx.single_source_shortest_path_length(g, by_name[r["name"]], cutoff=3)
        within = [sum(0 < x <= k for x in d.values()) for k in (1, 2, 3)]
        ok &= [int(r[k]) for k in ("linked", "within_two", "within_three")] == within
    results["06-reach"] = ok

    seeds = {t["id"]: 1 for t in top if t["hc_pos"] <= 100}
    trust = nx.pagerank(g, personalization=seeds, tol=1e-12 / len(g), max_iter=1000)
    kept = [
        (round(trust[n] / pagerank[n], 4), pr_pos[n], name[n], g.in_degree(n))
        for n in order[:1000]
        if g.in_degree(n) >= 10
    ]
    rows = expected("07")
    results["07-propped-up"] = [
        (float(r["trust_kept"]), int(r["pagerank_position"]), r["name"], int(r["linked_by"]))
        for r in rows
    ] == sorted(kept)[:15] and rows[0]["name"] == "invalid.farm-target"

    out = Counter(tld[a] for a, _ in g.edges())
    into = Counter(tld[b] for _, b in g.edges())
    inside = Counter(tld[a] for a, b in g.edges() if tld[a] == tld[b])
    results["08-home-turf"] = [
        (r["tld"], int(r["links_out"]), float(r["stays_inside"]), float(r["expected"]))
        for r in expected("08")
    ] == [
        (t, n, round(inside[t] / n, 4), round(into[t] / g.number_of_edges(), 4))
        for t, n in out.most_common(10)
    ]

    # The ranks file itself, against exact harmonic centrality on every domain.
    exact = ranked(nx.harmonic_centrality(g))
    results["published ranks"] = spearman(exact, hc_pos, len(g))[2] > 0.999999
    for k, ok in results.items():
        print(f"{k:20} {'pass' if ok else 'FAIL'}")
    return 0 if all(results.values()) else 1


if __name__ == "__main__":
    sys.exit(main())
