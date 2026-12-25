---
title: "How fast could news travel by email?"
description: "A research institution's email as a graph in SQL: who sits between departments, and why the shortest path says little about when you would have heard."
usecase: email
draft: true
---

<!-- DRAFT, not polished. Every number comes from
reports/2026-12-25-cloud-4cpu-16gb-mid-0.17.0-dev.md, a run on SNAP's real files.
It needs functions from pull request 663, which is not merged. No timings: the
machine was shared. -->

Draw who emails whom in a large research institution and everyone looks close.
From the best-connected person, links lead to 964 others in at most four steps.

Now add the clock. Ana can only pass on what she has already heard, so an email
she sent last week carries nothing she learned today. Ask when each person could
first have heard, and the same 964 people take up to 519 days:

```sql
SELECT id, arrival, hops
FROM temporal_reach(post, seeds => 90, time => second);
```

Half could have heard within 9.6 days. Nine tenths took 361. Much of that is
people who had not arrived yet: counted from the first email each person ever
received, the median wait across all pairs falls from 51.6 days to 10.2.

Four people show it best. By links each of them leads to 964 others.
In time each could tell one person, who wrote to nobody new afterwards.

## The data

SNAP publishes email between the members of a European research institution:
986 people, 332,334 emails, 803 days, people as anonymous numbers. A second file
gives 1,005 members and their departments. The two files number people
differently, so no question here joins a department to a time.

## Who sits between departments?

34.7% of links stay inside a department, against 4.8% by chance. Burt's
constraint finds the people whose contacts do not know each other. Here they are
mostly the people with the most links: the two orders by constraint and by
betweenness share 37 of their first 50.

## Whom would you tell first?

If each link has a 1% chance of passing news on, ten well-chosen people reach
about 44, and ten at random 16. Those who write to the most people do as well as
ten chosen by simulation. At 5% it no longer matters whom you tell.

## Run it

```bash
python3 usecases/email/run.py --size sample
```

That uses a small generated office, because SNAP states no licence for
redistributing its data. `fetch.py` and `prep.py --size mid` get the real files.
