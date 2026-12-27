# Comparisons

```bash
uv venv /tmp/cmp -p 3.12
uv pip install -p /tmp/cmp/bin/python $(python3 usecases/_engines/pins.py)
/tmp/cmp/bin/python usecases/bluesky/compare/compare.py --out /tmp/bluesky-cmp \
    --python /tmp/cmp/bin/python --ursa target/release/ursa
/tmp/cmp/bin/python usecases/bluesky/compare/verify.py --ursa target/release/ursa
```

- `compare.py`: each algorithm the study uses, in igraph, NetworKit, NetworkX
  and DuckDB, through `usecases/_engines`, every answer checked against Ursa's.
  An engine that is not installed is `unsupported`.
- `questions.py`: those engines' code for the study's own questions.
- `verify.py`: the whole answers in `expected/`, against what was planted in
  the sample and against numpy and NetworkX.

Where the engines differ:

- **Leiden and Louvain** have no single right answer. A result passes when its
  modularity is at most 0.02 (Leiden) or 0.05 (Louvain, the shared rule) below
  Ursa's. Ursa reads a follow each way as two edges; NetworkX gets weight 2.
- **Bridges** is betweenness from 400 drawn accounts to all, unnormalized.
- **Burt's constraint** counts a follow each way as a tie twice as strong, in
  all three engines.
- **igraph's triad census** did not finish in the time we gave it on a
  generated network of a few million follows with some very large accounts.
  Leave `triads` out with `--questions` at that size.
- DuckPGQ and GAP, which the issue names too, are not here: the DuckDB
  extension host was not tried, and GAP's kernels answer none of these
  questions beyond the shared ones in `usecases/_engines`.
