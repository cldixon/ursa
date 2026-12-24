# The web graph from Common Crawl

PageRank was invented to rank the web. Search engineers, spam researchers and
people who build web corpora still ask the same questions of the same graph:
which sites does the web hold up as important, which neighbourhoods does it
fall into, how far does one site's linking go, and whose rank is propped up by
sites that exist only to link to it. Common Crawl publishes that graph for
each crawl, together with its own PageRank and harmonic centrality for every
node. So an engine's answer here can be checked against somebody else's, at a
billion links.

**Where this stands.** Everything has been run on a small generated graph in
Common Crawl's file layout, and on nothing else. The real download was not
possible from the session that built this (`data.commoncrawl.org` is blocked
there), so there is no finding about the real web in this directory yet.

![1,000 made-up domains placed by a force-directed layout, in twelve clusters](web-map.svg)

*The sample: generated domains, not the real web. Drawn by `map.py`. A label
sits in the middle of a community and names its best-placed domain.*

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

Query 01 computes the same five numbers, so on `mid` and `full` it is a check.

| File | Columns |
|---|---|
| `nodes.parquet` | `id`, `name` (reversed), `tld`, `n_hosts` (NULL in the host graph) |
| `edges.parquet` | `src`, `dst` |
| `ranks.parquet` | Common Crawl's ranks: `hc_pos`, `hc_val` (harmonic centrality), `pr_pos`, `pr_val` (PageRank), `name` |
| `top_nodes.parquet`, `top_edges.parquet` | The cut: the nodes with the best `hc_pos` (1,000 in the sample, 50,000 in the others) with their ranks, and the links among them |

## Questions

| Query | Question |
|---|---|
| `01-shape.sql` | How big is this web, and how much of it can you get around in? |
| `02-pagerank.sql` | Which domains does the web hold up as important? |
| `03-pagerank-check.sql` | Does Ursa's PageRank agree with the published one? Overlap, rank correlation and score difference on the top 10 to 100,000 |
| `04-harmonic-check.sql` | On the cut, does exact harmonic centrality give the published order? |
| `05-communities.sql` | What neighbourhoods does the web fall into (Louvain), and which domains stand at the front of each? |
| `06-reach.sql` | How many domains can you get to from a site in one, two and three clicks? |
| `07-propped-up.sql` | Whose PageRank comes from nowhere the web trusts? (`personalized_pagerank` from 100 trusted domains) |
| `08-home-turf.sql` | Do sites link to sites under their own top-level domain? (`mixing_matrix`) |
| `09-web-map.sql` | A position for each domain in the cut (`layout_fa2`), for drawing. Not checked: a layout's floats are not a stable answer |

## What to expect of the rank checks

- **PageRank (03)** should agree closely. Common Crawl computes it with the
  LAW library's Gauss-Seidel solver, damping 0.85 as far as its scripts show
  (they pass no other value). How LAW treats domains with no links out has not
  been checked against its source. If it differs from Ursa, which spreads
  their score evenly, `median_gap` will show it.
- **Harmonic centrality (04)** should be close and not equal, for two reasons.
  Common Crawl estimates it (HyperBall, 2^12 registers by its default
  configuration), and the query computes it exactly but on the cut alone, where
  paths through the rest of the web are missing. On the sample, where the
  ranks are exact, the cut by itself brings the rank correlation down to 0.905
  over the 1,000 domains. Ursa has no estimated harmonic centrality, so the
  whole graph is out of reach for now.
- **With `prep.py --keep N`** the PageRank check is no check. The graph is a
  cut, so its ranks differ from the published ones by right.

## Run it

The sample needs only the `ursa` binary:

```bash
python3 usecases/common-crawl/run.py --size sample
```

The domain graph:

```bash
python3 usecases/common-crawl/fetch.py --size mid
python3 usecases/common-crawl/prep.py --size mid                  # or: --keep 5000000
python3 usecases/common-crawl/run.py --size mid --report
python3 usecases/common-crawl/map.py --data ~/.cache/ursa-usecases/common-crawl/mid \
    --note "Common Crawl domain graph, October to December 2026"
```

- **Download.** The release's announcement gives 882.5 MiB of vertices, 6.2
  GiB of edges and 2.3 GiB of ranks, as quoted by a web search; the page
  itself could not be opened.
- **Memory.** Do not count on 32 GB for the whole domain graph. Nobody has
  measured it. The nearest measurement is the Bluesky graph in
  `benchmarks/bluesky_cloud/reports/2026-12-14-mac-ec2-r7g.4xlarge-bsky23-full-0.15.3.md`:
  2.42 billion edges and 39.65 million nodes took 34.5 GB to build the index
  and 56 GB for Louvain. The domain graph has 0.63 times the edges and 3.2
  times the nodes.
- **On a smaller machine,** `--keep N` keeps the N domains with the best
  published harmonic centrality and the links among them. `prep.py` prints how
  many links that leaves.
- **Skipping.** `04-harmonic-check` runs a search from each of 50,000 domains;
  `--skip 04-harmonic-check` leaves it out, `prep.py --top N` makes the cut smaller.

`prep.py` reads the gzipped text as a stream. On a generated file of 20
million edges it peaked at about 100 MB, and at the same with two such files.

What was run and what was not:

| Path | Run? |
|---|---|
| `run.py --size sample`, `compare.py`, `verify.py`, `map.py` | Yes |
| `prep.py --size mid` and `--size full` | On the generated graph, in both layouts: single files, and many part files with a `paths.gz` listing. Never on a real graph |
| The ranks parser | Also on the 1,000 real rows Common Crawl publishes on GitHub for the September to November release |
| `fetch.py` | Against a local web server, with a download cut short and continued. Never against `data.commoncrawl.org` |
| `run.py --size mid` and `--size full` | No |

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

`compare/` answers six questions with Ursa, NetworKit, NetworkX and GAP, each
answer checked against Ursa's. On the sample every check passes
([report](reports/2026-12-24-cloud-4cpu-16gb-sample-0.17.0-dev-compare.md)).
The timings there say nothing about scale: at 30,382 links Ursa is the slowest
on most rows, where its time includes starting a process and opening the files.

`compare/verify.py` works out every checked answer in `expected/` again
without Ursa.

## Data and licence

- **The real graph:** Common Crawl, under its
  [terms of use](https://commoncrawl.org/terms-of-use). That page could not be
  opened from the session either, so read it before publishing anything built
  on `mid`. Nothing from it is committed here, apart from the counts above.
- **The sample** is generated by `fixture.py`, with a fixed seed:
  3,227 domains under the reserved top-level domains `.example`, `.test` and
  `.invalid`, and 30,382 links. See `sample/PROVENANCE.md`.
- **Names of people.** Some real domains are people's names. The top of the
  ranking is large sites, but look over the rows of 05, 07 and the map before
  publishing them. A low `trust_kept` in 07 is a reason to look at a domain,
  not evidence of spam, and should not be published as an accusation.
