# Run log

Note: I also ran `ursa --help` and `ursa --skill` (the built-in guide) once each, not counted below. Attempt counts are ursa runs that produced the answer, including failures.

## count-nodes-edges

- Attempts (ursa invocations): 1
- Errors hit: none
- Docs used (file and section): README.md 'A first query'; sql.md CREATE PROPERTY GRAPH (g.nodes / g.edges)
- Docs that misled or were missing: Nothing wrong
- Where I got stuck: None
- Confidence (low/medium/high): high

## top-degree

- Attempts (ursa invocations): 1
- Errors hit: My own side check failed: 'Error: Only identifiers and literals are supported in tuples' (I used count(DISTINCT (least(src,dst), greatest(src,dst)))). Not needed for the answer.
- Docs used (file and section): algorithms.md 'Run an algorithm', 'Direction' (explains 'both' for edges stored once)
- Docs that misled or were missing: Nothing wrong; degree defaults to 'out' so one must know to pass direction => 'both'
- Where I got stuck: None
- Confidence (low/medium/high): high

## string-ids-betweenness

- Attempts (ursa invocations): 1
- Errors hit: none
- Docs used (file and section): algorithms.md 'Direction'; reference/functions.md betweenness
- Docs that misled or were missing: Doc does not say betweenness is unnormalized-vs-normalized effect on ranking; irrelevant here
- Where I got stuck: None; direction => 'both' needed
- Confidence (low/medium/high): high

## graph-stats

- Attempts (ursa invocations): 1
- Errors hit: none
- Docs used (file and section): algorithms.md statistics list; reference/functions.md density, avg_path_length, diameter, triangle_count
- Docs that misled or were missing: triangle_count returns per-node counts; docs do not say whether a whole-graph total is available, I summed and divided by 3 (45, matches known value). density/avg_path_length/diameter default to direction 'out', which would halve density, easy to miss
- Where I got stuck: Whether triangle_count is per node or per triangle membership
- Confidence (low/medium/high): high

## pagerank-by-club

- Attempts (ursa invocations): 1
- Errors hit: none
- Docs used (file and section): get-started.mdx 'Run an algorithm' (join to g.nodes USING (id)); algorithms.md
- Docs that misled or were missing: Nothing wrong
- Where I got stuck: None
- Confidence (low/medium/high): high

## cross-club-ties

- Attempts (ursa invocations): 1
- Errors hit: none
- Docs used (file and section): algorithms.md neighbors_agg; I used plain SQL joins instead
- Docs that misled or were missing: No example for 'fraction of neighbours in other group'; neighbors_agg could have done it but I used joins
- Where I got stuck: None
- Confidence (low/medium/high): high

## weak-points

- Attempts (ursa invocations): 1
- Errors hit: none
- Docs used (file and section): algorithms.md 'Weak points'
- Docs that misled or were missing: Nothing wrong
- Where I got stuck: None
- Confidence (low/medium/high): high

## brokers

- Attempts (ursa invocations): 1
- Errors hit: none
- Docs used (file and section): algorithms.md Centrality list; articulation_points pieces/stranded; reference/functions.md betweenness
- Docs that misled or were missing: Task is ambiguous between betweenness and articulation points; docs do not guide which to pick for 'broker'. Unclear whether weights should be distances
- Where I got stuck: Choosing the measure
- Confidence (low/medium/high): medium

## dense-core

- Attempts (ursa invocations): 1
- Errors hit: none
- Docs used (file and section): algorithms.md 'Weak points' core_number
- Docs that misled or were missing: Nothing wrong
- Where I got stuck: None
- Confidence (low/medium/high): high

## common-friends-pgq

- Attempts (ursa invocations): 1
- Errors hit: none
- Docs used (file and section): sql.md 'Pattern matching' (multiple edges, either-way edge -[]-)
- Docs that misled or were missing: No example of a two-hop 'common neighbour' pattern with both ends bound; I used a single-path pattern with a DISTINCT
- Where I got stuck: None
- Confidence (low/medium/high): high

## weighted-path

- Attempts (ursa invocations): 1
- Errors hit: none
- Docs used (file and section): algorithms.md 'distances' and 'shortest_path'; weight expression 'any expression over the edge columns'
- Docs that misled or were missing: Whether weight => 1.0/weight is accepted is implied only by 'any expression' and the log10 example; it worked
- Where I got stuck: None
- Confidence (low/medium/high): high

## max-flow

- Attempts (ursa invocations): 1
- Errors hit: none
- Docs used (file and section): algorithms.md 'max_flow and min_cut' (without capacity, counts edge-disjoint paths; the karate example is exactly this)
- Docs that misled or were missing: Nothing wrong
- Where I got stuck: None
- Confidence (low/medium/high): high

## duckpgq-port

- Attempts (ursa invocations): 2
- Errors hit: Error: INSTALL is not supported: Ursa has no extensions; Parquet, CSV, JSON and object storage are built in
- Docs used (file and section): sql.md 'Coming from SQL/PGQ or DuckPGQ'; reference/functions.md weakly_connected_component, local_clustering_coefficient
- Docs that misled or were missing: The docs say DuckPGQ queries run as written but do not mention that INSTALL/LOAD lines must be removed
- Where I got stuck: None after the error message, which was clear
- Confidence (low/medium/high): high

## persist-db

- Attempts (ursa invocations): 3
- Errors hit: none
- Docs used (file and section): get-started.mdx 'Open a database'; files.md 'The database file'
- Docs that misled or were missing: Nothing wrong
- Where I got stuck: Whether the fresh process would work: verified with a second process
- Confidence (low/medium/high): high

## export-parquet

- Attempts (ursa invocations): 2
- Errors hit: none
- Docs used (file and section): files.md 'Write a file with COPY'; algorithms.md 'Several algorithms at once'
- Docs that misled or were missing: Louvain has no documented default seed note; I passed seed => 1. Weight column dropped by selecting src,dst only
- Where I got stuck: None
- Confidence (low/medium/high): high

## messy-routes

- Attempts (ursa invocations): 1
- Errors hit: none
- Docs used (file and section): files.md 'read_parquet, read_csv and read_json' (delim option); algorithms.md distances/shortest_path
- Docs that misled or were missing: No example of loading a non-comma-delimited file as a graph
- Where I got stuck: None
- Confidence (low/medium/high): high
