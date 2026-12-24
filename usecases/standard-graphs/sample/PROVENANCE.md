# Provenance

## The sample graph: generated

`nodes.parquet`, `edges.parquet`, `roots.parquet`, `params.parquet` and
`graphalytics/fixture/` are made up. Nothing in them says anything about a real
network.

- Made by `prep.py --size sample`, which runs `fixture.py` (seed 116) and then
  the same conversion a downloaded Graphalytics graph goes through.
- 1,200 nodes and 7,391 directed edges with whole-number weights: a "social"
  part of 700 nodes, a street grid of 400 that it leads into, twenty chains of
  three nodes, and 40 nodes on no edge.
- `graphalytics/fixture/` is the graph in LDBC Graphalytics' file layout, with a
  reference output for each of its six algorithms. NetworkX and plain Python
  computed them (`fixture.reference`), not Ursa. The same code gives LDBC's own
  published answers on the two graphs below, which
  `test_standard_graphs.py` checks.
- Licence: the same as this repository.

## LDBC's two examples: real reference outputs

`graphalytics/example-directed/` (10 vertices, 17 edges) and
`graphalytics/example-undirected/` (9 vertices, 12 edges) are LDBC's, unchanged:
example graphs drawn up for its specification, with LDBC's reference outputs.

- Source: https://github.com/ldbc/ldbc_graphalytics at commit
  `7b8bde76cf7aab5e90b25ecd4b38829e2f98b292`. The `.v`, `.e` and output files are
  from `graphalytics-validation/src/main/resources/validation-graphs/example/`,
  the `.properties` files from `config-template/graphs/`.
- Licence: Apache License 2.0
  (https://github.com/ldbc/ldbc_graphalytics/blob/main/LICENSE).

No data from SNAP, the DIMACS challenge or LDBC's large data sets is here.
