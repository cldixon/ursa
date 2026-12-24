WITH circle AS (
  SELECT dst AS id FROM knows WHERE src = (SELECT ic6_person FROM params)
  UNION
  SELECT b.dst FROM knows a JOIN knows b ON b.src = a.dst
  WHERE a.src = (SELECT ic6_person FROM params) AND b.dst <> a.src)
SELECT t.name, count(*) AS posts
FROM circle c JOIN message m ON m.creator_id = c.id AND m.is_post
JOIN has_tag h ON h.message_id = m.id JOIN tag t ON t.id = h.tag_id
WHERE t.name <> (SELECT ic6_tag FROM params)
  AND EXISTS (SELECT 1 FROM has_tag g JOIN tag u ON u.id = g.tag_id
              WHERE g.message_id = m.id AND u.name = (SELECT ic6_tag FROM params))
GROUP BY t.name ORDER BY posts DESC, t.name LIMIT 10;
