---
title: "Ursa on the graphs everybody measures"
description: "LiveJournal, Orkut, Twitter and a road network: Ursa next to GAP, NetworKit and igraph, including where it loses."
usecase: standard-graphs
draft: true
---

<!-- DRAFT, on hold. The answers have been checked on eight real graphs. The
leaderboard and every sentence about speed wait on CL's laptop run: do not fill a
gap from a run on a shared machine. "WAITING" marks each one. -->

If you want to know how fast a graph engine is, its own benchmark will not tell
you much. The authors chose the graph. So the field settled on a few graphs that
everybody reports: friendships on LiveJournal and Orkut, who follows whom on
Twitter, a road network. We ran Ursa on them, next to the engines
people already trust, and this is what came out.

## Why these graphs

They are different shapes, and shape decides more than size.

A social graph is short and lopsided. A few people have a huge number of
friends, and nearly everybody is a handful of steps from everybody else. A
search from one node reaches most of the graph in a few very large waves.

A road network is long and flat. A junction has three or four roads, and
crossing the country takes thousands of steps. The same search now makes
thousands of tiny waves, and an engine tuned for the first kind can be poor at
the second.

A web graph is in between, with links that mostly go one way.

## First, are the answers right?

A fast wrong answer is easy. LDBC, the council that runs graph database
benchmarks, publishes a benchmark called Graphalytics. It says exactly how each
algorithm is to be run, and it ships the right answers.

Take PageRank. Most libraries run it until the scores stop moving, and each has
its own idea of when that is. Graphalytics asks for a fixed number of rounds, so
that everybody can be compared number by number. In Ursa that is:

```sql
SELECT id, pagerank
FROM pagerank(g, damping => 0.85, max_iter => 10, tol => 0)
ORDER BY pagerank DESC, id
LIMIT 10;
```

On the two small example graphs in LDBC's own repository, Ursa's PageRank,
breadth-first search, components and shortest paths all pass LDBC's rules, and
so does its clustering coefficient on the undirected one.

Then the real ones. LDBC publishes answers for wiki-Talk, cit-Patents and a
generated social network of 34 million edges. That is 16 answers, one value for
every vertex in each, and Ursa's pass on all 16.

Two of the algorithms have variants, and Graphalytics is particular about which.
Its label propagation moves every node at once and settles ties by the smallest
label, and its clustering coefficient takes direction into account. Neither is
Ursa's default, so each is an option:

```sql
SELECT id, label_propagation
FROM label_propagation(g, synchronous => true, max_iter => 10);

SELECT id, clustering_coefficient
FROM clustering_coefficient(g, mode => 'graphalytics');
```

## The leaderboard

WAITING on CL's laptop run (`compare/compare.py --threads 1,all --report`). One
table per graph, from the committed reports: PageRank, weak and strong
components, triangles, Louvain, breadth-first search, and weighted shortest
paths where the graph has weights. Kernel seconds, with one thread and with all of them.

The engines are:

- **GAP**, a set of hand-tuned C++ programs from Berkeley, one per algorithm.
  Researchers use it as the bar to clear. It is not something you would query.
- **NetworKit**, a parallel C++ library you call from Python.
- **igraph**, the library many analysts already have.
- **NetworkX**, the one everybody learns on, on the small graphs only.

Two notes for reading it. The GAP figure is the bare algorithm on a graph that
is already in its own format. The Ursa figure is a SQL statement, and includes
writing the answer to a file. And look at the one-thread rows as well as the
others: an engine can win by using eight cores and still do less with each.

## Where Ursa is slower

WAITING. This section stays, whatever the numbers are. It needs, from the
reports: every row where Ursa is behind, by how much per core, and what we think
the reason is.

## What it is like to use

WAITING for the time from a downloaded file to a first answer on each graph,
from the reports. That is the part a kernel benchmark leaves out: the graph has
to get into the engine first.

The whole setup is a few lines, and it is the same for every graph:

```sql
CREATE VIEW nodes AS FROM 'nodes.parquet';
CREATE VIEW edges AS FROM 'edges.parquet';
CREATE PROPERTY GRAPH g
  VERTEX TABLES (nodes KEY (id))
  EDGE TABLES (edges SOURCE KEY (src) REFERENCES nodes (id)
                     DESTINATION KEY (dst) REFERENCES nodes (id));
```

## Twitter

WAITING on an approved EC2 run of `twitter-2010`: 41.7 million people and 1.47
billion follows.

## Run it yourself

The sample takes seconds and needs only the `ursa` binary. It is a made-up graph
of 1,200 nodes, for checking the setup, and says nothing about speed:

```bash
python3 usecases/standard-graphs/run.py --size sample
```

For a real one:

```bash
python3 usecases/standard-graphs/fetch.py --size com-LiveJournal
python3 usecases/standard-graphs/prep.py --size com-LiveJournal
python3 usecases/standard-graphs/run.py --size com-LiveJournal
```

The graphs come from SNAP at Stanford and LDBC. The code, the parameters and the raw reports are in the repository. If
we have set your engine up badly, tell us how to do it better and we will run it
again.
