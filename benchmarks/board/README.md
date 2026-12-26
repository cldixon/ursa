# The benchmark board

One small page, `/benchmarks/` on the site, that compares Ursa with other graph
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

**Three axes.** Tools, graphs and tasks. The page opens on a summary of all of
them, and its controls go down to one time. `site/src/board.ts` has the
arithmetic, with tests in `site/tests/board.test.ts`.

**Fair to every tool.** This comes before looking good:

- Choose tasks, graphs and tools before a run, and keep them whoever wins.
  `build.py` refuses a report with a task or a tool the page would leave out.
- The yardstick in each test is its fastest tool, never Ursa. The summary is the
  geometric mean of those ratios, with how many tests the tool finished.
- Show both clocks: the graph loaded, and from files. They favour different tools.
- List tools by name, and tint every tool's cells by the same rule.
- Say on the page what is not fair yet, whichever way it leans.

**Status: preview.** The numbers are rough, so `board.toml` says
`status = "preview"`: the site builds the page only with `URSA_SITE_DRAFTS=1`, and
nothing links to it. Before it becomes `published`:

- every tool reads the same Parquet files, on the same clock;
- each test runs at least three times on a quiet machine;
- pattern queries run on equal clocks;
- NetworkX and DuckPGQ run on every graph, up to a time limit shown on the page.

**Keep it small.** A new coverage row follows the rule in `coverage.toml`.
