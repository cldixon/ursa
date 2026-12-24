WITH RECURSIVE reach(id, hops) USING KEY (id) AS (
  SELECT ic14_person1, 0 FROM params
  UNION
  SELECT k.dst, r.hops + 1 FROM reach r JOIN knows k ON k.src = r.id
  LEFT JOIN recurring.reach s ON s.id = k.dst WHERE s.id IS NULL),
-- Walk back from person 2, one level nearer person 1 at each step.
back(id, hops, path) AS (
  SELECT r.id, r.hops, [r.id] FROM reach r WHERE r.id = (SELECT ic14_person2 FROM params)
  UNION ALL
  SELECT r.id, r.hops, list_prepend(r.id, b.path) FROM back b JOIN knows k ON k.dst = b.id
  JOIN reach r ON r.id = k.src AND r.hops = b.hops - 1),
paths AS (SELECT path FROM back WHERE hops = 0),
steps AS (SELECT path, unnest(path[:-2]) AS a, unnest(path[2:]) AS b FROM paths),
talk AS (
  SELECT least(c.creator_id, m.creator_id) AS lo, greatest(c.creator_id, m.creator_id) AS hi,
         sum(CASE WHEN m.is_post THEN 1.0 ELSE 0.5 END) AS weight
  FROM message c JOIN message m ON m.id = c.reply_of GROUP BY ALL)
SELECT array_to_string(s.path, ';') AS people, CAST(coalesce(sum(t.weight), 0) AS DOUBLE) AS weight
FROM steps s LEFT JOIN talk t ON t.lo = least(s.a, s.b) AND t.hi = greatest(s.a, s.b)
GROUP BY s.path ORDER BY weight DESC, people;
