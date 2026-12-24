-- BI20: which past or present employee of a company is easiest to reach through friends who studied together?
WITH ends AS (
  SELECT DISTINCT w.id, CAST(d.distance AS BIGINT) AS weight
  FROM distances(classmates, source => (SELECT bi20_person FROM params), weight => weight, direction => 'out') d
  JOIN GRAPH_TABLE (snb
    MATCH (b:person)-[:work_at]->(o:organisation) COLUMNS (b.id, o.name AS company)) w ON w.id = d.id
  WHERE w.company = (SELECT bi20_company FROM params) AND w.id <> (SELECT bi20_person FROM params)
)
SELECT id, weight FROM ends WHERE weight = (SELECT min(weight) FROM ends) ORDER BY id LIMIT 20;
