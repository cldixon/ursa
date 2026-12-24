WITH RECURSIVE trust AS (
  SELECT k.src, k.dst, CAST(greatest(round(40 - sqrt(t.replies)), 1) AS BIGINT) AS weight
  FROM knows k JOIN (
    SELECT least(c.creator_id, m.creator_id) AS lo, greatest(c.creator_id, m.creator_id) AS hi, count(*) AS replies
    FROM message c JOIN message m ON m.id = c.reply_of GROUP BY ALL) t
    ON t.lo = least(k.src, k.dst) AND t.hi = greatest(k.src, k.dst)),
best(id, cost, path) USING KEY (id) AS (
  SELECT ic14_person1, 0::BIGINT, [ic14_person1] FROM params
  UNION
  SELECT id, min(cost), arg_min(path, cost) FROM (
    SELECT t.dst AS id, b.cost + t.weight AS cost, list_append(b.path, t.dst) AS path
    FROM best b JOIN trust t ON t.src = b.id
    LEFT JOIN recurring.best s ON s.id = t.dst WHERE s.id IS NULL OR s.cost > b.cost + t.weight)
  GROUP BY id)
SELECT array_to_string(path, ';') AS people, cost FROM best WHERE id = (SELECT ic14_person2 FROM params);
