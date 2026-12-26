# The Ursa graph index format

> **Status:** Draft 1 for review, 2026-12-17. Format version 1.0, not frozen.
> **Area:** Labs, touching Core (storage) and Performance (object-storage reads).
> **Linear:** project "Range-readable .ursa format": URSA-135 (this spec),
> URSA-136 (prototype), URSA-137 (precomputed outputs), URSA-138 (graduation).
> **Code:** the crate [`ursa-format`](../ursa-format) is the prototype reader and
> writer. Where this document gives a byte layout, the crate writes exactly
> that, and `ursa-format/tests/spec.rs` pins the worked example byte for byte.
> **Supersedes:** [`design/range-format.md`](range-format.md) (the v0 draft)
> and its simulation in `spikes/range-format/`.

## 1. Summary

Ursa builds a graph index once and then answers queries from it. Today the
index is a private file that Ursa memory-maps from local disk. This document
specifies an **open format** for that index, so that:

- a reader on the other end of an HTTPS connection (a Lambda, a Worker, a
  browser tab) answers a lookup or a neighbourhood query by fetching **a few
  byte ranges**, never the whole file;
- the index can **change over time** without being rebuilt: new edges arrive
  as small delta files, old states stay readable, and a commit is one
  conditional write to object storage;
- anyone can write a second reader from this document.

It has two layers.

1. **A segment file** (`.ugi`, section 4). One immutable file. It holds a
   whole graph (a *base*) or a change to one (a *delta*): node keys, a key
   index, adjacency in pages in both directions, node columns such as
   precomputed scores, and top-k lists. Its first bytes say where everything
   is.
2. **A graph table** (section 5). A directory of segment files and a chain of
   small JSON manifests. A manifest lists the snapshots of the graph and the
   files that make up each. This is the Iceberg idea, cut down to what a graph
   index needs.

The measured result (section 12), on a synthetic 6M-node, 151M-edge graph and
cold caches: a key lookup takes **2 round trips** after the open and a 1-hop
neighbourhood with the neighbours' keys and scores takes **3**, whatever the
node order or page size. The engine's current layout, modelled as it would
be read in place, takes 3 and 5. The file is about the size of the current plain layout with **both**
directions stored (707 MiB against 726 MiB with one direction).

On a real network (12.9): Bluesky's 2023 follow graph (2.5M accounts, 96M
follows) as a 355 MiB file in S3, read from about 40 ms away, answers a
cold key lookup in **79 ms** and a 1-hop with keys and a score in **133
ms** at the median, with exactly the rounds, requests and bytes counted in
memory.

### Terms

| Term | Meaning |
|---|---|
| **node id** | A node's number in the file, `0..n`, a `u32`. Assigned by the writer. Also called a *slot*. |
| **key** | The user's identifier for a node: an `i64` or a byte string. |
| **vertex table** | A named set of nodes with one key type (a SQL/PGQ vertex table, a label). |
| **edge table** | A named set of edges from one vertex table to another. |
| **adjacency** | An edge table in one direction: each node's neighbours. *Out*: the nodes its edges point at. *In*: the nodes whose edges point at it. |
| **page** | A self-contained block of a few KiB that holds the bytes of a run of nodes. The unit a remote reader fetches. |
| **prelude** | The first bytes of a file: header, section directory, metadata and the small sections a reader must hold to plan any read. |
| **round** | A batch of range requests sent together. A read that needs the answer of one request to know the next takes two rounds. Rounds are what latency is made of. |
| **segment** | One file of this format: a base or a delta. |
| **snapshot** | The graph at one commit: a base and the deltas after it. |
| **epoch** | A numbering of the nodes. Node ids mean the same node in every segment of one epoch. |

## 2. Goals and non-goals

**Goals**

1. **Few rounds, fixed by the layout.** After the open, a key lookup is at
   most 2 rounds, a 1-hop is at most 3, and a k-hop is `k + 1`. These hold for
   every seed, graph size and node order. Bytes and requests vary; rounds do
   not.
2. **One request to open**, when the reader knows the prelude's length (a
   manifest records it). At most two when it has only a URL.
3. **Static hosting.** Any server that honours `Range:` serves a graph: S3,
   R2, GCS, a CDN, GitHub Pages. No server-side code.
4. **Safe to open from a URL.** A hostile file is an error. It is never a
   panic, an out-of-bounds read or an unbounded allocation (section 9).
5. **A small, independent core.** The crate has two dependencies (a CRC-32
   and a JSON parser), no async runtime, no Arrow, no DataFusion. It builds
   for `wasm32-unknown-unknown`.
6. **Incremental.** Adding edges writes a file in proportion to the change.
   Readers of old snapshots are not disturbed.
7. **Forward compatible.** A version 1 reader reads any later 1.x file, and
   refuses cleanly what it cannot read.

**Non-goals for version 1**

- Updates in place. Files are immutable; change is new files.
- Transactions across several graphs, or a server that arbitrates writers.
- Storing node and edge *properties*. They stay in Parquet (section 4.10).
- Making whole-graph algorithms fast over a network. They read everything;
  the file helps by storing their *outputs* (section 4.10).
- Encryption and signing. Use the store's.
- Graphs of more than 2^32 - 1 node ids in one epoch (section 4.13).

## 3. Read paths and budgets

A budget is what a conforming reader must be able to achieve on a conforming
file. *Cold* means nothing cached but the prelude. Requests and bytes are
medians from section 12 on the 6M-node graph in the default layout; they
depend on the graph. Rounds do not.

| Read | Rounds after open | Requests | Bytes | How |
|---|---|---|---|---|
| Open, length known | 1 (the open) | 1 per file | prelude, 13 to 512 KiB | section 4.3 |
| Key lookup, integer key, with two columns | 2 | 3 | 32 KiB | bucket; then column slots |
| Key lookup, string key | 2 | 4 | 40 KiB | bucket; then key page and column slots together |
| 1-hop, neighbour ids only | 2 | 2 | 56 KiB | bucket; adjacency page |
| 1-hop with neighbours' keys and a score | 3 | 10 | 99 KiB | bucket; page; key and score slots |
| 2-hop (ids) | 3 | 9 | 311 KiB | bucket; page; the frontier's pages |
| k-hop | k + 1 | grows with the frontier | | one round a level |
| Top-k by a precomputed score | 0 | 0 | 0 | the list is in the prelude |
| Full scan of one adjacency | 1 + ceil(size / window) | 35 at 8 MiB | all of it | sequential, section 8.5 |
| Pattern match `(a)-[]->(b)-[]->(c)` | one a pattern edge | as k-hop | | frontier expansion; not built |

With delta segments, every read above keeps its rounds and gains requests:
two more a delta for a neighbour list (section 5.4).

**Three places a file is read**

| Where | How the bytes arrive | What the reader does |
|---|---|---|
| Local disk | The file is memory-mapped and handed over whole (`Session::add_whole`). | The same code; nothing is fetched or copied. A page is a view of the map. |
| Object storage, from a process | Range requests through an object-store client. | Rounds as above. A local block cache (PR 633) sits under the source. |
| Browser (WASM) | `fetch` with a `Range` header. | The same core compiled to WASM; the driver awaits each round. |

### One format for mmap and range reads?

**Decision: one file format, two ways to use it.** The same `.ugi` file is
read by range and by memory map. But a memory map of it is **not** a drop-in
replacement for the engine's current index when a whole-graph algorithm
runs, and the document should not pretend otherwise. Measured, single thread
(section 12.7):

| Full scan of the out-adjacency | Edges a second |
|---|---|
| Engine's plain layout: `u32` targets read as slices | 1,328 M |
| Engine's compressed layout (#173): flat varint segments | 262 M |
| This format, mapped, page checksums checked | 243 M |
| This format, mapped, checksums off | 251 M |

A page is the engine's compressed layout cut into checksummed blocks, so it
scans at the compressed layout's speed, about a fifth of raw slices. Random
access through the prototype's session costs more again (1.3 M neighbour
lists a second against 5.4 M for slices), because every read goes through
the range cache; that is the prototype, not the format.

So the positions are:

- **Point reads and traversals** (the read paths above) run on the file as
  it lies, mapped or remote. This is what the format is for.
- **Whole-graph kernels on a local machine** want raw arrays. The engine
  keeps its current index file (`URSAIDX`, version 7) as a **derived local
  cache**: built from a `.ugi` by one sequential decode (`bridge::read_topology`
  in the prototype), never published, free to change with the engine. At 250 M
  edges a second a core, the 2.42 B-edge Bluesky graph decodes in about 10 s
  on one core. A parallel decode by page range is straightforward and not
  built.
- **Later**, kernels that already stream the compressed layout
  (`Adjacency::for_each_neighbor`) can run on mapped pages directly, since a
  page body is that layout's segments byte for byte. That would remove the
  derived cache for graphs stored compressed. It is a Stage 3 question, with
  numbers.

*Rejected: one layout that is optimal for both.* Raw `u32` arrays cost 4
bytes an edge and need a dependent read (offsets, then targets) per
neighbourhood, which is the two extra rounds measured for the current layout.
*Rejected: two published formats.* Two specs, two sets of readers, and the
question "which one is on the CDN" for every file.

## 4. The segment file

### 4.1 Conventions

- All integers are **little-endian**. A big-endian reader swaps.
- Offsets are from the start of the file, in bytes, unless said otherwise.
- **CRC-32** is the IEEE one (zlib, PNG; polynomial `0xEDB88320` reflected).
- Every **section** starts at a multiple of **64** bytes. Every **page**
  starts at a multiple of 8 bytes within its section. Padding is zero, and a
  full verification checks that it is.
- A file is written once and never changed. The extension is `.ugi`.

### 4.2 Layout

```text
┌────────────────────────────────────┐ 0
│ header (80 bytes)                  │
│ section directory (40 bytes each)  │
│ META   metadata (JSON)             │  THE PRELUDE
│ PROO   page directory roots        │  what a reader holds to plan any read
│ TOPK   top-k lists                 │
│ DEAD   dead node ids               │
│ KBKT, PDIR that fit the budget     │
├────────────────────────────────────┤ prelude length
│ KBKT, PDIR that did not fit        │  THE OPEN REGION
│                                    │  fetched whole, or a chunk on demand
├────────────────────────────────────┤ open length
│ KCOL / PAGE   key columns          │
│ KREC          key index records    │  DATA
│ PAGE          adjacency, out       │  read by range
│ PAGE          adjacency, in        │
│ NCOL          node columns         │
│ ECOL          edge columns         │
├────────────────────────────────────┤
│ footer (16 bytes)                  │
└────────────────────────────────────┘ file length
```

The split into three regions is the answer to the v0 draft's open question
about a 1.2 MiB open request (section 4.6).

### 4.3 Header

80 bytes at offset 0.

| Offset | Size | Field |
|---|---|---|
| 0 | 8 | magic: `89 55 47 49 0D 0A 1A 0A` (`\x89UGI\r\n\x1a\n`) |
| 8 | 2 | major version: 1 |
| 10 | 2 | minor version: 0 |
| 12 | 4 | header length: 80 |
| 16 | 8 | incompatible feature bits |
| 24 | 8 | compatible feature bits |
| 32 | 8 | file length |
| 40 | 4 | prelude length |
| 44 | 4 | open length |
| 48 | 4 | number of sections |
| 52 | 4 | section entry length: 40 |
| 56 | 16 | file id |
| 72 | 4 | CRC-32 of the section directory |
| 76 | 4 | CRC-32 of bytes 0..76 |

The magic follows PNG's: a byte above 127 catches a transfer that strips the
top bit, and the CR LF, control-Z and LF catch one that rewrites line endings.

A reader checks, in this order, and refuses the file at the first failure:

1. the magic;
2. the major version equals 1 (else *unsupported*);
3. the header length is between 80 and 4,096;
4. the CRC of bytes 0..76;
5. no incompatible feature bit it does not know is set (else *unsupported*);
6. at most 65,536 sections; a section entry length between 40 and 1,024;
7. `header length + sections x entry length <= prelude length <= open length`
   and `open length + 16 <= file length`.

**The file id** names the file's content, for caches and file names. It is
128 bits computed from the bytes that describe the file: the header's first 56
bytes and the whole section directory, which holds every section's length and
CRC. With `FNV(basis, bytes)` the 64-bit FNV-1a hash from offset basis `basis`
(prime `0x100000001b3`) and `mix64` as in section 4.9:

```text
a = FNV(0xcbf29ce484222325, bytes)
b = FNV(0x84222325cbf29ce4, bytes with every byte XOR 0x5a)
a = mix64(a);  b = mix64(b XOR a)
file id = a (8 bytes, little-endian) then b (8 bytes, little-endian)
```

It is **not** a cryptographic hash. It detects accident, not malice
(section 9). Its strength is bounded by what it hashes: the sections' lengths
and 32-bit CRCs. Two different files of the same layout collide when every
section CRC collides, which chance does not produce and an attacker can. Two writes of the same input with the same options give the same
bytes and the same id.

### 4.4 Section directory

At offset `header length`: one entry per section, `section entry length` bytes
each. A reader uses the first 40 bytes of an entry and skips the rest.

