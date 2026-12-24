-- Question: do shoppers group products the way the store's shelves do?
-- Seven ways to split the same products, scored on the same links. modularity
-- is the share of links inside groups beyond what chance would put there;
-- coverage is that share unadjusted. The other columns count only products
-- with a link and a shelf: groups of two or more, the largest group, typical
-- (half the products sit in a group no larger), and same_shelf, the share on
-- their group's most common shelf. Smaller groups raise same_shelf by
-- themselves, so compare it between splits of a like size.
-- 'Leiden, density 0.01' is the themes view (setup.sql) of the later queries.
WITH split AS (
  SELECT 'Louvain' AS split, id, CAST(louvain AS VARCHAR) AS grp FROM louvain(store, seed => 1)
  UNION ALL SELECT 'Leiden', id, CAST(leiden AS VARCHAR) FROM leiden(store, seed => 1)
  UNION ALL SELECT 'Leiden, density 0.001', id, CAST(leiden AS VARCHAR)
    FROM leiden(store, seed => 1, objective => 'cpm', resolution => 0.001)
  UNION ALL SELECT 'Leiden, density 0.01', id, CAST(theme AS VARCHAR) FROM themes
  UNION ALL SELECT 'Leiden, density 0.1', id, CAST(leiden AS VARCHAR)
    FROM leiden(store, seed => 1, objective => 'cpm', resolution => 0.1)
  UNION ALL SELECT 'store department', id, department FROM products WHERE department IS NOT NULL
  UNION ALL SELECT 'store shelf', id, category FROM products WHERE category IS NOT NULL
), score AS (
  SELECT 'Louvain' AS split, * FROM modularity(store, communities => (SELECT id, louvain FROM louvain(store, seed => 1)))
  UNION ALL SELECT 'Leiden', * FROM modularity(store, communities => (SELECT id, leiden FROM leiden(store, seed => 1)))
  UNION ALL SELECT 'Leiden, density 0.001', * FROM modularity(store, communities =>
    (SELECT id, leiden FROM leiden(store, seed => 1, objective => 'cpm', resolution => 0.001)))
  UNION ALL SELECT 'Leiden, density 0.01', * FROM modularity(store, communities => (SELECT id, theme FROM themes))
  UNION ALL SELECT 'Leiden, density 0.1', * FROM modularity(store, communities =>
    (SELECT id, leiden FROM leiden(store, seed => 1, objective => 'cpm', resolution => 0.1)))
  UNION ALL SELECT 'store department', * FROM modularity(store, communities => (SELECT id, department FROM products))
  UNION ALL SELECT 'store shelf', * FROM modularity(store, communities => (SELECT id, category FROM products))
), linked AS (
  SELECT src AS id FROM also_bought UNION SELECT dst FROM also_bought
), shelves AS (
  SELECT s.split, s.grp, p.category, count(*) AS n
  FROM split s JOIN linked l ON l.id = s.id JOIN products p ON p.id = s.id
  WHERE p.category IS NOT NULL
  GROUP BY s.split, s.grp, p.category
), main AS (
  SELECT split, grp, max(n) AS most, sum(n) AS n FROM shelves GROUP BY split, grp
), reached AS (
  SELECT split, n, most, sum(n) OVER (PARTITION BY split ORDER BY n, grp) AS upto,
         sum(n) OVER (PARTITION BY split) AS total
  FROM main
)
SELECT c.split, round(c.modularity, 4) AS modularity, round(c.coverage, 4) AS coverage,
       m.groups, m.largest, m.typical, round(m.same_shelf, 4) AS same_shelf
FROM score c
JOIN (SELECT split, count(*) FILTER (WHERE n > 1) AS groups, max(n) AS largest,
             min(n) FILTER (WHERE 2 * upto >= total) AS typical,
             CAST(sum(most) AS DOUBLE) / sum(n) AS same_shelf
      FROM reached GROUP BY split) m ON m.split = c.split
ORDER BY c.modularity DESC, c.split;
