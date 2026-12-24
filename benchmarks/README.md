# Ursa benchmarks

Everything here measures Ursa: speed, memory, scale and correctness, against itself over time and against other graph libraries. Pick the harness by the question:

| Question | Harness | Where it runs | Docs |
|---|---|---|---|
| How does the SQL engine do on a real, large graph, and is it still correct? | **Bluesky benchmark** (`bluesky_cloud/`): the released `ursa` binary on the 2.42B-edge Bluesky follows graph, 29 steps, 23 correctness checks | laptop (a 95.7M-edge cut), EC2, Fargate, GitHub Actions | [`bluesky_cloud/README.md`](bluesky_cloud/README.md) |
| How does Ursa's SQL engine compare with igraph, rustworkx and NetworkX at scale? | **Cross-library comparison** (`compare/`, #378): four engines × six algorithms on Bluesky cuts of 5.1M to 2.4B edges, results checked against `ursa-sql` | laptop, EC2 | [`compare/README.md`](compare/README.md) |
| Did a change to the Rust kernels make them faster or slower? | **Criterion** (`ursa-core/benches/`) | laptop, weekly CI (`bench.yml`) | [below](#kernel-micro-benchmarks-criterion) |
| How does the `ursa` binary scale on synthetic graphs (1M–20M edges, string ids, weights, isolated vertices, GRAPH_TABLE)? | **SQL scale** (`sql_scale/`) | laptop | [below](#sql-scale-test-sql_scale) |

The plan that ties these together (metrics, tiers, cadence, and the current baseline) is [`SQL_PERFORMANCE.md`](SQL_PERFORMANCE.md).

**Results.**
- **Rendered reports are committed; raw rows are not.** That includes [`reports/ursa-sql-benchmark.html`](reports/ursa-sql-benchmark.html) (open it in a browser), `bluesky_cloud/reports/*.md`, and `compare/results/*.md`.
- Raw `results.json` files stay in each run's output folder and in the AWS bucket.

**AWS.** The Bluesky and comparison runs share one CloudFormation stack (`bluesky_cloud/stack.yml`): a private bucket with the data, ECR, ECS/Fargate, and an EC2 role. It costs nothing while idle. Every command checks it is signed in to the account you name (`BENCH_ACCOUNT`), and every long run should have a time budget. See [`bluesky_cloud/README.md`](bluesky_cloud/README.md#aws).

## Kernel micro-benchmarks (criterion)

To time the Rust kernels on their own, without the SQL engine around them, use the criterion benches in `ursa-core/benches/kernels.rs`. `ursa-core/benches/codecs.rs` times decoders for the compressed adjacency side by side, Stream VByte (which no index uses) among them.
They cover the CSR build, transpose and undirected views, `i64` id interning,
and every kernel family on seeded Erdős–Rényi and R-MAT graphs of 10k to 1M edges.
A full run takes about four minutes:

```bash
cargo bench -p ursa-core                      # everything
cargo bench -p ursa-core -- pagerank          # filter by name (regex)
```

To compare two commits, save a baseline on one and measure the other against it:

```bash
git checkout main
cargo bench -p ursa-core -- --save-baseline main
git checkout my-branch
cargo bench -p ursa-core -- --baseline main   # prints the change per bench
```

Baselines live under `target/criterion/`. The `Bench` workflow
(`.github/workflows/bench.yml`) runs the suite weekly and on demand and uploads
that directory as an artifact, saved as the `ci` baseline. Shared runners are
noisy, so treat a small delta there as a hint and confirm it locally.

Each weekly run is compared with the last one by
[`bench_regress.py`](bench_regress.py) (URSA-47). A benchmark whose median is
more than 15% slower, with the two runs' 95% intervals apart, fails the job; the
job summary lists it beside its medians of earlier weeks, which the
`bench-history` artifact carries from run to run. The same script compares two
local baselines:

```sh
python3 benchmarks/bench_regress.py --current target/criterion --current-name new \
    --baseline target/criterion --baseline-name main
```

Its tests: `python3 -m unittest benchmarks/test_bench_regress.py`.

## SQL scale test (`sql_scale/`)

A scale test of the `ursa` SQL binary at millions of edges. No comparison
libraries, and its generator does not go through NetworkX.

```bash
# Seeded R-MAT (Graph500-style) edge lists as Parquet: int64 ids, a weighted
# variant, and string ids up to --string-max. 20M edges take seconds.
uv run --no-project --with numpy --with pyarrow \
    python benchmarks/sql_scale/gen.py --out DATA --sizes 1M,5M,20M --weighted

# Every step as its own process (the release binary). Wall time and peak memory per step, the index builds
# and loads the CLI reports, and the stored index's size.
cargo build --release -p ursa-cli
uv run --no-project --with pyarrow python benchmarks/sql_scale/run.py \
    --data DATA --work WORK --out results.csv --repeat 3
```

Keep `DATA` and `WORK` outside the repository. Each step has a timeout
(`--timeout`) and a memory ceiling (`--mem-limit-gb`); a step that passes
either is killed and recorded as `timeout` or `memory`, not dropped. Memory is
the process's own footprint (`peak_mem_mb`: on Linux the peak of `RssAnon +
RssShmem`, on macOS `phys_footprint`), which leaves out the clean pages of a
memory-mapped stored index; peak RSS (`peak_rss_mb`, from `wait4`) is recorded
beside it. Raw rows
are appended to the CSV, and a Markdown summary of medians is printed.
