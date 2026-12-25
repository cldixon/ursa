WITH RECURSIVE trust AS (
  SELECT k.src, k.dst, CAST(greatest(round(40 - sqrt(t.replies)), 1) AS BIGINT) AS weight
  FROM knows k JOIN (
    SELECT least(c.creator_id, m.creator_id) AS lo, greatest(c.creator_id, m.creator_id) AS hi, count(*) AS replies
    FROM message c JOIN message m ON m.id = c.reply_of GROUP BY ALL) t
    ON t.lo = least(k.src, k.dst) AND t.hi = greatest(k.src, k.dst)),
best(root, id, cost) USING KEY (root, id) AS (
  SELECT p.id, p.id, 0::BIGINT FROM person p WHERE p.city_id = (SELECT bi19_city1 FROM params)
  UNION
  SELECT b.root, t.dst, min(b.cost + t.weight) FROM best b JOIN trust t ON t.src = b.id
  LEFT JOIN recurring.best s ON s.root = b.root AND s.id = t.dst WHERE s.id IS NULL OR s.cost > b.cost + t.weight
  GROUP BY b.root, t.dst),
ends AS (SELECT b.root, b.id, b.cost FROM best b JOIN person p ON p.id = b.id WHERE p.city_id = (SELECT bi19_city2 FROM params))
SELECT root AS person1, id AS person2, cost AS weight FROM ends
WHERE cost = (SELECT min(cost) FROM ends) ORDER BY 1, 2;
