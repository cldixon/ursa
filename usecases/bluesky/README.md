# Bluesky, a network growing up

Bluesky's follow graph is already Ursa's scale benchmark
([`benchmarks/bluesky_cloud`](../../benchmarks/bluesky_cloud/)). This use case
asks what the graph says. Which communities appeared, and when? How far does an
account reach? Who follows back? Do people talk to the communities they follow?
Which accounts tie the communities together? These are questions for people who
study social networks, and for people who build feeds and labelers.

> **Not run on the real network yet.** Everything here has been run on the
> committed sample, which is **generated**. Its answers show that the queries
> work, and say nothing about Bluesky. The real run needs the ICPSR files (see
> [Run it](#run-it)). There are no findings below for that reason.

## The graph

- **Nodes:** accounts that follow someone or are followed, at the size's cut.
- **Edges:** `src` follows `dst`. Directed, one row per pair, no weights.
- **Dates:** each follow has the day it was made. The graph at a cut is the
  follows before that day. The files hold no unfollows, so an early cut has
  only the follows that lasted until the data was collected.

| File | Columns |
|---|---|
| `nodes.parquet` | `id`, `created`, `active`, `status` |
| `edges.parquet` | `src`, `dst`, `followed` |
| `cuts.parquet` | `cut` |
| `interactions.parquet` | `src`, `dst`, `kind` (`like`, `repost`, `reply`, `follow`), `at`. Optional |

Ids are pseudonymous, exactly as the files have them. Nothing here looks up who
an account is, and no list of accounts belongs in a report or a post beyond the
ids in an answer.

## Questions

| Query | Question |
|---|---|
| `01-growth` | How big was the network at each cut, and what share of follows were returned? |
| `02-communities-by-cut` | Which communities were there at each cut, and which were new? |
| `03-leiden-or-louvain` | Do Leiden and Louvain agree on how divided the network is? |
| `04-reach` | How many accounts are within one, two and three hops, for a large account and a middling one? |
| `05-returned-follows` | What share of follows are returned? |
| `06-who-follows-back` | Do large accounts follow back? |
| `07-triads` | Which shapes of three accounts are more common than chance gives? |
| `08-bridges` | Which accounts tie the communities together? |
| `09-dense-core` | Where is the network densest, and do those accounts follow each other back? |
| `10-follow-or-engage` | Do the communities people follow in match the ones they engage in? |
| `11-engagement-kinds` | Which kind of engagement stays closest to who follows whom? |

How to read some of them:

- **New communities (02).** Leiden runs on each cut alone, so its labels do not
  carry over. A community continues an earlier one when each is the other's
  best match by shared accounts, and is new otherwise. A split gives one that
  continues and one that is new.
- **Reach (04)** counts accounts, not views. `followers` is who a post could
  reach if everyone passed it on.
- **Chance (07)** is one random network with the same number of follows made and
  received for every account (`rewire`). A network with many returned follows
  has far more of the shapes built on them, so read the triads together with 05.
- **Bridges (08)** is an estimate, from 400 accounts drawn by a fixed hash.
  Trust the first few places, and draw others before acting on the rest.

## Follows and engagement cannot be joined to the ICPSR data

Questions 10 and 11 need likes, reposts and replies, which the ICPSR files do
not have. [`collect_jetstream.py`](collect_jetstream.py) collects them from
Jetstream, Bluesky's public event stream, over a fixed window (seven days by
default), as Parquet.

The two sources cannot be joined, and should not be: the ICPSR ids are
de-identified, and linking them to live accounts would undo that. So the
collector also records the follows made in its window, and question 10 compares
the two graphs of one collection. New follows are not the whole follow graph.
They show whom people are choosing to follow that week.

The collector replaces every account with a number from a keyed hash and deletes
the key when it finishes. It keeps no text, no post address and no name.

**It has not been run against Bluesky.** The machine it was written on cannot
reach `*.bsky.network`. It has been tested against a stand-in server that sends
events in Jetstream's documented format, drops the connection and replays
([`test_collect.py`](test_collect.py)). Try it for a minute first:

```bash
python usecases/bluesky/collect_jetstream.py --out /tmp/bsky-minute --hours 0.02
```

Without an `interactions.parquet`, `run.py` leaves the two questions out and
says so.

## This use case and the benchmark

| | `benchmarks/bluesky_cloud` | `usecases/bluesky` |
|---|---|---|
| Asks | How fast, how much memory, and are 23 known values right? | What does the network look like? |
| Reads | the two ICPSR files | the same two files, by the same names, through `prep.py` |
| Nodes | all 39.65M users | the accounts with a follow at the cut |
| Follows | every row, repeats included | one per pair, none of oneself |
| Sizes | any `--before` date | the cuts of [`benchmarks/compare`](../../benchmarks/compare/) |

`prep.py` keeps the same follows as `benchmarks/compare/prep.py`. For `bsky-5m`
it stops unless it finds the 107,689 accounts and 5,119,823 follows of
[that comparison's report](../../benchmarks/compare/results/2026-11-18-laptop-bsky-5m.md).
The benchmark is unchanged, checks included, and the sample is built on its
generator, `smoke_data.py`.

## The sample

About 2,400 accounts with planted answers (`sample/truth.json`): four
communities, two of which appear at the third and fourth cut; five accounts that
bridge two communities each; twenty accounts that all follow each other; and
engagement that splits one follow community in two. The queries find all of
them. [`compare/verify.py`](compare/verify.py) checks that, and works the answers
out again with numpy and NetworkX. [`compare/compare.py`](compare/) checks the
algorithms against igraph, NetworKit, NetworkX and DuckDB. The committed reports
([run](reports/2026-12-25-cloud-4cpu-16gb-sample-0.17.0-dev.md),
[comparison](reports/2026-12-25-cloud-4cpu-16gb-sample-0.17.0-dev-compare.md))
are of the sample only.

## Run it

```bash
python3 usecases/bluesky/run.py --size sample                 # generated, checked

# The real network: ICPSR 300499, which you have to get from ICPSR yourself.
python3 usecases/bluesky/fetch.py --from ~/Downloads/ICPSR_300499-V1.1
python3 usecases/bluesky/prep.py --size bsky-5m               # or --size mid, the same
python3 usecases/bluesky/run.py --size bsky-5m --report
```

What has been run, and what has not:

- **Run:** the sample; `fetch.py`, `prep.py` and `run.py` on a generated pair of
  files in the ICPSR format with several million follows; the collector against the
  stand-in server.
- **Not run:** anything on the real files, and the collector on the real stream.
- **Memory at `bsky-96m`:** the pattern in 05 (`MATCH (a)-[]->(b)-[]->(a)` over
  the whole network, counted) ran out of memory on another graph of that order
  on the 16 GB machine these reports come from. 06 uses the same pattern. Plan
  for a larger machine, or skip the two; 01 has the returned share as well.
- Taking a cut straight from the benchmark's bucket is no shortcut. It holds one
  file with every follow, and `ursa-format/results/fetch-bsky23.py` notes that
  reading the 2023 cut out of it transfers about 11.7 GB.

## Data and licence

- **ICPSR 300499**, Bluesky follows and accounts, de-identified, under ICPSR's
  terms of use. Not redistributed here, not even as a sample. Read the terms
  before you publish anything from a run.
- **Jetstream** is public, but what it carries belongs to the people who wrote
  it. Collect only what the question needs, and do not commit a collection.
- **The sample** is this repository's own ([provenance](sample/PROVENANCE.md)).
