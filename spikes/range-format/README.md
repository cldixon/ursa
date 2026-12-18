# Range-readable `.ursa`: layout simulation

**Area:** Labs. Stage 1 of [Range-readable .ursa format](https://linear.app/subverse-labs/project/range-readable-ursa-format-ba464ce7656f)
([URSA-135](https://linear.app/subverse-labs/issue/URSA-135), [URSA-136](https://linear.app/subverse-labs/issue/URSA-136)).
The spec this simulated is [`design/range-format.md`](../../design/range-format.md),
the v0 draft. It is superseded by
[`design/graph-index-format.md`](../../design/graph-index-format.md), whose
prototype (`ursa-format`) writes the real bytes; section 12.4 there lays this
simulation's predictions beside the measured numbers.

`sim.py` is a paper prototype. It lays a graph out the way the spec describes
(locality order, hot nodes, adjacency pages, node columns, key index) without
writing the bytes, then replays queries against a reader that counts:

- **rounds**: dependent steps, each waiting for the one before (latency);
- **requests**: HTTP range requests, after ranges in a round less than 16 KiB
  apart are merged;
- **bytes** transferred.

Everything is measured **after open** (the open is one request for the header,
directory and hot index, reported on its own).

It exists to settle the spec's choices (page size, node order, hot index
budget) before the Rust writer and reader are built.

## The graph

Synthetic, standing in for a Bluesky sample until we run on the real one: a
directed degree-corrected stochastic block model with Pareto community sizes,
lognormal out-degrees (mean 32), Pareto(1.1) popularity, and node ids
shuffled so the given order has no locality. `--mu` is the share of edges that
leave their community; 0.4 is a guess at a follow graph, 0.7 a hard case.

## Run

```bash
python3 sim.py --nodes 2000000 --degree 32 --mu 0.4 --out results/n2m-mu04.json   # ~8 min, ~4 GB
python3 table.py results/*.json                                                    # the spec's table
```

NumPy only. Label propagation (the community order) is most of the time.

## Limits

- Synthetic graph. Real follow graphs may have weaker or stronger community
  structure; the next step is the 95.7M-edge `bsky23` sample.
- Byte counts for pages are the varint-coded sizes; no page headers beyond a
  4-byte local offset a node.
- The version 6 baseline models reads in place (lookup-table slot, id check,
  offsets, targets, neighbour ids) with the same reader.
