-- Question: how big is the crates.io dependency graph, and how is it wired?
-- One row: crates, dependency edges (all, and without optional ones), crates
-- that depend on nothing, crates nothing depends on, and the largest weakly
-- connected component's share of the crates that have any dependency at all.
WITH outd AS (SELECT id, degree AS deps FROM degree(deps, direction => 'out')),
ind AS (SELECT id, degree AS dependents FROM degree(deps, direction => 'in')),
comp AS (SELECT connected_components AS c, count(*) AS n
         FROM connected_components(deps) GROUP BY connected_components)
SELECT (SELECT count(*) FROM crates) AS crates,
       (SELECT count(*) FROM crates WHERE version IS NOT NULL) AS live_crates,
       (SELECT count(*) FROM depends_on) AS edges,
       (SELECT count(*) FROM required_deps) AS required_edges,
       (SELECT count(*) FROM outd WHERE deps = 0) AS depend_on_nothing,
       (SELECT count(*) FROM ind WHERE dependents = 0) AS nothing_depends_on,
       (SELECT max(n) FROM comp) AS largest_component,
       round(100.0 * (SELECT max(n) FROM comp)
             / (SELECT count(*) FROM outd o JOIN ind i USING (id)
                WHERE o.deps > 0 OR i.dependents > 0), 1) AS largest_component_pct;
