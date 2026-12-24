-- Question: which communities cross the store's shelves?
-- Communities (the themes view) of at least 20 products where no shelf holds three
-- quarters of them: the two largest shelves in each, and how many of the
-- community's links stay inside it. These are themes the store splits up.
WITH member AS (
  SELECT l.id, l.theme AS community, p.category
  FROM themes l JOIN products p ON p.id = l.id
  WHERE p.category IS NOT NULL
), shelf AS (
  SELECT community, category, count(*) AS n,
         sum(count(*)) OVER (PARTITION BY community) AS size,
         row_number() OVER (PARTITION BY community ORDER BY count(*) DESC, category) AS r
  FROM member GROUP BY community, category
), stats AS (
  SELECT * FROM community_stats(store, communities => (SELECT id, theme FROM themes))
)
SELECT a.size AS products,
       a.category AS first_shelf, round(CAST(a.n AS DOUBLE) / a.size, 3) AS first_share,
       b.category AS second_shelf, round(CAST(b.n AS DOUBLE) / b.size, 3) AS second_share,
       round(s.internal_weight / (s.internal_weight + s.cut_weight), 3) AS links_inside
FROM shelf a
JOIN shelf b ON b.community = a.community AND b.r = 2
JOIN stats s ON s.community = a.community
WHERE a.r = 1 AND a.size >= 20 AND a.n < 0.75 * a.size
ORDER BY products DESC, first_shelf, second_shelf, first_share DESC, second_share DESC, links_inside DESC
LIMIT 15;
