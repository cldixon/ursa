-- Question: which crates hold the ecosystem up?
-- PageRank lets rank flow from each crate to its dependencies, so a crate
-- ranks high when many crates, or a few highly ranked ones, depend on it.
-- dependents counts direct dependents; transitive counts every crate that
-- pulls it in through required (non-optional) dependencies, at any depth.
WITH ranked AS (
  SELECT p.id, p.pagerank FROM pagerank(deps, direction => 'out', tol => 1e-12, max_iter => 1000) p
  JOIN crates c ON c.id = p.id
  ORDER BY p.pagerank DESC, c.name LIMIT 15
), transitive AS (
  SELECT seed AS id, count(*) AS transitive
  FROM hop(required, seeds => (SELECT id FROM ranked), steps => 1000, direction => 'in')
  GROUP BY seed
)
SELECT c.name, c.version, r.pagerank, d.degree AS dependents,
       coalesce(t.transitive, 0) AS transitive
FROM ranked r
JOIN crates c ON c.id = r.id
JOIN degree(deps, direction => 'in') d ON d.id = r.id
LEFT JOIN transitive t ON t.id = r.id
ORDER BY r.pagerank DESC, c.name;
