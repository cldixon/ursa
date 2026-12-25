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

On the real cut, with every process held to 4.5 GB of address space:

```bash
export OMP_NUM_THREADS=1 MALLOC_ARENA_MAX=1; ulimit -v 4500000
/tmp/cmp/bin/python usecases/common-crawl/compare/compare.py --index-first --timeout 900 \
  --data ~/.cache/ursa-usecases/common-crawl/mid --out /tmp/cc-cmp-mid \
  --python /tmp/cmp/bin/python --gap /tmp/gapbs
/tmp/cmp/bin/python usecases/common-crawl/compare/cut.py \
  --data ~/.cache/ursa-usecases/common-crawl/mid --out /tmp/answers.md
```

`--index-first` builds Ursa's stored index in a process of its own and counts
its time. Without it Louvain does not fit under that cap. `cut.py` writes the
whole answer to each query on the cut and works out the main ones again with
SciPy and NumPy.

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
- **Loading 93 million links.** NetworKit gets them in batches read straight
  from Parquet. Handed over in one call, or with four threads each keeping its
  own malloc arena, they do not fit under the cap. NetworkX fails on every
  question there: it runs out of memory while adding the links.
- **Louvain** is randomised and may split the graph differently, so the check
  is modularity on the undirected graph, within 0.02 of Ursa's.
- **Threads.** NetworKit and GAP use OpenMP, whose threads wait by spinning.
  On a busy machine with four threads NetworKit's PageRank on the sample took
  seconds instead of a hundredth of one. The committed report set
  `OMP_NUM_THREADS=1` for them, and the summary says so. Unset it on a quiet
  machine. The run on the cut set it for another reason, memory: one
  thread for them and every core for Ursa is not a fair race, so read no
  ranking into those times.
