# The standard graphs

If you have read a paper about a graph engine, you have met these graphs:
LiveJournal, Orkut, the Twitter follower graph, the roads of the USA. They are
how people who build and choose graph engines compare them. This use case runs
Ursa on the same graphs, asks the standard questions, checks the answers by LDBC
Graphalytics' own rules, and puts Ursa next to GAP, NetworKit, igraph and
NetworkX.

**Where this stands.** Eight real graphs have been downloaded, prepared, run and
checked, up to LiveJournal's 34.7 million friendships. The machine was a shared
cloud container with 4 CPUs and a limit of 4.5 GB of memory per process, so there
are no speed claims here. Rough times and memory are in [`reports/`](reports/).
The leaderboard waits for a quiet laptop.

| Graph | `run.py` | Against the other engines | Against LDBC's reference outputs |
|---|---|---|---|
| `ca-GrQc`, `email-Eu-core` | Yes | GAP, NetworKit, igraph and NetworkX: all agree | None exist |
| `roadNet-PA`, `web-Google` | Yes | GAP, NetworKit and igraph: all agree | None exist |
| `wiki-Talk`, `cit-Patents` | Yes | GAP, NetworKit and igraph: all agree | 5 of 5 pass on each |
| `datagen-7_5-fb` | Yes | Did not fit: preparing 68 million edges for the libraries in NumPy ran out of the 4.5 GB | 6 of 6 pass |
| `com-LiveJournal` | Yes | Not tried, for the same reason | None exist |
| `road-NY`, `road-USA` | No | | The DIMACS challenge's site no longer serves them |
| `com-Orkut`, `twitter-2010`, `twitter_mpi` | No, too large for this machine | | |

## What the real graphs show

**Every answer LDBC publishes for these three graphs, Ursa reproduces.** By
LDBC's own rules, with the parameters in each graph's properties file:

| | BFS | PageRank | WCC | SSSP | CDLP | LCC |
|---|---|---|---|---|---|---|
| `wiki-Talk` | pass | pass | pass | no weights | pass | pass |
| `cit-Patents` | pass | pass | pass | no weights | pass | pass |
| `datagen-7_5-fb` | pass | pass | pass | pass | pass | pass |

