"""Check ``expected/`` against the planted truth and against answers worked out
here in plain Python and NetworkX, without Ursa.

The sample is generated, so some answers were known before any query ran
(``sample/truth.json``). The rest are recomputed from the Parquet files with
other code. The two random questions are repeated here with Python's own draws
and must agree within four standard errors. Ursa itself is asked only for what
``expected/`` does not keep (Leiden's labels, the ten people the simulation
chose) and for the planted cases and small graphs whose answer is known. Prints
one line per check and exits 1 if one fails.

    /tmp/cmp/bin/python usecases/email/compare/verify.py [--ursa PATH]

Needs pyarrow and networkx (with numpy and scipy).
"""

from __future__ import annotations

import argparse
import csv
import hashlib
import io
import json
import math
import random
import shutil
import statistics as st
import subprocess
import sys
from bisect import bisect_left
from collections import Counter, defaultdict
from itertools import pairwise
from pathlib import Path

import networkx as nx
import pyarrow.parquet as pq
from compare import RUNS, earliest

USECASE = Path(__file__).resolve().parent.parent
SAMPLE = USECASE / "sample"
DAY = 86400
failed = 0


def report(ok: bool, what: str) -> None:
    global failed
    failed += not ok
    print(f"{'ok  ' if ok else 'FAIL'} {what}", flush=True)


def expected(name: str) -> list[dict]:
    with open(USECASE / "expected" / f"{name}.csv", newline="") as f:
        return list(csv.DictReader(f))


def near(shown: str, value: float) -> bool:
    """``shown`` is ``value``, rounded to as many places as it shows."""
    if shown == "" or value is None:
        return shown == "" and value is None
    places = len(shown.partition(".")[2]) if "." in shown else 0
    return abs(float(shown) - value) <= 0.5000001 * 10**-places + 1e-12


def same(name: str, want: list[list], columns: list[str] | None = None) -> None:
    """Every row of ``expected/name.csv``, in order, against ``want``."""
    rows = expected(name)
    columns = columns or list(rows[0])
    bad = [
        (r[c], w)
        for row, wanted in zip(rows, want, strict=False)
        for r, c, w in ((row, c, w) for c, w in zip(columns, wanted, strict=True))
        if not (r[c] == w if isinstance(w, str) else near(r[c], w))
    ]
    ok = not bad and len(rows) == len(want)
    report(ok, f"{name}: {len(rows)} rows, columns {', '.join(columns)} {bad[:3] or ''}")


def ursa_rows(binary: str, sql: str, setup: bool = True) -> list[list[str]]:
    before = (USECASE / "setup.sql").read_text().replace("{data}", SAMPLE.as_posix())
    p = subprocess.run(
        [binary, "--no-init", "--format", "csv", f"--command={before if setup else ''}{sql}"],
        capture_output=True,
        text=True,
        check=True,
    )
    return list(csv.reader(io.StringIO(p.stdout)))[1:]


def steps_from(out: dict, source: int) -> dict[int, int]:
    seen, ring = {source: 0}, [source]
    while ring:
        ring = [v for v in dict.fromkeys(b for a in ring for b in out[a]) if v not in seen]
        seen |= dict.fromkeys(ring, max(seen.values()) + 1)
    return seen


def hops_of(groups: list, source: int, heard: dict[int, int]) -> dict[int, int]:
    """Fewest emails on a chain that reaches everyone on it at their earliest."""
    use = defaultdict(set)
    for second, emails in groups:
        for a, b in emails:
            if heard.get(b) == second and (a == source or heard.get(a, math.inf) <= second):
                use[a].add(b)
    return steps_from(use, source)


def rewired(edges: list, rng: random.Random, directed: bool) -> list:
    """Double edge swaps, ten tried per edge."""
    es, have = list(edges), set(edges)
    for _ in range(10 * len(es)):
        i, j = rng.randrange(len(es)), rng.randrange(len(es))
        (a, b), (c, d) = es[i], es[j]
        if not directed and rng.random() < 0.5:
            c, d = d, c
        x, y = (a, d), (c, b)
        if not directed:
            x, y = tuple(sorted(x)), tuple(sorted(y))
        if i == j or a == d or c == b or x in have or y in have or x == y:
            continue
        have -= {es[i], es[j]}
        have |= {x, y}
        es[i], es[j] = x, y
    return es


