# The web graph from Common Crawl

PageRank was invented to rank the web. Search engineers, spam researchers and
people who build web corpora still ask the same questions of the same graph:
which sites does the web hold up as important, which neighbourhoods does it
fall into, how far does one site's linking go, and whose rank is propped up by
sites that exist only to link to it. Common Crawl publishes that graph for
each crawl, together with its own PageRank and harmonic centrality for every
node. So an engine's answer here can be checked against somebody else's, at a
billion links.

**Where this stands.** The study has been run on a real cut of the web: the
1,000,000 domains Common Crawl places highest by harmonic centrality, and the
93,294,164 links among them. That is 0.8% of the domains and 6.11% of the links
of the release's domain graph. The committed sample is something else, a small
generated graph that tests the queries. Not run by anyone yet: the whole domain
graph (126 million domains, 1.5 billion links) and the host graph.

![10,000 real domains placed by a force-directed layout](web-map-top1m.svg)

*From the real cut: the 10,000 best-placed domains, positioned by a layout of the
best 50,000 and the links among them (17 of them fall outside the frame). Drawn
by `map.py`. A label sits in the
middle of a community and names its best-placed domain.*

## What the real cut says

Every number here is from the two reports of 25 December 2026: the
[run](reports/2026-12-25-cloud-4cpu-16gb-mid-top1m-0.17.0-dev.md) and the
[full answers](reports/2026-12-25-cloud-4cpu-16gb-mid-top1m-0.17.0-dev-answers.md),
which also hold a second calculation without Ursa.

**PageRank on the cut against the published PageRank.** For the published top k
among the domains in the cut:

| k | Also in Ursa's top k | Rank correlation (Spearman) |
|---:|---:|---:|
| 10 | 8 | 0.867 |
| 100 | 76 | 0.777 |
| 1,000 | 724 | 0.762 |
| 10,000 | 7,408 | 0.813 |
| 100,000 | 87,497 | 0.827 |
| 1,000,000 | all, by definition | 0.867 |

These are not 1 and should not be. A cut is not the whole graph. The published
score of a domain counts the links from all 126 million domains, and 58.5% of
all links end outside the cut while 87.2% start outside it. Of the links that
point into the cut, only 14.7% also come from it. So the table measures how much
of the published order survives when only the best-placed million may vote. It
does not measure whether Ursa's PageRank is right. That was checked separately:
SciPy's PageRank on the same cut agrees with Ursa's on every one of the
1,000,000 domains, to a relative difference of 1e-12.

**Harmonic centrality** on the best 50,000 and the links among them has a rank
correlation of 0.794 with the published order, with 618 of the top 1,000 shared.
The same caution applies, and the published values are themselves estimates.

**Shape.** 29.8% of the cut's domains link to no other domain in it, and 69.4%
are in the strong core, where every domain can reach every other. In the whole
domain graph, by Common Crawl's counts, those shares are 63.4% and 25.8%. The
cut is the well-connected part of the web, by construction.

**Reach.** Every site tried that links out at all gets to the whole cut in three
clicks. `commoncrawl.org` links to 286 of these domains, reaches
945,991 in two clicks and all the rest in three. `wikipedia.org` links to
609,992 directly. `bbc.co.uk` and `nytimes.com` reach nothing: the graph has no
link out of either. That is a fact about the crawl, not about those sites.

**Communities.** Louvain splits the cut into 15 communities, from 311,382
domains down to 10,814. In nine of them the most common top-level domain is a
country's (`.de`, `.jp`, `.uk`, `.ru`, `.fr`, `.fi`, `.it`, `.nl`, `.ca`). The
answers report has the five domains with the best published PageRank in each.

**Propped up.** The domains that lose most of their PageRank when only the 100
best-placed domains hand it out are not link farms of the planted kind. By their
names they are mostly domain resellers and registrars, and hosts that serve
files for site builders. The report gives their numbers and leaves the names out.

**Home turf.** 40.6% of the links that leave `.de` domains go to `.de`, where
2.7% would if the top-level domain made no difference. For `.jp` it is 47.2%
against 2.2%. For `.net` it is 3.8% against 2.9%, so there it hardly matters.

## The graph

- **Nodes:** domains, such as `commoncrawl.org`, with all their hosts folded
  in. In the `full` size, hosts, such as `www.commoncrawl.org`. Names are
  reversed, as Common Crawl writes them: `org.commoncrawl`.
- **Edges:** `src` links to `dst` if any page crawled on the one links to any
  page on the other. Directed, one edge per pair, no self-links, no weights.
  Links to images, scripts and fonts count, which is why font and script hosts
  rank so high.

