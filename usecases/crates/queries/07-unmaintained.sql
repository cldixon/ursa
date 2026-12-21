-- Question: which crates that RustSec marks unmaintained does the ecosystem
-- lean on most?
-- Ranked by PageRank. dependents counts direct dependents (required and
-- optional), transitive every crate that requires it at any depth.
WITH flagged AS (
  SELECT crate AS id, min(advisory) AS advisory, min(date) AS flagged
  FROM active_advisories
  WHERE kind = 'unmaintained' AND latest_affected
  GROUP BY crate
), ranked AS (
  SELECT f.*, p.pagerank FROM flagged f
  JOIN pagerank(deps, direction => 'out', tol => 1e-12, max_iter => 1000) p ON p.id = f.id
  JOIN crates c ON c.id = f.id
  ORDER BY p.pagerank DESC, c.name LIMIT 12
), transitive AS (
  SELECT seed AS id, count(*) AS transitive
  FROM hop(required, seeds => (SELECT id FROM ranked), steps => 1000, direction => 'in')
  GROUP BY seed
)
SELECT c.name, c.version, r.advisory, r.flagged, r.pagerank,
       d.degree AS dependents, coalesce(t.transitive, 0) AS transitive
FROM ranked r
JOIN crates c ON c.id = r.id
JOIN degree(deps, direction => 'in') d ON d.id = r.id
LEFT JOIN transitive t ON t.id = r.id
ORDER BY r.pagerank DESC, c.name;
