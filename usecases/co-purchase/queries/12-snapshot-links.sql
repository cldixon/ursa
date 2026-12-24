-- Question: does a product id mean the same product in two of SNAP's files?
-- SNAP's pages do not say, so two tests. First, read each file's links with the
-- catalogue's ids: same_department is the share that stay in one department,
-- beside the share chance alone gives. The catalogue's own links show what a
-- right match looks like. Second, count the links that the next snapshot also
-- has, and count again after adding 1 to every id: if the ids matched, the
-- shift would lose nearly all of them. Compare the pairs, not either number
-- alone: nearby ids link often in every file, so both counts pass blind chance.
WITH files AS (
  SELECT CAST(snapshot AS VARCHAR) AS file, src, dst FROM snapshot_links
  UNION ALL SELECT 'catalogue', src, dst FROM also_bought
), ends AS (
  SELECT f.file, a.department AS src_dept, b.department AS dst_dept, count(*) AS n
  FROM files f JOIN products a ON a.id = f.src JOIN products b ON b.id = f.dst
  WHERE a.department IS NOT NULL AND b.department IS NOT NULL
  GROUP BY f.file, a.department, b.department
), total AS (
  SELECT file, sum(n) AS n, sum(n) FILTER (WHERE src_dept = dst_dept) AS same FROM ends GROUP BY file
), src_side AS (
  SELECT file, src_dept AS dept, sum(n) AS n FROM ends GROUP BY file, src_dept
), dst_side AS (
  SELECT file, dst_dept AS dept, sum(n) AS n FROM ends GROUP BY file, dst_dept
), chance AS (
  SELECT s.file, sum(CAST(s.n AS DOUBLE) * d.n) AS both_sides
  FROM src_side s JOIN dst_side d ON d.file = s.file AND d.dept = s.dept GROUP BY s.file
), dates AS (
  SELECT snapshot, count(*) AS links, lead(snapshot) OVER (ORDER BY snapshot) AS later
  FROM snapshot_links GROUP BY snapshot
), looked_for AS (
  SELECT d.snapshot, d.later, 0 AS shift, x.src, x.dst
  FROM dates d JOIN snapshot_links x ON x.snapshot = d.snapshot WHERE d.later IS NOT NULL
  UNION ALL
  SELECT d.snapshot, d.later, 1, x.src + 1, x.dst + 1
  FROM dates d JOIN snapshot_links x ON x.snapshot = d.snapshot WHERE d.later IS NOT NULL
), shared AS (
  SELECT l.snapshot, count(*) FILTER (WHERE l.shift = 0) AS same_ids,
         count(*) FILTER (WHERE l.shift = 1) AS shifted_ids
  FROM looked_for l
  JOIN snapshot_links y ON y.snapshot = l.later AND y.src = l.src AND y.dst = l.dst
  GROUP BY l.snapshot
)
SELECT t.file, coalesce(d.links, (SELECT count(*) FROM also_bought)) AS links,
       round(CAST(t.same AS DOUBLE) / t.n, 4) AS same_department,
       round(c.both_sides / (CAST(t.n AS DOUBLE) * t.n), 4) AS by_chance,
       s.same_ids AS links_in_next, s.shifted_ids AS links_in_next_shifted
FROM total t JOIN chance c ON c.file = t.file
LEFT JOIN dates d ON CAST(d.snapshot AS VARCHAR) = t.file
LEFT JOIN shared s ON s.snapshot = d.snapshot
ORDER BY t.file;
