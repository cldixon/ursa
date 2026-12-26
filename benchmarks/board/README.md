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

**Ursa is the subject.** Someone who has never heard of it should get the
comparison in seconds, on a phone: one sentence, one picture, then Ursa against
each tool as "faster" or "slower". Every measured time, by graph, is below that.
The method is a short note and a link. `site/src/board.ts` has the arithmetic,
with tests in `site/tests/board.test.ts`.

**Honest without a lecture:**

- Choose tasks, graphs and tools before a run, and keep them whoever wins.
  `build.py` refuses a report with a task or a tool the page would leave out.
- Losses sit in the same table as wins, in the same words.
- "Faster" is the geometric mean over the graphs of more than a million edges.
  The page also gives the figure with the small graphs counted.

**Status: preview.** The numbers are rough, so `board.toml` says
`status = "preview"`: the site builds the page only with `URSA_SITE_DRAFTS=1`, and
nothing links to it. Before it becomes `published`:

- every test runs on a quiet machine of a known type (`build.py` already refuses
  to publish fewer than three runs of each);
- NetworkX and DuckPGQ run on every graph, up to a time limit shown on the page.

**Keep it small.** A new coverage row follows the rule in `coverage.toml`.
