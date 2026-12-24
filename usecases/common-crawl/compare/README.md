# Comparisons

`compare.py` runs Ursa, NetworKit 11.3, NetworkX 3.7 and GAP (commit
`941462c`) on six questions: PageRank, weak and strong components, breadth-first
search from the best-placed domain, harmonic centrality on the cut, and
Louvain. Each cell is its own process. `ursa` is measured end to end by the
shared runner; a library cell times ingest (Parquet to graph) and the kernel
apart, with imports outside the clock. Every answer is checked against Ursa's.

```bash
uv venv /tmp/cmp -p 3.12 && uv pip install -p /tmp/cmp/bin/python \
  networkit==11.3 networkx==3.7 pyarrow numpy scipy
git clone https://github.com/sbeamer/gapbs /tmp/gapbs && make -C /tmp/gapbs pr cc bfs
/tmp/cmp/bin/python usecases/common-crawl/compare/compare.py --out /tmp/cc-cmp \
  --python /tmp/cmp/bin/python --gap /tmp/gapbs
/tmp/cmp/bin/python usecases/common-crawl/compare/verify.py
```

Without `--gap`, or without NetworKit, those cells say `not installed` and the
run still passes: CI's Python has NetworkX and no NetworKit.

`verify.py` is a different check. It recomputes every checked answer in
`expected/` with NetworkX and plain Python, and holds the communities against
the topics that `fixture.py` planted.

Quirks:

- **PageRank, when to stop.** NetworkX stops when the L1 change is below
  `n * tol`, Ursa below `tol`, NetworKit by its own norm. All are given
  tolerances tight enough to compare converged scores.
- **PageRank, domains that link nowhere.** Ursa and NetworkX spread their
  score over every node, and so does NetworKit when told to
  (`SinkHandling.DistributeSinks`; its documentation spells the name
  differently). GAP lets it leak away. That scales every score by the same
  factor, so GAP is checked on the order of its top five and on the ratio of
  its scores to Ursa's being constant.
- **GAP prints a summary,** not an answer per node: five PageRank scores, the
  number of components and the largest, how many nodes a search reached. It is
  checked on those, and it must pass its own verifier (`-v`). It has no strong
  components, harmonic centrality or Louvain. It reads a text edge list, which
  `compare.py` writes outside the clock.
- **Harmonic centrality.** Common Crawl measures the distance to a node, as
  NetworkX does. NetworKit measures from it, so its cell gets the graph
  reversed.
- **Louvain** is randomised and may split the graph differently, so the check
  is modularity on the undirected graph, within 0.02 of Ursa's.
- **Threads.** NetworKit and GAP use OpenMP, whose threads wait by spinning.
  On a busy machine with four threads NetworKit's PageRank on the sample took
  seconds instead of a hundredth of one. The committed report set
  `OMP_NUM_THREADS=1` for them, and the summary says so. Unset it on a quiet
  machine for `mid`.
