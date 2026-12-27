WITH RECURSIVE reach(id, hops) USING KEY (id) AS (
  SELECT bi10_person, 0 FROM params
  UNION
  SELECT k.dst, r.hops + 1 FROM reach r JOIN knows k ON k.src = r.id
  LEFT JOIN recurring.reach s ON s.id = k.dst WHERE s.id IS NULL AND r.hops < 4),
experts AS (
  SELECT p.id FROM reach r JOIN person p ON p.id = r.id JOIN place ci ON ci.id = p.city_id JOIN place co ON co.id = ci.part_of
  WHERE r.hops IN (3, 4) AND co.name = (SELECT bi10_country FROM params)),
picked AS (
  SELECT DISTINCT e.id, m.id AS message_id FROM experts e JOIN message m ON m.creator_id = e.id
  JOIN has_tag h ON h.message_id = m.id JOIN tag t ON t.id = h.tag_id JOIN tagclass c ON c.id = t.class_id
  WHERE c.name = (SELECT bi10_tag_class FROM params))
SELECT p.id, t.name AS tag, count(*) AS messages
FROM picked p JOIN has_tag h ON h.message_id = p.message_id JOIN tag t ON t.id = h.tag_id
GROUP BY p.id, t.name ORDER BY messages DESC, t.name, p.id LIMIT 100;