The release is `cc-main-2026-oct-nov-dec` (crawls CC-MAIN-2026-43, 47 and 51).
Its shape, as Common Crawl publishes it in
[cc-webgraph-statistics](https://github.com/commoncrawl/cc-webgraph-statistics)
(commit `47582d1`, `docs/domain.tsv` and `docs/host.tsv`); these are their
numbers, not Ursa's:

| | domain graph (`mid`) | host graph (`full`) |
|---|---:|---:|
| Nodes | 126,131,366 | 229,409,498 |
| Links | 1,526,018,718 | 2,057,532,769 |
| Nodes with no link out | 79,930,888 | 163,566,851 |
| Strong components | 93,331,909 | 189,311,076 |
| Largest strong component | 32,602,373 | 39,009,650 |

Query 01 computes the same five numbers, so on a whole graph it is a check. On
the cut it is not: there it describes the cut.

**The cut (`mid`).** `prep.py` takes the 1,000,000 domains with the best
`hc_pos`, then reads the whole edges file once as a stream (6.2 GiB, not stored)
and keeps a link when both its ends are in the cut. With `--count` it reads the
file a second time and counts:

| Links | Number | Share |
|---|---:|---:|
| In the source | 1,526,018,718 | 100% |
| Start in the cut | 195,939,658 | 12.84% |
| End in the cut | 633,312,434 | 41.50% |
| Both, so kept | 93,294,164 | 6.11% |

The count in the source equals the one Common Crawl publishes.

| File | Columns |
|---|---|
| `nodes.parquet` | `id`, `name` (reversed), `tld`, `n_hosts` (NULL in the host graph) |
| `edges.parquet` | `src`, `dst` |
| `ranks.parquet` | Common Crawl's ranks: `hc_pos`, `hc_val` (harmonic centrality), `pr_pos`, `pr_val` (PageRank), `name` |
| `top_nodes.parquet`, `top_edges.parquet` | The cut: the nodes with the best `hc_pos` (1,000 in the sample, 50,000 in the others; the "top" graph below) with their ranks, and the links among them |

## Questions

| Query | Question |
|---|---|
| `01-shape.sql` | How big is this web, and how much of it can you get around in? |
| `02-pagerank.sql` | Which domains does the web hold up as important? |
| `03-pagerank-check.sql` | Does Ursa's PageRank agree with the published one? Overlap, rank correlation and score difference on the top 10 to 1,000,000. A check on a whole graph, a comparison on a cut |
| `04-harmonic-check.sql` | On the top graph, does exact harmonic centrality give the published order? |
| `05-communities.sql` | What neighbourhoods does the web fall into (Louvain), and which domains stand at the front of each? |
| `06-reach.sql` | How many domains can you get to from a site in one, two and three clicks? |
| `07-propped-up.sql` | Whose PageRank comes from nowhere the web trusts? (`personalized_pagerank` from 100 trusted domains) |
| `08-home-turf.sql` | Do sites link to sites under their own top-level domain? (`mixing_matrix`) |
| `09-web-map.sql` | A position for each domain in the cut (`layout_fa2`), for drawing. Not checked: a layout's floats are not a stable answer |

## What to expect of the rank checks

- **PageRank (03), on a whole graph,** should agree closely. Common Crawl
  computes it with the LAW library's Gauss-Seidel solver, damping 0.85 as far as
  its scripts show (they pass no other value). How LAW treats domains with no
  links out has not been checked against its source. If it differs from Ursa,
  which spreads their score evenly, `median_gap` will show it. Nobody has run
  this yet.
- **PageRank (03), on a cut,** is no check: see the table above.
- **Harmonic centrality (04)** is a comparison at every size, for two reasons.
  Common Crawl estimates it (HyperBall, 2^12 registers by its default
  configuration), and the query computes it exactly but on the top graph alone,
  where paths through the rest of the web are missing. On the sample, where the
  ranks are exact, the smaller graph by itself brings the rank correlation down
  to 0.905 over the 1,000 domains.
- **Harmonic centrality on every domain, estimated,** is what Common Crawl
  does, and Ursa can do it too, by another method: it searches from a sample of
  the domains and scales the sum up, where HyperBall counts the reached domains
  approximately. No query here does it yet, because it has not been run on the
  real cut:

  ```sql
  SELECT id, harmonic
  FROM harmonic(web, direction => 'in', sample_size => 1000, seed => 1);
  ```

  On the sample's 3,227 domains, whose published ranks are exact, the order from
  1,000 of them has a rank correlation of 0.998 with the published one and
  shares 95 of the top 100. From 100 it is 0.959, with 81 shared, and from all
  of them the two orders are the same.

## Run it

The sample needs only the `ursa` binary:

```bash
python3 usecases/common-crawl/run.py --size sample
```

The real cut:

```bash
python3 usecases/common-crawl/fetch.py --size mid        # vertices and ranks, 3.1 GiB
python3 usecases/common-crawl/prep.py --size mid --count # reads 6.2 GiB of edges, twice
python3 usecases/common-crawl/run.py --size mid --report
python3 usecases/common-crawl/map.py --data ~/.cache/ursa-usecases/common-crawl/mid \
    --dots 10000 --out /tmp/web-map-top1m.svg --note "Common Crawl domain graph, a cut"
```

- **Memory.** Every query on the cut ran with its address space capped at 4.5 GB
  (`ulimit -v 4500000`). The largest resident peaks were 2.83 GB (01) and
  2.78 GB (07). It is close: 01 failed to allocate in one later run under the
  same cap, when it built the index and ran four algorithms in one process.
  That is why the cut is 1,000,000 domains and not `--keep 5000000`.
- **The whole domain graph** is `prep.py --size mid --whole`, then
  `run.py --size mid --data <cache>/domain`. Do not count on 32 GB for it.
  Nobody has measured it. The nearest measurement is the Bluesky graph in
  `benchmarks/bluesky_cloud/reports/2026-12-14-mac-ec2-r7g.4xlarge-bsky23-full-0.15.3.md`:
  2.42 billion edges and 39.65 million nodes took 34.5 GB to build the index
  and 56 GB for Louvain. The domain graph has 0.63 times the edges and 3.2
  times the nodes. `personalized_pagerank` (07) also copies every edge to
  16 bytes, so 1.5 billion links are at least 24 GB for that alone.
- **The committed map** draws dots without names and writes no CSV (`--dots`).
  Without `--dots`, `map.py` writes all 50,000 names; keep that out of the
  repository.

What was run and what was not:

| Path | Run? |
|---|---|
| `run.py --size sample`, `compare.py`, `verify.py`, `map.py` | Yes |
| `fetch.py --size mid` | Yes, on 24 December 2026, against `data.commoncrawl.org`. Both files were hashed again a day later and match `usecase.toml` |
| `prep.py --size mid --count` | Yes, the whole edges file streamed twice without a break |
| `run.py --size mid`, `compare/cut.py`, `compare.py` on the cut | Yes |
| `prep.py --size mid --whole` | On the generated graph only |
| `fetch.py --size full` | No. Its two listings were downloaded by hand and pinned (48 vertices files, 192 edges files); the ranks file is there with the size in `usecase.toml` |
| `prep.py --size full` | On the generated graph, in the many-file layout |
| `run.py --size full` | No |

## The host graph on EC2

Needs CL's approval first. Nothing here has been run, and there is no time or
cost estimate, because no committed report measures a graph with this many
nodes. What the reports do say:

- The Bluesky graph (2.42 billion edges, 39.65 million nodes) fits an
  r7g.4xlarge (16 vCPUs, 128 GiB). Its largest step was Louvain, at 56.6 GB
  (`benchmarks/bluesky_cloud/reports/2026-12-14-mac-ec2-r7g.4xlarge-bsky23-full-0.15.3.md`).
- The host graph has fewer links (2.06 billion) and 5.8 times the nodes.
  Whatever grows with nodes, Louvain above all, is the risk. So the run below
  leaves Louvain for last, on its own.
- `benchmarks/bluesky_cloud/README.md` puts the r7g.4xlarge at about $0.86 an
  hour on demand. `ec2-up --hours 6` ends the instance after six hours whatever
  happens, so about $5.20 of instance time is the ceiling of one attempt. That
  is a limit, not a forecast.

It uses the stack that is already there, and needs a released `ursa` that has
`personalized_pagerank` and `mixing_matrix` (0.17.0 or later).

```bash
cd benchmarks/bluesky_cloud          # AWS_PROFILE and BENCH_ACCOUNT set, as its README says
BUCKET=$(./bench-cloud.sh outputs | awk '/ Bucket /{print $4}')
tar -czf /tmp/common-crawl.tgz -C ../.. usecases/_runner usecases/common-crawl
aws s3 cp /tmp/common-crawl.tgz s3://$BUCKET/data/tools/common-crawl.tgz
URSA_VERSION=0.17.0 ./bench-cloud.sh ec2-up r7g.4xlarge --hours 6
./bench-cloud.sh ec2-exec --timeout 1800 'cloud-init status --wait'

# How big is it? Lists the part files and downloads none of them.
./bench-cloud.sh ec2-exec 'mkdir -p /work/repo /work/cc /work/tmp
tar -xzf /work/data/tools/common-crawl.tgz -C /work/repo
python3.11 /work/repo/usecases/common-crawl/fetch.py --size full --cache /work/cc --listings
df -h /work'

./bench-cloud.sh ec2-exec --detach cc '
set -e
export TMPDIR=/work/tmp BENCH_HOST_LABEL=r7g.4xlarge
cd /work/repo/usecases/common-crawl
python3.11 fetch.py --size full --cache /work/cc
python3.11 prep.py --size full --cache /work/cc
python3.11 run.py --size full --cache /work/cc --out /work/cc/out/main \
    --skip 04-harmonic-check,05-communities || true
python3.11 run.py --size full --cache /work/cc --out /work/cc/out/louvain \
    --steps 05-communities || true
bench-finish $(date -u +%Y%m%dT%H%M%SZ)-ec2-common-crawl-host /work/cc/out'
./bench-cloud.sh ec2-exec tail -n 20 /work/jobs/cc.log     # progress
./bench-cloud.sh results                                   # when the instance is gone
```

- `TMPDIR` matters: `run.py` keeps its database, with the stored index, in the
  temporary directory. Bluesky's index ended at 37.3 GiB, and `/tmp` on Amazon
  Linux 2023 is memory.
- The disk is 250 GB, and first boot also copies the Bluesky files there.
- The second `run.py` builds the index again, because each run starts with a
  fresh database.
- If a step runs out of memory it is recorded as failed and the rest go on. An
  r7g.8xlarge (256 GiB) is the next size up; the stack's README says what
  quota it needs.
- If `fetch.py` or `prep.py` fails, the job stops there and the instance stays
  up until its limit. Run `./bench-cloud.sh ec2-down` once you have read the log.

## Comparison

`compare/cut.py` answers the questions on the real cut in full and works out the
counts, PageRank, the whole of query 03 and the reach of nine sites again with
SciPy and NumPy. All of them agree. The cut itself was checked against the
source: over the first 69,457,480 links of the edges file, a separate filter in
NumPy keeps the same 3,957,806 links as `prep.py`.

`compare/compare.py` answers six questions with Ursa, NetworKit, NetworkX and GAP, each
answer checked against Ursa's. On the sample every check passes
([report](reports/2026-12-25-cloud-4cpu-16gb-sample-0.17.0-dev-compare.md)).

On the real cut ([report](reports/2026-12-25-cloud-4cpu-16gb-mid-top1m-0.17.0-dev-compare.md)),
with every process held to 4.5 GB of address space:

- **NetworKit** gives the same PageRank, components, strong components and
  distances. Its Louvain finds a slightly better split than Ursa's (modularity
  0.3881 against 0.3782). Harmonic centrality on the 50,000 did not finish in
  its 900 seconds, on one thread; a breadth-first search in NetworKit from each
  of 300 random domains gives Ursa's values.
