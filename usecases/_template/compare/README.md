# Comparisons

One adapter per engine that fits this use case, in the pattern of
`benchmarks/compare/cell.py`: each cell (engine x question) is its own process,
with a time limit; import time is outside the clock; ingest (file to graph)
and the kernel are timed apart; a failure or an `unsupported` question is a
row of data, not a gap. Every answer is checked against `ursa`'s: exact for
counts, a tolerance for PageRank, the same partition for components,
modularity for communities, the same set for reachability.

Pin every engine's version in `usecase.toml`, and list each library's quirks
(parameters that mean different things, lazy imports) below.
