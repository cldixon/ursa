WITH circle AS (
  SELECT dst AS id FROM knows WHERE src = (SELECT ic11_person FROM params)
  UNION
  SELECT b.dst FROM knows a JOIN knows b ON b.src = a.dst
  WHERE a.src = (SELECT ic11_person FROM params) AND b.dst <> a.src)
SELECT p.id, p.first_name, p.last_name, o.name AS company, w.work_from
FROM circle c JOIN person p ON p.id = c.id JOIN work_at w ON w.person_id = p.id
JOIN organisation o ON o.id = w.organisation_id JOIN place pl ON pl.id = o.place_id
WHERE pl.name = (SELECT ic11_country FROM params) AND w.work_from < (SELECT ic11_before_year FROM params)
ORDER BY w.work_from, p.id, o.name DESC LIMIT 10;
