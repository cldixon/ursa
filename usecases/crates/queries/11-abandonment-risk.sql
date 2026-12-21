-- Question: which crates does the ecosystem lean on that one person alone
-- can publish?
-- From the crates.io database dump: crates with a single owner and no team
-- owner, ranked by PageRank. One owner is not a problem in itself, but if
-- that person stops, or their account is taken over, nobody else can ship
-- a fix. downloads is all-time; transitive counts the crates that require
-- it at any depth. On a size built without the dump, owners is NULL and
-- the answer is empty.
WITH single AS (
  SELECT id FROM crates WHERE owners = 1 AND team_owners = 0
), ranked AS (
  SELECT p.id, p.pagerank
  FROM pagerank(deps, direction => 'out', tol => 1e-12, max_iter => 1000) p
  JOIN single s ON s.id = p.id
  JOIN crates c ON c.id = p.id
  ORDER BY p.pagerank DESC, c.name LIMIT 15
), transitive AS (
  SELECT seed AS id, count(*) AS transitive
  FROM hop(required, seeds => (SELECT id FROM ranked), steps => 1000, direction => 'in')
  GROUP BY seed
)
SELECT c.name, c.version, CAST(c.published AS DATE) AS last_release,
       c.downloads, r.pagerank, d.degree AS dependents,
       coalesce(t.transitive, 0) AS transitive
FROM ranked r
JOIN crates c ON c.id = r.id
JOIN degree(deps, direction => 'in') d ON d.id = r.id
LEFT JOIN transitive t ON t.id = r.id
ORDER BY r.pagerank DESC, c.name;
