---
title: "Customers also bought: recommendations and graph features from a table you already have"
description: "Amazon's co-purchase links as a graph in SQL: recommendations by random walk, communities against the store's shelves, products that would tie a bundle together, and a features file for your model."
usecase: co-purchase
draft: true
---

<!-- DRAFT. Every number comes from reports/2026-12-24-cloud-4cpu-16gb-mid-0.17.0-dev.md,
a run on SNAP's real files. No timings are given: that machine was shared. The
part marked WAITING needs a quiet machine. -->

If you run a store, you already have a graph. It is the table behind "customers
who bought this also bought": one column for the product, one for the product it
sells with. Most teams use it once, to fill the strip under a product page.

The same table can say which products to recommend beyond that strip, which
shelves shoppers ignore, which single product ties two groups of customers
together, and a handful of numbers per product that a ranking or demand model
could use. This post asks those questions in SQL, over Parquet files, and
writes the features back to Parquet.

## The data

Stanford's SNAP group collected Amazon's catalogue in the summer of 2006:
548,552 books, CDs, DVDs and videos, each with its title, its category paths and
a short list of products that customers also bought. Nearly a third of those links, 557,286,
point at products outside the catalogue. That leaves 1,231,439 links among
366,997 products. The other 181,555 products have no links, and nothing below
can help with them.

The graph is two views and one statement:

```sql
CREATE PROPERTY GRAPH store
  VERTEX TABLES (products)
  EDGE TABLES (also_bought SOURCE KEY (src) REFERENCES products (id)
                           DESTINATION KEY (dst) REFERENCES products (id));
```

## What goes next to this product?

Start 2,000 short random walks at a product and count where they land. A
product that many routes lead to, by short paths, is visited often. Leave out
what the page already lists, and the rest is a ranking:

```sql
SELECT id, count(*) AS visits
FROM random_walk(store, seeds => 162283, steps => 8,
                 walks_per_node => 2000, direction => 'both', random_seed => 7)
WHERE id <> 162283
  AND id NOT IN (SELECT dst FROM also_bought WHERE src = 162283)
GROUP BY id ORDER BY visits DESC, id LIMIT 5;
```

The plain alternative counts shared neighbours: products two hops away. Here are
the walks' first three for the best seller of each department (among products
that at least 20 pages list), with the rank the two-hop count gives them:

| Product | Walks recommend | Two-hop rank |
|---|---|---:|
| *Rich Dad, Poor Dad* (book) | *Richest Man in Babylon* | 1 |
| | *The Millionaire Next Door* | 3 |
| | *Rich Dad's Prophecy* | 5 |
| *Pride and Prejudice* (DVD) | *Jane Eyre* (DVD) | 19 |
| | *Charles Dickens Four Complete Novels* (book) | 10 |
| | *Mansfield Park* (video) | 11 |
| Creedence Clearwater Revival, *Chronicle, Vol. 1* (CD) | Tom Petty, *Greatest Hits* | 2 |
| | Steve Miller Band, *Greatest Hits 1974-1978* | 4 |
| | ZZ Top, *Greatest Hits* | 1 |
| *Sesame Street: Learning About Letters* (video) | *Kids' Favorite Songs* (DVD) | 1 |
| | *Learning to Share* | 2 |
| | *Get Up and Dance* | 16 |

Where a product has many neighbours in common with others, the two methods
agree. For *Pride and Prejudice* the shared counts are small and full of ties,
and the walks order them. They also use a link the two-hop count does not see:
the page for *Jane Eyre* lists *Pride and Prejudice*.

Lists like these always look plausible, so test them. Hide one link from each of
500 products, let each method rank candidates without it, and see how often the
hidden product comes back in the first ten. The engine can leave the links out
of a call with `exclude_edges`, so there is no second graph to build.

| Method | Could score | Found in first ten |
|---|---:|---:|
| Random walks | 469 | 384 |
| Adamic-Adar | 417 | 331 |
| Two hops | 417 | 325 |
| Jaccard | 417 | 215 |
| Most linked-to products | 7 | 0 |

Random walks found 77% of the hidden links, against 65% for the two-hop count.
Part of the gap is reach: 83 of the hidden products share no neighbour with
their source, so a two-hop method never sees them. We also tried walks that
restart, stay near or roam further. They found between 378 and 385, which is
within the noise of 500 trials, so start with the plain one.

This measures whether a method can find a link the store already had. It does
not measure whether a shopper would buy. That takes an experiment on your store.

