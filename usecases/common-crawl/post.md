---
title: "Ranking the web in SQL, and checking the answer"
description: "PageRank, communities, reach and link farms on Common Crawl's web graph with Ursa SQL, checked against the ranks Common Crawl publishes."
usecase: common-crawl
draft: true
---

<!-- DRAFT, NOT READY TO PUBLISH. The queries have been run on a generated
graph of 3,227 made-up domains and on a real cut: the 1,000,000 best-placed
domains of Common Crawl's domain graph and the 93,294,164 links among them.
Not on the whole domain graph. Common Crawl's terms of use have not been read
yet. Real numbers come from reports/2026-12-25-*; each section says which graph
it is about. -->

PageRank was invented for one graph: pages, and the links between them. Most
of us have only met it on something smaller. Common Crawl makes it possible to
go back to the original. For each crawl it publishes the web as a graph, one
node per domain, and with it the PageRank it computed for every one of them.

That second part is what makes it a good test. When a new engine says that a
site is the fourth most important on the web, you would like to know what
somebody else's program said.

## The data

The release we use covers the crawls of October to December 2026. Common Crawl
counts 126,131,366 domains in it and 1,526,018,718 links. A link means that at
least one page on the one domain points at something on the other: a page, but
also an image, a script or a font.

Most of that web is a dead end. 79,930,888 of the domains, 63%, have no link
out in the crawl. The part you can get around in, where every domain can reach
every other by following links, is 32,602,373 domains, or 26%. (These are
Common Crawl's published counts, not ours.)

The files are gzipped text: an id and a name per domain, two ids per link. A
script turns them into Parquet, and then the graph is one statement:

```sql
CREATE PROPERTY GRAPH web
  VERTEX TABLES (domains KEY (id))
  EDGE TABLES (links SOURCE KEY (src) REFERENCES domains (id)
                     DESTINATION KEY (dst) REFERENCES domains (id));
```

The whole graph did not fit the machine we had, so we cut it: the 1,000,000
domains Common Crawl places highest by harmonic centrality, and the links among
them. That keeps 93,294,164 links, 6.11% of the total. We also wrote a small web
of our own in the same format, 3,227 made-up domains with twelve topics and one
link farm hidden in it, to see whether the queries find what we know is there.
Each result below says which of the two it is from.

## Does the ranking agree?

```sql
SELECT id, pagerank FROM pagerank(web, tol => 1e-10, max_iter => 300)
ORDER BY pagerank DESC LIMIT 20;
```

To compare, take the published top k, look up the same domains in our answer,
and correlate the two orders. On the generated web the "published" ranks were
computed by NetworkX, and the two agree at every k: the same domains, a rank
correlation of 1.0, and no difference in the scores to six decimals.

On the real cut they do not agree so closely, and they should not. Of the
published top 100, 76 are in Ursa's top 100; of the top 1,000, 724. Over the
whole million the rank correlation is 0.867. The published scores count links
from all 126 million domains, and ours only those from the best-placed million.
SciPy, given the same cut, agrees with Ursa to a relative difference of 1e-12.

**WAITING for a run on the whole domain graph:** the same table where the two
should agree.

## Who is propping up whom?

The generated web has a trap in it. The highest PageRank belongs to
`farm-target.invalid`, which 120 made-up domains exist only to link to. No
other domain links to any of them. PageRank cannot tell: every domain starts
with a little score to give away, and 120 of them give it to one place.

Common Crawl sorts its ranking by another measure, harmonic centrality, which
asks how close a domain is to everything that can reach it. By that measure the
farm's target is 3,005th.

A third way is to hand out score only from domains you already trust, and see
who still has some at the end. That is personalized PageRank:

```sql
SELECT id, personalized_pagerank
FROM personalized_pagerank(web,
  seeds => (SELECT id FROM top_domains WHERE hc_pos <= 100));
```

Divide that by the ordinary PageRank and sort. In the generated web, among
domains with at least ten others linking to them, the farm's target comes
first with a share of zero. The next domain keeps 0.65%.

On the real web a low share is a reason to look, not a verdict. A corner of the
web that the trusted sites do not link to looks just the same.

On the real cut the domains that lose most are, by their names, mostly domain
resellers and registrars, and the hosts that serve files for site builders. None
drops to zero: the lowest keeps 20% of its score.

## Neighbourhoods, and a map

Louvain finds groups of domains that link among themselves more than to the
rest. On the generated web it finds all twelve topics, and puts the link farm
in a group of its own, along with three of the big platform domains and a few
other sites.

```sql
SELECT id, louvain FROM louvain(web, seed => 1);
```

Lay out the thousand best-placed domains by their links alone and the same
groups appear as clusters, with the platform domains that everyone links to in
the middle:

![1,000 made-up domains placed by a force-directed layout, in twelve clusters](web-map.svg)

*Generated data, not the real web.*

The real cut falls into 15 communities, the largest of 311,382 domains. In nine
of them the most common top-level domain is a country's.

![10,000 real domains placed by a force-directed layout](web-map-top1m.svg)

*Real data: the 10,000 best-placed domains of the cut.*

## How far does a link go?

```sql
SELECT distance, count(*) FROM hop(web, seeds => [1320], steps => 3)
GROUP BY distance ORDER BY distance;
```

In the generated web the best-placed domain links to 9 others. In two clicks
you can be at 91 domains, and in three at 610, out of 3,227.

In the real cut, `commoncrawl.org` links to 286 of the million domains. Two
clicks reach 945,991 of them, and three reach them all.

## Against other libraries

We asked NetworKit, NetworkX and the GAP benchmark's reference programs the
same questions, and every answer matched Ursa's. On a graph this small the
timings mean little, and they do not flatter us: Ursa took around a tenth of a
second per question, start-up included, where NetworKit and GAP mostly needed a
fraction of that.

**WAITING for the mid run:** a table of times at 1.5 billion links, including
where Ursa is slower.

## Run it yourself

```bash
python3 usecases/common-crawl/run.py --size sample
```

The README has the commands for the real domain graph and for the host graph.
