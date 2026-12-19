-- Question: through which airports do the one-stop seats from New York to the
-- Bay Area connect?
-- The flow of 27-nyc-bay-seats with at most one stop (max_steps => 2), edge
-- by edge: a flow edge that leaves New York for an airport outside the Bay
-- Area is the first leg of a one-stop trip, so its flow, summed by the
-- airport it lands at, is the capacity that connects there, in seats a month.
-- The sample has no seats, so this returns no rows there.
WITH months AS (
  SELECT count(DISTINCT (year, month)) AS n FROM monthly_routes
), nyc AS (
  SELECT id FROM airports WHERE code IN ('JFK', 'LGA', 'EWR')
), bay AS (
  SELECT id FROM airports WHERE code IN ('SFO', 'OAK', 'SJC')
), legs AS (
  SELECT f.dst AS hub, f.flow
  FROM max_flow_edges(flights, source => (SELECT id FROM nyc), target => (SELECT id FROM bay),
                      capacity => seats, max_steps => 2) f
  WHERE f.src IN (SELECT id FROM nyc) AND f.dst NOT IN (SELECT id FROM bay)
)
SELECT a.code, a.city,
       CAST(round(sum(l.flow) / (SELECT n FROM months)) AS BIGINT) AS seats_a_month
FROM legs l
JOIN airports a ON a.id = l.hub
WHERE (SELECT n FROM months) > 0
GROUP BY a.code, a.city
ORDER BY seats_a_month DESC, a.code
LIMIT 10;
