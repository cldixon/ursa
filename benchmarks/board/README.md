# The benchmark board

One small page, `/benchmarks/` on the site, that shows Ursa against other graph
tools. Everything on it comes from reports committed elsewhere in this
repository, through one file, `board.json`.

| File | What it is |
|---|---|
| `board.toml` | What is on the page: tools, tasks, graphs, and the report each part is read from |
| `coverage.toml` | Which tool offers what, by the name it has there |
| `build.py` | Reads both and the reports, checks them, writes `board.json` |
| `check_coverage.py` | Checks `coverage.toml` against the pinned packages |
| `board.json` | What the page reads. Generated: do not edit |

```sh
python3 benchmarks/board/build.py                          # after changing a report or a setting
python3 benchmarks/board/build.py --check                  # is board.json current?
python3 -m unittest benchmarks/board/test_build.py
cd site && bun run dev                                     # http://localhost:4321/benchmarks/
```

**One story first, then detail in layers.** Someone who has never heard of Ursa
should get the comparison in seconds, on a phone. Each layer is one step deeper:

1. One bar chart, in seconds: a task people know, on the largest graph, against
   named tools. This is the pattern of uv, Ruff and esbuild.
2. Tabs of the same kind of chart: every task on one graph, one task on every
   graph (the DuckDB Labs benchmark), an overall ranking (ClickBench), and SQL
   queries against DuckDB. One switch says whether tools start from Parquet files
   or from a graph in memory.
3. Closed until asked for: what each tool offers, the work around the
   algorithm, and the method.

`site/src/board.ts` has the arithmetic and draws the charts, with tests in
`site/tests/board.test.ts`.

**Honest without a lecture:**

- Choose tasks, graphs and tools before a run, and keep them whoever wins.
  `build.py` refuses a report with a task or a tool the page would leave out.
- Losses sit in the same charts as wins. The text under the first chart says who
  is ahead of Ursa overall in memory, if anyone is.
- No "times faster" without its chart beside it.
- The ranking is each tool's time over the fastest tool's, as a geometric mean
  over the tests that every tool shown offers, on graphs of over a million edges.
  A test that a tool couldn't finish counts as the time limit.
- GAP is a speed reference: hand-written research code that shows how fast a task
  can go. It is drawn last in the charts, with that label, and never ranked.
- Name a graph by its kind and size. Nobody knows the dataset.

**Status: preview.** The numbers are rough, so `board.toml` says
`status = "preview"`: the site builds the page only with `URSA_SITE_DRAFTS=1`, and
nothing links to it. Before it becomes `published`:

- every test runs on a quiet machine of a known type (`build.py` already refuses
  to publish fewer than three runs of each);
- DuckPGQ runs on every graph, up to the limits shown on the page.

**Keep it small.** A new coverage row follows the rule in `coverage.toml`.
