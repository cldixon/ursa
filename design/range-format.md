# The range-readable `.ursa` file (v0 draft)

> **Superseded.** This draft is kept for its history. The current spec is
> [`design/graph-index-format.md`](graph-index-format.md), which has a
> working reader and writer (`ursa-format`) and measurements on real bytes.
> Where the two disagree, that document is right. Its section 12.4 compares
> this draft's simulated numbers with what the prototype measured.

> **Status:** Draft for review, 2026-12-14. **Area:** Labs, graduating to Core.
> Linear: [Range-readable .ursa format](https://linear.app/subverse-labs/project/range-readable-ursa-format-ba464ce7656f),
> spec [URSA-135](https://linear.app/subverse-labs/issue/URSA-135), prototype [URSA-136](https://linear.app/subverse-labs/issue/URSA-136).
> The numbers below come from a simulation (`spikes/range-format/sim.py`) on
> synthetic 50M-edge graphs, not from Bluesky yet. See [Results](#results-so-far).

## In one paragraph

A `.ursa` file today is an index that Ursa memory-maps from local disk
(`ursa-engine/src/database/index_file.rs`, version 6). This spec lays the same
graph out so that a reader on the other end of an HTTP connection can answer a
lookup or a neighbourhood query by fetching **a few byte ranges**, not the whole
file: a 16 KiB header and directory, a small **hot index** fetched with it,
**adjacency pages** of about 32 KiB in a **locality order**, fixed-width
**node columns** read by slot, a sorted **key index**, and **precomputed
scores** with a top-k list. Any static host that serves `Range:` requests (S3,
R2, a CDN, GitHub Pages) then serves a graph with no server, the way PMTiles
serves maps and DuckDB reads Parquet over HTTP.

## Goals and non-goals

**Goals**

1. After the open request, a reader answers a node lookup in **2 round trips**
   and a 1-hop neighbourhood (neighbours' keys and scores) in **3**, each moving
   well under 1 MiB.
2. Opening a file costs **one** request, whatever the graph's size, up to the
   Bluesky graph (39.65M nodes, 2.42B edges).
3. The file is still a good local file: every section is a 64-byte-aligned raw
   array, so a local reader maps it the way it maps a version 6 index today.
4. Whole-graph algorithms (PageRank, components) read it front to back at
   close to disk or network bandwidth.
5. Immutable: a file is written once. A new build is a new file (or, later, a
   delta segment).

**Non-goals for v0**

- Updates in place, transactions, incremental segments.
- Making whole-graph algorithms fast over HTTP. They read everything; the
  payoff is in lookups, neighbourhoods and precomputed results.
- Compression beyond varint gaps (zstd per page is an open question).
- Encryption and signing.

## How a reader uses it

A cold read of "the people `alice` follows, with their PageRank":

```text
round 0 (open)   GET bytes=0-(16 KiB + hot)    header, directory, hot index
round 1          GET one key-index page         alice -> node 1,204,331
round 2          GET one adjacency page         node 1,204,331's neighbours
round 3          GET key + score slots          coalesced into a few ranges, in parallel
```

Rounds are sequential, each waiting for the one before. The requests inside a
round go out in parallel and are **coalesced**: ranges less than 16 KiB apart
become one request. After the open, the header, directory and hot index are
cached for the session, so the next query starts at round 1.

If `alice` is a **hot node** (one of the most-followed nodes, whose key and
columns sit in the hot index), round 1 is skipped. A top-k query ("the 100
nodes with the highest PageRank") is answered from the hot index with no
request at all.

## Layout

```text
┌──────────────────────────────┐ 0
│ header (128 B)               │
│ section directory            │   first 16 KiB: always one fetch
│ (padding)                    │
├──────────────────────────────┤ 16 KiB
│ hot index                    │   fetched with the header, length in the header
│   page directory             │
│   key-index directory        │
│   hot nodes (keys, columns)  │
│   top-k lists                │
├──────────────────────────────┤
│ adjacency pages (out)        │   ~32 KiB each, locality order
├──────────────────────────────┤
│ adjacency pages (in), opt.   │
├──────────────────────────────┤
│ node columns                 │   one section a column: key, degree, scores, …
├──────────────────────────────┤
│ edge columns                 │   in adjacency slot order: edge id, weights, …
├──────────────────────────────┤
│ key index pages              │   (key, node) sorted by key
├──────────────────────────────┤
│ footer (32 B)                │   copy of the header's identity, CRC
└──────────────────────────────┘
```

Integers are little-endian. Every section starts at a multiple of 64 bytes.
Padding is zero.

### Header (128 bytes at offset 0)

| Offset | Size | Field |
|---|---|---|
| 0 | 8 | magic `"URSARNG\0"` |
| 8 | 2 | major version (0 for this draft) |
| 10 | 2 | minor version |
| 12 | 4 | flags: bit 0 string keys, bit 1 has in-adjacency, bit 2 directed |
| 16 | 8 | `n_nodes` |
| 24 | 8 | `n_edges` |
| 32 | 8 | hot index offset (16384) |
| 40 | 8 | hot index length |
| 48 | 4 | number of sections in the directory |
| 52 | 4 | node order id (0 given, 1 in-degree, 2 community, 3 community + hot first) |
| 56 | 4 | hot node count `H` (nodes `0..H` are the hot nodes) |
| 60 | 4 | page target size in bytes |
| 64 | 32 | content hash (BLAKE3 of every section's bytes, in order) |
| 96 | 28 | reserved (zero) |
| 124 | 4 | CRC-32 of bytes 0..124 |

The content hash names the file: two builds of the same graph with the same
options have the same hash, and a cache keys on it.

### Section directory

Right after the header, one 40-byte entry per section:

| Size | Field |
|---|---|
| 4 | kind (table below) |
| 4 | element width in bytes (0 for paged or variable) |
| 8 | offset |
| 8 | length in bytes |
| 8 | element count |
| 4 | CRC-32 of the section (0 for paged sections, whose pages carry their own) |
| 4 | name length; the name (UTF-8, such as `pagerank`) follows the entries |

| Kind | Section |
|---|---|
| 1 | hot index |
| 2 | out-adjacency pages |
| 3 | in-adjacency pages |
| 10 | node column, fixed width (key, degree, a score, a label) |
| 11 | node column, variable width, paged (string keys, labels) |
| 20 | edge column, fixed width (edge id, a weight) |
| 30 | key index pages |
| 40 | top-k list (lives inside the hot index) |
| 50 | node original ids (`u32`), as kind 13 in version 6 |

Kinds the reader does not know are skipped, so a minor version can add
sections. The directory has to fit the first 16 KiB with the header: that is
about 390 sections with short names, far more than needed.

### Node order

Nodes are numbered `0..n_nodes` in a **locality order** chosen by the writer,
and the original id of each node is kept (kind 50), as version 6 does after an
in-degree relabel (#172). The order matters twice: a node's neighbours land on
fewer pages, and neighbour-id gaps get smaller, so the varints get shorter.

v0 order (writer's default):

1. **Hot nodes first.** The `H` nodes with the highest in-degree are nodes
   `0..H`, in in-degree order. Their keys and columns are copied into the hot
   index, so the most-read slots of every column cost no request. `H` is chosen
   so the hot node block stays within a budget (default 256 KiB, `H` = 16,384
   with a key and two 4-byte columns).
2. **Then communities.** The rest are grouped by community (label propagation
   in the prototype; the engine can use its Louvain or a Rabbit-order pass),
   communities largest first, and by in-degree inside a community.

The order is recorded in the header so a reader can tell, but a reader never
depends on it: any permutation gives a correct file.

### Hot index

Fetched with the header in the open request. Its own small directory lists:

- **Page directory** for each adjacency section: for page `p`, the first node
  in it and its byte offset, both delta-coded as varints. A reader binary
  searches the decoded arrays to find the page holding node `v`.
- **Key-index directory**: the first key of each key-index page (`i64`, or a
  prefix for string keys).
- **Hot nodes**: for nodes `0..H`, their keys and the hot columns (by default
  degree and every stored score).
- **Top-k lists**: for each score column, the top `K` nodes (default 1,000) as
  `(node u32, score)` pairs, highest first.

### Adjacency pages

An adjacency section is a run of pages. A page holds the out-edges (or
in-edges) of a contiguous range of nodes `[first, next_first)`:

```text
page header (16 B)   first node u32, node count u32, slot of first edge u64
local offsets        node count + 1 u32: byte position of each node's segment
segments             each node's neighbours, ascending, varint gaps (as #173)
page CRC-32          4 B
```

A writer fills a page until the next node would push it past the target size
(32 KiB by default, see the results). A node whose segment alone is larger than a page gets a
page of its own, of any size; a reader reads it as one range.

`slot of first edge` gives each edge its position in the edge columns, so the
edges of node `v` are slots `[first_slot + Σ degrees before v, …)` and a reader
can fetch their weights by slot after it has the page.

Why pages and not a global offsets array (version 6's `offsets`, 8 bytes a
node, 317 MB for Bluesky): with a global array a neighbourhood costs two
dependent reads, the offsets and then the targets. A page costs one, and its
directory is small enough to sit in the hot index.

### Node columns

A **fixed-width** column (kind 10) is a raw array, one value per node, in node
order. A reader fetches exactly the slots it needs (`8 * v .. 8 * v + 8` for
an `i64` key). Ranges close together are coalesced, which is where the
locality order pays: a community's neighbours sit in a few runs.

A **variable-width** column (kind 11, string keys and labels) is paged like
adjacency: pages of a node range, each with local offsets and the bytes, and a
page directory in the hot index.

### Edge columns

Fixed-width, in adjacency slot order, read by slot range. The edge id column
is left out when it is the identity, as in version 6 (#155).

### Key index

`(key, node)` pairs sorted by key, in pages of 32 KiB (2,730 pairs for an
`i64` key). The hot index holds each page's first key, so a lookup is one
request. String keys are sorted by bytes and paged with local offsets.

Why a sorted index, not version 6's hash table (kind 12): a hash lookup reads a
slot, then the key column to confirm the match, and probes again on a collision,
which is two or more dependent rounds. A sorted page is always one. It also
answers prefix and range lookups (`key LIKE 'did:plc:ab%'`).

### Footer (32 bytes)

The header's content hash and `n_nodes`, `n_edges`, the file length, and
`"GNRASRU\0"`. A reader that opened a file by its tail (some CDNs serve
`bytes=-N` faster) can check it.

## Reader rules

- **Open** with one request for `16 KiB + hot index length`. A reader that does
  not know the hot index length yet asks for the first 512 KiB, and fetches the
  rest in a second request only if the hot index is larger.
- **Coalesce** ranges in a round that are less than 16 KiB apart.
- **Parallelise** the requests of a round (HTTP/2 multiplexes them on one
  connection).
- **Cache** by content hash and range. The header, directory and hot index
  stay cached for the session; pages go in an LRU.
- **Check** each page's CRC before using it, and the header's CRC on open.

## Relation to version 6

Same ideas, different priorities. Version 6 is tuned for a local map: one
global array per field, so every kernel sees a ready `&[u32]`. This layout
keeps the arrays that are read by slot (node columns, edge columns, original
ids) exactly as version 6 has them, and changes only the ones that need a
dependent read to use: the offsets and targets become pages, and the hash
lookup table becomes a sorted key index. A local reader can still map every
fixed-width section in place; for adjacency it decodes the pages (the
compressed layout, #173, already decodes varint segments).

Two ways to ship it, to decide in review:

- **A.** A new file, `.ursa` with magic `URSARNG`, written by a new `COPY …
  TO 'graph.ursa' (FORMAT ursa)` and read by `ursa_open('https://…')`. The
  version 6 index store stays as the local cache.
- **B.** Version 7 of the index file, replacing version 6 everywhere.

A is the Labs path: nothing in Core changes until the numbers hold. B is the
graduation (stage 3).

## Results so far

From `spikes/range-format/sim.py`, which lays a graph out as above without
writing the bytes and replays queries against a reader that counts rounds,
requests and bytes. Rounds and bytes are **after open**. 400 queries a row,
seeds uniform over nodes with out-edges.

**2,000,000 nodes, 49,851,588 edges, mu = 0.4** (share of edges leaving their community)

| Order | Page | Hot nodes | Open (KiB) | B/edge | Lookup rounds | Lookup KiB p50 | 1-hop rounds | 1-hop requests p50 / p90 | 1-hop KiB p50 / p90 | 2-hop requests p50 / p90 | 2-hop KiB p50 / p90 |
|---|---|---|---|---|---|---|---|---|---|---|---|
| given | 64 KiB | 16,384 | 315 | 2.42 | 2 | 32 | 3 | 18 / 83 | 96 / 143 | 11 / 40 | 704 / 2856 |
| in_degree | 64 KiB | 16,384 | 314 | 2.31 | 2 | 32 | 3 | 16 / 68 | 96 / 218 | 10 / 36 | 673 / 2783 |
| community | 64 KiB | 16,384 | 312 | 2.06 | 2 | 32 | 3 | 12 / 46 | 98 / 156 | 8 / 27 | 480 / 2150 |
| community | 64 KiB | 0 | 56 | 2.06 | 2 | 32 | 3 | 16 / 54 | 116 / 218 | 7 / 29 | 480 / 2102 |
| community | 16 KiB | 16,384 | 367 | 2.06 | 2 | 32 | 3 | 12 / 46 | 50 / 108 | 9 / 32 | 176 / 644 |
| community | 32 KiB | 16,384 | 330 | 2.06 | 2 | 32 | 3 | 12 / 46 | 66 / 124 | 8 / 30 | 288 / 1187 |
| community | 256 KiB | 16,384 | 298 | 2.06 | 2 | 32 | 3 | 12 / 46 | 290 / 348 | 7 / 21 | 1569 / 6740 |
| *version 6 read in place* | none | 0 | 16 | (8 + 4 + 4 a slot) | 3 | — | 5 | 14 / 42 | 12 / 97 | — | — |

**2,000,000 nodes, 54,541,175 edges, mu = 0.7** (share of edges leaving their community)

| Order | Page | Hot nodes | Open (KiB) | B/edge | Lookup rounds | Lookup KiB p50 | 1-hop rounds | 1-hop requests p50 / p90 | 1-hop KiB p50 / p90 | 2-hop requests p50 / p90 | 2-hop KiB p50 / p90 |
|---|---|---|---|---|---|---|---|---|---|---|---|
| given | 64 KiB | 16,384 | 316 | 2.27 | 2 | 32 | 3 | 16 / 62 | 96 / 119 | 12 / 48 | 800 / 3451 |
| in_degree | 64 KiB | 16,384 | 315 | 2.17 | 2 | 32 | 3 | 14 / 55 | 96 / 165 | 12 / 44 | 801 / 3328 |
| community | 64 KiB | 16,384 | 315 | 2.18 | 2 | 32 | 3 | 14 / 55 | 96 / 162 | 12 / 43 | 801 / 3301 |
| community | 64 KiB | 0 | 59 | 2.19 | 2 | 32 | 3 | 19 / 60 | 124 / 259 | 12 / 43 | 800 / 3265 |
| community | 16 KiB | 16,384 | 378 | 2.18 | 2 | 32 | 3 | 14 / 55 | 48 / 114 | 12 / 50 | 240 / 1043 |
| community | 32 KiB | 16,384 | 336 | 2.18 | 2 | 32 | 3 | 14 / 55 | 64 / 130 | 12 / 48 | 432 / 1839 |
| community | 256 KiB | 16,384 | 299 | 2.18 | 2 | 32 | 3 | 14 / 55 | 288 / 354 | 10 / 34 | 2848 / 10846 |
| *version 6 read in place* | none | 0 | 16 | (8 + 4 + 4 a slot) | 3 | — | 5 | 13 / 35 | 12 / 84 | — | — |

What it says:

- **Round trips are fixed by the layout, not the graph.** A lookup is 2 rounds
  after open and a 1-hop neighbourhood with keys and scores is 3, for every
  seed, order and page size. Version 6 read in place needs 5 for the same
  1-hop (lookup-table slot, id check, offsets, targets, neighbour ids). At
  50 ms a round trip that is 150 ms against 250 ms, before transfer.
- **Requests and bytes are where order and pages matter.** With community
  structure (mu = 0.4), the community order cuts 1-hop requests by a third
  against the given order (18 to 12 at the median) and 2-hop bytes by a third
  (704 to 480 KiB), and the varints shrink from 2.42 to 2.06 bytes an edge.
  With weak structure (mu = 0.7) it is no better than the in-degree order
  Ursa already has. The real graph decides which case we are in.
- **Hot nodes pay for themselves.** Copying the 16,384 most-followed nodes'
  keys and columns into the hot index cuts 1-hop requests by a quarter (16 to
  12, and 19 to 14), for 256 KiB more in the open.
- **32 KiB pages are the default.** Requests barely change with page size,
  since they are set by how many places the neighbours live. Bytes do: 32 KiB
  pages move 66 KiB for a 1-hop and 288 KiB for a 2-hop, against 98 and 480
  at 64 KiB. Smaller pages grow the page directory in the open request.
- **Version 6 moves fewer bytes for a 1-hop** (12 KiB at the median), because
  it reads exactly one node's targets. Pages trade bytes for two fewer rounds.
  Over HTTP the rounds cost more than the bytes.

**Bluesky, by extrapolation.** At 2.06 to 2.4 bytes an edge the out-adjacency
is 5 to 6 GB (version 6's out-adjacency is about 20 GB with edge ids). With
32 KiB pages that is about 170,000 pages; delta-coded at about 5 bytes a page
the page directory is about 0.8 MiB. The key-index directory is about 115 KiB.
So the open request is **about 1.2 MiB** with 256 KiB of hot nodes, which is
one request but not a small one; see open question 3. Lookups and 1-hops stay
at 2 and 3 rounds whatever the size.

## Open questions for review

1. **Ship as A or B?** (see above). Recommendation: A for stage 1 and 2.
2. **Page size.** 32 KiB in the simulation; 16 KiB moves fewer bytes but
   grows the open request. Should the page size be per file (a header field,
   as drafted) or fixed by the spec?
3. **The open request for Bluesky is about 1.2 MiB.** Acceptable for a browser
   tab, or should the page directory go two-level (root in the first 16 KiB,
   leaf directories fetched on demand and cached), as PMTiles does? Two-level
   costs one more round on first touch of a region.
4. **In-adjacency.** Store it by default (doubles adjacency, needed for
   "who follows X") or only on request?
5. **zstd per page.** Varint gaps give about 2 bytes an edge. zstd on top
   might give another 30 to 40% at some decode cost. Worth testing in stage 1?
6. **Its own crate and spec?** (the open question in Thinking bigger). A small
   `ursa-format` crate with no DataFusion dependency would let other engines
   and a pure JS reader use it.

## Next, after review

1. Settle the open questions above, and freeze v0.
2. **The real prototype** ([URSA-136](https://linear.app/subverse-labs/issue/URSA-136)):
   a Rust writer from a built topology and a read-only reader over
   `object_store` ranges, with a counting HTTP layer, in a Labs crate.
3. **Run on Bluesky.** The 95.7M-edge `bsky23` sample first (laptop size), then
   the full graph, which needs the EC2 setup and so a go-ahead on cost.
