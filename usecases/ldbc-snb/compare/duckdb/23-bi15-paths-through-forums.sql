WITH RECURSIVE thread AS (
  SELECT id, id AS root_id, forum_id FROM message WHERE is_post
  UNION ALL
  SELECT m.id, t.root_id, t.forum_id FROM message m JOIN thread t ON m.reply_of = t.id),
opened AS (SELECT id FROM forum WHERE created BETWEEN (SELECT bi15_start FROM params) AND (SELECT bi15_end FROM params)),
talk AS (
  SELECT least(c.creator_id, m.creator_id) AS lo, greatest(c.creator_id, m.creator_id) AS hi,
         sum(CASE WHEN m.is_post THEN 1.0 ELSE 0.5 END) AS score
  FROM message c JOIN message m ON m.id = c.reply_of JOIN thread t ON t.id = c.id
  WHERE t.forum_id IN (SELECT id FROM opened) GROUP BY ALL),
edges AS (
  SELECT k.src, k.dst, CAST(1.0 / (1.0 + coalesce(t.score, 0)) AS DOUBLE) AS weight
  FROM knows k LEFT JOIN talk t ON t.lo = least(k.src, k.dst) AND t.hi = greatest(k.src, k.dst)),
best(id, cost) USING KEY (id) AS (
  SELECT bi15_person1, 0::DOUBLE FROM params
  UNION
  SELECT e.dst, min(b.cost + e.weight) FROM best b JOIN edges e ON e.src = b.id
  LEFT JOIN recurring.best s ON s.id = e.dst WHERE s.id IS NULL OR s.cost > b.cost + e.weight + 1e-12
  GROUP BY e.dst)
SELECT coalesce((SELECT cost FROM best WHERE id = (SELECT bi15_person2 FROM params)), -1) AS weight;
