-- Who sits between groups that do not otherwise talk, and is it the same people as plain betweenness?
-- Low constraint is a broker: the ten lowest, with their rank by each other measure.
WITH a AS (
  SELECT * FROM algorithms(office, "constraint"(), effective_size(),
                           links => degree(direction => 'both'), betweenness())
), n AS (
  SELECT l.id, count(DISTINCT p.department) AS departments
  FROM (SELECT src AS id, dst AS other FROM links UNION SELECT dst, src FROM links) l
  JOIN people p ON p.id = l.other GROUP BY l.id
), r AS (
  SELECT *, rank() OVER (ORDER BY "constraint", id) AS place,
         rank() OVER (ORDER BY betweenness DESC) AS betweenness_rank,
         rank() OVER (ORDER BY links DESC) AS links_rank
  FROM a WHERE "constraint" IS NOT NULL
)
SELECT place, r.id, round("constraint", 4) AS "constraint", round(effective_size, 1) AS effective_size,
       round(efficiency, 3) AS efficiency, links, departments, round(betweenness, 0) AS betweenness,
       betweenness_rank, links_rank
FROM r JOIN n ON n.id = r.id
WHERE place <= 10
ORDER BY place;
