-- Question: which shelves in different departments sell together?
-- Each pair's links against what chance would give two shelves with that many
-- links (lift). Pairs with at least 20 links between them. A DVD shelf beside a
-- video shelf is left out: the same films, in two formats.
WITH mix AS (
  SELECT * FROM mixing_matrix(store, attribute => category, direction => 'both')
), ends AS (
  SELECT source_value AS category, sum(share) AS share FROM mix GROUP BY source_value
), dept AS (
  SELECT DISTINCT category, department FROM products WHERE category IS NOT NULL
)
SELECT m.source_value AS shelf, m.target_value AS other_shelf, m.edges AS links,
       round(m.share / (a.share * b.share), 2) AS lift
FROM mix m
JOIN ends a ON a.category = m.source_value
JOIN ends b ON b.category = m.target_value
JOIN dept da ON da.category = m.source_value
JOIN dept db ON db.category = m.target_value
WHERE m.source_value < m.target_value AND da.department <> db.department AND m.edges >= 20
  AND NOT (da.department IN ('DVD', 'Video') AND db.department IN ('DVD', 'Video'))
ORDER BY lift DESC, shelf, other_shelf LIMIT 10;
