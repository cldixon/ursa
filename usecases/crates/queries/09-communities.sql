-- Question: does the ecosystem fall into neighbourhoods, and what anchors
-- each one?
-- Louvain on the dependency graph (read as undirected). Each row is one of
-- the ten largest communities: its size and its three crates with the
-- highest PageRank.
WITH groups AS (
  SELECT l.id, l.louvain AS grp, p.pagerank
  FROM louvain(deps, seed => 1) l
  JOIN pagerank(deps, direction => 'out', tol => 1e-12, max_iter => 1000) p ON p.id = l.id
), sized AS (
  SELECT grp, count(*) AS crates FROM groups GROUP BY grp
), top AS (
  SELECT grp, string_agg(name, ', ' ORDER BY r) AS anchors FROM (
    SELECT g.grp, c.name,
           row_number() OVER (PARTITION BY g.grp ORDER BY g.pagerank DESC, c.name) AS r
    FROM groups g JOIN crates c ON c.id = g.id)
  WHERE r <= 3 GROUP BY grp
)
SELECT s.crates, t.anchors
FROM sized s JOIN top t USING (grp)
ORDER BY s.crates DESC, t.anchors
LIMIT 10;
