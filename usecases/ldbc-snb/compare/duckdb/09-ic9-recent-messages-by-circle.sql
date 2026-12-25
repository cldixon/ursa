WITH circle AS (
  SELECT dst AS id FROM knows WHERE src = (SELECT ic9_person FROM params)
  UNION
  SELECT b.dst FROM knows a JOIN knows b ON b.src = a.dst
  WHERE a.src = (SELECT ic9_person FROM params) AND b.dst <> a.src)
SELECT p.id, p.first_name, p.last_name, m.id AS message_id, coalesce(m.image_file, m.content) AS content, m.created
FROM circle c JOIN person p ON p.id = c.id JOIN message m ON m.creator_id = p.id
WHERE m.created < (SELECT ic9_max_date FROM params)
ORDER BY m.created DESC, m.id LIMIT 20;
