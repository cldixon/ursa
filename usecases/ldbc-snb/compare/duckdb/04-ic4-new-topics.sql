WITH tagged AS (
  SELECT t.name, m.created FROM knows k JOIN message m ON m.creator_id = k.dst AND m.is_post
  JOIN has_tag h ON h.message_id = m.id JOIN tag t ON t.id = h.tag_id
  WHERE k.src = (SELECT ic4_person FROM params))
SELECT name, count(*) AS posts FROM tagged
WHERE created >= (SELECT ic4_start FROM params) AND created < (SELECT ic4_end FROM params)
  AND name NOT IN (SELECT name FROM tagged WHERE created < (SELECT ic4_start FROM params))
GROUP BY name ORDER BY posts DESC, name LIMIT 10;
