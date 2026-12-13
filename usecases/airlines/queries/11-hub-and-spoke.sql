-- Question: which airlines run hub-and-spoke networks, and which fly point to point?
-- For the fifteen airlines with the most routes: their airports, their
-- busiest airport, and the share of their routes that touch it. A high share
-- is a hub-and-spoke carrier; a low one flies point to point.
-- Plain SQL over the edge table: `operated_by` lists the airlines that fly
-- each route themselves (codeshares left out: KLM sells 830 routes in this
-- data, and flies 210 of them).
WITH flown AS (
  SELECT r.src, r.dst, unnest(string_to_array(r.operated_by, ' ')) AS airline
  FROM routes r WHERE r.operators > 0
), ends AS (
  SELECT airline, src AS id FROM flown UNION ALL SELECT airline, dst FROM flown
), per_airport AS (
  SELECT airline, id, count(*) AS n,
         row_number() OVER (PARTITION BY airline ORDER BY count(*) DESC, id) AS r
  FROM ends GROUP BY airline, id
), totals AS (
  SELECT airline, count(*) AS routes FROM flown GROUP BY airline
)
SELECT t.airline, t.routes,
       (SELECT count(*) FROM per_airport p2 WHERE p2.airline = t.airline) AS airports,
       a.code AS busiest, round(p.n * 1.0 / t.routes, 3) AS share_at_busiest
FROM totals t
JOIN per_airport p ON p.airline = t.airline AND p.r = 1
JOIN airports a ON a.id = p.id
ORDER BY t.routes DESC, t.airline
LIMIT 15;
