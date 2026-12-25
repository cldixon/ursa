-- BI19: which two residents of two cities are closest, where a friendship costs less the more they reply to each other?
WITH ends AS (
  SELECT p.id AS person1, d.id AS person2, CAST(d.distance AS BIGINT) AS weight
  FROM (SELECT id FROM person WHERE city_id = (SELECT bi19_city1 FROM params)) p,
       LATERAL distances(trust, source => p.id, weight => weight, direction => 'out') d
  WHERE d.id IN (SELECT id FROM person WHERE city_id = (SELECT bi19_city2 FROM params))
)
SELECT * FROM ends WHERE weight = (SELECT min(weight) FROM ends) ORDER BY person1, person2;
