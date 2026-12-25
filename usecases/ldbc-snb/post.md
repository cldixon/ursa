---
title: "Can SQL/PGQ run the LDBC social network queries?"
description: "The reads graph databases are measured with, written in standard SQL graph syntax: what Ursa runs today, what needs a rewrite, and what the syntax cannot say yet."
usecase: ldbc-snb
draft: true
---

<!-- DRAFT. Everything here comes from the committed sample, which is LDBC's
own synthetic test data: 222 made-up persons. The section "At size" waits on
the scale factor 10 run, and the DuckPGQ comparison on a machine that can
install the extension. Do not publish before both are filled in. -->

If you have compared graph databases, you have met the LDBC Social Network
Benchmark. It is a set of questions over a made-up social network: which topics
have my friends started posting about, who should I be introduced to, how many
friendships separate two people. Most published answers are in Cypher or in a
vendor's own language.

SQL now has graph syntax of its own, called SQL/PGQ. You describe a pattern in a
`GRAPH_TABLE` and get rows back. We wrote the benchmark's reads in it to find out
how far it gets you in Ursa today. This is a coverage study and not a benchmark
result: nothing was audited, and we did not use the benchmark's data sizes.

## The data

The sample is LDBC's own small test data set, published under the Apache License
2.0. It has 222 persons, 8,142 messages and 805 forums. All of it was made by
LDBC's generator, so the answers below say nothing about real people. They are
here to show what the queries do.

## A read that is short in SQL/PGQ

IC8 asks for the latest replies to a person's messages. The pattern is one line:

```sql
SELECT id, first_name, last_name, created, comment_id, content
FROM GRAPH_TABLE (snb
  MATCH (a:person)<-[:has_creator]-(:message)<-[:reply_of]-(c:message)-[:has_creator]->(b:person)
  COLUMNS (a.id AS start, b.id, b.first_name, b.last_name, c.created, c.id AS comment_id, c.content))
JOIN params ON start = ic8_person
ORDER BY created DESC, comment_id LIMIT 20;
```

Everything outside the pattern is ordinary SQL. `params` is a one-row table with
the benchmark's parameters.

## A path

IC13 asks how many friendships apart two people are. On the sample's pair the
answer is 2.

```sql
SELECT coalesce(max(hops), -1) AS hops
FROM GRAPH_TABLE (snb
  MATCH p = ANY SHORTEST (a:person WHERE a.id IN (SELECT ic13_person1 FROM params))
                          -[:knows]->*(b:person WHERE b.id IN (SELECT ic13_person2 FROM params))
  COLUMNS (path_length(p) AS hops)) CROSS JOIN params;
```

IC14 goes further. Its first version wants every shortest path between two
people, ranked by how much the neighbours on it talk to each other. The sample's
pair has 24 such paths.

## Where the pattern stops

IC14's second version asks for the cheapest path, where a friendship costs less
the more two people reply to each other. Ursa's patterns have no cheapest path,
so this one is a function call over a weighted graph:

```sql
SELECT array_to_string(array_prepend(arg_min(src, step), array_agg(dst ORDER BY step)), ';') AS people,
       CAST(max(cost) AS BIGINT) AS cost
FROM shortest_path(trust, source => (SELECT ic14_person1 FROM params),
                   target => (SELECT ic14_person2 FROM params),
                   weight => weight, direction => 'out')
HAVING count(*) > 0;
```

The cheapest path costs 116. Asking `k_shortest_paths` for the best five shows
that three routes tie at 116 and the next two cost 150. Three of the BI reads
need a function for the same reason.

## The scorecard

| Reads | Run as first written | Run after a rewrite | Need a function |
|---|---:|---:|---:|
| Interactive, IC1 to IC14, with two versions of IC14 | 6 | 8 | 1 |
| Business intelligence, twelve chosen | 7 | 2 | 3 |

Every answer was compared, row by row, with a plain-SQL version in DuckDB. We
checked that version against LDBC's reference SQL, except for IC14's second
version, where we had none to run. There, NetworkX agrees on the cost.

The rewrites have two causes. Some are syntax Ursa does not accept yet: for
example, a subquery inside a pattern can only read tables that the statement also
names outside it. The others are a planning problem. A long pattern that starts
at one person can join whole node tables with each other before it follows an
edge. Four of our first versions ran out of memory that way on a machine with
16.87 GB, on this small sample. Splitting the search for people from what those
people did fixes it, and the split versions of those four needed no more than
0.02 GB each. The engine should do this by itself.

The full table, with the exact error for each read, is in the use case's
`coverage/` directory.

## At size

**Waiting on the scale factor 10 run.** This section will have the time and
memory of each read, and which ones do not finish.

## Against DuckPGQ and DuckDB

**Waiting on a machine that can install DuckPGQ.** The SQL for 22 of the reads is
written in its form and has not been run on it.

On the sample, plain DuckDB took less time than Ursa on most of the questions.
The sample is far too small for those times to mean much, and Ursa's include
starting the process.

## Run it yourself

The sample ships with Ursa's repository:

```bash
python3 usecases/ldbc-snb/run.py --size sample
```

Scale factor 10 is a download from LDBC. These commands are written but have not
been run on LDBC's files yet:

```bash
python3 usecases/ldbc-snb/fetch.py --sizes sf10
python3 usecases/ldbc-snb/prep.py --size mid
python3 usecases/ldbc-snb/run.py --size mid --report
```
