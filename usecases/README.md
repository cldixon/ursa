# Use cases

Each directory here is one real question asked of one real dataset, set up so
anyone can rerun it with one command and compare it the same way. The contract
(what every use case has, and why) is the Linear project document **Use-case
contract and agent playbook**; this page is the practical part.

| Directory | What it is |
|---|---|
| [`ad-chains/`](ad-chains/) | FAA airworthiness directives: which are in force, where each came from, and what applies to one operator's fleet. Sample is an invented fixture; the real run waits on the plane-text data |
| [`airlines/`](airlines/) | The world's airline routes (OpenFlights): hubs, bridges, shortest trips, and what breaks when Denver closes |
| [`aml/`](aml/) | Laundering patterns in transfers (IBM AML, Elliptic): rings, fans and pass-through chains in time order, with precision and recall. Sample is generated with planted patterns; the real run waits on the Kaggle files |
| [`co-purchase/`](co-purchase/) | Amazon co-purchase links (SNAP): recommendations by random walk, communities against store categories, bridge products, and a features file. The committed sample is generated (SNAP states no licence for redistribution); the mid report is on SNAP's real files |
| [`bluesky/`](bluesky/) | The Bluesky follows graph as a story: growth by cut date, communities, reach, returned follows, bridges and dense cores, plus a Jetstream collector for an interaction graph. The sample is generated; no real run yet (the data is in the benchmark bucket, and the collector has not met the real firehose) |
| [`common-crawl/`](common-crawl/) | Common Crawl's web graph: PageRank and harmonic centrality against the published ranks, communities, reach and a map. Run on a real cut (the top 1M domains and the 93M links among them); the committed sample is generated, and the whole domain graph has not been run |
| [`crates/`](crates/) | Every crate on crates.io and the RustSec advisories: how far a vulnerability really reaches once version requirements are resolved, and which crates the ecosystem leans on |
| [`email/`](email/) | A research institution's email (SNAP email-Eu-core): who talks across departments, who brokers, conversation shapes against a rewired null model, how fast news could travel in time order, and who to tell first. Run on SNAP's real files; the committed sample is generated |
| [`karate/`](karate/) | Zachary's karate club: the worked example, the template filled in with the 34-member club that ships in `datasets/` |
| [`ldbc-snb/`](ldbc-snb/) | Social network pattern queries in SQL/PGQ (the read queries LDBC publishes for its Social Network Benchmark), on LDBC's own test data set and at scale factor 1, against DuckPGQ and plain DuckDB SQL, with a coverage table of what runs, what needs a rewrite and what the syntax cannot say yet. Not an LDBC benchmark result |
| [`ownership/`](ownership/) | Corporate ownership (GLEIF, UK PSC, OpenSanctions): ultimate parents, ownership rings, sanctions exposure and hidden groups. Run on all of GLEIF (3.5M entities), with a real GLEIF cut and an invented fixture as samples; the PSC and sanctions queries wait on those downloads |
| [`standard-graphs/`](standard-graphs/) | The graphs every engine reports on (SNAP, LDBC Graphalytics), each as a size, validated against LDBC's official reference outputs on three real Graphalytics graphs. Eight real graphs run so far, up to com-LiveJournal; the larger ones and the leaderboard wait on a bigger machine |
| [`_engines/`](_engines/) | Shared comparison engines: NetworkX, igraph, rustworkx, NetworKit, DuckDB, DuckPGQ and GAP behind one adapter each, two clocks, answers checked against `ursa` |
| [`_runner/`](_runner/) | The shared runner: one `ursa` process per step, timed and measured, answers checked |
| [`_template/`](_template/) | Every file in the contract, to copy for a new use case |

## Run one

```bash
cargo build --release -p ursa-cli            # or put a released `ursa` on the PATH
python3 usecases/karate/run.py --size sample
```

`run.py` finds `ursa` on the `PATH`, else `target/release/ursa`; `--ursa PATH`
picks another. It runs `setup.sql`, then each `queries/NN-name.sql` in its own
`ursa` process, checks each answer on the sample against `expected/NN-name.csv`,
and writes `results.json` and `summary.md` to `usecases/<slug>/out/<size>/`
(not committed). It exits non-zero if a step fails or an answer is wrong.

