"""Check the sample's answers against what was planted, and by other means.

``compare.py`` checks single algorithms against other engines. This checks the
whole answers in ``expected/``, which combine them: against ``truth.json``
(what ``generate.py`` planted), and against the same question worked out with
numpy and NetworkX from the Parquet files. Communities are Ursa's own labels,
exported once, so that sizes, modularity and overlaps are recomputed for them.

    python verify.py [--ursa PATH]          # needs numpy, pyarrow and networkx
"""

from __future__ import annotations

import argparse
import csv
import datetime as dt
import json
import shutil
import subprocess
import sys
import tempfile
from collections import Counter, defaultdict
from pathlib import Path

import networkx as nx
import numpy as np
import pyarrow.parquet as pq

USECASE = Path(__file__).resolve().parent.parent
SAMPLE = USECASE / "sample"
bad = []


def ok(what: str, passed: bool, detail: object = "") -> None:
    print(f"{'pass' if passed else 'FAIL'}  {what}  {detail}")
    if not passed:
        bad.append(what)


def answer(name: str) -> list[dict]:
    with open(USECASE / "expected" / f"{name}.csv", newline="") as f:
        return list(csv.DictReader(f))


def close(a: object, b: float, tol: float = 6e-5) -> bool:
    return abs(float(a) - b) <= tol


def export(ursa: str, tmp: Path) -> dict:
    """Ursa's community labels and its shuffled network, as columns."""
    sql = (USECASE / "setup.sql").read_text() + (
        USECASE / "queries/10-follow-or-engage.sql"
    ).read_text()
    sql = sql.replace("{data}", SAMPLE.as_posix()).partition("WITH both_in")[0]
    asks = {
        "cuts": "SELECT cut, id, leiden, louvain FROM algorithms(by_cut, leiden(seed => 1),"
        " louvain(seed => 1), partition => cut)",
        "now": "SELECT id, community FROM communities_now",
        "shuffled": "SELECT * FROM rewire(bsky, seed => 1)",
        "f": "SELECT id, leiden FROM leiden(window_follows, seed => 1)",
        "e": "SELECT id, leiden FROM leiden(engagement, weight => times, seed => 1)",
    }
    for k, q in asks.items():
        sql += f"COPY ({q}) TO '{(tmp / k).as_posix()}.parquet';\n"
    subprocess.run([ursa, "--no-init", f"--command={sql}"], check=True, stdout=subprocess.DEVNULL)
    return {k: pq.read_table(tmp / f"{k}.parquet").to_pydict() for k in asks}


def modularity(edges: list, label: dict) -> float:
    g = nx.MultiGraph(edges)
    groups = defaultdict(set)
    for n in g:
        groups[label[n]].add(n)
    return nx.community.modularity(g, groups.values())


