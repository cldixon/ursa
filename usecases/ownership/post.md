---
title: "Who owns this company, and who else do they own?"
description: "Ultimate parents checked against all of GLEIF, ownership rings, sanctions exposure and hidden groups, in Ursa SQL."
usecase: ownership
draft: true
---

<!-- DRAFT. The GLEIF sections are from the committed mid report,
reports/2026-12-24-cloud-4cpu-16gb-mid-0.17.0-dev.md. Sections marked WAITING need
the UK register or OpenSanctions, which have not been run; their examples come
from an invented sample, and the text says so. OpenSanctions is CC BY-NC 4.0:
check that this post counts as non-commercial use, or get a licence. GLEIF's CC0
licence was not read at its source: check it too. -->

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

**Two kinds of result follow.** Ultimate parents, groups and rings are from all of
GLEIF as published on 24 December 2026: 3,539,787 entities. Sanctions exposure and
hidden groups are shown on a small invented sample, with the answers planted in
advance. Those say what the query does, not what the world looks like.

## Who is at the top?

`hop` follows edges from a set of starting points. Start from every entity that
has no parent, walk down, and each entity is paired with its top:

```sql
SELECT id, seed AS root, distance AS levels
FROM hop(gleif, steps => 1000, direction => 'in', seeds => (
  SELECT DISTINCT dst FROM direct_parents
  WHERE dst NOT IN (SELECT src FROM direct_parents)));
```

Only 128,107 entities name a direct parent. Most of the rest say why they do not,
and the commonest reason, for 1,248,373 of them, is that people control them. So
GLEIF alone tells you about corporate groups, and little about who is behind a
family firm.

Where there is a chain, it is short. 100,315 of the 128,103 entities with a top
are one step below it. The longest chains are nine steps, under Citigroup and
Standard Chartered. The largest groups are Morgan Stanley with 778 entities, Bank
of America with 722 and Citigroup with 704.

## Can you trust the answer?

GLEIF also asks each entity for its ultimate parent, so the walk can be checked.
120,546 entities have both. For 115,512 of them, 95.8%, the two agree.

The other 5,034 are the interesting part, because GLEIF's own records explain
most of them:

- **A missing step: 2,569.** The walk stops at a company whose direct parent has
  no LEI, or is not public. That company still names an ultimate parent, and it is
  the same one. Morgan Stanley Domestic Holdings is the largest case, with 199
  entities. If your walk stops, look at the ultimate parent of the company it
  stopped at.
- **A top that names no parent: 2,095.** The entity names an ultimate parent, but
  the company above it reports none. 35 entities under Santander Consumer USA name
  Banco Santander, and Santander Consumer USA itself records no parent. The
  subsidiary knows more than the company that owns it.
- **A record that stops short: 320.** The ultimate parent on record is only
  part-way up the chain.
- **Everything else: 50.** Two records that name different groups, in one way or
  another.

Age is part of it. Almost half of the entities that disagree, 48.6%, have an LEI
that has lapsed, so nobody has confirmed the record lately. Among those that agree
it is 27.6%.

The lesson for a compliance file is to keep both answers. When they match, you
have two records that support each other. When they do not, the reason tells you
what to ask for.

## Who owns themselves?

A ring is a path from a company back to itself. In SQL/PGQ that is one pattern:

```sql
FROM GRAPH_TABLE (control
  MATCH p = ANY SHORTEST (a)-[h]->+ (a)
  COLUMNS (a.id AS id, path_length(p) AS hops, vertices(p) AS route))
```

All of GLEIF has two rings. Each is a pair of companies that name each other as
direct parent, which is more likely a filing mistake than a real cross-holding.
Rings are rare here, but they matter: a walk that does not expect one never ends.

## How close is a sanctioned party?

**On the invented sample.** This needs OpenSanctions, which has not been run yet.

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

<!-- WAITING on a mid run with OpenSanctions: the counts, with no person or company named. -->

## Which groups are hidden?

**On the invented sample.** This needs the UK register, which has not been run yet.

Find the connected groups in GLEIF alone, then in all sources together. A group
in the second that covers several in the first is one GLEIF does not show. In the
sample, three groups that look separate are held by one person: five entities in
all.

This needs care with real data. The UK register gives a person a new id at each
company, so the match uses name and month of birth. Two people can share both.

<!-- WAITING on a mid run with the UK register: how many groups join, and how they were checked. -->

## Compared with what people use now

The usual tools are a recursive CTE or a graph library. The same questions were
run in DuckDB and in NetworkX over all of GLEIF, and all three gave the same
answers, row for row: every walked top, every reason and both rings.

<!-- WAITING: timings from a quiet machine. The rough ones so far, in the compare
report, have DuckDB ahead of Ursa on all four GLEIF questions. Say so here. -->

## Run it yourself

```bash
python3 usecases/ownership/run.py --size sample
```

The README has the commands for the full data.