Useful options (all of them: `--help`):

- `--list`: the steps, with each query's question.
- `--steps 01-busiest-hubs,03-fewest-flights` or `--skip 14-route-map`: run some.
- `--size mid --cache DIR`: a larger size, after `fetch.py` and `prep.py --size mid`.
- `--report`: also copy `summary.md` to `reports/<date>-<machine>-<size>-<release>.md`,
  to commit. Set `BENCH_HOST_LABEL` to name the machine (for example `m3-max-64gb`).
- `--update-expected`: write `expected/` from this run instead of checking it.
  Read the diff before committing it: it is the definition of a right answer.

The comparison with other libraries is separate, as it needs them installed:

```bash
uv venv /tmp/cmp -p 3.12 && uv pip install -p /tmp/cmp/bin/python \
  networkx==3.7 igraph==1.0.0 pyarrow numpy scipy
/tmp/cmp/bin/python usecases/karate/compare/compare.py --out /tmp/karate-cmp \
  --python /tmp/cmp/bin/python
```

## Add one

1. `cp -r usecases/_template usecases/<slug>` and fill in `usecase.toml`: every
   field is described in the template's copy. Pin each source to a version and a
   SHA-256, and check its licence allows a committed sample.
2. `fetch.py` downloads every source once into `--cache` (default
   `~/.cache/ursa-usecases/<slug>`), never into the repository. The airlines use
   case's `fetch.py` works for any use case whose sources are plain downloads;
   `karate/fetch.py` only checks files already in the repository.
3. `prep.py --size sample` writes `sample/` (under 5 MB, committed, with a
   `PROVENANCE.md`); `--size mid` and `--size full` write `<cache>/<size>/` with
   the same columns, so the same queries run on every size.
4. `setup.sql` creates the views and property graphs; `{data}` stands for the
   size's data directory. Then one question per `queries/NN-name.sql`, its first
   comment line the question in plain words. Order every result fully (break
   ties), so the answer is the same on every run.
5. `python3 usecases/<slug>/run.py --size sample --update-expected`, check the
   answers by hand (or against another library), and commit `expected/`.
6. `compare/`: the engines people would really use for this job, each cell in
   its own process, every answer checked against Ursa's.
7. Ursa Shell opens it at `?example=<slug>`, from these files; `[shell]` in
   `usecase.toml` keeps it out of the menu or skips a query a browser can't run.
8. `README.md` (the story and the graph's shape), `post.md` (the blog draft) and
   a committed report in `reports/`.

CI (`.github/workflows/usecases-smoke.yml`) builds `ursa` from the commit and
runs every `usecases/*/sample/` and every `compare/compare.py` on the sample,
whenever `usecases/` or the engine crates change. Directories starting with `_`
are skipped.

## Where reports go

`usecases/<slug>/reports/<date>-<machine>-<size>-<release>.md`, written by
`run.py --report`. A number goes in a post or a README only if a committed
report has it. Runs on AWS (`full` sizes) use the stack in
`benchmarks/bluesky_cloud/` and are approved by CL first, with a budget and a
time limit: `bench-cloud.sh estimate --usecase <slug> --size <size>` prints both,
and `run --usecase <slug> --size <size>` runs it. See "Any use case on this
stack" in `benchmarks/bluesky_cloud/README.md`.

## The runner

`_runner/ursa_runner.py` is the measuring code of `benchmarks/bluesky_cloud/run.py`,
factored out: process-per-step wall, user and sys time; peak memory as the
process's own footprint (macOS `phys_footprint`, Linux `RssAnon + RssShmem`)
and peak RSS; `--steps`, `--skip`, `--timeout`; checks that fail the run;
`results.json` and `summary.md`. The Bluesky benchmark imports it.
`_runner/usecase.py` drives a use case directory with it, and `_runner/cloud.py`
runs one inside the cloud image. Standard library only
(Python 3.11 or later, for `tomllib`).
