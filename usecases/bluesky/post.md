---
title: "How a social network grows up"
description: "Bluesky's follow graph in SQL: which communities appeared when, how far an account reaches, who follows back, and who ties the communities together."
usecase: bluesky
draft: true
tags: [social networks, communities]
---

<!-- DRAFT, WAITING ON THE REAL RUN. Nothing here has been run on Bluesky's
network yet, so there are no findings, only the questions and the queries. The
committed sample is generated: its numbers must not be quoted as Bluesky's.
Use pseudonymous ids only, and as few as an answer needs. -->

A follow is one row: this account follows that one, since this day. Put a few
million of those rows in a file and you can ask how a social network grew.

## The data

ICPSR study 300499 holds Bluesky's follows with the accounts de-identified. We
use the follows before 1 June 2023, when the network was young and had
107,689 accounts and 5,119,823 follows. The ids are pseudonyms and stay that way.

## When did each community appear?

Take the network at four dates. Find the communities at each one, and match them
from one date to the next by the accounts they share.

```sql
SELECT cut, id, leiden
FROM leiden(by_cut, seed => 1, partition => cut);
```

<!-- WAITING: the table from 02-communities-by-cut. -->

## Who follows back?

```sql
SELECT count(*) FROM GRAPH_TABLE (bsky
  MATCH (a)-[]->(b)-[]->(a) COLUMNS (a.id AS a, b.id AS b));
```

<!-- WAITING: the share returned (05), by number of followers (06). -->

## How far does an account reach?

```sql
SELECT distance, count(*) FROM hop(bsky, seeds => [...], steps => 3, direction => 'in')
GROUP BY distance;
```

<!-- WAITING: 04-reach, and the accounts that bridge communities, 08. -->

## Do people talk to the communities they follow?

<!-- WAITING: a week of collect_jetstream.py, then 10 and 11. -->

## The comparison

<!-- WAITING: compare/compare.py on the real cut. -->
