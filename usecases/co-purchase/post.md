---
title: "Customers also bought: recommendations and graph features from a table you already have"
description: "Co-purchase links as a graph in SQL: recommendations by random walk, communities against the store's shelves, products that would tie a bundle together, and a features file for your model."
usecase: co-purchase
draft: true
---

<!-- DRAFT. The real data has not been run. Every number below comes from a
GENERATED network and is marked as such. The parts marked WAITING need the mid
run on SNAP's Amazon files, and the title and opening may change with it. Do
not publish before that. -->

If you run a store, you already have a graph. It is the table behind "customers
who bought this also bought": one column for the product, one for the product it
sells with. Most teams use it once, to fill the strip under a product page.

The same table can say which products to recommend beyond that strip, which
shelves shoppers ignore, which single product ties two groups of customers
together, and a handful of numbers per product that a ranking or demand model
could use. This post asks those questions in SQL, over Parquet files, and
writes the features back to Parquet.

## The data

The dataset is Stanford SNAP's Amazon co-purchase collection: a catalogue with
titles, departments, category paths and also-bought links, and four snapshots
of the links from March to June 2003.

**WAITING: the size and shape of the real catalogue.**

Until then, the numbers here come from a network we generated: 3,004 made-up
products and 14,415 links in the same file formats, with communities, bridges
and changes planted in it. That is a test with known answers, not evidence
about shoppers.

The graph is two views and one statement:

```sql
CREATE PROPERTY GRAPH store
  VERTEX TABLES (products)
  EDGE TABLES (also_bought SOURCE KEY (src) REFERENCES products (id)
                           DESTINATION KEY (dst) REFERENCES products (id));
```

## What goes next to this product?

Start 2,000 short random walks at a product and count where they land. A
product that many routes lead to, by short paths, is visited often:

```sql
SELECT id, count(*) AS visits
FROM random_walk(store, seeds => (SELECT id FROM shown), steps => 8,
                 walks_per_node => 2000, direction => 'both', random_seed => 7)
GROUP BY id ORDER BY visits DESC, id;
```

The plain alternative counts shared neighbours: products two hops away.

Which is better is a question you can test. Hide one link from each of 500
products, let each method rank candidates without it, and see how often the
hidden product comes back in the first ten. The engine can leave the links out
of a call with `exclude_edges`, so there is no second graph to build.

On the generated network, every graph method found between 142 and 172 of the
500. Showing everyone the most linked-to products found 11. The gaps between
the graph methods are mostly within the noise of 500 trials.

**WAITING: the same table on the real catalogue. This is the result the
section is for.**

## Do shoppers follow the shelves?

Community detection groups products by their links alone. The store has its own
grouping, the shelf. Score both on the same links with modularity, the share of
links inside groups beyond what chance would give.

On the generated network, the communities score 0.9422, the shelves 0.6558 and
the departments 0.3678. The communities that straddle two shelves are the ones
we planted that way: gardening books with gardening DVDs, or yoga books with
fitness videos.

**WAITING: the real communities that cross shelves.**

One practical lesson does not depend on whose data it is. Modularity merges
neighbouring groups as a graph grows. On a generated network of 400,113
products with 3,343 planted communities, Leiden by modularity returned 1,309.
Asked for a minimum density instead (`objective => 'cpm'`), it returned 3,343.
If your communities get coarser as your catalogue grows, look there first.

## Which product ties a bundle together?

A bridge product sits on the shortest paths between two communities.
Betweenness measures that. Computing it from every product is slow on a large
catalogue, so the query measures paths among 200 products spread through the
catalogue and keeps the products with at least three links into another
community. We planted six bridges, and it found those six and nothing else.

**WAITING: the real bridge products, and whether they make sensible bundles.**

## Features for a model

Everything above reduces to a few numbers per product, computed in one call and
written in one statement:

```sql
COPY (
  SELECT * FROM algorithms(store,
    links_in => degree(direction => 'in'),
    pagerank => pagerank(direction => 'out'),
    community => leiden(seed => 1, objective => 'cpm', resolution => 0.01),
    clustering => clustering_coefficient())
) TO 'features.parquet';
```

The full query adds the community's size, the core number, and how many of a
product's neighbours share its shelf. The file joins to the product table on
its id. We have not tested whether these features improve a model.

## What changed between the snapshots?

There is a trap here. It is tempting to compare the snapshots link by link, but
that only works if an id means the same product in both files, and we could not
confirm that it does. So one query compares shapes only, and another counts
shared links beside the number that chance alone would give. On the generated
network, where ids do match, it finds 10,434 shared links against 29 by chance.

**WAITING: which of the two the real files look like, and what changed.**

## Against NetworkX and igraph

Each engine ran in its own process and every answer was checked. This is the
generated network of 400,113 products on a busy 4-CPU cloud machine, in seconds
from files to answer, with a limit of 60:

| Question | Ursa | NetworkX 3.7 | igraph 1.0.0 |
|---|---:|---:|---:|
| PageRank | 2.1 | 12.7 | 3.1 |
| Clustering coefficient | 0.5 | 19.6 | 2.2 |
| Leiden communities | 3.1 | timeout | 14.3 |
| 20,000 random walks | 0.5 | 8.3 | 7.3 |

Ursa is not always ahead. On the 3,004-product sample igraph is faster on six
of eight questions, because starting a process is most of Ursa's time there.
At the larger size, igraph's PageRank alone, once its graph is loaded, takes
1.8 seconds against 2.1 for Ursa's whole run, loading included.

**WAITING: the same table on the real catalogue and a quiet machine.**

## Run it

```bash
python3 usecases/co-purchase/run.py --size sample
```

For the real catalogue:

```bash
python3 usecases/co-purchase/fetch.py
python3 usecases/co-purchase/prep.py --size mid
python3 usecases/co-purchase/run.py --size mid
```
