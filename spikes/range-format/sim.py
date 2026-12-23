"""Simulate range reads of a paged .ursa layout (URSA-135, URSA-136).

This is a paper prototype: it lays a graph out the way design/range-format.md
describes, without writing the bytes, and replays typical queries against a
reader that counts HTTP round trips, requests and bytes. It answers "how many
round trips and how many bytes", which is what the spec's choices (page size,
node order, what goes in the hot index) turn on, before any Rust is written.

The graph is synthetic (see `gen_graph`): a degree-corrected stochastic block
model with heavy-tailed out-degrees, heavy-tailed popularity and community
structure, and node ids in random order, standing in for a Bluesky sample.

Usage::

    python3 sim.py [--nodes 1000000] [--degree 32] [--mu 0.4] [--seed 7] [--out results.json]
"""

from __future__ import annotations

import argparse
import json
import math
import time

import numpy as np

KIB = 1024
KEY_PAGE = 32 * KIB  # key index pages: (key i64, node u32) sorted by key


# --------------------------------------------------------------------------- graph


def gen_graph(n: int, mean_deg: float, mu: float, rng: np.random.Generator):
    """A directed DC-SBM: returns (src, dst) as int64 arrays of original node ids.

    Communities have Pareto sizes. Each node's out-degree is lognormal (mean
    `mean_deg`, long tail), and its popularity (chance of being followed) is
    Pareto(1.1). An edge stays in its source's community with chance 1 - mu,
    else picks a target from the whole graph; either way by popularity. The
    ids are then shuffled, so the given order carries no locality.
    """
    n_comm = max(8, n // 500)
    sizes = rng.pareto(1.5, n_comm) + 1.0
    sizes = np.maximum(2, np.round(sizes / sizes.sum() * n)).astype(np.int64)
    sizes[-1] += n - sizes.sum()
    if sizes[-1] < 2:
        sizes = np.maximum(2, sizes)
        n = int(sizes.sum())
    comm = np.repeat(np.arange(n_comm), sizes)  # nodes 0..n-1 grouped by community
    starts = np.concatenate([[0], np.cumsum(sizes)])

    sigma = 1.3
    out_deg = rng.lognormal(math.log(mean_deg) - sigma**2 / 2, sigma, n)
    out_deg = np.minimum(np.round(out_deg), n // 4).astype(np.int64)
    pop = rng.pareto(1.1, n) + 1.0
    pop = np.minimum(pop, pop.max())

    src = np.repeat(np.arange(n), out_deg)
    m = src.size
    cum = np.cumsum(pop)
    cum0 = np.concatenate([[0.0], cum])
    local = rng.random(m) >= mu
    dst = np.empty(m, dtype=np.int64)
    # global targets
    g = ~local
    dst[g] = np.searchsorted(cum, rng.random(g.sum()) * cum[-1], side="right")
    # in-community targets, by popularity within the community
    c = comm[src[local]]
    lo = cum0[starts[c]]
    hi = cum0[starts[c + 1]]
    dst[local] = np.searchsorted(cum, lo + rng.random(local.sum()) * (hi - lo), side="right")
    np.minimum(dst, n - 1, out=dst)

    keep = src != dst
    src, dst = src[keep], dst[keep]
    key = np.unique(src * n + dst)
    src, dst = key // n, key % n

    perm = rng.permutation(n)  # original ids carry no locality
    return n, perm[src], perm[dst]


# --------------------------------------------------------------------------- orders


def csr(n, src, dst):
    o = np.argsort(src, kind="stable")
    off = np.zeros(n + 1, dtype=np.int64)
    cnt = np.bincount(src, minlength=n)
    off[1:] = np.cumsum(cnt)
    return off, dst[o]


def label_propagation(n, src, dst, rng, iters=8):
    """Community labels by label propagation on the undirected graph.

    Each round half the nodes, at random, take the label most common among
    their neighbours (ties broken at random), which keeps synchronous LP from
    oscillating. A stand-in for the parallel community-based orders (Rabbit
    order, Louvain-then-sort) a real writer would use.
    """
    u = np.concatenate([src, dst])
    v = np.concatenate([dst, src])
    label = np.arange(n, dtype=np.int64)
    for _ in range(iters):
        k = u * n + label[v]
        keys, counts = np.unique(k, return_counts=True)
        node = keys // n
        lab = keys % n
        noise = rng.random(counts.size)
        o = np.lexsort((noise, counts, node))
        node, lab = node[o], lab[o]
        last = np.ones(node.size, dtype=bool)
        last[:-1] = node[1:] != node[:-1]
        best = label.copy()
        best[node[last]] = lab[last]
        upd = rng.random(n) < 0.5
        label = np.where(upd, best, label)
    return label


def make_orders(n, src, dst, rng):
    """Each order maps original id -> new node number (a permutation)."""
    indeg = np.bincount(dst, minlength=n)
    orders = {}
    orders["given"] = np.arange(n)

    rank = np.argsort(-indeg, kind="stable")  # node numbers by in-degree, highest first
    o = np.empty(n, dtype=np.int64)
    o[rank] = np.arange(n)
    orders["in_degree"] = o

    t = time.time()
    label = label_propagation(n, src, dst, rng)
    # communities by size (largest first), nodes within one by in-degree
    sizes = np.bincount(label, minlength=n)
    comm_rank = np.empty(n, dtype=np.int64)
    comm_rank[np.argsort(-sizes, kind="stable")] = np.arange(n)
    seq = np.lexsort((-indeg, comm_rank[label]))
    o = np.empty(n, dtype=np.int64)
    o[seq] = np.arange(n)
    orders["community"] = o
    n_comm = int((sizes > 0).sum())
    print(f"  label propagation: {n_comm} communities in {time.time() - t:.1f}s")
    return orders, indeg


# --------------------------------------------------------------------------- layout


def varint_len(x):
    x = np.maximum(x, 1)
    bits = np.floor(np.log2(x)).astype(np.int64) + 1
    return (bits + 6) // 7


class Layout:
    """Where every page of the paged layout sits, for one node order."""

    def __init__(self, n, src, dst, order, indeg, page_bytes, col_nodes, hot_nodes):
        self.n = n
        s = order[src]
        d = order[dst]
        # hot nodes: the most-followed, numbered first whatever the order
        if hot_nodes:
            hot = np.argsort(-indeg, kind="stable")[:hot_nodes]  # original ids
            is_hot = np.zeros(n, dtype=bool)
            is_hot[order[hot]] = True
            new = np.empty(n, dtype=np.int64)
            hot_new = order[hot]
            rest = np.flatnonzero(~is_hot)  # in current numbering order
            new[hot_new] = np.arange(hot_nodes)
            new[rest] = np.arange(hot_nodes, n)
            s, d = new[s], new[d]
            order = new[order]
        self.order = order
        self.hot_nodes = hot_nodes
        o = np.lexsort((d, s))
        s, d = s[o], d[o]
        self.off = np.zeros(n + 1, dtype=np.int64)
        self.off[1:] = np.cumsum(np.bincount(s, minlength=n))
        self.adj = d
        # bytes of each node's segment: sorted gaps as varints (first gap from 0)
        gaps = np.diff(d, prepend=0)
        first = np.zeros(d.size, dtype=bool)
        first[self.off[:-1][self.off[:-1] < self.off[1:]]] = True
        gaps[first] = d[first]
        glen = varint_len(gaps + 1)  # +1: a gap of 0 cannot happen without parallel edges
        seg = np.zeros(n, dtype=np.int64)
        np.add.at(seg, s, glen)
        # per node also a u32 local offset in the page's offsets block
        node_bytes = seg + 4
        self.adj_bytes = int(node_bytes.sum())
        # greedy pages: start a new page when the next node would overflow it
        cum = np.cumsum(node_bytes)
        page_of = np.zeros(n, dtype=np.int64)
        # vectorised greedy approximation: page = floor((cum - node_bytes) / page_bytes),
        # i.e. a node goes in the page its first byte falls in; a node bigger than a
        # page spans several (it is read as one range anyway).
        page_of = (cum - node_bytes) // page_bytes
        _, page_of = np.unique(page_of, return_inverse=True)
        self.page_of = page_of
        n_pages = int(page_of.max()) + 1
        starts = np.concatenate([[0], cum])
        first_node = np.searchsorted(page_of, np.arange(n_pages))
        self.page_start = starts[first_node]
        self.page_end = np.concatenate([self.page_start[1:], [starts[-1]]])
        self.n_pages = n_pages
        # node columns: fixed count of nodes a page
        self.col_nodes = col_nodes
        # key index: (key i64, node u32) sorted by key, 12 bytes an entry
        self.key_entries_per_page = KEY_PAGE // 12

        # regions of the file, laid out one after another
        self.hdr = 16 * KIB  # header + directory, first fetch
        dir_bytes = 12 * n_pages + 8 * math.ceil(n / self.key_entries_per_page)
        topk = 1000 * 16
        hot_cols = hot_nodes * (8 + 4 + 4)  # key, score, degree of each hot node
        self.hot_bytes = dir_bytes + topk + hot_cols
        self.base_adj = self.hdr + self.hot_bytes
        self.base_key = self.base_adj + self.adj_bytes
        self.base_score = self.base_key + 8 * n
        self.base_deg = self.base_score + 4 * n
        self.base_keyidx = self.base_deg + 4 * n
        self.size = self.base_keyidx + 12 * n
        self.dir_bytes = dir_bytes

    # byte ranges -------------------------------------------------------------
    def adj_page(self, v):
        p = self.page_of[v]
        return (self.base_adj + self.page_start[p], self.base_adj + self.page_end[p])

    def col_slot(self, base, width, v):
        """A fixed-width column is read by slot: exactly the value's bytes."""
        return (base + v * width, base + (v + 1) * width)

    def key_page(self, orig_id):
        # keys are the original ids here; the index is sorted by key
        p = orig_id // self.key_entries_per_page
        e = self.key_entries_per_page * 12
        return (self.base_keyidx + p * e, self.base_keyidx + min(12 * self.n, (p + 1) * e))

    def is_hot(self, v):
        return v < self.hot_nodes


# --------------------------------------------------------------------------- reader


class Reader:
    """Counts rounds (dependent steps), requests and bytes.

    The requests of one round go out in parallel. Ranges in a round are
    deduplicated and merged when the gap between them is at most `merge_gap`
    bytes, as a range-reading client (DuckDB's httpfs, object_store's
    coalescing) would.
    """

    def __init__(self, merge_gap=16 * KIB, cache=None):
        self.rounds = 0
        self.requests = 0
        self.bytes = 0
        self.merge_gap = merge_gap
        self.cache = cache if cache is not None else set()

    def round(self, ranges):
        ranges = sorted(set(r for r in ranges if r not in self.cache))
        if not ranges:
            return
        self.rounds += 1
        cur = None
        for a, b in ranges:
            self.cache.add((a, b))
            if cur and a <= cur[1] + self.merge_gap:
                cur[1] = max(cur[1], b)
            else:
                if cur:
                    self.requests += 1
                    self.bytes += cur[1] - cur[0]
                cur = [a, b]
        if cur:
            self.requests += 1
            self.bytes += cur[1] - cur[0]


# --------------------------------------------------------------------------- queries


def q_lookup(L: Layout, r: Reader, key):
    """A node by key: its degree and precomputed score (both node columns)."""
    v = L.order[key]
    if not L.is_hot(v):
        r.round([L.key_page(key)])
        r.round([L.col_slot(L.base_deg, 4, v), L.col_slot(L.base_score, 4, v)])


def q_hop1(L: Layout, r: Reader, key, with_score=True):
    """A node's out-neighbours, as keys (and their scores)."""
    v = L.order[key]
    if not L.is_hot(v):
        r.round([L.key_page(key)])
    r.round([L.adj_page(v)])
    nb = L.adj[L.off[v] : L.off[v + 1]]
    nb = nb[nb >= L.hot_nodes]
    rs = [L.col_slot(L.base_key, 8, int(u)) for u in nb]
    if with_score:
        rs += [L.col_slot(L.base_score, 4, int(u)) for u in nb]
    r.round(rs)
    return nb.size


def q_hop2_count(L: Layout, r: Reader, key, cap_pages=None):
    """How many nodes are within two steps: reads the neighbours' adjacency."""
    v = L.order[key]
    if not L.is_hot(v):
        r.round([L.key_page(key)])
    r.round([L.adj_page(v)])
    nb = L.adj[L.off[v] : L.off[v + 1]]
    pages = np.unique(L.page_of[nb]) if nb.size else np.array([], dtype=np.int64)
    r.round([(L.base_adj + L.page_start[p], L.base_adj + L.page_end[p]) for p in pages])
    return pages.size


def q_topk(L: Layout, r: Reader, k=100):
    """The top k nodes by a precomputed score: in the hot index."""
    return 0


# --------------------------------------------------------------------------- run


def pct(a, q):
    return float(np.percentile(np.asarray(a, dtype=np.float64), q)) if len(a) else 0.0


def run(args):
    rng = np.random.default_rng(args.seed)
    t = time.time()
    n, src, dst = gen_graph(args.nodes, args.degree, args.mu, rng)
    m = src.size
    print(f"graph: {n:,} nodes, {m:,} edges, mu={args.mu} ({time.time() - t:.1f}s)")
    orders, indeg = make_orders(n, src, dst, rng)
    outdeg = np.bincount(src, minlength=n)

    # seeds: half uniform, half by popularity (people look up who is followed)
    k = args.queries
    uni = rng.integers(0, n, k)
    pop = rng.choice(n, k, p=indeg / indeg.sum())
    # 1-hop / 2-hop seeds need out-edges
    act = np.flatnonzero(outdeg > 0)
    hop_seeds = rng.choice(act, k)

    results = {
        "graph": {
            "nodes": n,
            "edges": int(m),
            "mu": args.mu,
            "mean_out_degree": m / n,
            "max_out_degree": int(outdeg.max()),
            "max_in_degree": int(indeg.max()),
        },
        "configs": [],
    }

    configs = []
    for name in ("given", "in_degree", "community"):
        configs.append((name, args.page_kib, args.hot))
    configs.append(("community", args.page_kib, 0))
    for pk in (16, 32, 256):
        configs.append(("community", pk, args.hot))

    for name, pk, hot in configs:
        t = time.time()
        L = Layout(n, src, dst, orders[name], indeg, pk * KIB, args.col_nodes, hot)
        res = {
            "order": name,
            "page_kib": pk,
            "hot_nodes": hot,
            "file_bytes": int(L.size),
            "adj_bytes": int(L.adj_bytes),
            "adj_bytes_per_edge": L.adj_bytes / m,
            "pages": L.n_pages,
            "hot_index_bytes": int(L.hot_bytes),
            "open": {"rounds": 1, "kib": (L.hdr + L.hot_bytes) / KIB},
            "queries": {},
        }

        def measure(label, fn, seeds, L=L, res=res):
            rows = []
            for s in seeds:
                # after open: the header, directory and hot index are cached
                r = Reader(merge_gap=args.merge_gap)
                fn(L, r, int(s))
                rows.append((r.rounds, r.requests, r.bytes))
            a = np.array(rows)
            res["queries"][label] = {
                "rounds_p50": pct(a[:, 0], 50),
                "rounds_p90": pct(a[:, 0], 90),
                "rounds_max": int(a[:, 0].max()),
                "requests_p50": pct(a[:, 1], 50),
                "requests_p90": pct(a[:, 1], 90),
                "kib_p50": pct(a[:, 2], 50) / KIB,
                "kib_p90": pct(a[:, 2], 90) / KIB,
                "kib_mean": float(a[:, 2].mean()) / KIB,
            }

        measure("lookup_uniform", q_lookup, uni)
        measure("lookup_popular", q_lookup, pop)
        measure("hop1_keys_scores", q_hop1, hop_seeds)
        measure("hop2_count", q_hop2_count, hop_seeds[: max(50, k // 4)])
        res["queries"]["topk_100"] = {
            "rounds_p50": 0,
            "rounds_p90": 0,
            "kib_p50": 0,
            "kib_p90": 0,
            "requests_p50": 0,
            "requests_p90": 0,
            "kib_mean": 0,
            "rounds_max": 0,
        }
        results["configs"].append(res)
        q = res["queries"]
        lk, h1, h2 = q["lookup_uniform"], q["hop1_keys_scores"], q["hop2_count"]
        print(
            f"  {name:>10} page={pk:>3}KiB hot={hot:>6}: file {L.size / 2**20:7.1f} MiB, "
            f"{L.adj_bytes / m:.2f} B/edge, hot index {L.hot_bytes / KIB:6.1f} KiB | "
            f"lookup rounds {lk['rounds_p50']:.0f} | hop1 rounds {h1['rounds_p50']:.0f} "
            f"req p50/p90 {h1['requests_p50']:.0f}/{h1['requests_p90']:.0f} "
            f"KiB p50/p90 {h1['kib_p50']:.0f}/{h1['kib_p90']:.0f} | "
            f"hop2 req p50/p90 {h2['requests_p50']:.0f}/{h2['requests_p90']:.0f} "
            f"KiB p50/p90 {h2['kib_p50']:.0f}/{h2['kib_p90']:.0f} ({time.time() - t:.0f}s)"
        )

    # The v6 baseline, read in place with the same reader: open (header and
    # section table), a lookup-table slot, the id there to confirm it, the
    # offsets, the targets, the neighbours' ids. In-degree order (the default).
    o = orders["in_degree"]
    off, adj = csr(n, o[src], o[dst])
    T, IDS, OFF, TGT = 10**12, 2 * 10**12, 3 * 10**12, 4 * 10**12  # far-apart sections
    rows = []
    for s_ in hop_seeds:
        v = int(o[s_])
        r = Reader(merge_gap=args.merge_gap)  # after open (header and section table)
        slot = (int(s_) * 2654435761) % (n + n // 2 + 1)
        r.round([(T + 4 * slot, T + 4 * slot + 4)])
        r.round([(IDS + 8 * v, IDS + 8 * v + 8)])
        r.round([(OFF + 8 * v, OFF + 8 * v + 16)])
        r.round([(TGT + 4 * off[v], TGT + 4 * off[v + 1])])
        nb = adj[off[v] : off[v + 1]]
        r.round([(IDS + 8 * int(u), IDS + 8 * int(u) + 8) for u in nb])
        rows.append((r.rounds, r.requests, r.bytes))
    a = np.array(rows)
    results["v6_baseline_hop1"] = {
        "rounds_p50": pct(a[:, 0], 50),
        "requests_p50": pct(a[:, 1], 50),
        "requests_p90": pct(a[:, 1], 90),
        "kib_p50": pct(a[:, 2], 50) / KIB,
        "kib_p90": pct(a[:, 2], 90) / KIB,
        "note": "keys only, no scores; after open (1 round, 16 KiB); in-degree order",
    }
    print(
        f"  v6 baseline hop1 (keys only, in-degree order): rounds {pct(a[:, 0], 50):.0f}, "
        f"req p50/p90 {pct(a[:, 1], 50):.0f}/{pct(a[:, 1], 90):.0f}, "
        f"KiB p50/p90 {pct(a[:, 2], 50) / KIB:.0f}/{pct(a[:, 2], 90) / KIB:.0f}"
    )
    return results


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--nodes", type=int, default=1_000_000)
    ap.add_argument("--degree", type=float, default=32.0)
    ap.add_argument("--mu", type=float, default=0.4)
    ap.add_argument("--seed", type=int, default=7)
    ap.add_argument("--queries", type=int, default=400)
    ap.add_argument("--page-kib", type=int, default=64)
    ap.add_argument("--col-nodes", type=int, default=4096)
    ap.add_argument("--hot", type=int, default=16384)
    ap.add_argument("--merge-gap", type=int, default=16 * KIB)
    ap.add_argument("--out", default=None)
    args = ap.parse_args()
    res = run(args)
    res["args"] = vars(args)
    if args.out:
        with open(args.out, "w") as f:
            json.dump(res, f, indent=2)


if __name__ == "__main__":
    main()
