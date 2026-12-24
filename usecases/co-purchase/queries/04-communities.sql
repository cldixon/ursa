-- Question: do shoppers group products the way the store's shelves do?
-- Five ways to split the same products, scored on the same links. modularity
-- is the share of links inside groups beyond what chance would put there;
-- coverage is that share unadjusted. groups counts those of two or more.
-- 'by density' is the themes view (setup.sql), which the later queries use.
-- same_shelf: the share of products on their group's most common shelf.
WITH split AS (
  SELECT 'Louvain' AS split, id, CAST(louvain AS VARCHAR) AS grp FROM louvain(store, seed => 1)
  UNION ALL SELECT 'Leiden', id, CAST(leiden AS VARCHAR) FROM leiden(store, seed => 1)
  UNION ALL SELECT 'Leiden, by density', id, CAST(theme AS VARCHAR) FROM themes
  UNION ALL SELECT 'store department', id, department FROM products WHERE department IS NOT NULL
  UNION ALL SELECT 'store shelf', id, category FROM products WHERE category IS NOT NULL
), score AS (
  SELECT 'Louvain' AS split, * FROM modularity(store, communities => (SELECT id, louvain FROM louvain(store, seed => 1)))
  UNION ALL SELECT 'Leiden', * FROM modularity(store, communities => (SELECT id, leiden FROM leiden(store, seed => 1)))
  UNION ALL SELECT 'Leiden, by density', * FROM modularity(store, communities => (SELECT id, theme FROM themes))
  UNION ALL SELECT 'store department', * FROM modularity(store, communities => (SELECT id, department FROM products))
  UNION ALL SELECT 'store shelf', * FROM modularity(store, communities => (SELECT id, category FROM products))
), shelves AS (
  SELECT s.split, s.grp, p.category, count(*) AS n
  FROM split s JOIN products p ON p.id = s.id WHERE p.category IS NOT NULL
  GROUP BY s.split, s.grp, p.category
), main AS (
  SELECT split, grp, max(n) AS top, sum(n) AS n FROM shelves GROUP BY split, grp
)
SELECT c.split, round(c.modularity, 4) AS modularity, round(c.coverage, 4) AS coverage,
       m.groups, m.largest, round(m.same_shelf, 4) AS same_shelf
FROM score c
JOIN (SELECT split, count(*) FILTER (WHERE n > 1) AS groups, max(n) AS largest,
             CAST(sum(top) AS DOUBLE) / sum(n) AS same_shelf
      FROM main GROUP BY split) m ON m.split = c.split
ORDER BY c.modularity DESC, c.split;