## Do shoppers follow the shelves?

Up to a point. Take each linked pair of products once: 95.7% are in the same
department, and 66.6% are on the same shelf.

Community detection groups products by their links alone. We asked Leiden for
groups with a minimum density, which gave 19,687 groups, the largest with 205
products. They hold 86.2% of the links, against 66.4% for the store's own
shelves, although the shelves are far bigger.

Of the 7,312 communities with at least 20 products, 4,060 have no shelf holding
three quarters of them. Some are one film shelf in two formats, DVD and video.
Others are themes that a shelf plan splits:

- 107 products around sewing and fashion, 64.5% in Home & Garden and 31.8% in
  Arts & Photography.
- 112 products around cities and planning, 39.3% in Nonfiction and 33.0% in
  Professional & Technical. *The Death and Life of Great American Cities* is the
  one most pages list.
- 176 products split between Literature & Fiction (58.0%) and Children's Books
  (34.1%), led by *20,000 Leagues Under the Sea*.

One caution: Amazon files a product on several shelves, and we kept the first.
Some of these communities would look less mixed with all of them.

The setting matters more than the algorithm. Leiden's usual objective,
modularity, put half the linked products in groups of 2,724 or more. Asking for a
minimum density of 1% (`objective => 'cpm', resolution => 0.01`) brought that to
30, a size someone can merchandise. There is no right value: try a few and look.

## Which product ties a bundle together?

A bridge product sits on the shortest paths between communities. Betweenness
measures that. Computing it from every product is slow on a large catalogue, so
the query measures paths among 400 products spread through the catalogue, and
keeps products with at least three links into one other community.

First is Bob Dylan's memoir, *Chronicles, Vol. 1*. It links books to music, and
the best linked product on the other side is *The Bootleg Series, Vol. 4*, his
1966 live album. That is a bundle anyone would recognise. Others in the first
ten:

- *To Kill a Mockingbird*, towards *Anne Frank: The Diary of a Young Girl*
- *The Prince*, towards *Wealth of Nations*
- The APA *Publication Manual*, towards *Understanding Nursing Research*

It is an estimate. We drew another 400 products and ranked again: six of the
ten were in the first ten both times, *Chronicles* was third, and one fell to
96th. Draw more products before you act on the lower ranks. We have not tested
whether any of these sell as bundles.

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
product's neighbours share its shelf. On this catalogue it writes 548,552 rows,
one per product, and the file joins to the product table on its id. The
departments already differ: a DVD is listed on 4.4 pages on average and a video
on 0.9. We have not tested whether these features improve a model.

## What changed between the snapshots?

SNAP also has four snapshots of the links from 2003. There is a trap here. It is
tempting to look up a snapshot's products in the catalogue, or to follow a
product from March to June. Both need an id to mean the same product in two
files, and it does not.

Two queries show it. In the catalogue, 96.4% of links stay inside a department,
where chance gives 58.5%. Read the snapshots with the catalogue's ids and it is
57% to 58%, about what chance gives. And the first two snapshots share 38,577
pairs of ids, which looks like a lot until you add 1 to every id in one of them:
38,268 still match.

So we can only compare shapes. From 2 to 12 March the links went from 1,234,877
to 3,200,440. That looks like a change in the crawl, not in shoppers: the longest list
on a page went from five products to ten, and 400,727 products were covered
instead of 262,111. After that little changes. From 12 March to 1 June, links per
product went from 7.99 to 8.40, and the share of links that are listed back from
53% to 56%.

If you keep snapshots of your own table, keep the product's own id in each.

## Against NetworkX and igraph

We ran eight of these questions through NetworkX and igraph as well, on the real
catalogue, and every answer that finished agreed with Ursa's within its
tolerance.

**WAITING: timings from a quiet machine.**

## Run it

```bash
python3 usecases/co-purchase/run.py --size sample
```

That uses a small generated network, because SNAP states no licence for
redistributing its data. For the real catalogue:

```bash
python3 usecases/co-purchase/fetch.py
python3 usecases/co-purchase/prep.py --size mid
python3 usecases/co-purchase/run.py --size mid
```

The data is from J. Leskovec and A. Krevl, *SNAP Datasets: Stanford Large Network
Dataset Collection*, 2014. SNAP names as its source J. Leskovec, L. Adamic and B. Adamic,
*The Dynamics of Viral Marketing*, 2007.
