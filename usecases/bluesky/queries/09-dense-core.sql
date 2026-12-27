-- Where is the network at its densest, and do those accounts follow each other back?
-- The innermost k-core: accounts with at least k neighbours among themselves.
-- The innermost k-truss: ties whose two ends share at least k - 2 neighbours.
WITH members AS (
  SELECT 'k-core' AS kind, id, k
  FROM (SELECT id, core_number AS k, max(core_number) OVER () AS top FROM core_number(bsky))
  WHERE k = top
  UNION
  SELECT 'k-truss', unnest([src, dst]), k
  FROM (SELECT src, dst, truss_number AS k, max(truss_number) OVER () AS top
        FROM truss_number(bsky))
  WHERE k = top),
pairs AS (  -- each pair once, with how many ways it follows
  SELECT a.kind, least(f.src, f.dst) AS x, greatest(f.src, f.dst) AS y, count(*) AS ways
  FROM follows f JOIN members a ON a.id = f.src JOIN members b ON b.id = f.dst AND b.kind = a.kind
  GROUP BY 1, 2, 3)
SELECT m.kind, m.k, m.accounts, p.follows AS follows_among_them,
       round(1.0 * p.follows / (m.accounts * (m.accounts - 1)), 4) AS density,
       round(1.0 * p.returned / p.follows, 4) AS returned, m.communities
FROM (SELECT kind, max(k) AS k, count(*) AS accounts, count(DISTINCT c.community) AS communities
      FROM members LEFT JOIN communities_now c ON c.id = members.id GROUP BY kind) m
JOIN (SELECT kind, sum(ways) AS follows, sum(CASE WHEN ways = 2 THEN 2 ELSE 0 END) AS returned
      FROM pairs GROUP BY kind) p ON p.kind = m.kind
ORDER BY m.kind;