| Offset | Size | Field |
|---|---|---|
| 0 | 4 | tag: four ASCII bytes |
| 4 | 4 | flags: zero in version 1.0, ignored by a reader |
| 8 | 8 | offset |
| 16 | 8 | length in bytes |
| 24 | 8 | element count (pages, records, values) |
| 32 | 4 | element width in bytes; 0 for variable |
| 36 | 4 | checksum: CRC-32 of the section's bytes; for a `PAGE` section, see below |

A reader checks that each section lies between the header and the footer,
that `offset + length` does not overflow, and, when the width is not zero,
that `count x width = length`.

| Tag | Section | Width | Region |
|---|---|---|---|
| `META` | Metadata, JSON (4.5) | 0 | prelude |
| `PAGE` | The pages of a paged section (4.6) | 0 | data |
| `PDIR` | A page directory: 8 bytes a page | 8 | prelude if it fits, else open |
| `PROO` | A page directory's root: 16 bytes a chunk, plus one | 16 | prelude |
| `KCOL` | An integer key column: `i64` a node | 8 | data |
| `KREC` | Key index records (4.9) | 12 | data |
| `KBKT` | Key index bucket starts: `u32` a bucket, plus one | 4 | prelude if it fits, else open |
| `NCOL` | A node column, fixed width (4.10) | 4 or 8 | data |
| `ECOL` | An edge column, fixed width, in out-adjacency slot order (4.10) | 4 or 8 | data |
| `TOPK` | A top-k list of a node column | 12 | prelude |
| `DEAD` | Dead node ids, ascending `u32` | 4 | prelude |

A section is **named by its index** in the directory; the metadata refers to
sections by index. A reader **skips tags it does not know**. Several sections
may share a tag (there is one `PAGE` section per adjacency and per string key
column).

**The checksum of a `PAGE` section is the CRC-32 of its pages' CRC fields**:
the last four bytes of each page, concatenated in page order. It is not the
CRC of the section's bytes, for a reason worth spelling out. Each page ends
in the CRC of what precedes it, and the CRC-32 of any block that ends in its
own CRC is a constant. So the CRC of a run of such pages depends only on
their lengths, not on their contents. The first prototype used the plain CRC
here; two files with the same page lengths and different edges then had the
same file id. `tests/spec.rs` holds that case.

**Decision: one level of section directory.** A file has tens of sections,
not thousands: 3 per adjacency, 2 per key index, 1 or 3 per key column, 1 or
2 per node column. A graph with 20 edge tables stored both ways has about 150
sections, 6 KiB of directory. The two-level structure is inside the paged
sections, where the count is large.

### 4.5 Metadata

The `META` section is a JSON object. The directory is physical (where bytes
are). The metadata is logical (what they mean).

```json
{
  "format": "ursa-graph-index",
  "kind": "base",
  "epoch": 0,
  "node_start": 0, "node_count": 34,
  "page_size": 32768, "order": "hot-community", "hot_nodes": 0,
  "groups": [
    {"table": "member", "first": 0, "count": 34, "key_type": "int64",
     "keys": {"section": 1}}
  ],
  "key_indexes": [
    {"table": "member", "key_type": "int64", "records": 2, "buckets": 3}
  ],
  "edge_tables": [
    {"name": "ties", "source": "member", "destination": "member",
     "out": {"codec": "varint-gap", "edges": 78,
             "pages": 4, "dir": 5, "root": 6, "dir_chunk": 4096},
     "in":  {"codec": "varint-gap", "edges": 78,
             "pages": 7, "dir": 8, "root": 9, "dir_chunk": 4096}}
  ],
  "columns": [{"name": "pagerank", "type": "f64", "section": 10, "topk": 11}],
  "dead": 12,
  "writer": "ursa-format 0.16.0-dev",
  "properties": {}
}
```

| Member | Required | Meaning |
|---|---|---|
| `format` | yes | `"ursa-graph-index"` |
| `kind` | yes | `"base"` or `"delta"` |
| `epoch` | yes | The id epoch (5.6) |
| `node_start`, `node_count` | yes | The node ids this segment introduces: `node_start .. node_start + node_count`. A base starts at 0. |
| `page_size` | yes | The adjacency page size the writer aimed for. Informational. |
| `order` | no | The node order's name. Informational: no reader depends on it. |
| `hot_nodes` | no (0) | Nodes `0 .. hot_nodes` are the most read (4.8) |
| `groups` | no (none) | Runs of node ids of one vertex table, with their key column |
| `key_indexes` | no | One per vertex table |
| `edge_tables` | no | Each with `out`, `in`, and in a delta `del_out`, `del_in`; in a base, optional `columns` (edge columns, as node columns but without `topk`) |
| `columns` | no | Node columns |
| `dead` | no | The index of the `DEAD` section |
| `writer` | no | Who wrote the file |
| `properties` | no | Free-form: the source binding (6) and the graph's definition (7) |

Rules:

- A reader **ignores members it does not know**, at every level.
- `kind`, `key_type`, a column's `type` and an adjacency's `codec` are closed
  sets in a given reader. An unknown value is *unsupported*, not *corrupt*.
- Every section index is checked: it exists, has the expected tag and width,
  and the counts agree (a key column has its group's count; a node column has
  `node_start + node_count` values).
- The groups must be contiguous: each starts where the one before ends, the
  first at `node_start`, and their counts add up to `node_count`.
- The writer emits members in sorted key order with no whitespace, so the
  bytes are a function of the content.

**Decision: JSON for metadata, binary for data.** The metadata is a few
hundred bytes to a few KiB and is read once. JSON makes the file inspectable
with `head -c` and makes "ignore what you do not know" free. *Rejected:*
FlatBuffers or Protobuf (a schema compiler and a dependency for no measurable
gain at this size); a fixed binary struct (the v0 draft's header fields; every
new field then needs a version).

### 4.6 Paged sections

Adjacency and string key columns are **paged sections**: a variable number of
bytes for each node of a run, cut into pages, found through a two-level
directory. Only the meaning of a node's bytes differs.

A paged section is three directory sections: `PAGE` (the pages), `PDIR` (8
bytes a page) and `PROO` (the root).

#### A page

```text
offset  size  field
     0     4  first node
     4     4  node count (at least 1)
     8     8  first slot: the items (edges) the section holds before this page
    16     1  flags: bit 0 wide, bit 1 sparse
    17     3  zero
    20     4  body length
    24     …  sparse only: the node ids, u32 each, ascending
     …     …  offsets: count + 1 of them, u16 (u32 if wide), from 0 to the
              body length: where each node's bytes start in the body
     …     …  body: every node's bytes, one after another
     …     …  zero padding, to make the page's length a multiple of 8
  last     4  CRC-32 of every byte of the page before it
```

- A **dense** page holds the nodes `first .. first + count`. A base uses
  dense pages.
- A **sparse** page lists its nodes. A delta uses sparse pages, because the
  nodes it touches are scattered.
- **Wide** is set when the body is longer than 65,535 bytes, so offsets need
  32 bits.
- A reader checks: the length is a multiple of 8 and at least 32; unknown flag
  bits and the three zero bytes are zero; the count is not zero; the parts add
  up to the page's length exactly; the first offset is 0 and the last is the
  body length; each node's offsets do not go backwards.

A writer closes a page before the node that would push it past the target
size, so pages are at most the target, except that **a node whose bytes alone
exceed the target gets a page of its own**, of whatever size. A dense writer
also closes a page at a gap in the node ids (the end of a vertex table's run).

#### The directory, in two levels

`PDIR` has 8 bytes a page, in page order: the page's first node (`u32`) and
its offset (`u32`), in **units of 8 bytes from the first page of its chunk**.
A **chunk** is `dir_chunk` consecutive pages (4,096 by default, so 32 KiB of
entries). A page ends where the next begins.

`PROO` has 16 bytes a chunk, then one final entry:

| Size | Field |
|---|---|
| 4 | the chunk's first node |
| 4 | CRC-32 of the chunk's directory entries |
| 8 | offset of the chunk's first page within the `PAGE` section |

The final entry holds `0xFFFFFFFF`, 0 and the length of the `PAGE` section.

To find node `v`: binary-search the root for the last chunk whose first node
is at most `v`; fetch that chunk's entries if they are not cached (their
range is arithmetic: `dir offset + 8 x dir_chunk x chunk`); binary-search
them for the page; fetch the page; find the node in it (subtraction for a
dense page, binary search for a sparse one).

**The root is always in the prelude.** A chunk is in the prelude if the
writer's prelude budget (512 KiB by default) had room for its whole `PDIR`
section, else in the open region. A reader chooses:

- **small open:** read the prelude only. The first read that needs a chunk
  from the open region pays one more round, once; the chunk is then cached.
- **full open:** read through the open length. No read ever pays for a
  directory.

**Decision: two levels, and the reader chooses how much to open.** This
settles the v0 question. One level put every page's entry in the open
request: 136 KiB for the 6M-node graph, about 4 MiB projected for Bluesky
(section 12.8). Two levels keep the prelude under the budget at any size and
cost one extra round on first touch of a region of 4,096 pages (128 MiB of
adjacency). A reader that prefers latency to bytes fetches the open region in
the background right after the prelude. *Rejected:* delta-coded varint
directory entries as PMTiles uses (smaller, but a chunk must then be decoded
whole before a binary search; fixed 8-byte entries are searched in place and
are 32 KiB a chunk already).

**Decision: page size is per file, default 32 KiB for adjacency, 8 KiB for
string keys.** The metadata records the target; a reader never depends on it,
since every page says its own length through the directory. Measured (12.3):
requests do not change with page size, bytes do. 16 KiB pages move 16% fewer
bytes for a 1-hop and 36% fewer for a 2-hop than 32 KiB, and double the
directory (270 KiB against 136). 64 KiB moves 33% and 73% more. 32 KiB is the
middle; a writer for a browser audience may choose 16. String keys are read a
key at a time, so their pages are smaller: 8 KiB key pages cut the bytes of a
1-hop that names its neighbours from 332 to 153 KiB against 32 KiB key pages.

### 4.7 Adjacency encoding

A node's bytes in an adjacency are its neighbours' ids **in ascending order**,
each stored as the **gap** from the one before (the first as is), each gap a
**LEB128 varint**: seven bits a byte, low bits first, the top bit set on every
byte but a value's last. A parallel edge is a gap of 0, so multiplicity is
kept. This is codec `"varint-gap"`, the only one in version 1.

