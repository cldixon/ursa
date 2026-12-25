WITH circle AS (
  SELECT dst AS id FROM knows WHERE src = (SELECT ic5_person FROM params)
  UNION
  SELECT b.dst FROM knows a JOIN knows b ON b.src = a.dst
  WHERE a.src = (SELECT ic5_person FROM params) AND b.dst <> a.src)
SELECT f.id AS forum_id, f.title, count(m.id) AS posts
FROM circle c JOIN has_member h ON h.person_id = c.id AND h.joined > (SELECT ic5_min_date FROM params)
JOIN forum f ON f.id = h.forum_id
LEFT JOIN message m ON m.creator_id = c.id AND m.forum_id = f.id
GROUP BY f.id, f.title ORDER BY posts DESC, f.id LIMIT 20;
