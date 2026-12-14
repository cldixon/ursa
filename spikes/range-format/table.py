"""Print the results of sim.py runs as the Markdown table in design/range-format.md."""
import json, sys

for path in sys.argv[1:]:
    r = json.load(open(path))
    g = r["graph"]
    print(f"\n**{g['nodes']:,} nodes, {g['edges']:,} edges, mu = {g['mu']}** (share of edges leaving their community)\n")
    print("| Order | Page | Hot nodes | Open (KiB) | B/edge | Lookup rounds | Lookup KiB p50 | 1-hop rounds | 1-hop requests p50 / p90 | 1-hop KiB p50 / p90 | 2-hop requests p50 / p90 | 2-hop KiB p50 / p90 |")
    print("|---|---|---|---|---|---|---|---|---|---|---|---|")
    for c in r["configs"]:
        q = c["queries"]; lk = q["lookup_uniform"]; h1 = q["hop1_keys_scores"]; h2 = q["hop2_count"]
        print(f"| {c['order']} | {c['page_kib']} KiB | {c['hot_nodes']:,} | {c['open']['kib']:.0f} | {c['adj_bytes_per_edge']:.2f} | "
              f"{lk['rounds_p50']:.0f} | {lk['kib_p50']:.0f} | {h1['rounds_p50']:.0f} | {h1['requests_p50']:.0f} / {h1['requests_p90']:.0f} | "
              f"{h1['kib_p50']:.0f} / {h1['kib_p90']:.0f} | {h2['requests_p50']:.0f} / {h2['requests_p90']:.0f} | {h2['kib_p50']:.0f} / {h2['kib_p90']:.0f} |")
    b = r["v6_baseline_hop1"]
    print(f"| *version 6 read in place* | none | 0 | 16 | (8 + 4 + 4 a slot) | 3 | — | {b['rounds_p50']:.0f} | {b['requests_p50']:.0f} / {b['requests_p90']:.0f} | {b['kib_p50']:.0f} / {b['kib_p90']:.0f} | — | — |")
