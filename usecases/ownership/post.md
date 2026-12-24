---
title: "Who owns this company, and who else do they own?"
description: "Ultimate parents, ownership rings, sanctions exposure and hidden groups in Ursa SQL, over GLEIF, the UK PSC register and OpenSanctions."
usecase: ownership
draft: true
---

<!-- DRAFT. Not publishable yet: no real data has been run. The examples come
from an invented sample, and the text says so. Sections marked WAITING need the
mid report. OpenSanctions is CC BY-NC 4.0: check that this post counts as
non-commercial use, or get a licence, before it is published. -->

A new customer sends you a company name. Before you open the account you need to
know who is at the top of the chain above it, what else they own, and whether
any of them is under sanctions. The records are public. The hard part is that
the answer is several steps away, and the number of steps is different each time.

That is a graph question. This post answers it in SQL.

## The data

- **GLEIF** publishes every legal entity identifier (LEI), and for many entities
  their direct and ultimate parent. It is free to use for anything (CC0).
- **The UK register of people with significant control** says which people and
  companies hold more than a quarter of each UK company, in bands.
- **OpenSanctions** collects sanctions lists and some ownership records. It is
  free for non-commercial use only. A business needs a licence.

Companies and people are nodes. Each edge runs from what is owned to its owner.
Entities are matched by LEI or company number, never by name. People appear only
as a hash.

**The results below come from an invented sample** of 38 made-up LEI entities and
the parties around them, with the answers planted in advance. They show what each
query does, not what the world looks like.

## Who is at the top?

`hop` follows edges from a set of starting points. Start from every entity that
has no parent, walk down, and each entity is paired with its top:

```sql
SELECT id, seed AS root, distance AS levels
FROM hop(gleif, steps => 1000, direction => 'in', seeds => (
  SELECT DISTINCT dst FROM direct_parents
  WHERE dst NOT IN (SELECT src FROM direct_parents)));
```

GLEIF also records an ultimate parent, so the walk can be checked. In the sample
18 of 25 entities agree. One does not: its record stops a level short of the top.
Four never reach a top, because they sit in or under a ring of companies that own
each other. The other two have only one of the two records.

<!-- WAITING on the mid run: the same table for all of GLEIF. -->

## Who owns themselves?

A ring is a path from a company back to itself. In SQL/PGQ that is one pattern:

```sql
FROM GRAPH_TABLE (control
  MATCH p = ANY SHORTEST (a)-[h]->+ (a)
  COLUMNS (a.id AS id, path_length(p) AS hops, vertices(p) AS route))
```

It finds the sample's one planted ring, of three companies.

<!-- WAITING on the mid run: how many rings there are, and how long. -->

## How close is a sanctioned party?

Walk down from every sanctioned party at once, three steps at most:

```sql
SELECT id, seed AS sanctioned_party, distance AS steps
FROM hop(control, seeds => (SELECT id FROM entities WHERE sanctioned),
         steps => 3, direction => 'in', per_seed => false);
```

In the sample three entities are one step away, three are two and one is three.
For the furthest, `k_shortest_paths` lists the routes. There are two, and the
shorter one runs through a UK company that has no LEI, so GLEIF alone would not
show it. `min_node_cut` then names the one company that both routes share.

Steps are not shares. Sanctions rules turn on how much is owned, often half or
more, and these sources mostly do not say. Take the result as a list of files to
open, not a verdict.

<!-- WAITING on the mid run: the counts, with no person or company named. -->

## Which groups are hidden?

Find the connected groups in GLEIF alone, then in all sources together. A group
in the second that covers several in the first is one GLEIF does not show. In the
sample, three groups that look separate are held by one person: five entities in
all.

This needs care with real data. The UK register gives a person a new id at each
company, so the match uses name and month of birth. Two people can share both.

<!-- WAITING on the mid run: how many groups join, and how they were checked. -->

## Compared with what people use now

<!-- WAITING: DuckDB recursive CTEs and NetworkX, timed on mid, with an honest
line on where Ursa is slower. The comparison is written and has not been run. -->

## Run it yourself

```bash
python3 usecases/ownership/run.py --size sample
```

The README has the commands for the full data.
