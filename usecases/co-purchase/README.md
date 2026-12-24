# Product co-purchase: "customers also bought" from a graph

A store already keeps the links. Every product page lists what customers who
bought it also bought, and that list is a table: one product, another product.
Data and ML teams usually copy it into a separate system to do anything
graph-shaped with it. This use case keeps it in Parquet and asks, in SQL: what
to recommend next to a product, whether shoppers group products the way the
store's shelves do, which products would tie a bundle together, and what the
graph knows about each product that a model could use. The last answer is
written back to Parquet.

> **The committed sample is generated, and no real data has been run.** SNAP's
> Amazon files are the intended dataset (`mid`), but `snap.stanford.edu` was
> blocked where this was built. The sample is a planted network of 3,004
> products in SNAP's file formats. Its numbers show that the queries find what
> was planted. They say nothing about real shoppers.

## The graph

- **Nodes:** products, from SNAP's `amazon-meta`: 3,004 in the sample. A
  discontinued product has only an id and an ASIN, and no links.
- **Edges:** `src` lists `dst` under "customers who bought this also bought",
  from the catalogue's own `similar` line. Directed, without weights: 14,415 in
  the sample. A link to a product that is not in the catalogue is left out, and
  `prep.py` prints how many.
- **Snapshots:** the same kind of link on four dates in 2003, as separate edge
  lists (`amazon0302`, `amazon0312`, `amazon0505`, `amazon0601`). The sample
  has the first and the last: 13,701 and 19,264 links.

