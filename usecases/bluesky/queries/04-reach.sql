-- How many accounts are within one, two and three hops of an account?
-- Five accounts, from the most followed to one in the middle, read both ways:
-- 'followers' is who a post can reach when each hop passes it on, 'follows' is
-- whose posts can reach the account. The last rows start from all five at once.
WITH ranked AS (
  SELECT id, degree AS followers, row_number() OVER (ORDER BY degree DESC, id) AS place,
         count(*) OVER () AS everyone
  FROM degree(bsky, direction => 'in')),
picked AS (
  SELECT id, followers, CASE place WHEN 1 THEN '1 most followed'
           WHEN 1 + everyone / 1000 THEN '2 top 0.1%' WHEN 1 + everyone / 100 THEN '3 top 1%'
           WHEN 1 + everyone / 10 THEN '4 top 10%' ELSE '5 middle' END AS who
  FROM ranked
  WHERE place IN (1, 1 + everyone / 1000, 1 + everyone / 100, 1 + everyone / 10, everyone / 2)),
reached AS (
  SELECT 'followers' AS way, seed, distance
  FROM hop(bsky, seeds => (SELECT id FROM picked), steps => 3, direction => 'in')
  UNION ALL
  SELECT 'follows', seed, distance
  FROM hop(bsky, seeds => (SELECT id FROM picked), steps => 3, direction => 'out')
  UNION ALL
  SELECT 'followers', NULL, distance
  FROM hop(bsky, seeds => (SELECT id FROM picked), steps => 3, direction => 'in', per_seed => false))
SELECT coalesce(p.who, '6 all five together') AS who, r.way, p.followers,
       sum(CASE WHEN distance = 1 THEN 1 ELSE 0 END) AS within_1,
       sum(CASE WHEN distance <= 2 THEN 1 ELSE 0 END) AS within_2,
       count(*) AS within_3,
       round(1.0 * count(*) / (SELECT count(*) FROM accounts), 4) AS share_within_3
FROM reached r LEFT JOIN picked p ON p.id = r.seed
GROUP BY p.who, r.way, p.followers
ORDER BY 1, 2;
