-- Question: which communities cross the store's shelves?
-- Communities (the themes view) of at least 20 products where no shelf holds three
-- quarters of them: the two largest shelves in each, and how many of the
-- community's links stay inside it. These are themes the store splits up.
-- crossing: how many such communities there are in all, of the of_all with at
-- least 20 products. best_known: the member most product pages list.
WITH member AS (
  SELECT l.id, l.theme AS community, p.category
  FROM themes l JOIN products p ON p.id = l.id
  WHERE p.category IS NOT NULL
), shelf AS (
  SELECT community, category, count(*) AS n,
         sum(count(*)) OVER (PARTITION BY community) AS size,
         row_number() OVER (PARTITION BY community ORDER BY count(*) DESC, category) AS r
  FROM member GROUP BY community, category
), known AS (
  SELECT m.community, p.title,
         row_number() OVER (PARTITION BY m.community ORDER BY d.degree DESC, m.id) AS r
  FROM member m JOIN products p ON p.id = m.id
  JOIN degree(store, direction => 'in') d ON d.id = m.id
), stats AS (
  SELECT * FROM community_stats(store, communities => (SELECT id, theme FROM themes))
)
SELECT a.size AS products,
       a.category AS first_shelf, round(CAST(a.n AS DOUBLE) / a.size, 3) AS first_share,
       b.category AS second_shelf, round(CAST(b.n AS DOUBLE) / b.size, 3) AS second_share,
       round(s.internal_weight / (s.internal_weight + s.cut_weight), 3) AS links_inside,
       k.title AS best_known,
       count(*) OVER () AS crossing,
       (SELECT count(*) FROM shelf WHERE r = 1 AND size >= 20) AS of_all
FROM shelf a
JOIN shelf b ON b.community = a.community AND b.r = 2
JOIN stats s ON s.community = a.community
JOIN known k ON k.community = a.community AND k.r = 1
WHERE a.r = 1 AND a.size >= 20 AND a.n < 0.75 * a.size
ORDER BY products DESC, first_shelf, second_shelf, first_share DESC, second_share DESC, links_inside DESC, best_known
LIMIT 15;