def cascade(out: dict, seeds: list[int], p: float, rng: random.Random) -> list[int]:
    sizes = []
    for _ in range(RUNS):
        told, new = set(seeds), list(seeds)
        while new:
            new = list({v for u in new for v in out[u] if rng.random() < p} - told)
            told |= set(new)
        sizes.append(len(told))
    return sizes


def ranks(scores: dict[int, float]) -> dict[int, float]:
    """1 is the highest; ties share their mean rank. Scores equal to 9 digits tie."""
    by = defaultdict(list)
    for i, s in scores.items():
        by[float(f"{s:.9g}")].append(i)
    out, at = {}, 1
    for s in sorted(by, reverse=True):
        out |= dict.fromkeys(by[s], at + (len(by[s]) - 1) / 2)
        at += len(by[s])
    return out


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--ursa", default=shutil.which("ursa") or "ursa")
    a = ap.parse_args()
    truth = json.loads((SAMPLE / "truth.json").read_text())

    def read(name: str) -> list[tuple]:
        columns = pq.read_table(SAMPLE / f"{name}.parquet").to_pydict().values()
        return list(zip(*columns, strict=True))

    dept = dict(read("nodes"))
    links = [(u, v) for u, v in read("edges") if u != v]
    timed, inside = read("timed"), read("inside")

    g = nx.DiGraph()
    g.add_nodes_from((i, {"d": d}) for i, d in dept.items())
    g.add_edges_from(links)
    und = nx.Graph(g)  # neighbours, without directions
    near_by = {i: set(und[i]) for i in dept}
    out = {i: sorted(g.successors(i)) for i in dept}

    # 01, against the plan the generator wrote and a recount
    seconds = sorted(t for *_, t in timed)
    quiet, before = max((b - a, a) for a, b in pairwise(seconds))
    want = {
        "departments": truth["departments"],
        "links: one member ever emailed another": truth["static_links"] - truth["self_emails"],
        "members": truth["people"],
        "members in the largest connected group": max(map(len, nx.connected_components(und))),
        "members with no email to or from a colleague": sum(not n for n in near_by.values()),
        "timed network: day the longest silence starts": before // DAY,
        "timed network: days from first email to last": (seconds[-1] - seconds[0]) // DAY,
        "timed network: days of the longest silence": quiet // DAY,
        "timed network: emails after the longest silence": sum(t > before for t in seconds),
        "timed network: emails sent in the same second as another": sum(
            n for n in Counter(seconds).values() if n > 1
        ),
        "timed network: emails, one a recipient": truth["timed_emails"],
        "timed network: links": len({(u, v) for u, v, _ in timed}),
        "timed network: people": truth["timed_people"],
    }
    same("01-shape", [[k, v] for k, v in sorted(want.items())])

    # 02 and 03: who writes to whom
    m = len(links)
    mix = Counter((dept[u], dept[v]) for u, v in links)
    row, col = Counter(dept[u] for u, _ in links), Counter(dept[v] for _, v in links)
    kept = sum(n for (x, y), n in mix.items() if x == y)
    chance = sum(row[d] * col[d] for d in row) / m**2
    same("02-like-with-like", [[kept, m, kept / m, chance, (kept / m - chance) / (1 - chance)]])
    size = Counter(dept.values())
    two = 2 * und.number_of_edges()  # each linked pair once, whoever wrote; two ends
    ends = Counter(d for u, v in und.edges for d in (dept[u], dept[v]))
    pairs = Counter(tuple(sorted((dept[u], dept[v]))) for u, v in und.edges)
    over = {
        (x, y): (n / two) / (ends[x] * ends[y] / two**2)
        for (x, y), n in pairs.items()
        if x != y and n >= 20
    }
    same(
        "03-department-pairs",
        [
            [x, y, size[x], size[y], pairs[x, y], over[x, y]]
            for x, y in sorted(over, key=lambda p: (-over[p], p))
        ][:10],
    )

    # 04 and 05: brokers, by NetworkX
    linked = sorted(i for i in dept if near_by[i])
    tie = nx.Graph()
    tie.add_edges_from((u, v, {"w": 1 + g.has_edge(v, u)}) for u, v in links)
    con = {i: v for i, v in nx.constraint(g).items() if v == v}
    eff = nx.effective_size(tie, nodes=tie, weight="w")
    bet = nx.betweenness_centrality(g, normalized=False)
    deg = dict(g.degree())
    order = sorted(con, key=lambda i: (float(f"{con[i]:.9g}"), i))
    rank_of = lambda s, i: 1 + sum(s[j] > s[i] + 1e-9 for j in linked)  # noqa: E731
    same(
        "04-brokers",
        [
            [
                k,
                i,
                con[i],
                eff[i],
                eff[i] / len(near_by[i]),
                deg[i],
                len({dept[j] for j in near_by[i]}),
                bet[i],
                rank_of(bet, i),
                rank_of(deg, i),
            ]
            for k, i in enumerate(order[:10], 1)
        ],
    )
    report(
        set(order[:3]) == set(truth["brokers"]),
        "04-brokers: the first three are the planted brokers",
    )
    measures = {
        "constraint": {i: -con[i] for i in linked},
        "effective size": eff,
        "links": deg,
        "betweenness": bet,
    }
    r = {k: ranks({i: s[i] for i in linked}) for k, s in measures.items()}
    top = {k: set(sorted(linked, key=lambda i: (r[k][i], i))[:50]) for k in r}
    rows = [
        [
            k,
            st.correlation([r[k][i] for i in linked], [r["betweenness"][i] for i in linked]),
            len(top[k] & top["betweenness"]),
        ]
        for k in ("constraint", "effective size", "links")
    ]
    same("05-broker-agreement", sorted(rows, key=lambda x: (-round(x[1], 3), x[0])))

    # 06: every open chain
    roles: dict[str, Counter] = defaultdict(Counter)
    for u, b in links:
        for v in out[b]:
            if v == u or g.has_edge(u, v):
                continue
            x, y, z = dept[u], dept[b], dept[v]
            roles[
                "coordinator"
                if x == y == z
                else "consultant"
                if x == z
                else "gatekeeper"
                if y == z
                else "representative"
                if x == y
                else "liaison"
            ][b] += 1
    total = sum(sum(c.values()) for c in roles.values())
    got = {e["role"].split(":")[0]: e for e in expected("06-broker-roles")}
    ok = set(got) == set(roles)
    for k, c in roles.items():
        most = max(c.values())
        who = min(b for b in c if c[b] == most)
        n = sum(c.values())
        ok &= [int(got[k][x]) for x in ("open_chains", "people", "most_by_one", "who")] == [
            n,
            len(c),
            most,
            who,
        ]
        ok &= near(got[k]["share"], n / total)
    report(ok, f"06-broker-roles: {total} open chains counted one by one")

    # 07 and 08: shapes, and 20 copies rewired here
    def shapes(d: nx.DiGraph) -> dict[str, float]:
        c = nx.triadic_census(d)
        return {
            "cycles of three": c["030C"] + c["120C"] + c["210"] + 2 * c["300"],
            "feed-forward triangles": c["030T"]
            + 2 * (c["120U"] + c["120D"])
            + c["120C"]
            + 3 * c["210"]
            + 6 * c["300"],
            "links that are answered": nx.overall_reciprocity(d),
        } | c

    real = shapes(g) | {"triples that close into a triangle": nx.transitivity(und)}
    rng, copies = random.Random(11), []
    for _ in range(20):
        d, u = (
            nx.DiGraph(rewired(links, rng, True)),
            nx.Graph(rewired(sorted({tuple(sorted(e)) for e in links}), rng, False)),
        )
        copies.append(shapes(d) | {"triples that close into a triangle": nx.transitivity(u)})
    worst = 0.0
    for name, key in (("07-conversation", "measure"), ("08-triples", "triad")):
        rows, ok = expected(name), True
        for e in rows:
            mine = [c[e[key]] for c in copies]
            error = max(st.stdev(mine), 0.05 * st.mean(mine) + 0.01) * math.sqrt(2 / 20)
            worst = max(worst, abs(st.mean(mine) - float(e["chance_mean"])) / error)
            ok &= near(e["office"], real[e[key]])
        report(ok, f"{name}: the office's own numbers, by NetworkX's census")
    report(
        worst <= 4, f"07, 08: chance, against 20 copies rewired here: {worst:.1f} standard errors"
    )

    # 09 to 12: news in time, one pass over the emails for each person
    def by_second(rows: list, start: float = 0) -> list:
        by = defaultdict(list)
        for u, v, t in rows:
            if t >= start:
                by[t].append((u, v))
        return sorted(by.items())

    people = sorted({n for u, v, _ in timed for n in (u, v)})
    to = defaultdict(list)
    for u, v in sorted({(u, v) for u, v, _ in timed}):
        to[u].append(v)
    best = max(people, key=lambda i: (len(to[i]), -i))
    static = {s: steps_from(to, s) for s in people}
    rows = []
    for told in (0.0, 0.25, 0.5, 0.75, 0.95):
        # the share of the other emails sent before this second
        start = next(t for t in seconds if bisect_left(seconds, t) / (len(seconds) - 1) >= told)
        groups = by_second(timed, start)
        heard = earliest(groups, best)
        hops = hops_of(groups, best, heard)
        days = sorted((t - start) / DAY for t in heard.values())
        at = lambda share: days[math.ceil(share * len(days) - 1e-9) - 1]  # noqa: B023, E731
        rows.append(
            [
                told,
                start / DAY,
                len(static[best]) - 1,
                len(days),
                at(0.5),
                at(0.9),
                days[-1],
                max(static[best].values()),
                max(hops.values()),
                st.mean(hops[v] for v in heard),
            ]
        )
    same("09-news-from-one", rows)

    groups = by_second(timed)
    news = {s: earliest(groups, s) for s in people}
    hops = {s: hops_of(groups, s, news[s]) for s in people}
    first = {}
    for t, emails in groups:
        for _, v in emails:
            first.setdefault(v, t)
    by_links = [n for s in people for n in static[s].values() if n]
    days = [t / DAY for s in people for t in news[s].values()]
    steps = [hops[s][v] for s in people for v in news[s]]
    after = [(t - first[v]) / DAY for s in people for v, t in news[s].items()]
    same(
        "10-news-from-anyone",
        [
            [
                len(by_links),
                len(days),
                len(days) / len(by_links),
                st.mean(by_links),
                st.mean(steps),
                max(by_links),
                max(steps),
                sum(d <= 30 for d in days) / len(by_links),
                st.median(days),
                max(days),
                st.median(after),
            ]
        ],
    )
    sent = defaultdict(list)
    for u, _, t in timed:
        sent[u].append(t / DAY)
    share = {
        s: len(news[s]) / (len(static[s]) - 1) for s in people if len(static[s]) > 1 and news[s]
    }
    same(
        "11-cut-off-by-time",
        [
            [
                s,
                len(static[s]) - 1,
                len(news[s]),
                share[s],
                len(sent[s]),
                min(sent[s]),
                max(sent[s]),
            ]
            for s in sorted(share, key=lambda s: (round(share[s], 4), s))[:10]
        ],
    )
    ids = truth["relay_timed_ids"]
    e = expected("11-cut-off-by-time")[0]
    report(
        (int(e["id"]), int(e["by_links"]), int(e["in_time"]))
        == (ids["A"], truth["relay_reached_static"], truth["relay_reached_in_time"]),
        "11-cut-off-by-time: the first is the planted relay, 3 by links and 1 in time",
    )
    last = expected("12-the-last-to-hear")
    slowest = max(news[best].values())
    final = [v for v, t in news[best].items() if t == slowest]
    ok = near(last[-1]["day"], slowest / DAY) and len(last) in {hops[best][v] for v in final}
    ok &= int(last[0]["steps_by_links"]) in {static[best][v] for v in final}
    whole = [float(x["day"]) for x in last]
    report(
        ok and whole == sorted(whole),
        "12-the-last-to-hear: the day, the steps, and never back in time",
    )

    # 13: the same spreads, drawn here
    def first_ten(score: dict[int, float]) -> list[int]:
        return sorted(score, key=lambda i: (-float(f"{score[i]:.9g}"), i))[:10]

    picks = {
        "lowest constraint": [first_ten({i: -v for i, v in con.items()})],
        "highest betweenness": [first_ten(bet)],
        "write to the most people": [first_ten({i: len(out[i]) for i in dept})],
        "elected apart (VoteRank)": [nx.voterank(g, 10)],
        "chosen by simulation at 1%": [
            [
                int(x)
                for (x,) in ursa_rows(
                    a.ursa,
                    "SELECT id FROM"
                    " influence_maximization(office, k => 10, probability => 0.01,"
                    " runs => 2000, seed => 1)",
                )
            ]
        ],
        "drawn at random": [
            sorted(dept, key=lambda i: hashlib.md5(f"{d} {i}".encode()).hexdigest())[:10]
            for d in range(1, 21)
        ],
    }
    rng, worst = random.Random(12), 0.0
    for e in expected("13-who-to-tell-first"):
        sizes = [cascade(out, ten, float(e["chance"]), rng) for ten in picks[e["told"]]]
        mean, sd = st.mean(map(st.mean, sizes)), st.mean(map(st.stdev, sizes))
        # Ursa's draws are the same for every ten, so its mean over tens has one ten's error
        error = math.hypot(sd * math.sqrt(2 / RUNS), 0.05 / math.sqrt(3))
        worst = max(worst, abs(mean - float(e["people_reached"])) / error)
        ok = abs(sd - float(e["sd_between_runs"])) <= 0.12 * sd + 0.05
        if not ok:
            report(False, f"13-who-to-tell-first: {e['told']} at {e['chance']}: sd {sd:.2f}")
    report(
        worst <= 4, f"13-who-to-tell-first: twelve spreads drawn here, {worst:.1f} standard errors"
    )

    # 14, and small graphs whose spread is known exactly
    reach = len(nx.descendants(g, nx.voterank(g, 1)[0])) + 1
    same("14-spread-control", [[reach, reach, 0, 0, 1]])
    small = (
        "CREATE VIEW n AS SELECT value AS id FROM range(1, 8);"
        "CREATE VIEW e AS SELECT * FROM (VALUES (1,2),(2,3),(3,4),(4,2),(2,2),(1,2),(5,1)) t(s,d);"
        "CREATE PROPERTY GRAPH g VERTEX TABLES (n KEY (id)) EDGE TABLES (e SOURCE KEY (s)"
        " REFERENCES n (id) DESTINATION KEY (d) REFERENCES n (id));"
    )
    got = ursa_rows(
        a.ursa,
        small + "SELECT id, reached_share, mean_step FROM cascade(g, seeds => 1,"
        " probability => 1.0, runs => 50, seed => 1) ORDER BY id",
        False,
    )
    want = [
        ["1", "1.0", "0.0"],
        ["2", "1.0", "1.0"],
        ["3", "1.0", "2.0"],
        ["4", "1.0", "3.0"],
        ["5", "0.0", ""],
        ["6", "0.0", ""],
        ["7", "0.0", ""],
    ]
    report(got == want, "small graph, certain: exactly the four who can be reached, at their steps")
    # half a chance a link, two links from 1 to 2: 1 + 3/4 (1 + 1/2 (1 + 1/2))
    mean, sd = map(
        float,
        ursa_rows(
            a.ursa,
            small + "SELECT mean_size, stddev_size FROM cascade_size("
            "g, seeds => 1, probability => 0.5, runs => 100000, seed => 1)",
            False,
        )[0],
    )
    z = abs(mean - 2.3125) / (sd / math.sqrt(100000))
    report(
        z <= 4,
        f"small graph, one in two: mean size {mean:.4f}, exactly 2.3125 ({z:.1f} standard errors)",
    )

    # 15 and 16: groups, from Ursa's labels
    def columns(grp: dict[int, str]) -> list[float]:
        both = Counter((grp[i], dept[i]) for i in linked)
        gs, ds = Counter(grp[i] for i in linked), Counter(dept[i] for i in linked)
        two = lambda c: sum(math.comb(n, 2) for n in c.values())  # noqa: E731
        by_chance = two(gs) * two(ds) / math.comb(len(linked), 2)
        w = nx.Graph()
        w.add_edges_from((u, v, {"weight": 1 + g.has_edge(v, u)}) for u, v in links)
        sets = [{i for i in linked if grp[i] == k} for k in gs]
        return [
            len(gs),
            nx.community.modularity(w, sets),
            sum(grp[u] == grp[v] for u, v in links) / m,
            (two(both) - by_chance) / ((two(gs) + two(ds)) / 2 - by_chance),
            sum(max(n for (k, _), n in both.items() if k == x) for x in gs) / len(linked),
        ]

    calls = {
        "Leiden": "leiden(office, seed => 1)",
        "Louvain": "louvain(office, seed => 1)",
        "Leiden, resolution 3": "leiden(office, resolution => 3.0, seed => 1)",
    }
    labels = {
        k: {int(i): c for i, c in ursa_rows(a.ursa, f"SELECT * FROM {v}")} for k, v in calls.items()
    }
    labels["the departments"] = {i: str(d) for i, d in dept.items()}
    same("15-communities", [[k, *columns(labels[k])] for k in sorted(labels)])
    fine, rows = labels["Leiden, resolution 3"], []
    big = Counter(fine[i] for i in linked)
    for d in sorted(size):
        mine = Counter(fine[i] for i in linked if dept[i] == d)
        n, k = max((n, -big[k], k) for k, n in mine.items())[::2]
        rows.append(
            [d, sum(mine.values()), len(mine), n, n / sum(mine.values()), big[k], n / big[k]]
        )
    same("16-departments-found", sorted(rows, key=lambda x: (-x[1], x[0]))[:12])

    # 17: each department's own emails
    rows = []
    for k in range(1, 5):
        own = [(u, v, t) for d, u, v, t in inside if d == k]
        d = nx.DiGraph((u, v) for u, v, _ in own)
        groups = by_second(own)
        pairs_ = sum(len(nx.descendants(d, s)) for s in d)
        times = [t / DAY for s in d for t in earliest(groups, s).values()]
        rows.append(
            [
                k,
                len(d),
                len(own),
                nx.overall_reciprocity(d),
                nx.transitivity(nx.Graph(d)),
                pairs_,
                len(times) / pairs_,
                sum(t <= 30 for t in times) / pairs_,
                st.median(times),
            ]
        )
    same("17-inside-departments", rows)

    # The planted order of emails
    def reach(who: int) -> set[int]:
        sql = f"SELECT id FROM temporal_reach(post, seeds => {who}, time => second) WHERE hops > 0"
        return {int(i) for (i,) in ursa_rows(a.ursa, sql)}

    by_link = {
        int(i)
        for (i,) in ursa_rows(
            a.ursa, f"SELECT id FROM distances(post, source => {ids['A']}) WHERE hops > 0"
        )
    }
    report(
        by_link == {ids["B"], ids["C"], ids["D"]}, "planted relay: by links A leads to B, C and D"
    )
    report(reach(ids["A"]) == {ids["B"]}, "planted relay: in time A reaches only B")
    t = truth["tie_timed_ids"]
    report(
        reach(t["P"]) == {t["Q"], t["R"]}, "planted tie: P reaches R through Q in the same second"
    )
    strict = ursa_rows(
        a.ursa,
        f"SELECT step FROM earliest_arrival(post, source => {t['P']},"
        f" target => {t['R']}, time => second, min_transfer => 1)",
    )
    report(strict == [], "planted tie: and not if passing it on takes a second")
    print(f"{failed} failed")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