- **GAP** agrees on the three questions it can answer.
- **NetworkX** runs out of memory while loading the links, on every question.

The timings are rough. The machine was shared, and the other engines had one
thread where Ursa had its default, to keep them under the memory cap. Do not
read a ranking into them. On the sample, Ursa is the slowest on most rows,
where its time includes starting a process and opening the files.

`compare/verify.py` works out every checked answer in `expected/` again
without Ursa.

## Data and licence

- **The real graph:** Common Crawl, under its
  [terms of use](https://commoncrawl.org/terms-of-use). **The terms were not
  read:** the network this ran on refuses `commoncrawl.org`. Read them before
  publishing anything built on the cut. No file or table of Common Crawl's is
  committed: only the counts above, the rows the reports quote, and a map of
  10,000 unnamed dots with a few labels.
- **The sample** is generated by `fixture.py`, with a fixed seed:
  3,227 domains under the reserved top-level domains `.example`, `.test` and
  `.invalid`, and 30,382 links. See `sample/PROVENANCE.md`.
- **Names of people.** Some real domains are people's names. The top of the
  ranking is large sites, but look over the rows of 05, 07 and the map before
  publishing them. A low `trust_kept` in 07 is a reason to look at a domain,
  not evidence of spam, and should not be published as an accusation.
