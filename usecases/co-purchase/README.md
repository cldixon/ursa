# Product co-purchase: "customers also bought" from a graph

A store already keeps the links. Every product page lists what customers who
bought it also bought, and that list is a table: one product, another product.
Data and ML teams usually copy it into a separate system to do anything
graph-shaped with it. This use case keeps it in Parquet and asks, in SQL: what
to recommend next to a product, whether shoppers group products the way the
store's shelves do, which products would tie a bundle together, and what the
graph knows about each product that a model could use. The last answer is
written back to Parquet.

There are two sizes. `mid` is the real thing: Amazon's catalogue of 548,552
products as Stanford's SNAP group collected it in 2006, and four snapshots of
the links from 2003. The committed `sample` is **generated**, because SNAP
states no licence that would let us redistribute a cut of its files. The sample
has planted answers and checks the queries; it says nothing about shoppers.

## What the real catalogue shows

Every number here is in [this report](reports/2026-12-24-cloud-4cpu-16gb-mid-0.17.0-dev.md), with the answers in full.

- **A page lists more than the catalogue holds.** The pages carry 1,788,725
  links; 557,286 of them, 31%, point at products outside the catalogue and are
  left out. That leaves 1,231,439 links among 366,997 products. The other
  181,555 products have no link at all, and no graph method can say anything
  about them.
- **Random walks recover more hidden links than shared neighbours do.** Of 500
  links hidden one at a time per product, short walks put 384 in their first
  ten, the two-hop count 325, Adamic-Adar 331 and Jaccard 215. Part of the
  reason is reach: 83 of the 500 share no neighbour with their product, so the
  two-hop methods cannot score them, and the walks scored 469. The four kinds
  of walk are between 378 and 385, which is noise. The most linked-to products
  find none.
- **Shoppers follow departments, and shelves less.** 95.7% of linked pairs stay
  inside a department, and 66.6% on one shelf. Communities of about 30 products
  hold 86.2% of the links; the shelves, which are far larger, hold 66.4%.
- **Many communities cross the shelves.** Of 7,312 with at least 20 products,
  4,060 have no shelf with three quarters of them. Read this one with care: see
  the note on shelves below.
- **Bridges.** Bob Dylan's memoir *Chronicles, Vol. 1* leads between books and
  music, and the product to pair it with is one of his live albums. Rankings
  below the first few move with the draw: six of the ten are in the first ten
  of a second draw as well.
- **The 2003 snapshots cannot be followed product by product**, and most of the
  growth between them looks like how they were collected. See below.

## The graph

- **Nodes:** products, from SNAP's `amazon-meta`. A discontinued product (5,868
  of them) has only an id and an ASIN, and no list of its own.
- **Edges:** `src` lists `dst` under "customers who bought this also bought",
  from the catalogue's own `similar` line. Directed, without weights.
- **Snapshots:** the same kind of link on 2 March, 12 March, 5 May and 1 June
  2003, as separate edge lists. The sample has the first and the last.

