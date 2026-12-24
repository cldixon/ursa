---
title: "Money that goes in circles: finding laundering patterns in SQL"
description: "Rings, fans and pass-through chains in transfer data, with every transfer later than the last: how to write them in Ursa SQL, and why the clock matters more than the shape."
usecase: aml
draft: true
---

<!-- DRAFT, NOT READY TO PUBLISH. Every number below is from a ledger we
generated, with laundering planted in it. The sections marked WAITING need the
mid run on IBM's data. Do not present the generated numbers as findings about
real laundering. -->

Money that has to be hidden is moved. It goes round a ring of accounts and
comes back to where it began. It is split across a dozen accounts and collected
in one. It passes through a chain of accounts, resting an hour in each. If you
work in fraud or compliance, you know these shapes. The hard part is that
ordinary customers make them too.

This post writes each pattern as a query in Ursa SQL and measures two things:
does it find the laundering, and how many innocent accounts does it flag on the
way?

## The data

**So far, this is a made-up ledger.** We generated 10,672 transfers between
1,996 accounts over 30 days, planted 51 laundering attempts in it, and added 63
look-alikes that are not laundering: rings that run in the wrong order, refunds,
hubs that pay out before they collect. Because we planted them, we know every
right answer. The generator is in the repository, with a fixed seed.

WAITING on the mid run: IBM's "Transactions for Anti Money Laundering", a
synthetic data set with labelled attempts, and the Elliptic Bitcoin graph. This
section will give their size, shape and licence.

In Ursa, accounts are nodes and each transfer is an edge:

```sql
CREATE PROPERTY GRAPH ledger
  VERTEX TABLES (accounts)
  EDGE TABLES (transfers SOURCE KEY (src) REFERENCES accounts (id)
                         DESTINATION KEY (dst) REFERENCES accounts (id));
```

## A ring is only a ring if the clock agrees

Three accounts, money going round, each transfer later than the last, all in 72
hours:

```sql
SELECT * FROM GRAPH_TABLE (ledger
  MATCH (a)-[e1]->(b)-[e2]->(c)-[e3]->(a)
  WHERE e1.ts < e2.ts AND e2.ts <= e1.ts + INTERVAL '72' HOUR
    AND e2.ts < e3.ts AND e3.ts <= e1.ts + INTERVAL '72' HOUR
    AND ALL_DIFFERENT(a, b, c)
  COLUMNS (a.account AS a, b.account AS b, c.account AS c, e1.ts AS started));
```

The time conditions matter more than the shape. On the generated ledger:

| Accounts in the ring | Any dates | In time order | Within 72 hours |
|---:|---:|---:|---:|
| 2 | 87 | 87 | 25 |
| 3 | 612 | 307 | 8 |
| 4 | 4,929 | 827 | 8 |
| 5 | 47,133 | 1,915 | 6 |

Ignore the dates and there are 47,133 rings of five, far too many to read. Ask
for money that could really have made the trip and there are 6. Five of those
were planted.

Short rings are weaker evidence. Of the 25 rings of two, only 5 were laundering.
Somebody paid, and somebody paid them back.

## Turn the graph inside out

Naming every transfer works when you know how long the ring is. For a chain of
any length, there is a better graph. Make each **transfer** a node, and draw an
edge from it to every later transfer its receiver makes:

```sql
CREATE VIEW follows AS
  SELECT i.tx AS earlier, o.tx AS later
  FROM transfers i JOIN transfers o ON o.src = i.dst
  WHERE o.ts > i.ts AND o.ts <= i.ts + INTERVAL '72' HOUR;
```

Now every path runs forward in time, because every edge does. Keep only the
edges where at least 90% of the money moves on within two hours, and a chain of
mule accounts is simply a path. We planted ten chains of 3 to 8 transfers. The
query found those ten and nothing else, including none of the slow chains or
the ones whose amounts did not match.

The same graph answers a question investigators ask after the first hit: where
could this money have gone next? Following the ledger from the known laundering
transfers, ignoring dates, one step reaches 636 more accounts. Following money
that could have moved in time, it is 116.

## Fans, and the trouble with busy accounts

A scatter-gather is one account paying at least four others that all pay the
same collector. The query found all 8 planted and nothing else. A gather-scatter
is a hub that collects from at least four accounts in a day and pays at least
four the next day. It found all 8, and one busy account that was innocent.

Then we made the ledger a hundred times bigger with the same laundering in it.
Scatter-gather still flagged 8 pairs, all 8 right. Gather-scatter flagged 2,765
hubs, and 8 were right. A busy account collects and pays out all day; the shape
alone says nothing about it. That rule needs something more, such as the
account's usual traffic.

WAITING on the mid run: precision and recall per pattern on IBM's labelled
attempts, which were not built to fit these rules.

## How it compares

On the generated ledger of a million transfers, in seconds from file to answer,
on a shared 4-CPU cloud machine. Every answer that came back was the same,
match for match.

| Pattern | Ursa | DuckDB | Plain Python |
|---|---:|---:|---:|
| Rings of 2 to 6 | 36.4 | 30.1 | 24.9 |
| Scatter-gather | 5.6 | 1.4 | 10.2 |
| Gather-scatter | 4.0 | 1.7 | 4.5 |
| Pass-through chains | 6.6 | 0.7 | 5.9 |

DuckDB is faster on all four. What Ursa offers here is the way the
question is written: the pattern reads like the drawing on the whiteboard, and
the same graph then takes `hop` or a community search. NetworkX lists rings
without looking at dates; it matched on the small ledger in 28 seconds and did
not finish the large one in three minutes.

There is one thing Ursa cannot yet say. You cannot write "between 2 and 6
transfers, each later than the last" as one pattern on the ledger. You write one
pattern per length, or build the inside-out graph.

WAITING on the mid run: this table on IBM's data, on a quiet machine.

## Run it yourself

```bash
git clone https://github.com/cldixon/ursa && cd ursa
cargo build --release -p ursa-cli
python3 usecases/aml/run.py --size sample
```

The sample is generated and committed. `usecases/aml/README.md` has the steps
for IBM's and Elliptic's data, which need a Kaggle account.

<!-- To add before publishing: the Ursa Shell link for the sample. -->
