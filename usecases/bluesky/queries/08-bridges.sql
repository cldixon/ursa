-- Which accounts tie the communities together?
-- The score counts shortest paths along follows from 400 accounts, drawn by a
-- fixed hash, to every other: an estimate of betweenness. A bridge here also has at
-- least a fifth of its ties outside its own community. `constraint_rank` is
-- its place by Burt's constraint among accounts with 20 neighbours or more,
-- where 1 is the account whose neighbours are least tied to each other.
WITH home AS (
  SELECT id, community FROM communities_now),
drawn AS (
  SELECT id, row_number() OVER (ORDER BY (id * 7919 + 13) % 1000003, id) AS r FROM accounts),
ties AS (
  SELECT src AS id, dst AS other FROM follows UNION ALL SELECT dst, src FROM follows),
sides AS (
  SELECT t.id, h.community, o.community AS other, count(*) AS n,
         sum(count(*)) OVER (PARTITION BY t.id) AS all_ties
  FROM ties t JOIN home h ON h.id = t.id JOIN home o ON o.id = t.other
  GROUP BY t.id, h.community, o.community),
away AS (
  SELECT id, community, max(all_ties) AS ties, sum(n) AS outside,
         arg_max(other, n * 1000 - other) AS most_ties_with
  FROM sides WHERE other <> community GROUP BY id, community),
holes AS (
  SELECT c.id, row_number() OVER (ORDER BY c."constraint", c.id) AS place
  FROM "constraint"(bsky) c JOIN effective_size(bsky) e ON e.id = c.id
  WHERE e.effective_size / nullif(e.efficiency, 0) >= 20)
SELECT a.id, a.community, a.most_ties_with, a.ties,
       round(1.0 * a.outside / a.ties, 3) AS share_outside,
       round(b.betweenness_subset, 1) AS paths, h.place AS constraint_rank
FROM betweenness_subset(bsky,
       source => (SELECT id FROM drawn WHERE r <= 400),
       target => (SELECT id FROM accounts)) b
JOIN away a ON a.id = b.id
LEFT JOIN holes h ON h.id = b.id
WHERE a.ties >= 20 AND a.outside * 5 >= a.ties
ORDER BY b.betweenness_subset DESC, a.id
LIMIT 10;