| File | Columns |
|---|---|
| `nodes.parquet` | `id`, `asin`, `title`, `department` (SNAP's `group`), `category` (department and shelf, such as `Book / Travel`), `salesrank`, `reviews`, `rating` |
| `edges.parquet` | `src`, `dst` |
| `snapshots.parquet` | `snapshot`, `src`, `dst` |

PageRank follows the links' direction. Recommendations, communities,
clustering and bridges read each link both ways: if a page lists a product,
the two sell together, whichever page says so.

**One shelf per product.** Amazon puts a product on several shelves: 312,967 of
these are on two or more. `prep.py` keeps the shelf of the first category path,
so two products that share a second shelf count as apart. That makes
communities look more mixed than they are. 22,903 products have no category and
get no shelf.

### An id is only good inside its own file

The obvious study takes the links of `amazon0601` and the titles of
`amazon-meta`, joined on the id. It would be wrong. SNAP's pages describe the
catalogue's id as "Product id (number 0, ..., 548551)" and say nothing about
ids on the snapshots' pages, so `12-snapshot-links.sql` tests it twice:

- **Against the catalogue.** 96.4% of the catalogue's own links join two
  products of one department, where chance gives 58.5%. Read with the
  catalogue's ids, the snapshots' links manage 57.2% to 58.0%, where chance
  gives 56.5% to 57.2%.
- **Against each other.** The first two snapshots, ten days apart, have 38,577
  id pairs in common out of 1,234,877. Add 1 to every id of the first and
  38,268 still match. The overlap comes from products with nearby numbers
  linking to each other in every file, not from shared products.

So each file numbers its products on its own. Questions 01 to 10 use only
`amazon-meta`, and question 11 compares the shapes of the snapshots. An earlier
version of question 12 compared the overlap with blind chance (about 24 pairs)
and would have called 38,577 a match. In the generated sample the ids do match,
and the same query says so: 10,434 shared, 32 when shifted.

### What changed across the snapshots

| Snapshot | Products | Links | Most on one page | Links per product | Listed back | Triangles closed |
|---|---:|---:|---:|---:|---:|---:|
| 2003-03-02 | 262,111 | 1,234,877 | 5 | 4.711 | 0.5427 | 0.2361 |
| 2003-03-12 | 400,727 | 3,200,440 | 10 | 7.987 | 0.5315 | 0.1605 |
| 2003-05-05 | 410,236 | 3,356,824 | 10 | 8.183 | 0.5466 | 0.1623 |
| 2003-06-01 | 403,394 | 3,387,388 | 10 | 8.397 | 0.5573 | 0.1656 |

The jump in March comes with a longer list on each page, up to ten products
instead of five, and with far more products covered in ten days. That looks like
a change in the crawl, and we would not take it as evidence that shoppers
changed. The last three snapshots are comparable, and they barely move: slightly
more links per product, listed back slightly more often.

## Questions

| Query | Question |
|---|---|
| `01-catalogue.sql` | How big is the catalogue's graph, and how is it wired? |
| `02-also-bought.sql` | What to show next to a product, beyond its page's own list: random walks, beside the plain two-hop count, for the best seller of each department |
| `03-hidden-links.sql` | Which recommender finds links it was not shown? Walks (plain, with restarts, and node2vec's `q` both ways), two hops, Jaccard, Adamic-Adar, and the most linked-to products as the bar to clear |
| `04-communities.sql` | Do shoppers group products as the store's shelves do? Louvain and Leiden, at three densities, against departments and shelves |
| `05-across-shelves.sql` | Which communities cross the shelves? |
| `06-like-with-like.sql` | How strongly do products link to their own kind? Assortativity by department and by shelf |
| `07-shelf-pairs.sql` | Which shelves in different departments sell together, against chance? |
| `08-bridges.sql` | Which products link two communities, and would make a bundle? Betweenness, on the cut between communities, with a second draw beside it |
| `09-features.sql` | Graph features per product, written to `features.parquet` |
| `10-features-check.sql` | Is that file what a model expects? Read back and joined to the catalogue |
| `11-snapshots.sql` | How did the network's shape change between the snapshots? |
| `12-snapshot-links.sql` | Does an id mean the same product in two of SNAP's files? |

**What the hidden-link test measures.** It hides a link the store already
showed and asks which method finds it again. It does not measure whether a
customer would buy the recommendation. Only links without a link back are
hidden, from products listing at least four.

**The community setting.** The `themes` view uses Leiden with `objective =>
'cpm'` at a density of 0.01. That was first tried on generated data; on the
real catalogue we kept it, after comparing it in `04-communities.sql`:

| Split | Groups | Largest | Half the products sit in groups up to | On the group's main shelf |
|---|---:|---:|---:|---:|
| Leiden by modularity | 6,246 | 11,468 | 2,724 | 0.5358 |
| Leiden, density 0.001 | 9,748 | 614 | 112 | 0.6391 |
| **Leiden, density 0.01** | 19,687 | 205 | 30 | 0.7009 |
| Leiden, density 0.1 | 48,573 | 50 | 9 | 0.7751 |

Modularity gives groups of thousands, too coarse to act on. Density 0.1 gives
groups about the size of two pages' lists. At 0.01 a group is a few dozen
products, which someone could merchandise. This is a choice of scale, not a
right answer: smaller groups match a shelf better by being smaller.

### The features file

`09-features.sql` writes `features.parquet` beside the size's data
(`sample/features.parquet` for the sample), so that directory has to be
writable. One row per product: `id`, `links_in`, `links_out`, `pagerank`,
`community`, `community_size`, `clustering`, `core` (core number) and
`same_shelf` (the share of its neighbours on its own shelf; NULL without any).
On the real catalogue it has 548,552 rows, no gaps, and PageRank sums to 1. We
have not tested whether the features improve a model.

A community's number is only a name, and can change when the graph does. Use it
as a category or a join key within one run.

### Things to know about the data

- One DVD, *Laura*, is on 549 pages, more than any other product, while its
  own page lists nothing. We do not know why. It turns up among the bridges.
- The store sells many films as both a DVD and a video, so `07-shelf-pairs.sql`
  leaves out pairs of a DVD shelf and a video shelf.
- We count 26,131 videos where SNAP's page says 26,132. Products, books, music,
  DVDs and links all match its page.

## Run it

```bash
cargo build --release -p ursa-cli
python3 usecases/co-purchase/run.py --size sample        # the generated sample, checked
python3 usecases/co-purchase/fetch.py                    # mid: five files from SNAP, 250 MB
python3 usecases/co-purchase/prep.py --size mid
python3 usecases/co-purchase/run.py --size mid --report
```

`prep.py --size sample` regenerates the sample (seed 122). All of these have
been run on a cloud machine with 4 CPUs and 16 GB. The whole `mid` run took
92.4 seconds there, on a machine shared with another job, and no query used
more than 1.1 GB of memory.

`compare/verify.py` compares the sample's `expected/` with the planted truth and
recomputes the rest without Ursa: 24 of 24 communities (adjusted Rand index
0.9967), the six planted bridges and no others, and every count.

## Comparison

[`compare/`](compare/) answers eight questions with Ursa, NetworkX and igraph,
and every answer that finished passed its check. On the real catalogue, in
seconds from files to answer, with the library's kernel alone in brackets and a
limit of 240 seconds. **The machine was shared, so these are rough:**

| Question | ursa | networkx 3.7 | igraph 1.0.0 |
|---|---:|---:|---:|
| PageRank | 0.678 | 10.911 (4.079) | 1.376 (0.432) |
| Clustering coefficient | 0.267 | 14.494 (9.005) | 1.337 (0.347) |
| Jaccard, 5,000 pairs | 0.329 | 5.607 (0.337) | 1.451 (0.388) |
| Betweenness, 100 books to 100 music | 3.261 | timeout | 18.516 (17.389) |
| Assortativity by shelf | 0.451 | 8.857 (3.141) | 1.800 (0.874) |
| Louvain | 0.491 | 120.732 (114.386) | 9.118 (8.121) |
| Leiden | 1.311 | timeout | 96.747 (95.702) |
| 20,000 walks | 0.329 | 9.411 (1.417) | 12.254 (11.225) |

From [this report](reports/2026-12-24-cloud-4cpu-16gb-mid-0.17.0-dev-compare.md).
igraph's Leiden ran until nothing improved and scored slightly higher (modularity
0.9465 against 0.9449), so that row does not compare equal work. On PageRank,
igraph's kernel alone is faster than Ursa's whole run.

Two older reports are on a generated network of 400,113 products, with an
earlier version of the queries.

## Next

FastRP node embeddings are proposed in pull request 662 and are not in this
build. They would suit both the features file and the hidden-links test.

## Data and licence

- **SNAP, Amazon product co-purchasing network and metadata** (Stanford):
  [amazon-meta](https://snap.stanford.edu/data/amazon-meta.html),
  [amazon0302](https://snap.stanford.edu/data/amazon0302.html),
  [amazon0312](https://snap.stanford.edu/data/amazon0312.html),
  [amazon0505](https://snap.stanford.edu/data/amazon0505.html),
  [amazon0601](https://snap.stanford.edu/data/amazon0601.html).
  Read on 2026-12-24, none of these pages nor SNAP's index states a licence.
  The [citing page](https://snap.stanford.edu/citing.html) says "We encourage
  you to cite our work if you have used our libraries, tools or datasets." The
  [licence page](https://snap.stanford.edu/snap/license.html) says "SNAP is
  distributed under the BSD license", with terms for source and binary forms:
  that is the software. So no rows are redistributed here. The report quotes
  some product titles.
- **Cite** J. Leskovec and A. Krevl, *SNAP Datasets: Stanford Large Network
  Dataset Collection*, 2014, and the source the pages name: J. Leskovec, L.
  Adamic and B. Adamic, *The Dynamics of Viral Marketing*, ACM Transactions on
  the Web 1(1), 2007.
- **People.** The metadata lists customer ids beside reviews. `prep.py` skips
  those lines, and keeps each product's review count and average rating.
- **The sample** is generated by `generate.py`. See
  [`sample/PROVENANCE.md`](sample/PROVENANCE.md).