Each is one call of a function ([how](#checked-by-graphalytics-rules)). The rules
allow PageRank, LCC and SSSP to be 0.01% off. In the first run, of 25 December
2026, Ursa was much closer: the largest relative difference was about 1 in 10^12.
The answers were also compared then in NumPy instead of Ursa's own SQL, with the
same result (CDLP that way on `wiki-Talk` only). That run had CDLP and the
directed LCC written out in SQL; the functions pass the same checks.

**The counts are the publishers'.** SNAP's page for each graph gives the number
of triangles and the size of the largest weak and strong component. Ursa's
answers equal them on all seven graphs that have such a page:

| Graph | Weak pieces | Largest | Strong pieces | Largest | Triangles | Louvain communities | Modularity |
|---|---:|---:|---:|---:|---:|---:|---:|
| `ca-GrQc` | 355 | 4,158 | 355 | 4,158 | 48,260 | 391 | 0.861 |
| `email-Eu-core` | 20 | 986 | 203 | 803 | 105,461 | 8 | 0.427 |
| `roadNet-PA` | 206 | 1,087,562 | 206 | 1,087,562 | 67,150 | 491 | 0.989 |
| `wiki-Talk` | 2,555 | 2,388,953 | 2,281,879 | 111,881 | 9,203,519 | 2,744 | 0.565 |
| `cit-Patents` | 3,627 | 3,764,117 | 3,774,768 | 1 | 7,515,023 | 3,696 | 0.811 |
| `datagen-7_5-fb` | 1 | 633,432 | 1 | 633,432 | 124,732,038 | 44 | 0.496 |
| `web-Google` | 2,746 | 855,802 | 371,764 | 434,818 | 13,391,903 | 3,231 | 0.980 |
| `com-LiveJournal` | 1 | 3,997,962 | 1 | 3,997,962 | 177,820,130 | 2,001 | 0.757 |

LDBC has no triangle count for `datagen-7_5-fb`, but its clustering coefficients
imply one, and it is the same number.

**Three published figures need care:**

- **The number of edges in `cit-Patents`.** LDBC's properties file says
  16,518,948, which is SNAP's count. LDBC's edge file has 16,518,947: SNAP's has
  one patent that cites itself, and LDBC took it out and kept the count.
- **SNAP's "fraction of closed triangles" is not transitivity.** It is triangles
  over triangles plus open triples, where transitivity counts each triangle three
  times. For `ca-GrQc` that is 0.3619 and 0.6298. Both describe the same graph.
- **That fraction looks wrong on SNAP's `wiki-Talk` page.** It says 0.001112. The
  graph has 12,593,522,422 connected triples, which gives 0.000732. Taking 2^32
  off the triples gives exactly 0.001112, so a 32-bit counter probably wrapped.

**One check depends on the graph, and it is not Ursa's doing.** The rule for
PageRank allows a difference of 0.2% of the top score. It was 0.1% until 26
December 2026, but on `wiki-Talk` GAP came out between 0.08% and 0.11% off, so it
passed on one run and failed on another, with the same ten nodes on top.
94% of that graph's nodes link to nobody. GAP drops the score they would pass on,
its scores add up to 0.168 instead of 1, and it stops when *those* have settled
to 1e-6. Asked for 1e-8, it is within 0.002% of the top score.

## What this found in Ursa

No wrong answers. Three things are slower or larger than they should be:

- **A graph function next to a one-row table.** `01-shape.sql` ends with
  `CROSS JOIN params`, and takes most of its time there. With `params` written
  first that time is gone. The planner does not know how many rows `degree(g)`
  returns, so it leaves the large side where it was written. The query is left
  as it is, to show when this is fixed.
- **Large aggregates without a memory limit.** Counting CDLP's 68 million votes
  on `datagen-7_5-fb` in one statement takes 4.9 GB, and under a 4.5 GB limit the
  process aborts. After `SET datafusion.runtime.memory_limit = '2G'` it finishes
  in 2.6 GB. This is from when `validate.py` counted them in SQL.
- **Shortest paths by weight take the most memory.** The index does not hold the
  weights, by design, so each query reads them again: `09-sssp.sql` is the largest
  step on `datagen-7_5-fb`, at 3.2 GB. In a session that had just built the index
  and answered two other queries, one such search did not fit in 4.5 GB.

Two functions were missing when these graphs were first run: Graphalytics' label
propagation, and a clustering coefficient that respects direction. `validate.py`
wrote both out in SQL, as joins and aggregates. Ursa has both now. From the files
to the written answer, building the index included, on the shared machine (4 CPUs,
release build, 26 December 2026, the faster of two runs):

| | CDLP in SQL | `label_propagation` | LCC in SQL | `clustering_coefficient` |
|---|---:|---:|---:|---:|
| `wiki-Talk` | 22.8 s, 1.3 GB | 0.8 s, 0.4 GB | 2.3 s, 1.3 GB | 0.7 s, 0.5 GB |
| `cit-Patents` | 68.5 s, 1.8 GB | 3.0 s, 0.9 GB | 8.2 s, 3.1 GB | 2.3 s, 1.0 GB |
| `datagen-7_5-fb` | 83.4 s, 1.8 GB | 4.5 s, 2.0 GB | not needed: undirected | 6.1 s, 1.9 GB |

## The graphs

Each graph is a size: `--size com-Orkut`. They were picked for their shape and
not only for how big they are.

| Size | What it is | Nodes | Edges in the file | Format |
|---|---|---:|---:|---|
| `sample` | Made up, 1,200 nodes, committed | 1,200 | 7,391 | Graphalytics |
| `karate`, `lesmis`, `florentine`, `kite` | The small classics in `datasets/`; no download | 10 to 77 | 18 to 254 | CSV |
| `example-directed`, `example-undirected` | LDBC's examples; no download | 10, 9 | 17, 12 | Graphalytics |
| `ca-GrQc` | Co-authors in general relativity | 5,242 | 28,980 | SNAP |
| `email-Eu-core` | Email in one institution | 1,005 | 25,571 | SNAP |
| `web-Google` | Web pages and links | 875,713 | 5,105,039 | SNAP |
| `com-LiveJournal` | Friendships | 3,997,962 | 34,681,189 | SNAP |
| `com-Orkut` | Friendships, much denser | 3,072,441 | 117,185,083 | SNAP |
| `roadNet-PA` | The roads of Pennsylvania: long and flat, the opposite of a social graph. No lengths | 1,088,092 | 3,083,796 | SNAP |
| `road-NY` | New York City's streets, with lengths. No longer served | | | DIMACS |
| `road-USA` | The roads of the USA, with lengths. No longer served | 23,947,347 | 58,333,344 | DIMACS |
| `wiki-Talk` | Wikipedia talk pages, with reference outputs | 2,394,385 | 5,021,410 | Graphalytics |
| `cit-Patents` | Patent citations, with reference outputs | 3,774,768 | 16,518,947 | Graphalytics |
| `datagen-7_5-fb` | Generated by LDBC, weighted, with reference outputs | 633,432 | 34,185,747 | Graphalytics |
| `twitter-2010` | Twitter followers; EC2 | 41,652,230 | 1,468,364,884 | SNAP |
| `twitter_mpi` | Another Twitter graph, with reference outputs; EC2 | 52,579,678 | 1,963,263,508 | Graphalytics |

The counts are those of the files, which `prep.py` checks: it refuses a file whose
counts differ from these or from its own header. For `com-Orkut` and
`twitter-2010` they are from SNAP's pages, for `twitter_mpi` from LDBC's
repository (commit `7b8bde7`, `config-template/graphs/`), and for `road-USA` from
a web search. SNAP's `ca-GrQc` and `roadNet-PA` files list every pair both ways,
though their first line says "each unordered pair of nodes is saved once"; the web
pages count each pair once (14,496 and 1,541,898).

**Which road graph.** The issue asks for the DIMACS roads. Every address of
the 9th DIMACS challenge we tried on www.diag.uniroma1.it answers 404
(2026-12-25), so `roadNet-PA` from SNAP is the road graph here. It has the shape
that matters, but no lengths, so weighted shortest paths are only tried on
`datagen-7_5-fb`. The DIMACS reader and both sizes stay for anyone who has the
files.

Three things differ from what the Linear issue assumed:

- **`twitter-2010` is not a Graphalytics graph.** LDBC's Twitter graph is
  `twitter_mpi`, which is larger and a different crawl. So `twitter-2010` has no
  reference outputs to check against, and `twitter_mpi` is here as a size as well.
- **`uk-2007-05` is not one either,** so the web graph is `web-Google`.
- **Orkut and LiveJournal are undirected.** The files list each friendship
  once, and it is stored both ways here, which is 234 million and 69 million rows.

Every graph becomes the same files, so the same queries run on all of them:

| File | Columns |
|---|---|
| `nodes.parquet` | `id` |
| `edges.parquet` | `src`, `dst`, `weight` (1 where the source has none). An undirected edge is two rows. No self-loops; of repeated edges, the lightest |
| `roots.parquet` | `n`, `id`: where searches start. Root 1 is the one Graphalytics sets, else the node with the most edges out; the other three are picked by the MD5 of the id |
| `params.parquet` | One row: name, directed, weighted, and what was left out |
| `coords.parquet` | Road graphs only: `id`, `lon`, `lat` |

## Questions

| Query | Question |
|---|---|
| `01-shape.sql` | What shape is this graph? |
| `02-pagerank-ldbc.sql` | PageRank as Graphalytics defines it: exactly ten rounds |
| `03-pagerank.sql` | PageRank run until it settles |
| `04-weak-components.sql` | How many pieces, ignoring direction? |
| `05-strong-components.sql` | How many pieces, following the edges? |
| `06-triangles.sql` | How many triangles? |
| `07-louvain.sql` | What communities, and how good is the division? |
| `08-bfs.sql` | From four fixed roots, how many nodes at each number of steps? |
| `09-sssp.sql` | From the same roots, how far is everything by weight? Weighted graphs only |
| `10-betweenness.sql` | Which nodes do most shortest paths run through? Small graphs only |

`run.py` leaves 09 and 10 out where they do not fit (`skip` in `usecase.toml`).

## Run it

The sample needs only the `ursa` binary:

```bash
python3 usecases/standard-graphs/run.py --size sample
```

On a laptop with 32 GB, start with the small ones, then do the rest. All of it has
been run except `com-Orkut` and `--threads 1`:

```bash
cd usecases/standard-graphs
python3 fetch.py --size ca-GrQc,email-Eu-core,roadNet-PA
python3 prep.py --size ca-GrQc,email-Eu-core,roadNet-PA
python3 run.py --size ca-GrQc --report

export BENCH_HOST_LABEL=m2-pro-32gb                    # name your machine
python3 fetch.py --size laptop                          # the nine graphs in the loop below
python3 prep.py --size laptop
for g in ca-GrQc email-Eu-core web-Google com-LiveJournal com-Orkut roadNet-PA \
         wiki-Talk cit-Patents datagen-7_5-fb; do
    python3 run.py --size $g --report
    /tmp/eng/bin/python compare/compare.py --size $g --threads 1,all \
        --out /tmp/standard-graphs/$g --timeout 1800 --mem-limit-gb 24 --report
done
python3 validate.py --size wiki-Talk,cit-Patents,datagen-7_5-fb --report
```

`/tmp/eng` is the engines' Python: [`compare/README.md`](compare/README.md) says
how to make it.

- **Checksums.** The SHA-256 of every file downloaded so far is pinned in
  `usecase.toml`. For the others `fetch.py` prints `NOT PINNED: sha256 = "..."`;
  paste it in and it is checked from then on.
- **Archives.** Graphalytics comes as `.tar.zst`: `prep.py` needs Python 3.14 or
  the `zstd` program (`brew install zstd`).
- **Memory.** `run.py` needed at most 3.2 GB, on `datagen-7_5-fb`, and 2.6 GB on
  `com-LiveJournal`. `compare.py` needs more: it prepares the graph for the
  libraries in NumPy, in memory. 4.5 GB was enough for 16.5 million edges and not
  for 68 million. Orkut's 234 million rows have not been tried.

## Checked by Graphalytics' rules

`validate.py` runs each algorithm with the parameters in the graph's own
properties file, writes the answer in the layout of LDBC's reference files, and
compares the two files as LDBC's validator does:

| Algorithm | Rule |
|---|---|
| BFS | Equal. A vertex that is not reached has 9223372036854775807 |
| WCC | The same groups, whatever they are called |
| PR, LCC, SSSP | Within 0.01% of the reference value |
| CDLP | Equal, label by label |

Each is one function with Graphalytics' parameters. Two need an option to follow
its definition:

- **CDLP** is `label_propagation(g, synchronous => true, max_iter => 10)`: all
  nodes take a new label at once, and the smallest label wins a tie. The default
  moves the nodes one after another.
- **LCC** is `clustering_coefficient(g, mode => 'graphalytics')`, which counts the
  links between a node's neighbours by direction. The default ignores direction.

An undirected graph is stored here with each edge both ways. That changes neither
answer: every vote counts twice, and two neighbours are joined both ways or not at
all.

The archives on LDBC's server are dated 22 July 2022. A web search quoted LDBC as
saying that some downloaded before March 2023 had wrong or missing reference
outputs. The three used here have every file their properties promise.

`python usecases/standard-graphs/test_standard_graphs.py` (needs `networkx`)
tests the readers, the download and the rules, including that wrong answers
fail. CI does not run it.

`validate.py` needs functions newer than the 0.17.0 release: build `ursa` from main.

## Twitter on EC2

This needs CL's approval first. Nothing here has been run.

**Size.** The nearest thing measured is the full Bluesky graph, with 39.65
million nodes and 2.42 billion edges, on an r7g.4xlarge (16 vCPUs, 128 GiB).
`twitter-2010` has 1.05 times the nodes and 0.61 times the edges, and
`twitter_mpi` 1.33 times the nodes and 0.81 times the edges. On Bluesky, from
`benchmarks/bluesky_cloud/reports/2026-12-14-mac-ec2-r7g.4xlarge-bsky23-full-0.15.3.md`:

| Step, ursa 0.15.3 | Time | Memory |
|---|---:|---:|
| Index build | 83.3 s | 34.5 GB |
| PageRank, 30 rounds | 31.5 s | 1.86 GB |
| Components, weak and strong | 2.5 s and 6.4 s | 0.49 and 0.87 GB |
| Triangles | 511.2 s | 11.2 GB |
| Louvain, the default | 160 s | 56.4 GB |

So an r7g.4xlarge should hold both graphs. That is a judgement from these
figures and not a measurement.

**Cost.** `benchmarks/bluesky_cloud/README.md` puts an r7g.4xlarge at about
$0.86 an hour on demand. The Bluesky run above took about 70 minutes and about
$1, but its data was Parquet in S3 already. Downloading and converting 1.5
billion lines of text has not been timed. So the figure to approve is a ceiling:
`--hours 4` ends the instance after four hours whatever happens, which is about
$3.44 of instance time. For `twitter_mpi`, six hours is about $5.16.

The commands use the stack in `benchmarks/bluesky_cloud/` and a released `ursa`
with `transitivity`, `community_stats` and `LATERAL` calls (0.17.0 or later).

```bash
cd benchmarks/bluesky_cloud          # AWS_PROFILE and BENCH_ACCOUNT set, as its README says
BUCKET=$(./bench-cloud.sh outputs | awk '/ Bucket /{print $4}')
tar -czf /tmp/standard-graphs.tgz -C ../.. usecases/_runner usecases/standard-graphs
aws s3 cp /tmp/standard-graphs.tgz s3://$BUCKET/data/tools/standard-graphs.tgz
URSA_VERSION=0.17.0 ./bench-cloud.sh ec2-up r7g.4xlarge --hours 4
./bench-cloud.sh ec2-exec --timeout 1800 'cloud-init status --wait'

./bench-cloud.sh ec2-exec --detach twitter '
set -e
mkdir -p /work/repo /work/sg /work/tmp
export TMPDIR=/work/tmp BENCH_HOST_LABEL=r7g.4xlarge
tar -xzf /work/data/tools/standard-graphs.tgz -C /work/repo
cd /work/repo/usecases/standard-graphs
python3.11 fetch.py --size twitter-2010 --cache /work/sg
python3.11 prep.py --size twitter-2010 --cache /work/sg
python3.11 run.py --size twitter-2010 --cache /work/sg --out /work/sg/out/twitter-2010 || true
cp /work/sg/raw/twitter-2010/provenance.json /work/sg/out/
bench-finish $(date -u +%Y%m%dT%H%M%SZ)-ec2-twitter-2010 /work/sg/out'
./bench-cloud.sh ec2-exec tail -n 20 /work/jobs/twitter.log     # progress
./bench-cloud.sh results                                        # when the instance is gone
```

- **With reference outputs instead:** use `twitter_mpi` and `--hours 6`, run
  `dnf install -y zstd` first, and add this before `bench-finish`:
  `python3.11 validate.py --size twitter_mpi --cache /work/sg > /work/sg/out/validate.txt || true`.
  It builds the index again for each algorithm.
  It needs a release after 0.17.0, so set `URSA_VERSION` to that one.
- **`TMPDIR` matters.** `run.py` keeps its database there, with the stored
  index, and `/tmp` on Amazon Linux 2023 is memory.
- **If `fetch.py` or `prep.py` fails,** the job stops and the instance stays up
  until its limit. Read the log, then run `./bench-cloud.sh ec2-down`.
- **The other engines are not in this run.** The shared engines prepare a graph
  in NumPy, and whether 1.5 billion edges of that fits in 128 GiB is not known.
  Measure `com-Orkut` first.

## Comparison

[`compare/README.md`](compare/README.md) says how to run it and how to read it.
The leaderboard waits for a quiet laptop.

## Data and licence

- **In this repository:** the made-up sample, and LDBC's two example graphs with
  their reference outputs (Apache 2.0). See
  [`sample/PROVENANCE.md`](sample/PROVENANCE.md) and `datasets/LICENSES.md`.
- **SNAP:** neither the graphs' pages, the index nor the citing page states a
  licence (read on 2026-12-25), so no row of these graphs is committed. SNAP asks
  for a citation: "We encourage you to cite our work if you have used our
  libraries, tools or datasets."
- **LDBC's large data sets:** ldbcouncil.org could not be opened from here and the
  archives hold no licence file, so the terms have not been read. Nothing from
  them is committed.
- **DIMACS roads:** a web search quoted the challenge's page as saying public
  domain. The page is gone, so nobody could confirm it.
- **People.** The social graphs have numbers and no names. Do not try to link
  them to accounts, and publish no single node as a finding.