def nmi(a: list, b: list) -> float:
    n = len(a)

    def entropy(c: Counter) -> float:
        return -sum(v / n * np.log(v / n) for v in c.values())

    ca, cb = Counter(a), Counter(b)
    mutual = entropy(ca) + entropy(cb) - entropy(Counter(zip(a, b, strict=True)))
    return 2 * mutual / (entropy(ca) + entropy(cb))


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--ursa", default=shutil.which("ursa") or "ursa")
    a = ap.parse_args()
    truth = json.loads((SAMPLE / "truth.json").read_text())
    e = pq.read_table(SAMPLE / "edges.parquet").to_pydict()
    edges = list(zip(e["src"], e["dst"], strict=True))
    day = dict(zip(edges, e["followed"], strict=True))
    accounts = pq.read_table(SAMPLE / "nodes.parquet")["id"].to_pylist()
    cuts = pq.read_table(SAMPLE / "cuts.parquet")["cut"].to_pylist()
    with tempfile.TemporaryDirectory() as tmp:
        got = export(a.ursa, Path(tmp))

    ok(
        "no follow repeated, none of oneself",
        len(day) == len(e["src"]) and all(s != d for s, d in edges),
    )
    planted = {
        i: name
        for name, c in truth["communities"].items()
        for i in range(c["ids"][0], c["ids"][1] + 1)
    }
    g = nx.DiGraph(edges)

    # 01, 03: every cut on its own
    labels: dict = {m: defaultdict(dict) for m in ("leiden", "louvain")}
    for i, c in enumerate(got["cuts"]["cut"]):
        for m in labels:
            labels[m][c][got["cuts"]["id"][i]] = got["cuts"][m][i]
    for r in answer("01-growth"):
        kept = [p for p in edges if day[p] < dt.date.fromisoformat(r["cut"])]
        h = nx.DiGraph(kept)
        want = (len(h), len(kept), nx.overall_reciprocity(h))
        same = (int(r["accounts"]), int(r["follows"])) == want[:2] and close(r["returned"], want[2])
        ok(f"01 at {r['cut']}", same, want)
    for r in answer("03-leiden-or-louvain"):
        c = dt.date.fromisoformat(r["cut"])
        lab = labels[r["method"]][c]
        kept = [p for p in edges if day[p] < c]
        inside = sum(lab[s] == lab[d] for s, d in kept) / len(kept)
        q, sizes = modularity(kept, lab), Counter(lab.values())
        same = close(r["modularity"], q) and close(r["follows_inside"], inside)
        same &= int(r["communities"]) == len(sizes) and int(r["largest"]) == max(sizes.values())
        ok(f"03 {r['method']} at {c}", same, f"modularity {q:.4f}")

    # 02: the planted communities, when they were planted
    number: dict = {}
    for c in cuts:
        lab, first = labels["leiden"][c], {}
        sizes = Counter(lab.values())
        for i in sorted(lab):
            first.setdefault(lab[i], i)
        order = sorted(sizes, key=lambda x: (-sizes[x], first[x]))
        number[c] = {x: k + 1 for k, x in enumerate(order) if sizes[x] * 100 >= len(lab)}
    rows = answer("02-communities-by-cut")
    for c, before in zip(cuts, [None, *cuts], strict=False):
        mine = [r for r in rows if r["cut"] == str(c)]
        placed = {i: number[c][x] for i, x in labels["leiden"][c].items() if x in number[c]}
        old = (
            {
                i: number[before][x]
                for i, x in labels["leiden"][before].items()
                if x in number[before]
            }
            if before
            else {}
        )
        sizes = Counter(placed.values())
        both = Counter((k, old[i]) for i, k in placed.items() if i in old)
        good = {int(r["community"]): int(r["accounts"]) for r in mine} == dict(sizes)
        for r in mine:
            k = int(r["community"])
            good &= int(r["already_there"]) == sum(n for (x, _), n in both.items() if x == k)
            came = min((-n, o) for (x, o), n in both.items() if x == k)[1] if before else None
            went = before and min((-n, x) for (x, o), n in both.items() if o == came)[1] == k
            good &= r["status"] == ("first cut" if not before else "continues" if went else "new")
            good &= r["earlier_community"] == (str(came) if went else "")
        ok(f"02 at {c}", good, f"{len(mine)} communities")
    for name, c in truth["communities"].items():
        members = [i for i, x in planted.items() if x == name]
        start = dt.date.fromisoformat(c["from"])
        where = next(k for k in cuts if k > start)
        lab = labels["leiden"][where]
        # the community most of the planted one is in, and its share of it
        label, n = Counter(lab[i] for i in members if i in lab).most_common(1)[0]
        row = next(
            r
            for r in rows
            if r["cut"] == str(where) and int(r["community"]) == number[where][label]
        )
        want = "first cut" if where == cuts[0] else "new"
        share = n / sum(i in lab for i in members)
        if where == cuts[0]:  # the network is still thin there: look at the last cut
            lab = labels["leiden"][cuts[-1]]
            share = Counter(lab[i] for i in members).most_common(1)[0][1] / len(members)
        ok(
            f"02 planted {name} is '{want}' at {where}",
            row["status"] == want and share > 0.95,
            f"{share:.3f} of it",
        )

    # 04: the last row, from all five at once (compare.py checks the others)
    into = Counter(d for _, d in edges)
    ranked, n = sorted(accounts, key=lambda i: (-into[i], i)), len(accounts)
    five = {ranked[p - 1] for p in (1, 1 + n // 1000, 1 + n // 100, 1 + n // 10, n // 2)}
    d = nx.multi_source_dijkstra_path_length(g.reverse(), five, cutoff=3, weight=None)
    want = [sum(0 < x <= k for x in d.values()) for k in (1, 2, 3)]
    last = answer("04-reach")[-1]
    ok("04 all five together", [int(last[f"within_{k}"]) for k in (1, 2, 3)] == want, want)

    # 05, 06
    back = {p for p in edges if (p[1], p[0]) in day}
    r = answer("05-returned-follows")[0]
    ok(
        "05",
        int(r["returned_follows"]) == len(back) == 2 * int(r["mutual_pairs"])
        and int(r["one_way_pairs"]) == len(edges) - len(back),
        f"{len(back)} returned",
    )
    out, mutual = Counter(s for s, _ in edges), Counter(s for s, _ in back)
    bands = (("0", 0, 1), ("1 to 9", 1, 10), ("10 to 99", 10, 100), ("100 to 999", 100, 1000))
    for r, (name, lo, hi) in zip(answer("06-who-follows-back"), bands, strict=True):
        who = [i for i in accounts if lo <= into[i] < hi]
        makes, has, m = (sum(x[i] for i in who) for x in (out, into, mutual))
        same = r["followers"] == name and int(r["accounts"]) == len(who)
        same &= int(r["follows_made"]) == makes and int(r["follows_received"]) == has
        same &= close(r["gets_back"], m / makes) and (has == 0 or close(r["gives_back"], m / has))
        ok(f"06 {name}", same, len(who))

    # 07: the shuffled network keeps every degree, and has NetworkX's census
    shuffled = nx.DiGraph(zip(got["shuffled"]["src"], got["shuffled"]["dst"], strict=True))
    shuffled.add_nodes_from(accounts)
    same = all(
        shuffled.in_degree(i) == into[i] and shuffled.out_degree(i) == out[i] for i in accounts
    )
    ok("07 the shuffled network keeps the degrees", same and len(shuffled.edges) == len(edges))
    real, chance = nx.triadic_census(g), nx.triadic_census(shuffled)
    same = all(
        int(r["triads"]) == real[r["triad"]] and int(r["by_chance"]) == chance[r["triad"]]
        for r in answer("07-triads")
    )
    ok("07 both censuses", same)

    # 08: the five planted bridges come first, between their two communities
    now = dict(zip(got["now"]["id"], got["now"]["community"], strict=True))
    name_of = {
        k: Counter(planted.get(i) for i, x in now.items() if x == k).most_common(1)[0][0]
        for k in set(now.values())
    }
    rows = answer("08-bridges")
    found = {
        r["id"]: {name_of[int(r["community"])], name_of[int(r["most_ties_with"])]} for r in rows[:5]
    }
    ok("08 the planted bridges", found == {i: set(p) for i, p in truth["bridges"].items()})
    same = True
    for r in rows:
        i = int(r["id"])
        ties = [d for s, d in edges if s == i] + [s for s, d in edges if d == i]
        away = sum(now[t] != now[i] for t in ties)
        same &= int(r["ties"]) == len(ties) and close(r["share_outside"], away / len(ties), 6e-4)
    ok("08 ties and shares", same)

    # 09: the planted clique, and nothing else
    lo, hi = truth["clique"]
    clique = set(range(lo, hi + 1))
    u = nx.Graph(edges)
    core = set(nx.k_core(u))
    truss = nx.k_truss(u, 20)
    ok("09 the planted clique", core == clique == {n for n in truss if truss.degree(n)})
    ok(
        "09 the answers",
        [(r["k"], r["accounts"], r["density"], r["returned"]) for r in answer("09-dense-core")]
        == [("19", "20", "1.0", "1.0"), ("20", "20", "1.0", "1.0")],
    )

    # 10, 11: follows find the three groups, engagement splits the first
    f, en = (dict(zip(got[k]["id"], got[k]["leiden"], strict=True)) for k in "fe")
    for kind, lab in (("follow", f), ("engagement", en)):
        groups = truth["interactions"][f"{kind}_groups"]
        tops = [Counter(lab[i] for i in ids).most_common(1)[0] for ids in groups.values()]
        share = sum(n for _, n in tops) / len(lab)
        ok(
            f"10 the planted {kind} groups",
            len({x for x, _ in tops}) == len(groups) and share > 0.97,
            f"{share:.3f}",
        )
    both_in = sorted(f.keys() & en.keys())
    want = nmi([f[i] for i in both_in], [en[i] for i in both_in])
    ok(
        "10 alike",
        all(close(r["alike"], want) for r in answer("10-follow-or-engage")),
        f"{want:.4f}",
    )
    t = pq.read_table(SAMPLE / "interactions.parquet").to_pydict()
    rows = [(k, s, d) for k, s, d in zip(t["kind"], t["src"], t["dst"], strict=True) if s != d]
    followed = {(s, d) for k, s, d in rows if k == "follow"}
    for r in answer("11-engagement-kinds"):
        events = [(s, d) for k, s, d in rows if k == r["kind"]]
        pairs = set(events)
        also = len(pairs & followed) / len(pairs)
        placed = [(s, d) for s, d in pairs if s in f and d in f]
        inside = sum(f[s] == f[d] for s, d in placed) / len(placed)
        same = int(r["events"]) == len(events) and int(r["pairs"]) == len(pairs)
        same &= close(r["also_followed"], also) and close(r["same_follow_community"], inside)
        ok(f"11 {r['kind']}", same)

    print(f"{len(bad)} failed" if bad else "all checks pass")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