It is byte for byte the segment encoding of the engine's compressed layout
(`ursa_core::packed`, #173).

A reader checks while decoding: no varint is longer than five bytes; none is
cut off by the end of the node's bytes; every decoded id is below the number
of node ids. The number of neighbours is the number of bytes without the top
bit, so a degree is read without decoding.

**Edge slots.** The `first slot` of a page plus the neighbour counts of the
nodes before `v` in the page give the position of `v`'s first edge in the
adjacency's order. That position is a stable name for an edge within one
file. It is where an edge column would be read (4.10).

**Decision: varint gaps, no general compression.** Measured on the 6M-node
graph, bytes an edge of the out-adjacency:

| Encoding | Bytes an edge |
|---|---|
| Raw `u32` | 4.00 |
| Elias-Fano, estimated (`2 + ceil(log2(n / d))` bits a neighbour) | 2.42 |
| Varint gaps, in pages with headers, offsets and CRCs | 1.89 |
| Varint gaps, bare | 1.81 |
| The same pages under zstd level 3, and level 19 | x 0.93, x 0.93 |

- **zstd per page: no.** It saves 7 to 10% on a social-shaped graph, at either
  level. Varint gaps of well-ordered ids are already high-entropy bytes. It
  would add a decompressor to every reader (the largest dependency of a WASM
  build by far) and a decompression-bomb surface for untrusted files. The
  `codec` member leaves the door open. One counter-example was measured:
  on the small, dense airline graph (12.6) zstd gave x 0.57. A graph of
  1,378 nodes fits in one request either way.
- **Elias-Fano: no.** With quasi-succinct lists a neighbour costs about
  `2 + log2(n/d)` bits whatever the order. Good ordering makes varint gaps
  beat it, and varints decode a byte at a time with no bit manipulation.
  Elias-Fano's strength is skipping inside a list (fast intersection), which
  matters for triangle counting on mapped data, not for range reads. The
  airline graph is again the exception (0.87 estimated against 1.04 bytes an
  edge): when lists are long relative to `n`, Elias-Fano wins. It is the
  natural second codec.
- **WebGraph/BV reference compression and Zuckerli: no.** They reach 1 to 2
  bytes an edge on social graphs and far less on web graphs by copying from
  nearby lists, at the cost of a decode that depends on other nodes' lists.
  The gain on social graphs over well-ordered varints is small (Zuckerli
  reports about 12 bits an edge on twitter-2010; varint gaps here are 14 to
  19), and a reference chain across a page boundary would cost a round.
- **The first neighbour relative to the node itself: no.** Measured worse
  (1.89 against 1.81 bare) because hot-first ordering sends most first
  neighbours to small ids.

### 4.8 Node order

Nodes are numbered by the writer. **Any order gives a correct file.** The
order decides two things: how many pages a neighbourhood touches, and how
small the gaps are.

The prototype's default, `hot-community`:

1. **Hot nodes first.** The `hot_nodes` nodes of highest in-degree (16,384 by
   default) are nodes `0 .. hot_nodes`. Every column is a flat array by node
   id, so the hot nodes' values are one prefix of each column, which a reader
   fetches once and keeps (256 KiB for an `i64` key and two 4-byte columns).
   Most neighbour lists are mostly hot nodes, so most of a 1-hop's key and
   score reads are then cache hits.
2. **Then communities.** The rest are grouped by community, the largest
   community first, by in-degree inside a community. The prototype finds
   communities by label propagation with a size cap. The cap matters: without
   it the labels of the few most popular nodes flood a heavy-tailed graph and
   everything lands in one community.

Measured on the 6M-node graph (12.2): against the in-degree order the engine
already has (#172), `hot-community` cuts the out-adjacency from 2.42 to 1.89
bytes an edge, 1-hop requests from 22 to 10 at the median, and 1-hop bytes
from 162 to 99 KiB. BFS order was worse than in-degree on every measure.

**Decision: the order is the writer's choice and is recorded by name only.**
The default is hot-first then communities. A production writer should use the
engine's Louvain or a Rabbit-order pass in place of the prototype's label
propagation; the format does not change. *Rejected:* fixing one order in the
spec (orders will improve; readers must not care).

With several vertex tables, each table's nodes are one or more contiguous
runs (*groups*), and the order applies within a table.

### 4.9 Keys and the key index

A vertex table's keys are all `int64` or all `bytes`. Different tables of one
graph may differ (Ursa supports edges between vertex tables of different key
types).

**Key columns** give a node's key:

- `int64`: a `KCOL` section, one `i64` a node of the group, read by slot.
- `bytes`: a paged section (4.6). A node's bytes are its key.

**The key index** of a table gives a key's node. It is hashed, so the reader
computes where a key is:

```text
bucket     = (hash(key) x n_buckets) >> 64          n_buckets = KBKT count - 1
KBKT       n_buckets + 1 values, u32: bucket b's records are starts[b] .. starts[b+1]
KREC       12 bytes a record
```

- An **integer** key's record is `(key i64, node u32)`. Records of a bucket
  are sorted by key (signed). A match is exact.
- A **bytes** key's record is `(hash u64, node u32)`, sorted by hash. A match
  is a **candidate**: the reader confirms it by reading that node's key, in
  the same round as whatever it reads of that node next. Two keys with the
  same 64-bit hash are both candidates; the reader checks both.

A writer aims for 2,048 records a bucket (24 KiB). Dead nodes are not in a
key index. A reader checks that a bucket's two starts are ordered and within
the record count, that the bucket is within the page limit, and that every
node a record names is one this segment introduced.

The hashes are part of the format:

```text
mix64(x):   x ^= x >> 30;  x *= 0xbf58476d1ce4e5b9
            x ^= x >> 27;  x *= 0x94d049bb133111eb
            x ^= x >> 31                              (SplitMix64's finalizer)
hash(int k)     = mix64(k as u64)
hash(bytes b)   = mix64(FNV-1a-64(b))                 (basis 0xcbf29ce484222325)
```

A lookup is: 8 bytes of `KBKT` (cached with the prelude, or one round), then
one bucket of `KREC` (one round). So a lookup is one round when the bucket
starts are in the prelude, which they are up to tens of millions of nodes
(77 KiB for Bluesky's 39.65M).

**Decision: a hashed index, not the v0 draft's sorted one.** The sorted index
needed each page's first key in the open request. For integer keys that is
8 bytes a page; for string keys it is a prefix of unknown length, and DIDs
share a long prefix. The hashed index needs 4 bytes a bucket whatever the key
type, and string keys cost 12 bytes a record however long they are. *What is
given up:* prefix and range lookups on keys (`key LIKE 'did:plc:ab%'`). Those
go to the source Parquet, which is sorted and has statistics. *Rejected too:*
the current index's open-addressing table (a slot, then the key to compare,
then again on a collision: dependent rounds; measured at 3 rounds for a
lookup).

Not built: composite keys (a writer would encode them as one byte string;
the encoding is not specified yet).

### 4.10 Node columns, scores and top-k

A **node column** (`NCOL`) is a flat array with one fixed-width value per node
id of a base: `u32`, `u64`, `i64`, `f32` or `f64`. A reader fetches the 4 KiB
block around the slot it wants, so nearby slots share a request.

Columns are for **what Ursa computes**, not for what the user stores:
PageRank, a component id, a community label, a degree. That is URSA-137. A
column may have a **top-k list** (`TOPK`, 12 bytes an entry: node `u32`, value
`f64`), highest value first, ties by node id, dead nodes left out, 1,000
entries by default. It lives in the prelude, so "the 100 highest PageRank"
costs no request, and the keys of those nodes are in the hot prefix when the
score follows in-degree.

In a table, columns are read from the base. A node newer than the base has
no value (`NaN` in the prototype's API). A reader must drop top-k entries
whose node a later delta deleted.

**Decision: user properties stay in Parquet.** Node and edge properties are
wide, typed, nullable, and already stored once in the user's Parquet or
Iceberg tables, with statistics, encodings and a page index that a graph file
would have to reinvent. The index stores topology, keys and computed columns.
A query that needs a property joins by key, as Ursa does today. *What this
costs:* a 1-hop that returns a neighbour's `name` needs a second system
(Parquet by key). The measured mitigation is that keys and scores, the two
columns almost every neighbourhood query wants, are in the file.

**Edge columns.** An **edge column** (`ECOL`) is a flat array with one
fixed-width value per out-edge of an edge table, in out-adjacency slot order:
slot *s* is the *s*-th edge in the order the out pages list them (each node's
targets ascending, ties by the edge's row). It is listed in its edge table's
`columns` member, never has a top-k list, and is read like a node column: the
4 KiB block around a slot range. A base only: a delta has none, and a reader
asked for edge values over a table with deltas says *unsupported*. A 1-hop
with an edge column (a weighted neighbourhood) costs the same three rounds as
one with a node column: open, the node's pages, then the value blocks of its
slot range.

The bridge's whole-index export (`write_index`) writes these edge columns,
which together carry everything the engine's index holds:

| Column | Where | Meaning |
|---|---|---|
| `ursa.row` | edge column, `u32` or `u64` | the edge's row in the edge plan; the rows not listed are the rows the engine dropped (an endpoint with no vertex) |
| any `f64` column | edge column | a weight, when the caller asks for one |
| `ursa.original_id` | node column, `u32` | the node's id before a relabel, when the engine relabelled |
| `properties.ursa.rows` | metadata | how many rows the edge plan had, kept or dropped |

`read_index` rebuilds the engine's index from them: the edge ids are each
row's rank among the kept rows, and the kept-rows bitmap is rebuilt when any
row was dropped. In-adjacency edge ids are derived, as in index version 7
(URSA-73). Properties stay in Parquet (above): an edge's properties are read
from its source table through `ursa.row`, as the engine does today.

### 4.11 Dead nodes and statistics

`DEAD` lists node ids that are no longer nodes, ascending. In a base, they
are ids kept as holes so that ids stay stable (5.6): they have a key column
entry, no edges, and no key index record. In a delta, they are the nodes the
delta deletes.

**Statistics** in version 1 are the counts the metadata carries: nodes per
group, edges per adjacency, pages per section. A degree is free from a page.
Degree histograms and per-table summaries (what `SUMMARIZE PROPERTY GRAPH`
prints) belong in `properties.stats`; the member is reserved and not written
yet.

### 4.12 Footer and checksums

The last 16 bytes: the file length (`u64`), the header's CRC (`u32`), and
`UGI\n`. The footer lets a full verification detect a file that was cut short
or joined from two. A reader does **not** fetch it to open.

What each checksum covers:

| Bytes | Covered by | Checked |
|---|---|---|
| Header | its CRC | on open |
| Section directory | CRC in the header | on open |
| `META`, `PROO`, `TOPK`, `DEAD` | their section CRCs | on open |
| A `PDIR` chunk | CRC in the root | when first fetched |
| A page | its own CRC | when first fetched |
| A `PAGE` section as a whole | CRC of its pages' CRCs (4.4) | full verification |
| `KCOL`, `KREC`, `KBKT`, `NCOL` | their section CRCs | **only by a full verification** |
| Padding | must be zero | full verification |

So a range read of a fixed-width section is not checked against the file.
Over HTTPS the transport protects it in flight; a bit rotted at rest in a
column is caught only by `verify_all`. This is a known gap. The fix is a
compatible addition: a `BSUM` section of one CRC-32 per 64 KiB block of a
fixed-width section, placed in the open region (19 KiB for Bluesky's key
column). It is not built.

*Rejected:* a cryptographic content hash in the header (the v0 draft's
BLAKE3). It forces the writer to hash every byte and a reader still cannot
verify a range against it. A signed manifest that lists file hashes is the
right place for authenticity (section 9).

### 4.13 Limits of version 1

| Limit | Value | Why |
|---|---|---|
| Node ids in one epoch | 2^32 - 1 | `u32` ids halve adjacency and match the engine |
| Sections | 65,536 | a reader allocation bound |
| Prelude and open region | under 4 GiB (`u32` lengths) | |
| One directory chunk's pages | 32 GiB (a `u32` offset in units of 8) | use a smaller `dir_chunk` |
| Keys in one key index | 2^32 - 1 | `u32` bucket starts |

A graph beyond 4 billion nodes needs a wider id, which is an incompatible
feature bit and a second codec. It is not designed.

### 4.14 Versioning and forward compatibility

| Mechanism | A reader that does not know it |
|---|---|
| Major version | refuses the file |
| Minor version | reads the file |
| Incompatible feature bit | refuses the file |
| Compatible feature bit | ignores it |
| Header longer than 80 bytes | uses the first 80 (the CRC covers 0..76) |
| Section entry longer than 40 bytes | uses the first 40 |
| Section tag | skips the section |
| Metadata member | ignores it |
| `codec`, `kind`, `key_type`, column `type` | refuses with *unsupported* |
| Page flag bit | refuses the page |

A change is **minor** when an old reader still answers correctly: a new
section tag, a new metadata member, a new compatible bit. Anything an old
reader would answer *wrongly* must set an incompatible bit or use a new enum
value, so that it refuses instead. No feature bits are assigned in 1.0.

### 4.15 A worked example

Three people with keys 10, 20, 30; 10 follows 20 and 30. Default options,
nodes in the order given.
`cargo run -p ursa-format --example inspect` writes and prints it.

The file is 1,720 bytes. Most of it is alignment padding: a real file's
sections are far larger than 64 bytes.

```text
version           1.0
header length     80
feature bits      incompatible 0x0, compatible 0x0
file length       1720
prelude length    1472
open length       1472
file id           b73d8f74fc0ab1236dc4bc2bdc4df7dd
CRC-32 of file    61a3f4f4
sections          10

  #  tag   offset      length      count       width  crc32
  0  META  512         605         0           0      9cb54d3d
  1  KCOL  1472        24          3           8      f3d06b91
  2  KREC  1536        36          3           12     1ca32a0a
  3  KBKT  1280        8           2           4      77977087
  4  PAGE  1600        40          1           0      24bfb1e6
  5  PDIR  1344        8           1           8      6522df69
  6  PROO  1152        32          2           16     ca1b5dd8
  7  PAGE  1664        40          1           0      d892ac91
  8  PDIR  1408        8           1           8      6522df69
  9  PROO  1216        32          2           16     ca1b5dd8
```

The metadata (section 0), reformatted here; the file has it on one line with
no spaces. `records`, `buckets`, `keys.section`, `pages`, `dir` and `root`
are section indices.

```json
{
 "columns": [],
 "edge_tables": [
  {
   "destination": "person",
   "in": {
    "codec": "varint-gap",
    "dir": 8,
    "dir_chunk": 4096,
    "edges": 2,
    "pages": 7,
    "root": 9
   },
   "name": "follows",
   "out": {
    "codec": "varint-gap",
    "dir": 5,
    "dir_chunk": 4096,
    "edges": 2,
    "pages": 4,
    "root": 6
   },
   "source": "person"
  }
 ],
 "epoch": 0,
 "format": "ursa-graph-index",
 "groups": [
  {
   "count": 3,
   "first": 0,
   "key_type": "int64",
   "keys": {
    "section": 1
   },
   "table": "person"
  }
 ],
 "hot_nodes": 0,
 "key_indexes": [
  {
   "buckets": 3,
   "key_type": "int64",
   "records": 2,
   "table": "person"
  }
 ],
 "kind": "base",
 "node_count": 3,
 "node_start": 0,
 "order": "given",
 "page_size": 32768,
 "properties": null,
 "writer": "ursa-format 0.16.0-dev"
}
```

The bytes, without the metadata and the padding:

```text
header and section directory
000000  89 55 47 49 0d 0a 1a 0a 01 00 00 00 50 00 00 00  .UGI........P...
000010  00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00  ................
000020  b8 06 00 00 00 00 00 00 c0 05 00 00 c0 05 00 00  ................
000030  0a 00 00 00 28 00 00 00 b7 3d 8f 74 fc 0a b1 23  ....(....=.t...#
000040  6d c4 bc 2b dc 4d f7 dd 77 87 37 f2 38 a7 e2 b9  m..+.M..w.7.8...
000050  4d 45 54 41 00 00 00 00 00 02 00 00 00 00 00 00  META............
000060  5d 02 00 00 00 00 00 00 00 00 00 00 00 00 00 00  ]...............
000070  00 00 00 00 3d 4d b5 9c 4b 43 4f 4c 00 00 00 00  ....=M..KCOL....
000080  c0 05 00 00 00 00 00 00 18 00 00 00 00 00 00 00  ................
000090  03 00 00 00 00 00 00 00 08 00 00 00 91 6b d0 f3  .............k..
0000a0  4b 52 45 43 00 00 00 00 00 06 00 00 00 00 00 00  KREC............
0000b0  24 00 00 00 00 00 00 00 03 00 00 00 00 00 00 00  $...............
0000c0  0c 00 00 00 0a 2a a3 1c 4b 42 4b 54 00 00 00 00  .....*..KBKT....
0000d0  00 05 00 00 00 00 00 00 08 00 00 00 00 00 00 00  ................
0000e0  02 00 00 00 00 00 00 00 04 00 00 00 87 70 97 77  .............p.w
0000f0  50 41 47 45 00 00 00 00 40 06 00 00 00 00 00 00  PAGE....@.......
000100  28 00 00 00 00 00 00 00 01 00 00 00 00 00 00 00  (...............
000110  00 00 00 00 e6 b1 bf 24 50 44 49 52 00 00 00 00  .......$PDIR....
000120  40 05 00 00 00 00 00 00 08 00 00 00 00 00 00 00  @...............
000130  01 00 00 00 00 00 00 00 08 00 00 00 69 df 22 65  ............i."e
000140  50 52 4f 4f 00 00 00 00 80 04 00 00 00 00 00 00  PROO............
000150  20 00 00 00 00 00 00 00 02 00 00 00 00 00 00 00   ...............
000160  10 00 00 00 d8 5d 1b ca 50 41 47 45 00 00 00 00  .....]..PAGE....
000170  80 06 00 00 00 00 00 00 28 00 00 00 00 00 00 00  ........(.......
000180  01 00 00 00 00 00 00 00 00 00 00 00 91 ac 92 d8  ................
000190  50 44 49 52 00 00 00 00 80 05 00 00 00 00 00 00  PDIR............
0001a0  08 00 00 00 00 00 00 00 01 00 00 00 00 00 00 00  ................
0001b0  08 00 00 00 69 df 22 65 50 52 4f 4f 00 00 00 00  ....i."ePROO....
0001c0  c0 04 00 00 00 00 00 00 20 00 00 00 00 00 00 00  ........ .......
0001d0  02 00 00 00 00 00 00 00 10 00 00 00 d8 5d 1b ca  .............]..

section 1 (KCOL)
0005c0  0a 00 00 00 00 00 00 00 14 00 00 00 00 00 00 00  ................
0005d0  1e 00 00 00 00 00 00 00                          ........

section 2 (KREC)
000600  0a 00 00 00 00 00 00 00 00 00 00 00 14 00 00 00  ................
000610  00 00 00 00 01 00 00 00 1e 00 00 00 00 00 00 00  ................
000620  02 00 00 00                                      ....

section 3 (KBKT)
000500  00 00 00 00 03 00 00 00                          ........

section 4 (PAGE)
000640  00 00 00 00 03 00 00 00 00 00 00 00 00 00 00 00  ................
000650  00 00 00 00 02 00 00 00 00 00 02 00 02 00 02 00  ................
000660  01 01 00 00 10 e4 6f 96                          ......o.

section 5 (PDIR)
000540  00 00 00 00 00 00 00 00                          ........

section 6 (PROO)
000480  00 00 00 00 69 df 22 65 00 00 00 00 00 00 00 00  ....i."e........
000490  ff ff ff ff 00 00 00 00 28 00 00 00 00 00 00 00  ........(.......

section 7 (PAGE)
000680  00 00 00 00 03 00 00 00 00 00 00 00 00 00 00 00  ................
000690  00 00 00 00 02 00 00 00 00 00 00 00 01 00 02 00  ................
0006a0  00 00 00 00 9c 3e 6b a5                          .....>k.

section 8 (PDIR)
000580  00 00 00 00 00 00 00 00                          ........

section 9 (PROO)
0004c0  00 00 00 00 69 df 22 65 00 00 00 00 00 00 00 00  ....i."e........
0004d0  ff ff ff ff 00 00 00 00 28 00 00 00 00 00 00 00  ........(.......

footer
0006a8  b8 06 00 00 00 00 00 00 38 a7 e2 b9 55 47 49 0a  ........8...UGI.
```

Reading it by hand:

- **Header.** `b8 06` at 0x20 is the file length 1,720. Prelude and open
  length are both 0x5c0 = 1,472: everything but the key column, the key
  records and the pages is in the prelude. Ten sections of 40 bytes.
- **Key lookup of 20.** One bucket (`KBKT` has two starts, 0 and 3), so the
  bucket is records 0..3 of `KREC`: `(10, 0)`, `(20, 1)`, `(30, 2)`. Key 20
  is node 1.
- **Out-neighbours of node 0.** `PROO` (section 6) has one chunk starting at
  node 0, its pages at offset 0, and the sentinel giving the pages' length,
  40. `PDIR` (section 5) has one page: first node 0, offset 0. The page at
  0x640: first node 0, 3 nodes, first slot 0, flags 0, body length 2; offsets
  `0, 2, 2, 2`; body `01 01`. Node 0's bytes are `01 01`: gaps 1 and 1, so
  neighbours 1 and 2. Nodes 1 and 2 have none. Two zero bytes of padding,
  then the page's CRC `10 e4 6f 96`.
- **In-neighbours.** The page at 0x680: offsets `0, 0, 1, 2`, body `00 00`.
  Node 1's list is the single gap 0: neighbour 0. The same for node 2.
- **Section checksums.** Section 4's is `24bfb1e6`: the CRC-32 of the four
  bytes `10 e4 6f 96`. The two `PDIR` sections are identical, so are their
  CRCs.
- **Footer.** The file length again, the header's CRC `38 a7 e2 b9` again,
  and `UGI\n`.

## 5. The graph table

A segment file is immutable. A graph that changes is a **table**: a directory
of segment files and a chain of manifests.

```text
<table root>/
  latest.json                          a copy of the newest manifest (a hint)
  manifests/00000000000000000001.json  one per commit, never rewritten
  manifests/00000000000000000002.json
  data/base-<file id>.ugi              segment files, never rewritten
  data/delta-<file id>.ugi
```

```mermaid
flowchart LR
  L[latest.json] -. copy of .-> M3
  M1[manifest 1] --> M2[manifest 2] --> M3[manifest 3]
  M3 --> S1[snapshot 1]
  M3 --> S2[snapshot 2]
  M3 --> S3[snapshot 3]
  S1 --> B[base-ab12.ugi]
  S2 --> B
  S2 --> D1[delta-77fe.ugi]
  S3 --> B
  S3 --> D1
  S3 --> D2[delta-c0de.ugi]
```

### 5.1 The manifest

A manifest is one JSON object and is **complete on its own**: it lists every
snapshot still kept, and for each the files that make it up.

```json
{
  "format": "ursa-graph-table",
  "format-version": 1,
  "required-features": [],
  "table-id": "bluesky-follows",
  "version": 3,
  "current-snapshot": 3,
  "snapshots": [
    {
      "id": 3, "parent": 2, "timestamp-ms": 1797465600000,
      "operation": "append", "epoch": 0, "nodes": 39650112,
      "files": [
        {"path": "data/base-ab12….ugi", "kind": "base", "size": 14012345678,
         "prelude": 131072, "open": 4325376, "file-id": "ab12…",
         "node-start": 0, "node-count": 39650000},
        {"path": "data/delta-77fe….ugi", "kind": "delta", "size": 7012345,
         "prelude": 20480, "open": 20480, "file-id": "77fe…",
         "node-start": 39650000, "node-count": 112}
      ],
      "sources": {}
    }
  ],
  "properties": {}
}
```

| Member | Meaning |
|---|---|
| `version` | The manifest's number. Manifest `N` is `manifests/<N as 20 digits>.json`. |
| `current-snapshot` | The id of the snapshot a reader opens by default. |
| `snapshots[].id` | The version of the manifest that added the snapshot. |
| `snapshots[].parent` | The snapshot it was made from, or null. |
| `snapshots[].operation` | `create`, `append`, `compact` or `rebuild`. Informational. |
| `snapshots[].epoch`, `.nodes` | The id epoch and the size of the node id space. |
| `snapshots[].files` | A base, then its deltas in the order they apply. |
| `files[].prelude`, `.open` | The file's prelude and open lengths, so a reader opens every file of a snapshot **in one round**. |
| `files[].file-id`, `.size` | Checked against each file's header when it is opened. |
| `snapshots[].sources` | The source binding (section 6). |
| `required-features` | Names a reader must know. A reader refuses a manifest that lists one it does not. Empty in version 1. |

A reader ignores members it does not know, refuses a `format-version` other
than 1, refuses a path that is absolute or contains an empty, `.` or `..`
part, refuses a snapshot that is not one base followed by deltas, and
refuses a manifest larger than 16 MiB.

**Decision: one level of metadata, no manifest lists.** Iceberg has three
levels (metadata file, manifest list, manifests) because a table has millions
of data files and a query prunes them by partition. A graph snapshot has one
base and a handful of deltas. A manifest that keeps 1,000 snapshots of 10
files each is about 4 MiB. If retention ever makes it large, the first step
is to expire snapshots, not to add a level.

### 5.2 Commit

A writer that read manifest `N`:

1. writes the segment files it adds, each under its content's name
   (`data/<kind>-<file id>.ugi`), with **put-if-absent**;
2. writes manifest `N + 1` with **put-if-absent**;
3. overwrites `latest.json` with the same bytes, best effort.

Step 2 is the commit. Of two writers that both read `N`, exactly one creates
`N + 1`. The other gets a conflict, reads the table again and retries on top
of the winner. Its data files are garbage, collected later.

Put-if-absent on each store:

| Store | How | Checked for this document |
|---|---|---|
| Amazon S3 | `PutObject` with `If-None-Match: *` (since August 2024); a loser gets `412` | AWS documentation |
| Cloudflare R2 | the same header on its S3 API | Cloudflare's S3 compatibility page shows this exact use |
| Google Cloud Storage | `x-goog-if-generation-match: 0` | from memory, not re-checked |
| Azure Blob Storage | `If-None-Match: *` | from memory, not re-checked |
| Local directory | write a temporary file, then hard-link it into place (`EEXIST` loses) | the prototype's `DirStore`, tested with racing threads |

**`latest.json`** exists because a plain HTTPS reader cannot list a directory.
It is written after the commit and may lag or be missing. A reader that
wants the truth probes `N + 1`, `N + 2`, … after reading it until one is not
found (usually one extra request). A reader that can tolerate staleness (a
CDN-fronted browser) uses the hint as is.

**Decision: commit by conditional put of a numbered manifest; no catalog.**
It needs nothing but the object store, works the same on a local directory,
and is what Delta Lake's log and Lance's manifests do. *Rejected:* a mutable
pointer file swapped with compare-and-swap (`If-Match` on an ETag): it works
on S3 but support for conditional overwrite is less uniform than for
create-only, and an immutable numbered history gives time travel for free.
*Rejected for version 1:* a catalog (Iceberg REST, Glue). A catalog earns its
place when several tables must commit together or when access control is
per table. A later binding can register the table's root in one; the files
do not change.

Not handled: a store with neither conditional put nor atomic link. Such a
table has one writer, by convention.

### 5.3 Delta segments

A delta is a segment with `"kind": "delta"`. It holds:

- **new nodes**: groups and key columns for the ids
  `node_start .. node_start + node_count`, and key indexes over them;
- **added edges**: for each edge table, `out` and `in` adjacencies in sparse
  pages, over the nodes that gain edges;
- **deleted edges**: `del_out` and `del_in`, the same shape, listing for each
  node the neighbours to remove;
- **deleted nodes**: the `DEAD` section.

A delta always stores both directions, so that a reader never has to scan it.

**What a delta means.** Deltas apply in order. Each one, to the graph before
it:

1. adds its new nodes, whose ids continue the id space;
2. deletes its deleted edges: for each `(source, destination)` it lists, one
   copy of that edge if there is one (a parallel edge is listed once per copy
   to delete; a delete of an edge that is not there does nothing);
3. adds its added edges;
4. deletes its dead nodes and every edge at them, for good. A node id is
   never used again, so an edge a later delta adds at a dead id is not an
   edge.

Deletes come before adds within a delta. That order is what lets two
consecutive deltas be merged into one delta with the same meaning: the merged
delta deletes `del1 + (del2 - add1)` and adds `(add1 - del2) + add2`, as
multisets. (Merging deltas is specified here and not built.)

A deleted node's key may be used again. The new node has a new id; a lookup
returns the live node.

**Decision: deletes are tombstone lists by node, not deletion vectors.**
Iceberg v3 and Delta Lake mark deleted rows with a bitmap over row positions.
That fits a scan: read the file, skip the marked rows. A graph read asks a
different question: "what was removed from *this node's* list?". A tombstone
adjacency answers it with the same page fetch as everything else, in the
same round, and it is keyed by the endpoints, so it survives a rewrite of the
base and handles parallel edges by count. *When a vector becomes right:* once
edge columns exist (4.10), an edge has a slot, and a per-base bitmap over
slots is the cheap way to hide an edge's column values. It would be an
addition, not a replacement.

### 5.4 Merge on read

A node's neighbours in a snapshot are: its list from the base, then for each
delta in order, minus that delta's deletes, plus its adds, and finally minus
dead nodes. All lists are sorted, so each step is a linear merge.

Every part is found independently of the others: the base page, and for each
delta its added and deleted pages for that node. A reader asks for all of
them in **one round**.

Measured (12.5), one neighbour list on the 6M-node graph, each delta adding
0.2% of the edges and deleting 0.05%:

| Deltas | Rounds | Requests | KiB |
|---|---|---|---|
| 0 | 1 | 1 | 32 |
| 1 | 1 | 3 | 96 |
| 2 | 1 | 5 | 160 |
| 4 | 1 | 9 | 288 |
| 8 | 1 | 17 | 544 |

**Deltas add requests and bytes, never rounds.** The cost is linear in the
number of deltas: two requests and one or two 32 KiB pages each, because a
delta that touches 0.2% of the edges touches most pages' worth of nodes. A
delta's pages are sparse, so a smaller delta page size would cut the bytes;
that is not tuned.

A key lookup asks every segment's key index at once (one bucket a segment),
also in one round.

Not built: a filter in each delta's prelude (a bitmap or Bloom filter of the
nodes it touches) so that a reader skips deltas that have nothing for a
node. With it, the cost of a read grows with the deltas that touch the node,
not with all of them.

### 5.5 Compaction

Two operations, both committed as a new snapshot:

- **Compact** (`operation: "compact"`): read the snapshot whole and write it
  as one base in the **same epoch**. Ids do not change. Dead ids stay as
  holes in the `DEAD` list. The test suite checks that the compacted base is
  **byte for byte** the base a from-scratch build of the same graph writes.
- **Rebuild** (`operation: "rebuild"`): renumber into a **new epoch**. Dead
  ids are dropped, the node order is recomputed, and the writer returns the
  map from old ids to new.

**Policy (a recommendation; not built).** The prototype has the operations
and no scheduler.

| When | Do |
|---|---|
| More than 8 deltas | merge the smallest adjacent deltas into one (5.3) |
| Delta bytes above 10% of the base, or more than 32 deltas' worth of work pending | compact |
| Dead ids above 10% of the id space, or 1-hop requests have drifted 1.5x above the base's at build time | rebuild |

The first two are Lucene's tiered merge in miniature: keep the number of
segments a read must consult bounded, and pay the big rewrite rarely. The
numbers are starting points to be set from the measurement in 5.4 (8 deltas
cost a 1-hop 17 requests) and from write volume.

The prototype compacts by reading every node through the merged view, which
is simple and exact and holds the graph in memory. A production compaction
streams the base's pages and the deltas' pages side by side, since all are in
node order. **Node columns are not carried through compaction in the
prototype**: a compacted base has none. Scores describe the graph they were
computed on, so the right behaviour is to recompute or to carry them marked
with the snapshot they were computed at; that is URSA-137's question.

### 5.6 Stable node ids

Precomputed scores, cached results and any reader holding ids need an id to
keep meaning the same node. The rules:

1. **Within an epoch, ids are append-only.** A new node takes the next id. A
   delta's `node_start` must equal the size of the id space before it; a
   reader refuses a chain that does not line up.
2. **A dead id is never reused.** It stays in the `DEAD` list through
   compaction.
3. **Only a rebuild changes ids**, and it changes the epoch. Two snapshots
   of different epochs are compared through keys, never ids.

New nodes are appended in arrival order, so they do not sit in the locality
order. Locality decays as a graph grows; a rebuild restores it. That is the
price of rule 1.

### 5.7 Time travel and diff

A manifest keeps snapshots until they are expired. A reader opens any kept
snapshot by id, or the last one committed at or before a timestamp. Files
shared between snapshots (the base, earlier deltas) are stored once.

**Graph diff** between two snapshots of one epoch gives the edges added and
removed. When the newer snapshot is the older one plus deltas (the usual
case between compactions, recognised by file ids), the reader looks only at
the nodes those deltas touch, so the cost is the size of the change. A
deleted node needs the older snapshot's in-adjacency to find the edges that
pointed at it. Otherwise every node is compared. Across epochs, diff is
refused; mapping through keys is not built.

### 5.8 Garbage collection

- **Expire** commits a manifest that drops old snapshots.
- **Collect** deletes data files no kept snapshot lists, and manifests older
  than the current one.

Collection is only safe when no reader still uses an older manifest and no
writer is between writing its files and committing. A production collector
keeps anything younger than a grace period (a day, say). **The prototype's
collector has no grace period**: the caller says when. `latest.json` must be
rewritten before older manifests are deleted, or an HTTPS reader that starts
from a stale hint finds its files gone.

### 5.9 What is version 1 of the table, and what is later

| In version 1 (built and tested) | Later |
|---|---|
| Manifests, snapshots, conditional-put commit, conflict and retry | A catalog binding |
| Deltas: node inserts, edge inserts and deletes, node deletes | Delta-delta merge; a touch filter per delta |
| Merge on read, one round | Edge columns and deletion vectors over slots |
| Compact (same ids), rebuild (new epoch), both checked against a reference | A compaction policy and a streaming compactor |
| Time travel by id and timestamp; diff within an epoch | Diff across epochs; branches and tags |
| Expire and collect, caller-timed | Grace periods; orphan detection by listing |

## 6. Binding to source data

An index is derived from tables the user owns. A snapshot must say what it
was built from, so that a reader can tell a stale index and a builder knows
what is new.

Each snapshot has a `sources` member. **The prototype stores it and does not
interpret it.** The proposed content, which reuses the engine's existing
index key (`IndexKey`: a plan fingerprint and file identities):

```json
"sources": {
  "definition-fingerprint": "sha256 of the normalized CREATE PROPERTY GRAPH and its edge plans",
  "inputs": [
    {"role": "edge:follows", "kind": "files",
     "files": [{"location": "s3://b/follows/part-0001.parquet",
                "size": 1234567, "e-tag": "\"9b2c…\"", "modified": 1797465600}]},
    {"role": "vertex:account", "kind": "iceberg",
     "table-uuid": "…", "snapshot-id": 8123456789, "sequence-number": 412}
  ]
}
```

- **Staleness.** A file input is current when every listed file still has
  that size and ETag and the glob matches no other file. An Iceberg input is
  current when the table's current snapshot id is the one recorded. The check
  costs a `HEAD` a file or one metadata read; the reader decides whether to
  use a stale index, refuse, or say so.
- **Incremental build, files.** New files matched by the glob that are not
  in the list are read and turned into a delta of edge inserts. A changed or
  missing file cannot be diffed row by row: it forces a rebuild of that
  input.
- **Incremental build, Iceberg.** The snapshots between the recorded one and
  the current one are walked. Append snapshots give added data files, read
  as inserts. Deletes (position deletes, deletion vectors, overwrites) give
  removed rows only if the removed rows' keys can be read, which needs the
  old data file and the delete file; when that is not possible the builder
  falls back to a rebuild. Row lineage in Iceberg v3 (`_row_id`) would make
  this exact and is not relied on yet.
- **Delta Lake** inputs would record the table version; not designed
  further.

Each delta's snapshot records the inputs **after** it, so the chain of
snapshots is also the chain of source states.

## 7. Property graphs

SQL/PGQ's `CREATE PROPERTY GRAPH` maps onto one index directly.

```sql
CREATE PROPERTY GRAPH social
  VERTEX TABLES (accounts KEY (did), posts KEY (post_id))
  EDGE TABLES (
    follows SOURCE KEY (src) REFERENCES accounts (did)
            DESTINATION KEY (dst) REFERENCES accounts (did),
    likes   SOURCE KEY (did) REFERENCES accounts (did)
            DESTINATION KEY (post_id) REFERENCES posts (post_id));
```

| SQL/PGQ | In the file |
|---|---|
| Vertex table `accounts`, `KEY (did)` | A vertex table named `accounts`: one or more **groups** (runs of node ids), a key column, a key index. Key type `bytes`. |
| Vertex table `posts`, `KEY (post_id)` | The same, key type `int64`. The two tables share **one node id space**. |
| Edge table `follows` | An edge table with `source: "accounts"`, `destination: "accounts"`, and an adjacency per stored direction. |
| Edge table `likes` | `source: "accounts"`, `destination: "posts"`. Its out-adjacency has pages only over the `accounts` runs; its in-adjacency only over `posts`. |
| Labels | Version 1: a label is a table name. |
| Properties | Not in the file (4.10). |
| The statement itself | Stored in `properties.definition`, for people and for the source fingerprint. |

One id space for all tables means a traversal that crosses edge tables
(`account -likes-> post <-likes- account`) never translates ids. The group a
node id falls in gives its table by binary search over the groups.

Each edge table is its own pair of paged sections, so a query over `follows`
never touches `likes` pages. A pattern over several edge tables reads each
table's adjacency for the frontier, in the same round.

Not covered: a vertex table without a key (edge-only graphs get keys from
the edge endpoints, as today); composite keys; one table with several labels;
edge tables whose endpoints are several vertex tables.

## 8. Reader strategy

### 8.1 The reader does no I/O

A read is a plain function of the bytes fetched so far. It asks a context for
the ranges it needs. If any is missing it notes all of them and reports
*pending*. A driver fetches the missing ranges **in one round** and runs the
function again.

```text
loop:
    result = operation(cache)        # may note missing ranges
    if result is ready: return it
    fetch every noted range, coalesced, in parallel   # one round
    add them to the cache
```

This is why the core needs no async runtime, why the same code serves a map,
an object store and `fetch`, and why "how many rounds does this take" is
something the tests assert: the number of rounds is the length of the longest
chain of dependent reads, because everything nameable goes out together.

A conforming reader need not be built this way. It must be able to meet the
budgets of section 3.

### 8.2 Coalescing and prefetch

- **Coalesce** ranges of one file in one round that are within 16 KiB of each
  other into one request, gap included.
- **Parallelise** the requests of a round. Do not use multi-range requests
  (`Range: bytes=a-b,c-d`): CDNs and object stores handle them unevenly.
  HTTP/2 or HTTP/3 multiplexes single-range requests on one connection.
- **Hot prefix.** After opening, fetch nodes `0 .. hot_nodes` of each column
  and of an integer key column once and keep them. A reader may attach this
  to the first round that misses, so it never costs a round of its own.
- **Open region.** A latency-first reader fetches it in the background after
  the prelude.
- **Speculate across candidates.** A string-key 1-hop reads each candidate's
  key page and adjacency page in the same round, and uses the one that
  matches.

### 8.3 Caching

- Cache by **file id and byte range**. Files are immutable, so an entry never
  goes stale.
- **Pin** what the open read; evict the rest least recently used under a byte
  budget (1 GiB by default in the prototype, which evicts everything unpinned
  at once: crude, and fine for measuring).
- Remember which pages and chunks passed their CRC, and check each once.
- On a machine with a disk, the engine's block cache for remote files (PR
  633, 1 MiB blocks keyed by URL and ETag) sits **under** the range source
  and needs no change. Its 1 MiB blocks are larger than a page, so the first
  touch of a region costs more bytes and later touches are free.

### 8.4 CDN friendliness

| Object | Name | Cache header |
|---|---|---|
| Segment file | `data/<kind>-<file id>.ugi`, content-named | `Cache-Control: public, max-age=31536000, immutable` |
| Manifest | `manifests/<number>.json`, never rewritten | the same |
| `latest.json` | fixed name, overwritten | `max-age=60` or `no-cache` |

Range requests on an immutable object cache well on CDNs that cache by
range. A file opened through a manifest needs no validator: its name is its
content. A bare file opened by URL can be replaced under the same name; a
reader then sends `If-Match` with the first response's ETag where the server
supports it, and otherwise relies on the header's file id, which it sees
again on any later read of the prelude. (The prototype does neither over a
network, because it has no network source.)

### 8.5 Scans

A full scan reads the page directory, then the pages front to back in
requests of a window (8 MiB in the prototype), and keeps nothing. Over a
network a scan is bandwidth-bound: 272 MiB for the 6M-node out-adjacency in
35 requests. A scan of a snapshot with deltas merges the base's pages with
each delta's (all in node order); the prototype does this a node at a time
through the merged view.

## 9. Reading untrusted files

A browser opens files from URLs. A reader must treat every byte as hostile.
The rule: **every offset, length, count and id read from a file is checked
before it is used, and every allocation is bounded by bytes actually
received or by a reader limit.**

| Threat | Defence |
|---|---|
| Offsets or lengths outside the file | Each section is checked against the header's file length on open; each range against the real end once a read comes back short. |
| Arithmetic overflow | Checked arithmetic on every product and sum of file values. Comparisons are done in 64 bits before any cast to `usize` (a 32-bit WASM build would otherwise wrap). |
| A huge prelude, page, bucket or directory chunk | Reader limits: prelude 256 MiB, page 1 GiB, a round 4 GiB, an operation 100,000 rounds, sections 65,536, a manifest 16 MiB. Over a limit is a *limit* error, before the fetch. |
| Allocation from a claimed count | Never. Vectors are sized from bytes in hand. |
| Decompression bombs | None possible: no general compression. A varint segment decodes to at most one id a byte, so output is at most 4x input. |
| Varint overruns | At most five bytes a value; a value may not end past its node's bytes. |
| Ids out of range | Every decoded neighbour is checked against the node count; every key index record against the segment's id range; every top-k entry too. |
| Cycles | The format has no pointers that can loop: directory to page, one level each. |
| Deep or huge JSON | The JSON parser's recursion limit (128); metadata bounded by the prelude limit; manifests by 16 MiB. |
| Path traversal from a manifest | File paths must be relative with no empty, `.` or `..` part. A reader resolves them only under the table root. |
| A file swapped for another | The manifest's file id and size are checked against each header. |
| Wrong answers from a damaged file | Checksums (4.12), with the fixed-width gap noted there. |

The defaults are generous because they also serve trusted local files. **A
browser reader should lower them**: prelude 8 MiB, page 64 MiB, round 256 MiB.

What the checks do **not** give: authenticity. CRCs and the file id are not
cryptographic. Someone who can replace a file can make a valid file with
different edges. Trust comes from the transport and the store (HTTPS, bucket
policy) or, later, from a signature over a manifest that lists cryptographic
hashes of its files.

How it is tested (`ursa-format/tests/hostile.rs`): a file cut at every
length errors or answers correctly; every single flipped bit is caught by a
full verification; 10,000 random mutations with **all checksums recomputed**
so that they reach the decoders, each run through every read with checksums
on and off, must return an answer or an error. That found one unchecked
multiplication in the first prototype. A review for this draft found four
more ways to ask for an unbounded read (a directory chunk sized by the file,
an open sized by a manifest, an uncapped round, an uncapped manifest) and one
32-bit truncation; all are fixed and tested. There is no coverage-guided
fuzzing yet.

## 10. Migration from the current index

Today (`ursa-engine/src/database/index_file.rs`): one file per built index
under `<db>.ursa.d/indexes/<hash>.idx`, magic `URSAIDX\0`, **version 7**
(version 8 for string ids of more than 2 GiB, whose offsets are `i64` rather
than `i32`, URSA-45; versions 2 to 6 are still read), raw 64-byte-aligned arrays (`u64` offsets, `u32`
targets, optional edge ids, ids, an open-addressing lookup table, original
ids after a relabel), the in-adjacency and weights as appended chunks, keyed
by the edge plan's fingerprint and the identity of its source files.

The v0 draft asked "a new file, or version 7?". Version 7 has since been
used for something else (URSA-73).

**Decision: a new format with its own magic, crate and version line. The
current index file stays, as the engine's private local cache.**

| | Current index (`.idx`, version 7) | This format (`.ugi`, 1.0) |
|---|---|---|
| Purpose | fastest local kernels | published, range-readable, versioned |
| Audience | this engine build | any reader |
| Layout | global raw arrays | pages, key index, prelude |
| Changes | appended chunks, rewritten on change | immutable files, deltas, snapshots |
| Stability | may change every release | frozen at 1.0, forward compatible |

Mapping, which the bridge (`ursa-format`, feature `ursa-core`) implements for
one vertex table and one edge table:

| Current section | Becomes |
|---|---|
| Out offsets + targets, or compressed byte offsets + bytes | out-adjacency pages (sorted; the compressed layout's segments are copied as they are) |
| In-adjacency chunk | in-adjacency pages |
| Ids (`i64`, or string offsets + bytes) | key column |
| Lookup table (kind 12) | key index |
| Original ids (kind 13) | the `ursa.original_id` node column (4.10) |
| Edge ids, kept-rows bitmap | the `ursa.row` edge column and `properties.ursa.rows` (4.10) |
| Weights chunks | optional `f64` edge columns; the engine recomputes weights from Parquet today |
| Index key (fingerprint, files) | `sources` of the snapshot |

Path:

1. **Now (Labs).** `ursa-format` stands alone. Nothing in the query path
   calls it.
2. **Export and attach.** `COPY GRAPH g TO 's3://…'` writes a table from a
   built index through the bridge. `ATTACH 'https://…' (TYPE graph_index)`
   answers lookups and traversals from it without building anything.
3. **Hydrate.** A local engine that attaches a table and runs a whole-graph
   algorithm decodes it once into its `.idx` cache, keyed by file ids.
4. **Graduate.** The index store writes `.ugi` tables as its durable form and
   treats `.idx` as disposable. Version 7 files keep being read for one
   release.

## 11. The crate and the published spec

**Decision: its own crate, `ursa-format`, and this document published as the
spec.**

- Dependencies: `crc32fast`, `serde_json`. `std` only for `std::fs` in the
  local file source and directory store. No async runtime, Arrow, DataFusion
  or `object_store`.
- `cargo check -p ursa-format --target wasm32-unknown-unknown` passes.
- The bridge to `ursa_core::Topology` and `IdMap` is behind the off-by-default
  feature `ursa-core`, so another engine does not pull the engine in.
- `publish = false` until the format is frozen. Then it is published with a
  name that does not promise more than it is, and the spec moves to the docs
  site with test vectors (the worked example and a delta).

What a second implementation needs from this document: sections 4 and 5 for
bytes, 8.1 for the read algorithm, 9 for the checks. A JavaScript reader of a
base (open, lookup, 1-hop) is an estimated few hundred lines: header and
directory parsing, JSON, two binary searches, a varint loop, CRC-32. That
reader does not exist; writing it is the test of this spec.

## 12. Measurements

Everything here was produced by `ursa-format/examples/measure.rs`. It writes
real files and reads them back through the real reader. **Only the network is
simulated**: the file is in memory and the session counts the rounds,
requests and bytes that would cross a wire. Times in milliseconds come from a
link model (50 ms a round trip, 100 Mbit/s), not from a clock. Section
12.9 is the exception: the same reads, timed against S3 with
`ursa-format/examples/remote.rs`.

### 12.1 Method

```bash
cargo build --release -p ursa-format --example measure
M=./target/release/examples/measure
$M --nodes 2000000 --degree 32 --mu 0.4 --out ursa-format/results/sbm-2m-mu04.json
$M --nodes 2000000 --degree 32 --mu 0.7 --out ursa-format/results/sbm-2m-mu07.json
$M --nodes 6000000 --degree 32 --mu 0.4 --out ursa-format/results/sbm-6m-mu04.json
$M --edges routes.csv --hot 64        --out ursa-format/results/airlines-t100.json
```

- **Synthetic graphs.** The generator of the v0 simulation
  (`spikes/range-format/sim.py`), ported: a directed degree-corrected
  stochastic block model, heavy-tailed degrees, a fraction `mu` of each
  node's edges leaving its community, ids shuffled. Seed 7. 6M nodes and
  151.4M edges is the largest graph this 15 GiB, 4-core container builds
  with every order and baseline in memory.
- **A real graph.** The engine's airline example (US DOT T-100 routes):
  1,378 airports and 32,000 routes, with the airport codes as string keys,
  exported with `ursa-format/results/airlines-export.sql`. It is real and it
  is tiny.
- **A large real graph** (12.9): Bluesky's follows before 2024-01-01, the
  benchmark's `bsky23`: 2,476,178 accounts and 95,744,886 follows, with the
  de-identified account ids as integer keys. Fetched from the benchmark
  bucket with `ursa-format/results/fetch-bsky23.py` and measured with
  `--edges-bin … --main-only`.
- **Queries.** 400 seeds for each read, drawn from nodes with at least one
  out-edge, each run **cold**: the cache is dropped to the prelude (and the
  hot prefix, where the configuration has one) before every query. Medians
  and 90th percentiles are reported as p50 / p90.
- **1-hop** returns the neighbours with their keys and one score, both
  directions measured. **2-hop** returns node ids.
- **Machine.** Intel Xeon (cloud container), 4 cores, 15 GiB, rustc 1.97.
  Timings are single-threaded and for comparison with each other only.

### 12.2 Node order (6M nodes, 151.4M edges, mu 0.4, 32 KiB pages)

| Order | File MiB | Out B/edge | 1-hop requests | 1-hop KiB | 2-hop requests | 2-hop KiB |
|---|---|---|---|---|---|---|
| As given (shuffled) | 951 | 2.89 | 28 / 129 | 160 / 600 | 18 / 86 | 567 / 2,769 |
| In-degree (#172) | 883 | 2.42 | 22 / 92 | 162 / 626 | 15 / 71 | 502 / 2,450 |
| BFS | 894 | 2.61 | 24 / 104 | 160 / 622 | | |
| **Hot, then communities** | **707** | **1.89** | **10 / 42** | **99 / 264** | **9 / 37** | **311 / 1,206** |

The file sizes include **both directions**, an `i64` key column, the key
index and two 4-byte node columns. Rounds are 3 for the 1-hop and 3 for the
2-hop in every row.

The default layout in full:

| | |
|---|---|
| Prelude | 160 KiB, of which 136 KiB is page directories (17,347 pages) |
| Hot prefix, fetched once | 256 KiB (16,384 nodes: key and two columns) |
| Key lookup with two columns | 2 rounds, 3 requests, 32 KiB |
| 1-hop out, ids only | 2 rounds, 2 requests, 56 KiB |
| 1-hop out, keys and a score | 3 rounds, 10 / 42 requests, 99 / 264 KiB, 158 / 172 ms modelled |
| 1-hop in, keys and a score | 3 rounds, 10 / 30 requests, 104 / 228 KiB |
| 2-hop | 3 rounds, 9 / 37 requests, 311 / 1,206 KiB |
| Top-k | 0 requests |
| Build | about 31 s, most of it label propagation; 8 to 13 s for the simple orders |

With the **small open** (prelude 13 KiB, directories fetched on demand) the
first 1-hop is 4 rounds, 116 KiB and 208 ms modelled, and the first 2-hop is
4 rounds (5 at worst). That is the cost of not reading 147 KiB up front.

**Does the order hold on a less clustered graph?** 2M nodes, 54.0M edges, mu
0.7 (70% of edges leave the community): hot-community is 1.97 B/edge against
2.09 for in-degree; 1-hop 12 / 46 requests and 97 / 264 KiB against 17 / 57
and 159 / 515. The gain is smaller and still there, mostly from the hot
prefix.

### 12.3 Page size (6M nodes, hot-community)

| Page | Directory KiB | Out B/edge | 1-hop KiB | 2-hop KiB |
|---|---|---|---|---|
| 16 KiB | 270 | 1.89 | 83 / 252 | 199 / 741 |
| **32 KiB** | 136 | 1.89 | 99 / 264 | 311 / 1,206 |
| 64 KiB | 68 | 1.89 | 132 / 296 | 537 / 2,325 |
| 256 KiB | 18 | 1.96 | 324 / 492 | 1,561 / 8,470 |

Requests are 10 / 42 for the 1-hop at every size. Page size trades bytes a
read against bytes of directory, and nothing else.

**String keys** (the same graph with 16-byte string keys; adjacency pages
32 KiB):

| Key page | File MiB | Lookup | 1-hop requests | 1-hop KiB | Directory KiB |
|---|---|---|---|---|---|
| 32 KiB | 856 | 2 rounds, 4 requests, 64 KiB | 13 / 45 | 332 / 1,099 | 184 |
| **8 KiB** | 857 | 2 rounds, 4 requests, 40 KiB | 14 / 49 | 153 / 500 | 331 |
| 4 KiB | 858 | | 14 / 49 | 124 / 375 | 529 |

A 2-hop that starts from a string key is 4 rounds (the candidate's key is
confirmed alongside its page, then two levels). At 4 KiB the directories
pass the 512 KiB budget and spill into the open region (555 KiB), which is
why 8 KiB is the default.

### 12.4 Against the engine's layout, and against the simulation

**The engine's current layout, read in place, is modelled, not measured on a
real `.idx` file.** The harness lays out the same arrays (an
open-addressing key table, `u64` offsets, `u32` targets, ids; out direction
only) and counts the dependent reads a range reader would make, fetching all
candidates of a probe window in one round. 6M nodes:

| Read | Engine layout, in place | This format |
|---|---|---|
| Size | 726 MiB, one direction, 4.32 B/edge | 707 MiB, both directions, 1.89 B/edge |
| Key lookup | 3 rounds (4 at worst), 6 requests, 24 KiB | 2 rounds, 3 requests, 32 KiB |
| 1-hop with keys and a score | 5 rounds (6 at worst), 21 / 51 requests, 108 / 328 KiB, 259 / 279 ms | 3 rounds, 10 / 42 requests, 99 / 264 KiB, 158 / 172 ms |
| 2-hop | 6 rounds, 24 / 88 requests, 96 / 289 KiB | 3 rounds, 9 / 37 requests, 311 / 1,206 KiB |

The engine's layout moves **fewer bytes** for a 2-hop: it fetches exactly
the slices it needs, where pages bring neighbours' lists along. It pays for
that in rounds. Over a 50 ms link, rounds dominate.

**The v0 simulation's predictions against the prototype** (2M nodes, mu 0.4,
community order, 32 KiB pages, 16,384 hot nodes):

| | Simulation (Python) | Prototype (Rust, real bytes) |
|---|---|---|
| Out B/edge | 2.06 | 1.79 |
| Lookup rounds | 2 | 2 |
| 1-hop rounds | 3 | 3 |
| 1-hop requests | 12 / 46 | 8 / 28 |
| 1-hop KiB | 66 / 124 | 88 / 184 |
| 2-hop requests | 8 / 30 | 7 / 18 |
| 2-hop KiB | 288 / 1,187 | 216 / 631 |
| Open | 330 KiB | 59 KiB prelude + 256 KiB hot prefix |
| Engine layout, 1-hop | 5 rounds, 14 / 42 requests, 12 / 97 KiB | 5 rounds, 20 / 40 requests, 112 / 272 KiB |

The rounds were predicted exactly. Requests came out lower (the size cap on
communities, and coalescing). 1-hop bytes came out higher: the simulation
fetched exact slot ranges of columns, and the prototype fetches 4 KiB
blocks. The engine-layout bytes differ most, because the harness's model
reads 4 KiB blocks where the simulation counted exact slices; neither is a
measurement of the real file.

### 12.5 Deltas (6M nodes)

Each delta adds 0.2% of the edges and deletes 0.05%, and is 6.7 MiB.

| Deltas | Rounds | Requests | KiB |
|---|---|---|---|
| 0 | 1 | 1 | 32 |
| 1 | 1 | 3 | 96 |
| 2 | 1 | 5 | 160 |
| 4 | 1 | 9 | 288 |
| 8 | 1 | 17 | 544 |

(One neighbour list by node id, cold.) Rounds stay at 1. Requests are
`1 + 2 x deltas`.

### 12.6 Encodings

| | 6M mu 0.4 | 2M mu 0.4 | 2M mu 0.7 | Airlines |
|---|---|---|---|---|
| Raw `u32`, B/edge | 4.00 | 4.00 | 4.00 | 4.00 |
| Elias-Fano, estimated | 2.42 | 2.23 | | 0.87 |
| Varint gaps, bare | 1.81 | 1.71 | | 1.04 |
| In pages | 1.89 | 1.79 | 1.97 | 1.13 |
| zstd 3 over the pages | x 0.93 | x 0.90 | x 0.92 | x 0.57 |

zstd 19 gave x 0.93 on the 6M graph, the same as level 3. zstd decodes at
about 710 MiB/s here. Elias-Fano is an estimate from `n` and the degrees,
not an implementation. The first neighbour coded relative to its own node
was worse (1.89 against 1.81).

The airline graph in the format: under 0.2 MiB, the whole file's planning
data in a 13 to 14 KiB prelude, a lookup in 1 round and a 1-hop in 1 to 2
rounds and 32 to 36 KiB. The engine layout modelled on it: 3, 4 and 4
rounds.

### 12.7 Local speed (6M nodes, one thread)

| Full scan of the out-adjacency | M edges/s |
|---|---|
| CSR, `u32` slices | 1,328 |
| Flat varint segments (the engine's compressed layout) | 262 |
| This format through a memory source, checksums on / off | 257 / 266 |
| This format held whole (the mapped case), checksums on / off | 243 / 251 |

| Random neighbour lists | Lists/s |
|---|---|
| CSR slices | 5.4 M |
| This format, warm | 1.34 M |
| This format, first pass | 1.0 M |

A scan over the range interface reads 272 MiB in 35 requests. Checksums cost
about 3% of a scan. The flat varint layout with its offsets is 2.12 B/edge,
so pages (1.89) are smaller than the layout they are cut from, because page
offsets are 16-bit.

**"Held whole" is a `Vec` in memory, not an `mmap` of a file on disk.** Page
faults and the page cache are not in these numbers.

### 12.8 Projection to Bluesky (not measured)

The follow graph the engine is benchmarked on has 39.65M nodes and 2.42B
edges; its current index is 37.3 GiB. Scaling the 6M measurements:

| | Projected |
|---|---|
| File, both directions | 13 to 16 GiB (the current index also holds edge ids; not like for like) |
| Pages | 450,000 to 520,000 |
| Page directories | 3.5 to 4 MiB, in the open region |
| Bucket starts | 77 KiB |
| Prelude | 100 to 150 KiB |
| Cold 1-hop with string keys, small open | up to 5 rounds the first time; 3 after a full open |
| Sequential decode to arrays | about 10 s on one core |

These are arithmetic, not results. Real social graphs have stronger
communities than mu 0.4 in places and none in others. Section 12.9 runs the
2023 part of the same graph (4% of its edges); the whole graph still needs
the EC2 run of stage 1.

### 12.9 Bluesky 2023 over S3 (measured)

The first numbers from a real network. The graph is `bsky23` (12.1): 2.48M
accounts and 95.7M follows. The files sit in the benchmark bucket in
us-east-1, and the reader runs in a cloud container **outside AWS**, about
40 ms from the bucket. The reader is the same code as everywhere else in
this section; only its source changes, to `RemoteSource` (feature `remote`
of the crate): single-range GETs through `object_store`, every request of a
round in flight together, the files of a round (a base and its deltas) read
at once. 400 cold queries a read (100 for the 2-hop), the cache dropped to
the open and the hot prefix before each, the connection kept open between
queries as a server would.

```bash
python3 ursa-format/results/fetch-bsky23.py BUCKET /tmp/bsky23.bin
$M --edges-bin /tmp/bsky23.bin --main-only --write-dir /tmp/ugi --out ursa-format/results/bsky23.json
# upload /tmp/ugi/*.ugi to s3://BUCKET/results/labs-graph-index/bsky23/
cargo run --release -p ursa-format --features remote --example remote -- \
    --url s3://BUCKET/results/labs-graph-index/bsky23 --seeds /tmp/ugi/seeds.json \
    --queries 400 --out ursa-format/results/bsky23-s3.json
```

**The file.** Hot nodes, then communities, 32 KiB pages:

| | As given | Hot, then communities |
|---|---|---|
| File (both directions, keys, 2 columns) | 391 MiB | **355 MiB** |
| Out-adjacency, B/edge | 1.75 | **1.57** |
| 1-hop out requests, p50 / p90 | 13 / 62 | **6 / 25** |
| 1-hop out KiB, p50 / p90 | 125 / 704 | **88 / 272** |
| 1-hop in requests, p50 / p90 | 12 / 91 | **7 / 29** |
| 2-hop requests, p50 / p90 | 8 / 53 | 6 / 53 |

Bluesky's ids are already close to sign-up order, so the given order does
far better here than the shuffled synthetic graphs (1.75 B/edge against
2.89). The default order still halves the requests of a 1-hop and cuts its
90th-percentile bytes by more than half. Label propagation found 352,141
communities, the largest 0.4% of the accounts. Writing the file took 17 s
and 2.5 GiB of memory, in the harness.

**Over S3.** The link: a 32 KiB read takes 42 ms at the median (98 ms at
p90), and 1 MiB takes 48 ms, so a round costs its round trip and almost
nothing for its bytes. The model column is that link put into the formula
of 12.1: rounds x 42 ms plus bytes at 1.3 Gbit/s.

| Read (cold) | Rounds | Requests p50 / p90 | KiB p50 / p90 | Model ms | **Measured ms p50 / p90 / p99** |
|---|---|---|---|---|---|
| Open: prelude, then open region | 2 | 2 | 91 | 84 | 121 (once) |
| Hot prefix (16,384 nodes, pinned) | 1 | | 256 | 44 | 110 (once) |
| Key lookup, with two columns | 2 | 3 / 3 | 32 / 33 | 83 | **79 / 98 / 130** |
| 1-hop out, ids only | 2 | 2 / 2 | 56 / 57 | 84 | **75 / 87 / 146** |
| 1-hop out, keys and a score | 3 | 6 / 25 | 88 / 272 | 125 | **133 / 208 / 371** |
| 1-hop in, keys and a score | 3 | 7 / 29 | 95 / 415 | 126 | **143 / 266 / 473** |
| 2-hop, ids | 3 | 6 / 53 | 237 / 1,776 | 127 | **142 / 219 / 342** |
| One neighbour list, base only | 1 | 1 | 32 | 42 | **38 / 44 / 87** |
| ... with 1 delta | 1 | 3 | 96 | 42 | **42 / 51 / 101** |
| ... with 2 deltas | 1 | 5 | 160 | 43 | **45 / 64 / 107** |
| ... with 4 deltas | 1 | 9 | 288 | 44 | **46 / 69 / 102** |
| ... with 8 deltas | 1 | 17 | 544 | 45 | **52 / 92 / 166** |

What this shows:

- **Rounds, requests and bytes over S3 are exactly the in-memory counts.**
  The harness runs the same seeds from memory and from S3; every count
  matched. So the counts of 12.2 to 12.6 are what a network sees.
- **The median is the round count times the round trip.** The model is
  within 15% of the measured median for every query (the two reads done
  once, the open and the hot prefix, ran slower than modelled, on fresh
  connections). The spec's budgets in rounds (section 3) are the right
  unit.
- **The tail is S3's, and grows with requests.** A round waits for its
  slowest request. A 1-hop at p90 sends 25 requests, and its p90 is 75 ms
  above its median; a lookup sends 3 and is 19 ms above. Fewer requests a
  round (the node order, and a coalescing gap tuned to the store) is worth
  more for the tail than fewer bytes. Hedged requests (a second GET for a
  request slower than the store's p90) are the usual remedy and are not
  built.
- **Deltas cost bytes, not time.** Eight deltas add 6 ms at the median and
  16 requests, because every segment is read in the same round.
- **The stage 1 target is met for this graph from outside AWS**: a cold
  1-hop with keys and a score at 133 ms p50 against 250 ms. From Lambda in
  the bucket's region the round trip is shorter, so this is an upper bound
  for the median; the full graph's pages and open region are larger, so it
  is not a result for the full graph.
- **The engine's layout, read in place** (modelled on this graph, 12.4's
  method): 5 rounds and 18 / 35 requests for the same 1-hop, so about 210
  ms at this link's round trip. Still a model; a real `.idx` over S3 was
  not run.

The open's two rounds took 121 ms and the first `HEAD` (to learn the
file's length) 92 ms; a reader opening through a manifest knows the length
and skips it.

## 13. Related work: what transfers and what does not

Sources read for this draft are marked **[read]** (the specification or
documentation was fetched while writing). Everything else is **from memory**
and should be checked before it is quoted elsewhere; the network here did
not reach arXiv, the Iceberg, GraphAr, Lance or SlateDB sites, or docs.rs.

### Table formats

| System | What it does | Transfers | Does not |
|---|---|---|---|
| **Apache Iceberg** [read: spec on GitHub] | A table is a metadata file that lists snapshots; a snapshot points at a manifest list, which points at manifests, which list data files with statistics. A commit is an "atomic swap of one table metadata file for another", arbitrated by a catalog. v3 adds deletion vectors stored in Puffin files and row lineage (`_row_id`). | Immutable files plus a small root. Snapshots, time travel, expire then collect. Optimistic commit and retry. "Unknown fields are ignored, required features are refused." | Three levels of metadata: a graph snapshot has a handful of files, not millions. Partition pruning statistics. The catalog: we commit with the object store alone. Deletion vectors over row positions (5.3). |
| **Puffin** (Iceberg's sidecar for blobs such as sketches and deletion vectors) | A file of named blobs with a JSON footer. | The idea that derived artefacts (our score columns) are named, typed blobs tied to the snapshot they were computed from. We keep them in the segment instead, because a reader wants them in the same open. | A footer at the end: we lead with the directory, so the open is one read from offset 0. |
| **Delta Lake** (from memory) | An ordered log of JSON commits `_delta_log/000…N.json`, written with put-if-absent; periodic Parquet checkpoints; deletion vectors. | **The commit rule is ours**: a numbered file, created only if absent. | A log that must be replayed: each of our manifests is complete, so a reader fetches one object. Checkpoints are then unnecessary. |
| **Lance** [read: search results on its table format docs] | Versioned manifests listing fragments, per-fragment deletion files, optional stable row ids behind a feature flag, writer feature flags, manifest commit by conditional put. | Feature flags that a reader or writer must understand. Stable ids as an explicit, optional promise. Manifest-per-version with conditional put. | Fragments of rows and per-column files: a graph's unit is a node's neighbourhood. |
| **SlateDB** [read: search results on its manifest RFC], **turbopuffer** [read: search results on its architecture page] | LSM trees and search indexes whose only stateful dependency is object storage; manifest updates and a WAL coordinated with conditional writes; SSD caches in front. | The whole operating model: object storage as the source of truth, conditional writes instead of a consensus service, cache what is read. Their existence is the evidence that S3-class conditional writes are enough. | Write paths tuned for many small writes a second (a WAL, memtables). A graph index changes in batches; a delta per commit is enough. |

### Range-readable single files

| System | What it does | Transfers | Does not |
|---|---|---|---|
| **PMTiles v3** [read: spec on GitHub] | A 127-byte header; the root directory "MUST be contained in the first 16,384 bytes"; optional leaf directories; tile ids on a Hilbert curve; directories are delta-coded varints, compressed; a `clustered` flag says tiles are stored in id order. | The whole shape: header first, a root that fits one read, a second directory level only when needed, a locality order chosen by the writer, content addressed by a computed id. The discouragement of more than two levels. | A fixed 16 KiB first read (ours is a length in the header, bounded by a budget, because a graph's prelude also carries metadata and top-k lists). Compressed varint directories (4.6). Tile ids are computed from coordinates; node ids need a key index. |
| **Cloud Optimized GeoTIFF** (from memory) | A TIFF whose directories come first and whose pixels are tiled and overviewed, so a reader fetches the header and then the tiles it needs. | "Put what a reader needs first" as a layout discipline applied to an existing format. Overviews are precomputed answers, like our score columns and top-k lists. | It is a profile of an existing format. There was no existing graph file to profile. |
| **Parquet page index** (from memory) | Column and offset indexes in the footer give each page's min, max and location, so a reader fetches only matching pages. | Per-page directory entries with a "first value" (our first node id). | A footer at the end means two reads to open (footer length, then footer). Min/max pruning: adjacency pages are addressed by id, not searched by value. |
| **Vortex** [read: search results on its footer docs], **F3** (from memory; not verified) | Newer columnar files with a small postscript, a layout tree, and a segment map; F3 embeds decoders as WASM so old readers read new encodings. | A segment map that separates logical layout from physical bytes is our metadata/directory split. | Embedded decoders: a browser reader running code from an untrusted file is the opposite of section 9. We keep one codec and a version gate. |

### Graph storage

| System | What it does | Transfers | Does not |
|---|---|---|---|
| **Apache GraphAr** [read: format page on GitHub] | A property graph as YAML metadata plus chunked Parquet, ORC or CSV files: vertices in fixed-size chunks by an internal id, edges ordered by source or destination in chunks per vertex chunk, with `_graphArOffset` offset chunks (CSR-like and CSC-like), property groups in separate files. | See the assessment below. | |
| **WebGraph / BV** (from memory) | Gap coding plus copying from a nearby list within a window, with intervals and Elias gamma/delta/zeta codes; needs a locality order (LLP). Offsets in an Elias-Fano list. | Gap coding and the lesson that **order is most of the compression**. | Reference chains: decoding a list can need other lists (4.7). |
| **Elias-Fano** (from memory) | Quasi-succinct monotone sequences with constant-time access and fast skipping. | A candidate second codec for mapped intersection workloads. | As the default: larger than ordered varints here (2.42 against 1.89 bytes an edge) and bit-level decoding. |
| **Zuckerli** [read: abstract and search results] | BV's scheme with better entropy coding (ANS) and context modelling: 10 to 29% smaller than WebGraph; about 12 bits an edge on twitter-2010 by its table. | A measure of the floor: a social graph compresses to about 1.5 bytes an edge with the best known method. Varint gaps at 1.8 to 2.4 are within 1.2 to 1.6x of it. | Its decode cost and whole-graph context. |
| **Lucene segments** (from memory) | Immutable segments, deletes as per-segment live-docs bitmaps, a `segments_N` commit file, tiered merges that keep segment counts logarithmic. | Base plus deltas, a numbered commit point, merge policy as a budget on segments read per query (5.5). | Doc ids that change on merge: a merged Lucene segment renumbers. We keep ids within an epoch (5.6) because scores are keyed by them. |
| **LiveGraph, Aspen, Sortledton** (from memory) | In-memory transactional graph stores: versioned edge logs per vertex, purely functional compressed trees, sorted adjacency sets with skip lists. | The observation that **sorted adjacency** is worth its write cost because reads intersect and merge. Aspen's cheap snapshots as the bar for time travel. | Everything about concurrency control and pointer-based memory layout. Our writes are batches to immutable files. |
| **Kuzu** (from memory) | An embedded property graph database: columnar storage, CSR adjacency with per-node-group layout and gaps left for updates, factorized joins. | Node groups as the unit of adjacency (our pages). | In-place update with slack space: not possible on object storage. |
| **DuckPGQ** (from memory) | SQL/PGQ on DuckDB; builds a CSR in memory per query from the tables. | The SQL/PGQ mapping (7) and the lesson that building the CSR is the cost worth persisting. | No persisted index to learn a layout from. |

**GraphAr, assessed.** It is the closest existing thing and is a real Apache
standard for *exchanging* property graphs between systems, with properties,
labels and several file formats. As a *range-readable index* it falls short
in ways that are structural, not incidental:

- **Many files, many round trips.** A neighbourhood needs the YAML files,
  the vertex chunk for the key (no key index: finding a node by primary key
  is a scan or a Parquet filter), the offset chunk, then the edge chunk: each
  a Parquet file with a footer to read first. That is at least two requests
  a file and four dependent steps, against one prelude and two rounds here.
- **No key index.** The internal id is the row number; mapping a user key to
  it is left to the reader.
- **Offsets are `INT64` Parquet columns** per vertex chunk, the global-offsets
  design whose dependent read the pages here remove.
- **Chunks are sized for scans** (2^18 vertices, 2^22 edges recommended), not
  for point reads.
- **Nothing on updates, snapshots or remote reads** in the format page. A
  change rewrites chunks.
- What it has that this format lacks: properties and labels in the files,
  several adjacency orders, engine-neutral adoption (Spark, GraphScope).

The honest relation: GraphAr is to this format what a Parquet dataset is to
PMTiles. **An exporter to GraphAr is worth having** for interchange; it is
not a base to build the index on.

### Locality orders

| Order | Idea | For this format |
|---|---|---|
| **Degree** (in-degree first) | Popular nodes get small ids. | The engine has it (#172). Shrinks gaps; does little for page locality. Our baseline. |
| **BFS, RCM** (reverse Cuthill-McKee) | Number nodes in traversal order to reduce bandwidth. | Measured worse than in-degree here on every measure. Heavy-tailed graphs have no bandwidth to reduce. |
| **Hilbert** | Order *edges* along a space-filling curve over (source, destination). | An edge order, good for scanning edge lists in cache. Our unit is a node's list. Does not apply. |
| **Label propagation, LLP** | Group nodes by community; LLP layers several resolutions. | What the prototype uses, in its crudest form, with a size cap. Already cuts 1-hop requests by half against in-degree at mu = 0.4. |
| **Rabbit order** (from memory) | Hierarchical community detection by incremental aggregation, then a DFS of the dendrogram; parallel and fast. | The production candidate: the same idea as ours with a real hierarchy, so nearby communities also get nearby ids. |
| **Gorder** (from memory) | Greedy window-based order maximising shared neighbours of nearby ids; good and slow. | Best-case reference to measure against, not a default: its cost is far above a build's. |

No order was verified against the original papers for this draft.

## 14. What has not been measured or built

**Not measured**

- **The whole Bluesky graph.** 12.9 measures its 2023 part (2.5M nodes, 96M
  edges). The full 2.42B edges need the EC2 run of stage 1.
- **A network other than S3 from outside AWS.** 12.9 measured S3 over HTTP/1.1
  from a container about 40 ms away. No Lambda in the region, no CDN, no R2,
  no browser, no HTTP/2 multiplexing, no throttling under load.
- **A real `.idx` file read in place.** The engine baseline is a model of
  its layout (12.4).
- **A browser.** The core compiles to `wasm32-unknown-unknown`. No WASM
  reader, no JavaScript driver and no in-browser timing exist.
- **A true memory map.** "Held whole" is memory (12.7).
- **Parallel decode**, and decode of a compressed-layout kernel directly on
  pages.
- **Orders beyond the four.** No Rabbit order, Gorder, LLP or Louvain.
- **Writer memory and time at scale.** The writer holds the graph and builds
  the file in memory. Its peak was not recorded.
- **Delta pages smaller than 32 KiB**, delta-delta merges, and reads with a
  touch filter.
- **Elias-Fano**, which is estimated by formula.
- **Graphs with several vertex and edge tables** at size. They are tested
  for correctness on small inputs only.

**Specified here and not built**

- Edge ids, edge columns and weights (4.10). The largest gap.
- Block checksums for fixed-width sections (4.12).
- Degree histograms and summary statistics (4.11).
- Composite keys (4.9).
- Merging two deltas into one; the per-delta touch filter (5.3, 5.4).
- A compaction policy, a scheduler, a streaming compactor; node columns
  carried through compaction (5.5).
- A grace period in garbage collection (5.8).
- Interpreting `sources`; incremental builds from Parquet or Iceberg (6).
- An async driver and a JavaScript reader. (`RemoteSource`, an
  `object_store` source for S3 and HTTP(S), is built; it drives the
  blocking loop of 8.1 from a small runtime of its own.)
- Hedged requests against a store's tail latency (12.9).
- A streaming writer.
- `COPY GRAPH … TO`, `ATTACH … (TYPE graph_index)`, and any use from the
  query path (10).
- Signed manifests (9).
- Coverage-guided fuzzing.

**Known rough edges in the prototype**

- The cache evicts everything unpinned at once when over budget.
- Community detection is a capped label propagation, a stand-in.
- The bridge to the engine handles one vertex table and one edge table.
- The file id is as strong as the CRC-32s it hashes (4.3).

## 15. Staged plan

| Stage | Outcome | Exit test |
|---|---|---|
| **0. This draft** (URSA-135, URSA-136) | Spec, crate, measurements on synthetic graphs. | Done with this document. |
| **1. Prove it on real data** | Bluesky's follow graph written as `.ugi` on one EC2 run; an `object_store` source; the same queries over S3 from Lambda. A real `.idx` read in place as the baseline. | Rounds as specified; cold 1-hop p50 under 250 ms from Lambda; numbers replace 12.8. *Part done (12.9): the source, and the 2023 graph over S3 from outside AWS at 133 ms. Left: the full graph, Lambda, a real `.idx`.* |
| **2. A second reader** | A JavaScript or WASM reader of a base, written from this document alone; a demo page on `data.ursagraph.dev`. | It passes the worked example and a published test vector set. Every ambiguity found is fixed in the spec. |
| **3. Edge columns and scores** (URSA-137) | `ECOL`, edge ids and weights; score columns carried or recomputed across snapshots; block checksums. | A weighted traversal and a PageRank top-k from a remote file. |
| **4. Export and attach** | `COPY GRAPH … TO`, `ATTACH … (TYPE graph_index)`, hydrate into `.idx`. | A query over an attached remote graph, end to end, in the engine. |
| **5. Incremental builds** | `sources` interpreted; a delta from new Parquet files; compaction policy; collection with a grace period. | A daily append to a published graph without a rebuild. |
| **6. Freeze and graduate** (URSA-138) | Format 1.0 frozen; crate and spec published with test vectors; the index store writes tables. | The compatibility promise of 4.14 starts here. |

Stages 1 and 2 are the ones that can still change the bytes. Nothing should
be frozen before both.

## 16. Questions for CL

1. **The name and extension.** The draft uses `.ugi` ("Ursa graph index")
   and the crate `ursa-format`. The Linear project says ".ursa", which is
   also the database file's extension. Which name should the public format
   carry? *CL, 2026-12-17: `.ugi` stays as a placeholder for now. The
   candidates are plain `.ursa` or `.gr`; decided later, nothing is renamed
   until then.*
2. **In-adjacency by default.** A base stores both directions, which is why
   the file is the size of the current one-direction index. A writer can
   leave it out. Is "both, always" the right default for published graphs?
3. **Stage 1 needs one EC2 run** on Bluesky (the 64 GiB class used for the
   existing benchmark) and a few S3 requests. Go ahead? *Narrowed since: the
   2023 graph ran without EC2 (12.9). EC2 is now needed only for the full
   2.42B edges; Lambda is a further, smaller step.*
4. **The fate of `.idx`.** This draft keeps it as a derived local cache
   (section 3). The alternative is to retire it and run kernels on mapped
   pages at about a fifth of the scan speed. Agree with keeping it until
   Stage 3 has numbers?
5. **Edge columns before or after a second reader?** Weights are the largest
   functional gap; a second reader is the largest risk to the spec. The plan
   puts the reader first.
6. **Prefix lookups on keys** are given up by the hashed key index (4.9).
   Acceptable, given the source Parquet answers them?
7. **When to publish.** The crate is `publish = false` and the spec lives in
   `design/`. Publish at Stage 2 (as a draft, to get outside readers) or
   only at Stage 6?

## 17. Decisions in this draft

| Question | Position | Section |
|---|---|---|
| A new format or index version 7? | A new format, own magic and crate. `.idx` stays as a private derived cache. | 10 |
| One file for mmap and range reads? | One published format. Local kernels use a cache decoded from it. | 3 |
| The size of the open | A prelude under a 512 KiB budget, a root always in it, the rest in an open region the reader may fetch or not. | 4.6 |
| Page size | Per file. 32 KiB adjacency, 8 KiB string keys. | 4.6, 12.3 |
| Compression | Varint gaps. No zstd, no Elias-Fano, no reference coding in version 1; `codec` is an enum. | 4.7 |
| Node order | The writer's choice, recorded by name. Default: hot nodes, then communities. | 4.8 |
| Key index | Hashed buckets, 12-byte records, for integer and string keys. No prefix lookups. | 4.9 |
| In-adjacency | Stored by default in a base, always in a delta. | 5.3 |
| Properties | Stay in Parquet. The file holds topology, keys, computed columns. | 4.10 |
| Metadata encoding | JSON for metadata, binary for data. | 4.5 |
| Checksums | CRC-32 per page, chunk and section. No cryptographic hash in the file. | 4.12 |
| Updates | Immutable files; deltas; merge on read in one round. | 5.3, 5.4 |
| Deletes | Tombstone adjacency by node, not deletion vectors. | 5.3 |
| Commit | Put-if-absent of a numbered manifest. No catalog in version 1. | 5.2 |
| Table metadata | One complete JSON manifest per commit; no manifest lists. | 5.1 |
| Node ids | Stable within an epoch; only a rebuild renumbers. | 5.6 |
| Reader design | No I/O in the core; rounds driven from outside. | 8.1 |
| Crate | `ursa-format`, two dependencies, WASM-clean, engine bridge behind a feature. | 11 |
