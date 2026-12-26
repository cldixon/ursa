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

**Status: preview.** The numbers are rough, so `board.toml` says
`status = "preview"`: the site builds the page only with `URSA_SITE_DRAFTS=1`, and
nothing links to it. Before it becomes `published`, every tool's clock has to
start at the Parquet file, each test has to run three times on a quiet machine,
and the pattern query, NetworkX and DuckPGQ have to be run.

**Keep it small.** Six tasks, five tools, two graphs, about a dozen coverage
rows. A new row replaces an old one.
