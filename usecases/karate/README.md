# Zachary's karate club

The worked example: `usecases/_template/` filled in with the smallest real
social network there is. In the early 1970s Wayne Zachary recorded which
members of a university karate club met outside the club. During his study the
club split in two, after a dispute between the instructor (member 0, "Mr. Hi")
and the administrator (member 33, "Officer"). The data is who was friends with
whom, and which side each member joined.

Three questions a sociologist would ask, each a query, each checked against
NetworkX. Copy this directory's shape for a new use case; `usecases/README.md`
says how.

## The graph

- **Nodes:** 34 members. `nodes.parquet`: `id` (0 to 33), `club` (`Mr. Hi` or
  `Officer`, the side joined after the split).
- **Edges:** 78 friendships, each stored once with `src < dst`.
  `edges.parquet`: `src`, `dst`. Friendship has no direction, so every query
  reads edges both ways (`direction => 'both'`, or algorithms that treat edges
  as undirected).
- Nothing left out. The sample is the whole dataset, so there is no `mid` or
  `full`.

## Questions

| Query | Question |
|---|---|
| `01-leaders.sql` | Who are the club's leaders? |
| `02-the-split.sql` | Could the friendships alone have predicted how the club split? |
| `03-brokers.sql` | Who holds the club together? |

## What it shows

Every number here is in `expected/` or `reports/`.

- **Leaders.** The two rivals rank first and second by PageRank: the
  administrator (33, 17 friends) just ahead of the instructor (0, 16).
- **The split.** Louvain, which sees only the friendships, finds four groups.
  Three are all one side; the fourth has 11 of the administrator's side and 1
  of the instructor's. 33 of 34 members land in a group whose majority went
  the same way they did.
- **Brokers.** The instructor has the highest betweenness (231.1) and is the
  only member whose leaving splits the club: 6 members would be cut off from
  the rest.

## Comparison

`compare/compare.py` runs NetworkX 3.7 on five questions (degree, PageRank,
betweenness, articulation points, Louvain), each in its own process, and checks
every answer against Ursa's. Degree and articulation points match exactly,
PageRank and betweenness to 1e-6, and the Louvain partitions' modularity within
0.02. At 34 nodes the timings say only that both start fast. See
`compare/README.md` for each library's quirks.

## Run it

```bash
python3 usecases/karate/run.py --size sample      # the queries, checked against expected/
python3 usecases/karate/fetch.py                  # check the bundled sources' SHA-256
python3 usecases/karate/prep.py                   # rebuild sample/ byte for byte
```

## Data and licence

W. W. Zachary, "An information flow model for conflict and fission in small
groups", *Journal of Anthropological Research* 33(4), 1977. The copy here is the
one distributed with NetworkX (`karate_club_graph`, BSD 3-Clause), bundled in
`python/ursa/datasets/data/`. Members are numbers, not names.
