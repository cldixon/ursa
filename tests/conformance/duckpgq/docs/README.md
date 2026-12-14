# DuckPGQ's documentation examples

The SQL examples from DuckPGQ's documentation (URSA-142), one file per page,
each as the page writes it. Taken from
[duckpgq-docs](https://github.com/Dtenwolde/duckpgq-docs) at commit
`c30c190` (2026-11-03): `docs/index.md` and `docs/documentation/sql_pgq.md`,
`property_graph.md`, `graph_functions.md` and `pragma.md`. To refresh, diff
those files from `c30c190` to the new commit and carry each change over.

What is changed, and only this:

- DuckPGQ's remote datasets (`ATTACH 'https://…/snb.duckdb'`, `CREATE TABLE
  Person AS SELECT * FROM 'https://…csv'`) are swapped for small local tables
  with the same names and the columns the examples read. Each swap is a
  record of its own, marked `local data`.
- A record marked `setup` is not from the docs: it drops or creates what the
  page assumes between two examples (the page is a set of examples, not one
  script), so each file runs top to bottom in one session.
- Grammar templates with placeholders (`<property graph name>`), fragments
  that are not statements (one vertex or edge table), and the inheritance
  example, whose graph the page never defines, are left out.

Where the page shows a result, the case checks the result DuckPGQ gives on the
local data, worked out by hand from its documented behaviour. Where the page
shows none (the algorithm calls, most of the home page), the case checks that
the example runs; the values of the algorithms are checked in
`../algorithms.slt`. Every example that differs is on
`../../known_differences.toml`, with its reason.
