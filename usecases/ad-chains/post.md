---
title: "Which directives are in force on your fleet, and where did they come from?"
description: "Airworthiness directives supersede one another in chains. A graph of directives, models and aircraft answers what applies today and which older numbers to look for in the records."
usecase: ad-chains
draft: true
---

<!-- DRAFT, NOT READY TO PUBLISH. Nothing has been run on real data yet. The
sections marked "Waiting on the mid run" have no findings, on purpose. The one
worked example uses a made-up fixture and says so. -->

An airworthiness directive tells you to inspect or fix something on an
aircraft before it flies again. It rarely stays as it was. The FAA learns more
and issues a new directive that supersedes the first, and later another that
supersedes the second. The number on the task card changes each time.

If you run a fleet or plan its maintenance, that leaves two questions. Which
directives are in force on the aircraft we have today? And when one of them
gives credit for work done under an older directive, which older numbers do we
look for in the records?

Both are questions about a graph. A directive points to the one it replaced.
It also points to the models it covers. Each aircraft points to its model and
to the company that has it. This post asks both questions in Ursa SQL.

This is a way to find what to read. It does not decide compliance: serial
numbers, installed equipment and past work all matter, and none of them is
here.

## The data

Two tables from plane-text, a project that turns public aviation documents
into Parquet files: every final rule for an airworthiness directive, and the
FAA's registry of US aircraft. Both start as US government works.

**Waiting on the mid run:** how many directives, aircraft, models and
operators there are, the date of each snapshot, and how much of the make and
model text was matched.

That last number matters most. A directive says "Model 737-100, -200 and -300
series airplanes" and the registry says "737-3H4". The study keeps a table of
every spelling, what it was matched to, and by which rule, and lists what it
could not match. Read that list before trusting any count.

## Which directives are in force?

A directive is in force when nothing supersedes it. In the graph, no edge
enters it.

```sql
CREATE VIEW in_force AS
  SELECT id, effective_date, subject FROM ad
  WHERE in_data AND id NOT IN (SELECT dst FROM supersedes);
```

From each of those, `hop` walks back through everything it replaced:

```sql
SELECT seed AS ad, count(*) AS earlier_ads, max(distance) AS steps_back
FROM hop(chains, seeds => (SELECT id FROM in_force), steps => 1000)
GROUP BY seed ORDER BY earlier_ads DESC, ad;
```

**Waiting on the mid run:** how many are in force, how many of those replaced
an earlier one, and the directive with the most history.

## Where did this one come from?

One directive can replace two. Then its history is not a line but a tree, and
a list that follows one "supersedes" field at a time will miss a branch. The
pattern below follows them all:

```sql
WITH newest_ad AS (SELECT id FROM chosen_ad)
SELECT h.steps_back, h.ad
FROM GRAPH_TABLE (chains
  MATCH p = ANY SHORTEST (newest WHERE newest.id IN (SELECT id FROM newest_ad))
            -[s:supersedes]->{1,}(older)
  COLUMNS (older.id AS ad, path_length(p) AS steps_back)
) h
ORDER BY h.steps_back, h.ad;
```

Here is what it returns on the small test set that ships with Ursa. **These
directives are invented**, with numbers the FAA would never issue:

| Steps back | Directive (invented) | Subject |
|---:|---|---|
| 1 | 2009-55-08 | Flap tracks and actuators |
| 2 | 2002-42-10 | Flap track wear |
| 2 | 2004-61-07 | Flap actuator bolts |
| 3 | 1995-50-02 | Flap track wear |
| 3 | 1998-46-13 | Flap actuator bolts |
| 4 | 1990-43-06 | Flap track wear |

Two lines, one about flap tracks and one about actuator bolts, became one
directive at the first step back. A mechanic's record under any of the six
numbers may still count.

**Waiting on the mid run:** the same table for a real directive.

## What applies to my fleet?

From the company to its aircraft, to their models, to the directives that name
those models:

```sql
SELECT x.aircraft, x.model, f.id AS ad, f.subject, x.rule
FROM GRAPH_TABLE (fleet
  MATCH (o:operator)<-[:operated_by]-(a:aircraft)-[:registered_as]->(m:model)<-[t:applies_to]-(d:ad)
  COLUMNS (o.id AS operator, a.id AS aircraft, m.id AS model, d.id AS ad, t.rule AS rule)
) x
JOIN chosen_operator c ON c.id = x.operator
JOIN in_force f ON f.id = x.ad
ORDER BY x.aircraft, ad;
```

The `rule` column says how each match was made. "Exact" means the directive
names the model. "Family, a guess" means a person should read it.

One warning about the word "operator". The registry lists owners. Many
airliners belong to a leasing company or a bank, so an airline's own list of
tail numbers is a better place to start than the registry.

**Waiting on the mid run:** one operator's exposure.

## Which directives belong together?

Two directives that name the same models are likely to land in the same shop
visit. Joining every pair that shares a model, and looking for communities in
the result, sorts the directives into families without anyone naming them.

**Waiting on the mid run:** the families, the models with the most directives
in force, and the longest chain.

## Against DuckDB and NetworkX

A data team would write this with recursive CTEs in DuckDB, or load it into
NetworkX. We did both, and all three give the same answers on the test set.
DuckDB has no community detection. For the fleet question it needs no
recursion at all, only three joins. The test set has 254 directives and 278
aircraft, and at that size Ursa was the slowest of the three on every
question. Its time includes starting the program, and theirs leaves out
loading their libraries.

**Waiting on the mid run:** the table of times on the full data.

## Run it

```bash
python3 usecases/ad-chains/run.py --size sample
```

The README says how to get the full data, which columns it expects, and what
the study leaves out.
