WITH circle AS (
  SELECT dst AS id FROM knows WHERE src = (SELECT ic3_person FROM params)
  UNION
  SELECT b.dst FROM knows a JOIN knows b ON b.src = a.dst
  WHERE a.src = (SELECT ic3_person FROM params) AND b.dst <> a.src),
sent AS (
  SELECT m.creator_id AS id, pl.name AS country, count(*) AS n
  FROM message m JOIN place pl ON pl.id = m.country_id
  WHERE m.created >= (SELECT ic3_start FROM params) AND m.created < (SELECT ic3_end FROM params)
  GROUP BY m.creator_id, pl.name)
SELECT p.id, p.first_name, p.last_name, x.n AS x_count, y.n AS y_count, x.n + y.n AS total
FROM circle c JOIN person p ON p.id = c.id JOIN place ci ON ci.id = p.city_id JOIN place co ON co.id = ci.part_of
JOIN sent x ON x.id = p.id AND x.country = (SELECT ic3_country_x FROM params)
JOIN sent y ON y.id = p.id AND y.country = (SELECT ic3_country_y FROM params)
WHERE co.name NOT IN ((SELECT ic3_country_x FROM params), (SELECT ic3_country_y FROM params))
ORDER BY total DESC, p.id LIMIT 20;
