-- Question: which products link two communities, and would make a bundle?
-- Betweenness over the shortest paths among 400 products spread through the
-- catalogue (one search each, so it scales), kept to products on the cut: at
-- least three links into one other community. An estimate: rank_again is the
-- product's rank when another 400 are drawn. bundle_with is the most
-- linked-to product on the other side among those the bridge touches.
WITH member AS (
  SELECT id, theme AS community FROM themes
), spread AS (
  SELECT id, row_number() OVER (ORDER BY (id * 7919) % 1000003, id) AS place
  FROM products WHERE id IN (SELECT src FROM also_bought)
), touch AS (
  SELECT src AS id, dst AS other FROM also_bought UNION SELECT dst, src FROM also_bought
), across AS (
  SELECT t.id, a.community, b.community AS other_community, count(*) AS links,
         row_number() OVER (PARTITION BY t.id ORDER BY count(*) DESC, b.community) AS r
  FROM touch t JOIN member a ON a.id = t.id JOIN member b ON b.id = t.other
  WHERE a.community <> b.community
  GROUP BY t.id, a.community, b.community
), again AS (
  SELECT b.id, row_number() OVER (ORDER BY b.betweenness_subset DESC, b.id) AS rank_again
  FROM betweenness_subset(store, source => (SELECT id FROM spread WHERE place BETWEEN 401 AND 800),
                          target => (SELECT id FROM spread WHERE place BETWEEN 401 AND 800),
                          direction => 'both') b
  JOIN across x ON x.id = b.id AND x.r = 1 AND x.links >= 3
), top AS (
  SELECT b.id, b.betweenness_subset AS between_score, x.links, x.other_community
  FROM betweenness_subset(store, source => (SELECT id FROM spread WHERE place <= 400),
                          target => (SELECT id FROM spread WHERE place <= 400),
                          direction => 'both') b
  JOIN across x ON x.id = b.id AND x.r = 1 AND x.links >= 3
  ORDER BY b.betweenness_subset DESC, b.id LIMIT 10
), partner AS (
  SELECT t.id, m.id AS other,
         row_number() OVER (PARTITION BY t.id ORDER BY d.degree DESC, m.id) AS r
  FROM top t JOIN touch e ON e.id = t.id
  JOIN member m ON m.id = e.other AND m.community = t.other_community
  JOIN degree(store, direction => 'in') d ON d.id = m.id
)
SELECT t.id, p.title, p.category, round(t.between_score, 1) AS betweenness, g.rank_again,
       t.links AS links_across, q.title AS bundle_with, q.category AS other_shelf
FROM top t
JOIN products p ON p.id = t.id
JOIN again g ON g.id = t.id
JOIN partner x ON x.id = t.id AND x.r = 1
JOIN products q ON q.id = x.other
ORDER BY t.between_score DESC, t.id;
