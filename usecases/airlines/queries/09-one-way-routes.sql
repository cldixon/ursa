-- Question: how many routes run one way only, and where?
-- A route A to B with no route B to A. Some are real (triangle routings,
-- seasonal legs); many are gaps in the data. Either way they change what a
-- directed algorithm sees, so it is worth knowing before trusting one.
-- The first row is the whole network; then the ten airports with the most.
WITH one_way AS (
  SELECT r.src, r.dst FROM routes r
  WHERE NOT EXISTS (SELECT 1 FROM routes b WHERE b.src = r.dst AND b.dst = r.src)
), per_airport AS (
  SELECT id, count(*) AS one_way_routes FROM (
    SELECT src AS id FROM one_way UNION ALL SELECT dst FROM one_way)
  GROUP BY id
)
SELECT '(all)' AS code, '' AS city,
       (SELECT count(*) FROM one_way) AS one_way_routes,
       (SELECT count(*) FROM routes) AS routes
UNION ALL
SELECT * FROM (
  SELECT a.code, a.city, p.one_way_routes, d.degree AS routes
  FROM per_airport p
  JOIN airports a USING (id)
  JOIN degree(flights, direction => 'both') d USING (id)
  ORDER BY p.one_way_routes DESC, a.code LIMIT 10);
