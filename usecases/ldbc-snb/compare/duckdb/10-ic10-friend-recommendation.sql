WITH friends AS (SELECT dst AS id FROM knows WHERE src = (SELECT ic10_person FROM params)),
foaf AS (
  SELECT DISTINCT k.dst AS id FROM knows k JOIN friends f ON f.id = k.src
  WHERE k.dst <> (SELECT ic10_person FROM params) AND k.dst NOT IN (SELECT id FROM friends)),
interests AS (SELECT tag_id FROM has_interest WHERE person_id = (SELECT ic10_person FROM params)),
posts AS (
  SELECT m.creator_id AS id, count(*) AS total,
         count(*) FILTER (WHERE EXISTS (SELECT 1 FROM has_tag h JOIN interests i ON i.tag_id = h.tag_id
                                        WHERE h.message_id = m.id)) AS common
  FROM message m WHERE m.is_post GROUP BY m.creator_id)
SELECT p.id, p.first_name, p.last_name, coalesce(2 * s.common - s.total, 0) AS score, p.gender, ci.name AS city
FROM foaf f JOIN person p ON p.id = f.id JOIN place ci ON ci.id = p.city_id LEFT JOIN posts s ON s.id = p.id
WHERE (month(p.birthday) = (SELECT ic10_month FROM params) AND day(p.birthday) >= 21)
   OR (month(p.birthday) = (SELECT ic10_month % 12 + 1 FROM params) AND day(p.birthday) < 22)
ORDER BY score DESC, p.id LIMIT 10;
