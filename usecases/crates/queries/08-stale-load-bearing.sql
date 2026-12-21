-- Question: which load-bearing crates have gone longest without a release?
-- No release in three years is not abandonment (a finished crate needs
-- none), but it is where to look first. Among the 500 crates with the
-- highest PageRank, those whose latest release is over three years older
-- than the snapshot (the newest publish time in the data), by PageRank.
WITH snapshot AS (SELECT max(published) AS at FROM crates),
top AS (
  SELECT p.id, p.pagerank FROM pagerank(deps, direction => 'out', tol => 1e-12, max_iter => 1000) p
  JOIN crates c ON c.id = p.id
  ORDER BY p.pagerank DESC, c.name LIMIT 500
), unmaintained AS (
  SELECT DISTINCT crate AS id FROM active_advisories WHERE kind = 'unmaintained'
)
SELECT c.name, c.version, CAST(c.published AS DATE) AS last_release,
       d.degree AS dependents, t.pagerank,
       u.id IS NOT NULL AS flagged_unmaintained
FROM top t
JOIN crates c ON c.id = t.id
JOIN degree(deps, direction => 'in') d ON d.id = t.id
LEFT JOIN unmaintained u ON u.id = t.id
WHERE c.published < (SELECT at FROM snapshot) - INTERVAL '3 years'
ORDER BY t.pagerank DESC, c.name
LIMIT 15;
