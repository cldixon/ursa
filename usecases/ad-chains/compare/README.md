# Comparisons

`compare.py` answers six questions with Ursa, DuckDB and NetworkX, in the
pattern of `benchmarks/compare/cell.py`: each cell (engine x question) is its
own process, with a time limit; imports are outside the clock; ingest (file to
graph or views) and the kernel are timed apart; a failure or an `unsupported`
question is a row of data, not a gap. Every answer is checked against `ursa`'s.

```bash
uv venv /tmp/cmp -p 3.12 && uv pip install -p /tmp/cmp/bin/python \
  duckdb==2.0.1 networkx==3.7 pyarrow numpy scipy
/tmp/cmp/bin/python usecases/ad-chains/compare/compare.py --out /tmp/ad-chains-cmp \
  --python /tmp/cmp/bin/python --ursa target/release/ursa      # the sample
/tmp/cmp/bin/python usecases/ad-chains/compare/compare.py --out /tmp/ad-chains-cmp-mid \
  --python /tmp/cmp/bin/python --ursa target/release/ursa \
  --data ~/.cache/ursa-usecases/ad-chains/mid --timeout 1800   # not run yet
```

| Question | Ursa | DuckDB | NetworkX | Check |
|---|---|---|---|---|
| `in_force` | `hop` from every AD in force | recursive CTE | `single_source_shortest_path_length` from each | same ADs, counts and steps |
| `history` | `GRAPH_TABLE`, `ANY SHORTEST`, `{1,}` | recursive CTE | the same, from one | same ADs and steps |
| `exposure` | `GRAPH_TABLE` over three kinds of edge | three joins | dictionaries | same pairs |
| `longest_chain` | `longest_path` | recursive CTE | `dag_longest_path_length` | same length |
| `groups` | `bipartite_projection`, `connected_components` | self-join, then a recursive CTE | `overlap_weighted_projected_graph`, `connected_components` | same partition |
| `families` | `bipartite_projection`, `leiden` | `unsupported` | the same projection, `louvain_communities` | modularity within 0.02 |

## Quirks

- **DuckDB, chains.** `USING KEY (seed, id)` keeps one row per pair of ADs, at
  its fewest steps. A plain recursive CTE gives one row per way back, which is
  the same only while no AD is replaced by two that merge again later.
- **DuckDB, exposure.** No recursion is needed: it is three joins, and the
  shorter SQL. The pattern in Ursa says the same thing as a path.
- **DuckDB, groups.** Label propagation by hand: each AD takes the smallest AD
  number among those it shares a model with, until nothing changes.
- **NetworkX, families.** Louvain, which is what the issue asked for, against
  Ursa's Leiden, on the same Jaccard weights; the check is modularity, not the
  partition. NetworkX 3.7 has `leiden_communities` too, not used here.
- **NetworkX, exposure.** Not a graph algorithm: three dictionaries.
