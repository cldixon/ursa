"""Print the results of sim.py runs as the Markdown table in design/range-format.md."""

import json
import sys

HEADER = [
    "Order", "Page", "Hot nodes", "Open (KiB)", "B/edge", "Lookup rounds", "Lookup KiB p50",
    "1-hop rounds", "1-hop requests p50 / p90", "1-hop KiB p50 / p90",
    "2-hop requests p50 / p90", "2-hop KiB p50 / p90",
]  # fmt: skip


def row(cells):
    return "| " + " | ".join(str(c) for c in cells) + " |"


def pair(q, a, b):
    return f"{q[a]:.0f} / {q[b]:.0f}"


for path in sys.argv[1:]:
    with open(path) as f:
        r = json.load(f)
    g = r["graph"]
    print(
        f"\n**{g['nodes']:,} nodes, {g['edges']:,} edges, mu = {g['mu']}** "
        "(share of edges leaving their community)\n"
    )
    print(row(HEADER))
    print(row(["---"] * len(HEADER)))
    for c in r["configs"]:
        q = c["queries"]
        lk, h1, h2 = q["lookup_uniform"], q["hop1_keys_scores"], q["hop2_count"]
        print(
            row(
                [
                    c["order"],
                    f"{c['page_kib']} KiB",
                    f"{c['hot_nodes']:,}",
                    f"{c['open']['kib']:.0f}",
                    f"{c['adj_bytes_per_edge']:.2f}",
                    f"{lk['rounds_p50']:.0f}",
                    f"{lk['kib_p50']:.0f}",
                    f"{h1['rounds_p50']:.0f}",
                    pair(h1, "requests_p50", "requests_p90"),
                    pair(h1, "kib_p50", "kib_p90"),
                    pair(h2, "requests_p50", "requests_p90"),
                    pair(h2, "kib_p50", "kib_p90"),
                ]
            )
        )
    b = r["v6_baseline_hop1"]
    print(
        row(
            [
                "*version 6 read in place*",
                "none",
                0,
                16,
                "(8 + 4 + 4 a slot)",
                3,
                "—",
                f"{b['rounds_p50']:.0f}",
                pair(b, "requests_p50", "requests_p90"),
                pair(b, "kib_p50", "kib_p90"),
                "—",
                "—",
            ]
        )
    )
