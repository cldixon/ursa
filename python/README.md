# Ursa for Python (`ursa-graph`): on hold

> **On hold.** Ursa is developed as a SQL engine now: the `ursa` command-line
> tool, documented at <https://ursagraph.dev/docs/>. This Python package,
> `ursa-graph` on PyPI, still builds and its tests still run, but it gets no new
> features and may not be maintained. Its algorithms are the same Rust kernels
> as Ursa SQL's, and give the same values. Its documentation site is retired;
> the pages are in the repository's history, under `docs/`.

Polars-shaped dataframes for graph data: you write a query the way you write a
Polars query, and a Rust engine runs it (Apache Arrow for the data,
[DataFusion](https://datafusion.apache.org/) for the plan, and parallel,
deterministic kernels for the algorithms). There is no `Graph` object. An edge
table *is* the graph. Every operation returns a table.

## Install

```bash
pip install ursa-graph     # then: import ursa
# or
uv add ursa-graph
```

The package on PyPI is **`ursa-graph`**. The import name is **`ursa`**. Wheels include the compiled core, so you need no Rust toolchain. Python 3.10 or later.

`polars` is optional. Install `pip install 'ursa-graph[polars]'` for `.to_polars()` and `ur.from_polars()`. Data crosses the boundary as Arrow either way.

## Try it

Paste this into a Python session. It needs no files and no network.

```python
import ursa as ur

edges = ur.datasets.load_karate()   # 34 nodes, 78 edges, bundled with the package

top = (
    edges.nodes()
    .with_columns(
        degree=ur.degree(edges, direction="both"),
        triangles=ur.triangle_count(edges),
        community=ur.louvain(edges, seed=1),
    )
    .sort("degree", descending=True)
    .head(5)
    .collect()          # one query in the engine; the result is Arrow data
)
print(top)
```

```text
shape: (5, 4)
┌───────┬────────┬───────────┬───────────┐
│ id    ┆ degree ┆ triangles ┆ community │
│ ---   ┆ ---    ┆ ---       ┆ ---       │
│ int64 ┆ uint32 ┆ uint32    ┆ uint32    │
╞═══════╪════════╪═══════════╪═══════════╡
│ 33    ┆ 17     ┆ 15        ┆ 2         │
│ 0     ┆ 16     ┆ 18        ┆ 0         │
│ 32    ┆ 12     ┆ 13        ┆ 2         │
│ 2     ┆ 10     ┆ 11        ┆ 0         │
│ 1     ┆ 9      ┆ 12        ┆ 0         │
└───────┴────────┴───────────┴───────────┘
```

To run the same query over your own data, change the first line:

```python
edges = ur.scan_edges("edges.parquet", src="from_id", dst="to_id")
```

Nothing after that line changes.

## What it does

- **A dataframe API.** `with_columns`, `filter`, `sort`, `select`, `group_by`, `join`. Lazy until `collect()`. If you know Polars, you know the shape.
- **The standard algorithms.** Degree, PageRank, connected components, triangle count, clustering coefficient, closeness, betweenness, Louvain, label propagation. Each with a weighted form, where a weight is an expression over edge columns. Neighbour aggregation. Hops, shortest paths, and random walks.
- **Your data, where it is.** Parquet and CSV, local or on S3, GCS, and Azure (and in SQL, JSON/NDJSON and Arrow too). Polars, pandas, pyarrow, NetworkX, NumPy, and SciPy in memory. Arrow in, Arrow out, with no copies.
- **Results you can check.** Every kernel is deterministic on any thread count. Each one is pinned to the NetworkX call it matches, and the test suite checks it.

## Develop

From the repository root:

```bash
uv sync                  # builds the extension and installs the dev tools
uv run pytest            # the Python suite, including this README's example
uv run ruff check . && uv run ty check
```

The Python source is here, in `python/ursa`; the bindings are the `ursa-py`
crate.

## License

MIT OR Apache-2.0.
