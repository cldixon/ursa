"""Check ``expected/`` against the planted truth and against answers worked out
here in plain Python, without Ursa.

The sample is generated, so most questions have a right answer that was known
before any query ran (``sample/truth.json``, ``truth.csv``). The rest are
recomputed from the Parquet files with other code. Prints one line per check
and exits 1 if one fails.

    /tmp/cmp/bin/python usecases/co-purchase/compare/verify.py [--ursa PATH]

Needs pyarrow and networkx, and the ``ursa`` binary for the two checks that
need more rows than ``expected/`` keeps (Leiden's labels, biased walks).
"""

from __future__ import annotations

import argparse
import csv
import io
import json
import math
import shutil
import subprocess
import sys
from collections import Counter, defaultdict
from pathlib import Path

import networkx as nx
import pyarrow.parquet as pq

USECASE = Path(__file__).resolve().parent.parent
SAMPLE = USECASE / "sample"
failed = 0


def report(ok: bool, what: str) -> None:
    global failed
    failed += not ok
    print(f"{'ok  ' if ok else 'FAIL'} {what}")


def expected(name: str) -> list[dict]:
    with open(USECASE / "expected" / f"{name}.csv", newline="") as f:
        return list(csv.DictReader(f))


def ursa(binary: str, sql: str) -> list[list[str]]:
    setup = (USECASE / "setup.sql").read_text().replace("{data}", SAMPLE.as_posix())
    p = subprocess.run(
        [binary, "--no-init", "--format", "csv", f"--command={setup}{sql}"],
        capture_output=True,
        text=True,
        check=True,
    )
    return list(csv.reader(io.StringIO(p.stdout)))[1:]


def rand_index(a: list, b: list) -> float:
    """The adjusted Rand index of two labellings: 1 the same, 0 chance."""

    def pairs(c: Counter) -> int:
        return sum(math.comb(n, 2) for n in c.values())

    both, x, y = pairs(Counter(zip(a, b, strict=True))), pairs(Counter(a)), pairs(Counter(b))
    chance = x * y / math.comb(len(a), 2)
    return (both - chance) / ((x + y) / 2 - chance)


def near(got: str, want: float, places: int) -> bool:
    return abs(float(got) - want) <= 0.5000001 * 10**-places