| File | Columns |
|---|---|
| `nodes.parquet` | `id`, `asin`, `title`, `department` (SNAP's `group`), `category` (department and shelf, such as `Book / Travel`), `salesrank`, `reviews`, `rating` |
| `edges.parquet` | `src`, `dst` |
| `snapshots.parquet` | `snapshot`, `src`, `dst` |

PageRank follows the links' direction. Recommendations, communities,
clustering and bridges read each link both ways: if a page lists a product,
the two sell together, whichever page says so.

### Why the snapshots are not joined to the catalogue

The obvious study takes the links of `amazon0601` and the titles of
`amazon-meta`, joined on the id. We do not, because we could not confirm that
an id means the same product in two of SNAP's files. A search summary of the
published descriptions says that ids are **not** consistent across the
snapshots. We could not open the pages to check. So:

- Questions 01 to 10 use only `amazon-meta`, which holds both the links (by
  ASIN) and the shelves.
- Question 11 compares the snapshots' shapes, which needs no shared ids.
- Question 12 tests the ids. It counts the links two snapshots share, beside
  the number that two unrelated numberings would share by chance. Near chance,
  its other columns mean nothing.

## Questions

| Query | Question |
|---|---|
| `01-catalogue.sql` | How big is the catalogue's graph, and how is it wired? |
| `02-also-bought.sql` | What to show next to one product, beyond its page's own list: random walks, beside the plain two-hop count |
| `03-hidden-links.sql` | Which recommender finds links it was not shown? Walks (plain, with restarts, and node2vec's `q` both ways), two hops, Jaccard, Adamic-Adar, and the most linked-to products as the bar to clear |
| `04-communities.sql` | Do shoppers group products as the store's shelves do? Louvain and Leiden against departments and shelves, by modularity |
| `05-across-shelves.sql` | Which communities cross the shelves? |
| `06-like-with-like.sql` | How strongly do products link to their own kind? Assortativity by department and by shelf |
| `07-shelf-pairs.sql` | Which shelves in different departments sell together, against chance? |
| `08-bridges.sql` | Which products link two communities, and would make a bundle? Betweenness, on the cut between communities |
| `09-features.sql` | Graph features per product, written to `features.parquet` |
| `10-features-check.sql` | Is that file what a model expects? Read back and joined to the catalogue |
| `11-snapshots.sql` | How did the network's shape change between the snapshots? |
| `12-snapshot-links.sql` | Do two snapshots share their ids, and if so, which links lasted? |

### The features file

`09-features.sql` writes `features.parquet` beside the size's data
(`sample/features.parquet` for the sample), so that directory has to be
writable. One row per product: `id`, `links_in`, `links_out`, `pagerank`,
`community`, `community_size`, `clustering`, `core` (core number) and
`same_shelf` (the share of its neighbours on its own shelf; NULL without any).

A community's number is only a name, and can change when the graph does. Use it
as a category or a join key within one run.

## What the generated data shows

These are checks, not findings. `compare/verify.py` compares `expected/` with
the planted truth, and recomputes the rest without Ursa.

- Leiden finds 24 communities, and 24 were planted (adjusted Rand index
  0.9967 over the 2,883 linked products).
- The six products in `08-bridges.sql` are exactly the six planted bridges.
- `05-across-shelves.sql` lists six communities, all planted across two
  shelves. A seventh was planted, but the draw put more than three quarters of
  it on one shelf, which is above the query's limit.
- `12-snapshot-links.sql` gives the planted 10,434 links kept, 3,267 dropped
  and 8,830 new.
- In `03-hidden-links.sql` every graph method finds between 142 and 172 of 500
  hidden links in its first ten, and the most linked-to products find 11. With
  500 trials, a gap of a few points between two graph methods is noise. The
  generator closes triangles on purpose, so the ranking of the methods here
  does not carry over to real data.

**A lesson from scale.** On a generated network of 400,113 products with 3,343
planted communities, Leiden and Louvain by modularity return 1,309 and 1,322:
modularity merges neighbouring groups as a graph grows. The groups joined by a
bridge are among the merged, so the bridge query then found nothing. Leiden with
`objective => 'cpm'` asks for a density instead, and finds 3,343. The `themes`
view in `setup.sql` uses it, at 0.01. That value was tried on generated data
only. Look at `04-communities.sql` on the real catalogue before relying on it.

## Run it

```bash
cargo build --release -p ursa-cli
python3 usecases/co-purchase/run.py --size sample        # the generated sample, checked
python3 usecases/co-purchase/fetch.py                    # mid: five files from SNAP
python3 usecases/co-purchase/prep.py --size mid
python3 usecases/co-purchase/run.py --size mid --report
```

`prep.py --size sample` regenerates the sample (seed 122).

**Run here:** the sample, end to end; `prep.py --size mid` on generated files
in SNAP's formats, plain and gzipped, up to 400,113 products, and all twelve
queries on the result
([report](reports/2026-12-24-cloud-4cpu-16gb-generated400k-0.17.0-dev.md));
`fetch.py` on files already in its cache.

**Not run:** any download from SNAP, and `prep.py` on SNAP's real files. The
layout of `amazon-meta.txt` was written from knowledge of the format, not
checked against the file. `prep.py` stops if a snapshot's link count differs
from the one in its header. SNAP publishes no checksums, so `fetch.py` prints
each file's SHA-256 and says NOT PINNED until it is pasted into
`usecase.toml`.

## Comparison

[`compare/`](compare/) answers eight questions with Ursa, NetworkX and igraph,
and every answer that finished passed its check. On the generated network of
400,113 products (seconds, files to answer; the library's kernel alone in
brackets; a limit of 60 seconds; a busy machine, so read them as upper bounds):

| Question | ursa | networkx 3.7 | igraph 1.0.0 |
|---|---:|---:|---:|
| PageRank | 2.060 | 12.673 (4.481) | 3.125 (1.822) |
| Clustering coefficient | 0.498 | 19.569 (14.080) | 2.232 (0.533) |
| Jaccard, 5,000 pairs | 0.621 | 7.801 (0.523) | 2.112 (0.499) |
| Betweenness, 100 books to 100 music | 12.059 | timeout | 26.253 (23.972) |
| Assortativity by shelf | 0.840 | 12.000 (5.412) | 1.928 (0.451) |
| Louvain | 1.192 | timeout | 11.797 (10.654) |
| Leiden | 3.116 | timeout | 14.281 (13.027) |
| 20,000 walks | 0.538 | 8.261 (1.193) | 7.344 (6.500) |

From [this report](reports/2026-12-24-cloud-4cpu-16gb-generated400k-0.17.0-dev-compare.md).
On the 3,004-product sample igraph is faster than Ursa on six of the eight
([report](reports/2026-12-24-cloud-4cpu-16gb-sample-0.17.0-dev-compare.md)):
at that size, starting a process is most of Ursa's time.

## Next

FastRP node embeddings are proposed in pull request 662 and are not in this
build. They would suit both the features file and the hidden-links test.

## Data and licence

- **SNAP, Amazon product co-purchasing network and metadata** (Stanford). The
  2003 snapshots come from a crawl of the store's "customers who bought this
  item also bought". We found no licence statement for the datasets, so none
  of it is redistributed here. Cite J. Leskovec and A. Krevl, *SNAP Datasets:
  Stanford Large Network Dataset Collection*, 2014.
- **People.** The metadata lists customer ids beside reviews. `prep.py` skips
  those lines, and keeps each product's review count and average rating.
- **The sample** is generated by `generate.py`. See
  [`sample/PROVENANCE.md`](sample/PROVENANCE.md).
