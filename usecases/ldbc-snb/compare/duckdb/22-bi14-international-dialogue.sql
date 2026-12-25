WITH pairs AS (
  SELECT a.id AS p1, b.id AS p2, ca.id AS city_id, ca.name AS city
  FROM knows k JOIN person a ON a.id = k.src JOIN place ca ON ca.id = a.city_id JOIN place na ON na.id = ca.part_of
  JOIN person b ON b.id = k.dst JOIN place cb ON cb.id = b.city_id JOIN place nb ON nb.id = cb.part_of
  WHERE na.name = (SELECT bi14_country1 FROM params) AND nb.name = (SELECT bi14_country2 FROM params)),
replied AS (SELECT DISTINCT c.creator_id AS a, m.creator_id AS b FROM message c JOIN message m ON m.id = c.reply_of),
liked AS (SELECT DISTINCT l.person_id AS a, m.creator_id AS b FROM likes l JOIN message m ON m.id = l.message_id),
scored AS (
  SELECT *, CASE WHEN (p1, p2) IN (SELECT (a, b) FROM replied) THEN 4 ELSE 0 END
          + CASE WHEN (p2, p1) IN (SELECT (a, b) FROM replied) THEN 1 ELSE 0 END
          + CASE WHEN (p1, p2) IN (SELECT (a, b) FROM liked) THEN 10 ELSE 0 END
          + CASE WHEN (p2, p1) IN (SELECT (a, b) FROM liked) THEN 1 ELSE 0 END AS score
  FROM pairs)
SELECT p1, p2, city, score FROM scored
QUALIFY row_number() OVER (PARTITION BY city_id ORDER BY score DESC, p1, p2) = 1
ORDER BY score DESC, p1, p2 LIMIT 100;
