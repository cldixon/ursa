-- Question: does walking the direct parents reach the same ultimate parent that
-- GLEIF records?
WITH held AS (
  SELECT src AS id FROM direct_parents UNION SELECT id FROM recorded_tops),
walked AS (SELECT id, count(*) AS tops FROM walked_tops GROUP BY id),
matched AS (
  SELECT DISTINCT w.id FROM walked_tops w JOIN recorded_tops r ON r.id = w.id AND r.root = w.root),
judged AS (
  SELECT h.id, CASE
      WHEN m.id IS NOT NULL THEN '1 same ultimate parent'
      WHEN w.id IS NOT NULL AND r.id IS NOT NULL THEN '2 different ultimate parent'
      WHEN w.id IS NOT NULL THEN '3 walk finds one, GLEIF records none'
      WHEN d.id IS NOT NULL THEN '4 walk never ends (a cycle)'
      ELSE '5 GLEIF records one, but no direct parent' END AS outcome
  FROM held h
  LEFT JOIN walked w ON w.id = h.id
  LEFT JOIN matched m ON m.id = h.id
  LEFT JOIN (SELECT DISTINCT id FROM recorded_tops) r ON r.id = h.id
  LEFT JOIN (SELECT DISTINCT src AS id FROM direct_parents) d ON d.id = h.id)
SELECT outcome, count(*) AS entities,
       count(*) FILTER (WHERE e.registration = 'LAPSED') AS with_a_lapsed_lei
FROM judged j JOIN entities e ON e.id = j.id
GROUP BY outcome
ORDER BY outcome;
