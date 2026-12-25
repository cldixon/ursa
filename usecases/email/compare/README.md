# Comparisons

`compare.py` answers twelve questions with Ursa and with whichever of NetworkX
3.7, igraph 1.0.0 and plain Python can. Each cell is its own process with a time
limit: `ursa` measured end to end by the shared runner, the others as
`compare.py --cell`, with ingest (Parquet to graph) and the kernel timed apart
and imports outside the clock. Every answer is checked against Ursa's.

```bash
uv venv /tmp/cmp -p 3.12 && uv pip install -p /tmp/cmp/bin/python \
  networkx==3.7 igraph==1.0.0 pyarrow numpy scipy
/tmp/cmp/bin/python usecases/email/compare/compare.py --out /tmp/email-cmp \
  --python /tmp/cmp/bin/python --ursa target/release/ursa
/tmp/cmp/bin/python usecases/email/compare/verify.py --ursa target/release/ursa
```

| Question | Against | Check |
|---|---|---|
| `mixing`, `triad census` | NetworkX; igraph (census) | exact |
| `assortativity`, `constraint`, `betweenness`, `reciprocity` | NetworkX, igraph | 1e-9 relative |
| `effective size` | plain Python for everyone, NetworkX for about 25 people | 1e-9 relative |
| `voterank` | NetworkX | the same ten in the same order |
| `news in time` | plain Python: one pass over the time-sorted emails | every arrival exact |
| `leiden` | NetworkX, igraph | modularity within 0.02, computed here |
| `rewired copies` | igraph's `rewire`, 20 copies each | means within 4 standard errors |
| `spread` | plain Python, 2,000 runs each | means within 4 standard errors |

`verify.py` checks the sample's `expected/` without trusting Ursa: against the
planted truth, and by recomputing the rest in plain Python and NetworkX. The
random questions are drawn again with Python's generator. It takes Leiden's
labels and the simulation's choice of ten from Ursa, and checks what the queries
make of them. It also runs the spread on two small graphs whose answer can be
worked out by hand.

## Quirks

- **NetworkX's `effective_size` without `nodes=`** gives wrong sizes with SciPy
  1.18: 348 of the 986 people at `mid`. With `nodes=` it is right and took about
  two seconds a person, so it answers for about 25 people.
- **In a directed graph** the same function gives NaN to someone who only
  receives. The comparison gives it undirected ties instead, weight 2 when both
  wrote.
- **Leiden:** Ursa counts a link each way as two edges. igraph gets both rows;
  NetworkX gets weight 2.