def biased_visits(nbrs: dict, seed: int, steps: int, p: float, q: float) -> dict:
    """The exact share of visits of a node2vec walk: the chance of being at each
    (previous, current) pair, one step at a time. ``nbrs[v]`` counts edges."""
    state, total = {(None, seed): 1.0}, defaultdict(float)
    for _ in range(steps):
        nxt = defaultdict(float)
        for (t, v), pr in state.items():
            w = {
                x: n if t is None else n / p if x == t else n if x in nbrs[t] else n / q
                for x, n in nbrs[v].items()
            }
            s = sum(w.values())
            for x, wx in w.items():
                nxt[v, x] += pr * wx / s
        state = nxt
        for (_, v), pr in state.items():
            total[v] += pr / steps
    return total


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument(
        "--ursa",
        default=shutil.which("ursa") or str(USECASE.parent.parent / "target" / "release" / "ursa"),
    )
    a = ap.parse_args()
    truth = json.loads((SAMPLE / "truth.json").read_text())
    with open(SAMPLE / "truth.csv", newline="") as f:
        planted = {int(r["id"]): r for r in csv.DictReader(f)}
    nodes = {r["id"]: r for r in pq.read_table(SAMPLE / "nodes.parquet").to_pylist()}
    e = pq.read_table(SAMPLE / "edges.parquet").to_pydict()
    links = list(zip(e["src"], e["dst"], strict=True))
    link_set = set(links)
    und = nx.Graph(links)
    shelf = {i: r["category"] for i, r in nodes.items()}

    r = expected("01-catalogue")[0]
    ok = (
        int(r["products"]) == truth["products"]
        and int(r["links"]) == truth["catalogue_links"]
        and int(r["no_metadata"]) == truth["products_gone"]
    )
    report(ok, "01: products, links and discontinued products are the planted numbers")
    two_way = sum((d, s) in link_set for s, d in links) / len(links)
    ok = (
        near(r["two_way"], two_way, 4)
        and near(r["closed"], nx.transitivity(und), 4)
        and int(r["largest_component"]) == len(max(nx.connected_components(und), key=len))
        and int(r["most_links_in"]) == max(Counter(e["dst"]).values())
    )
    report(ok, "01: reciprocity, transitivity, largest component and most links in")

    # 02: the walk's order against the exact expected visits.
    nbrs: dict = defaultdict(Counter)
    for s, d in links:
        nbrs[s][d] += 1
        nbrs[d][s] += 1
    out, into = Counter(e["src"]), set(e["dst"])
    start = min(
        (r["salesrank"], i)
        for i, r in nodes.items()
        if r["salesrank"] and out[i] >= 5 and i in into
    )[1]
    listed = {d for s, d in links if s == start}
    rows = expected("02-also-bought")
    exact = biased_visits(nbrs, start, 8, 1, 1)
    order = sorted((i for i in exact if i != start and i not in listed), key=lambda i: -exact[i])
    worst = max(
        abs(int(r["visits"]) - 16000 * exact[int(r["id"])]) / math.sqrt(16000 * exact[int(r["id"])])
        for r in rows
    )
    inside = sum(int(r["id"]) in order[:15] for r in rows)
    report(
        worst < 5 and inside >= 9,
        f"02: visits within {worst:.1f} standard errors (counted as "
        f"independent) of the exact expectation; {inside} of 10 in the exact first 15",
    )
    ok = all(
        int(r["shared_neighbours"] or 0) == len(set(und[start]) & set(und[int(r["id"])]))
        for r in rows
    )
    ok &= all((r["links_here"] == "true") == ((int(r["id"]), start) in link_set) for r in rows)
    same = sum(planted[int(r["id"])]["community"] == planted[start]["community"] for r in rows)
    report(ok and same == 10, f"02: shared neighbours; {same} of 10 in the planted community")

    # 03: the scores that are not random, from scratch.
    pick: dict = {}
    for s, d in links:
        key = ((s * 7919 + d * 104729) % 1000003, d)
        if s not in pick or key < pick[s]:
            pick[s] = key
    hidden = [(s, k[1]) for s, k in pick.items() if out[s] >= 4 and (k[1], s) not in link_set]
    hidden = sorted(hidden, key=lambda h: ((h[0] * 7919) % 1000003, h[0]))[:500]
    left = [x for x in links if x not in set(hidden)]
    g = nx.Graph(left)
    pop = Counter(d for _, d in left)
    best = sorted(pop, key=lambda i: (-pop[i], i))[:100]
    found: Counter = Counter()
    for s, d in hidden:
        shared: dict = defaultdict(list)
        for m in g[s]:
            for x in g[m]:
                if x != s:
                    shared[x].append(m)
        score = {
            "two hops (shared neighbours)": {x: len(m) for x, m in shared.items()},
            "Jaccard": {x: len(m) / len(set(g[s]) | set(g[x])) for x, m in shared.items()},
            "Adamic-Adar": {
                x: sum(1 / math.log(g.degree(y)) for y in m) for x, m in shared.items()
            },
            "most linked-to": {x: pop[x] for x in best},
        }
        for method, sc in score.items():
            # Rounded: two sums of the same terms can differ in the last bit.
            top = sorted(
                (x for x in sc if x not in g[s] and x != s), key=lambda x: (-round(sc[x], 12), x)
            )[:10]
            found[method] += d in top
    rows03 = {r["method"]: r for r in expected("03-hidden-links")}
    ok = all(int(rows03[m]["found_in_first_ten"]) == n for m, n in found.items())
    report(ok, f"03: hits recomputed: {dict(found)}")

    # The biased walk itself, against its exact distribution.
    for q in (4.0, 0.25):
        got = {
            int(i): int(n)
            for i, n in ursa(
                a.ursa,
                f"""
            SELECT id, count(*) FROM random_walk(store, seeds => {start}, steps => 8,
              walks_per_node => 50000, direction => 'both', random_seed => 7,
              in_out_factor => {q}) WHERE step > 0 GROUP BY id""",
            )
        }
        want, n = biased_visits(nbrs, start, 8, 1, q), sum(got.values())
        tv = sum(abs(got.get(i, 0) / n - want.get(i, 0)) for i in set(got) | set(want)) / 2
        plain = sum(abs(exact.get(i, 0) - want.get(i, 0)) for i in set(exact) | set(want)) / 2
        report(
            tv < 0.02,
            f"node2vec walk, q={q}: {tv:.4f} from its exact shares "
            f"(the plain walk is {plain:.4f} from them)",
        )

    # 04, 05: the communities are the planted ones.
    lab = {int(i): c for i, c in ursa(a.ursa, "SELECT id, theme FROM themes")}
    linked = [i for i in lab if i in und]
    ari = rand_index([lab[i] for i in linked], [planted[i]["community"] for i in linked])
    rows04 = {r["split"]: r for r in expected("04-communities")}
    report(
        ari > 0.95 and int(rows04["Leiden, by density"]["groups"]) == truth["communities"],
        f"04: Leiden finds {rows04['Leiden, by density']['groups']} communities, "
        f"{truth['communities']} planted; adjusted Rand index {ari:.4f}",
    )
    mixed = {"Gardening", "Space Opera", "Yoga", "Civil War", "Musicals"}
    want = Counter()
    for c in {r["community"] for r in planted.values()}:
        size = Counter(shelf[i] for i, r in planted.items() if r["community"] == c and shelf[i])
        want[
            planted[next(i for i in planted if planted[i]["community"] == c)]["theme"] in mixed
        ] += max(size.values()) < 0.75 * sum(size.values())
    report(
        want[False] == 0 and want[True] == len(expected("05-across-shelves")),
        f"05: {want[True]} listed, all planted across two shelves; no single-shelf one is",
    )

    # 06, 07: from a plain count of links between shelves (each pair of products once).
    for r in expected("06-like-with-like"):
        kind = {"shelf": "category", "department": "department"}[r["kind"]]
        h = und.copy()
        nx.set_node_attributes(h, {i: n[kind] for i, n in nodes.items()}, "k")
        ok = near(r["assortativity"], nx.attribute_assortativity_coefficient(h, "k"), 4)
        ok &= near(
            r["links_inside"],
            sum(h.nodes[s]["k"] == h.nodes[d]["k"] for s, d in h.edges) / h.number_of_edges(),
            4,
        )
        report(ok, f"06: {r['kind']} assortativity and share inside, by NetworkX")
    ends, cross = Counter(), Counter()
    for s, d in und.edges:
        ends[shelf[s]] += 1
        ends[shelf[d]] += 1
        cross[frozenset((shelf[s], shelf[d]))] += 1
    tot = 2 * und.number_of_edges()
    rows = expected("07-shelf-pairs")
    ok = all(
        cross[k := frozenset((r["shelf"], r["other_shelf"]))] == int(r["links"])
        and near(r["lift"], cross[k] / tot / math.prod(ends[x] / tot for x in k), 2)
        for r in rows
    )
    report(ok, "07: links and lift recounted")
    report(
        all(float(r["lift"]) > 5 for r in rows[:5]) and all(float(r["lift"]) < 2 for r in rows[5:]),
        "07: the first five pairs are the five themes planted across two departments",
    )

    want = {i for i, r in planted.items() if r["bridge_to"]}
    got = {int(r["id"]) for r in expected("08-bridges")}
    report(got == want, f"08: the bridges found are the {len(want)} planted: {sorted(got)}")

    # 09, 10: the features file.
    feats = SAMPLE / "features.parquet"
    if feats.exists():
        f = {r["id"]: r for r in pq.read_table(feats).to_pylist()}
        und.add_nodes_from(nodes)
        core, clus = nx.core_number(und), nx.clustering(und)
        directed = nx.DiGraph()
        directed.add_nodes_from(nodes)
        directed.add_edges_from(links)
        pr, links_in = nx.pagerank(directed, max_iter=1000, tol=1e-15), Counter(e["dst"])
        ok = set(f) == set(nodes) and all(
            r["links_in"] == links_in[i]
            and r["links_out"] == out[i]
            and r["core"] == core[i]
            and abs(r["clustering"] - clus[i]) < 1e-12
            and abs(r["pagerank"] - pr[i]) < 1e-9
            for i, r in f.items()
        )
        report(
            ok,
            f"09: features.parquet, {len(f)} rows: links, PageRank, clustering, core by NetworkX",
        )
    else:
        report(False, "09: no sample/features.parquet; run run.py --size sample first")

    a_, b_ = expected("11-snapshots")
    ok = int(a_["links"]) == truth["march_links"] and int(b_["links"]) == truth["june_links"]
    ok &= int(b_["products"]) == truth["products"] - truth["products_gone"]
    ok &= int(a_["products"]) == truth["products"] - truth["products_new"]
    ok &= (int(a_["communities"]), int(b_["communities"])) == (
        truth["communities"] - 1,
        truth["communities"],
    )
    report(ok, "11: products, links and communities per snapshot are the planted numbers")
    r = expected("12-snapshot-links")[0]
    ok = [int(r[k]) for k in ("links_kept", "links_dropped", "links_new")] == [
        truth[k] for k in ("links_kept", "links_dropped", "links_new")
    ]
    report(ok, "12: links kept, dropped and new are the planted numbers")
    print(f"verify.py: {'all checks pass' if not failed else f'{failed} failed'}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
