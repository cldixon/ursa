WITH RECURSIVE studied AS (
  SELECT k.src, k.dst, CAST(min(abs(a.class_year - b.class_year)) + 1 AS BIGINT) AS weight
  FROM knows k JOIN study_at a ON a.person_id = k.src JOIN study_at b ON b.person_id = k.dst AND b.organisation_id = a.organisation_id
  GROUP BY k.src, k.dst),
best(id, cost) USING KEY (id) AS (
  SELECT bi20_person, 0::BIGINT FROM params
  UNION
  SELECT t.dst, min(b.cost + t.weight) FROM best b JOIN studied t ON t.src = b.id
  LEFT JOIN recurring.best s ON s.id = t.dst WHERE s.id IS NULL OR s.cost > b.cost + t.weight
  GROUP BY t.dst),
ends AS (
  SELECT b.id, b.cost FROM best b WHERE b.id <> (SELECT bi20_person FROM params) AND b.id IN (
    SELECT w.person_id FROM work_at w JOIN organisation o ON o.id = w.organisation_id
    WHERE o.name = (SELECT bi20_company FROM params)))
SELECT id, cost AS weight FROM ends WHERE cost = (SELECT min(cost) FROM ends) ORDER BY id LIMIT 20;
