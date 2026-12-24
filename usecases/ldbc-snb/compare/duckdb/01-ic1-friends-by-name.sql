WITH near AS (
  SELECT k.dst AS id, 1 AS distance FROM knows k WHERE k.src = (SELECT ic1_person FROM params)
  UNION ALL
  SELECT b.dst, 2 FROM knows a JOIN knows b ON b.src = a.dst WHERE a.src = (SELECT ic1_person FROM params)
  UNION ALL
  SELECT c.dst, 3 FROM knows a JOIN knows b ON b.src = a.dst JOIN knows c ON c.src = b.dst
  WHERE a.src = (SELECT ic1_person FROM params)
), found AS (
  SELECT n.id, min(n.distance) AS distance FROM near n JOIN person p ON p.id = n.id
  WHERE p.first_name = (SELECT ic1_first_name FROM params) AND p.id <> (SELECT ic1_person FROM params)
  GROUP BY n.id)
SELECT p.id, p.last_name, f.distance, p.birthday, p.created, p.gender, p.browser, p.ip, p.emails, p.languages,
       c.name AS city,
       (SELECT string_agg(o.name || '|' || s.class_year || '|' || pl.name, ';' ORDER BY o.name, s.class_year)
        FROM study_at s JOIN organisation o ON o.id = s.organisation_id JOIN place pl ON pl.id = o.place_id
        WHERE s.person_id = p.id) AS universities,
       (SELECT string_agg(o.name || '|' || w.work_from || '|' || pl.name, ';' ORDER BY o.name, w.work_from)
        FROM work_at w JOIN organisation o ON o.id = w.organisation_id JOIN place pl ON pl.id = o.place_id
        WHERE w.person_id = p.id) AS companies
FROM found f JOIN person p ON p.id = f.id JOIN place c ON c.id = p.city_id
ORDER BY f.distance, p.last_name, p.id LIMIT 20;
