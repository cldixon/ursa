-- Question: how many seats a month can fly from New York to the Bay Area,
-- nonstop, with one stop, and with any number of stops?
-- Max flow from New York's three airports (JFK, LaGuardia, Newark) to the Bay
-- Area's three (San Francisco, Oakland, San Jose), each route's capacity its
-- seats over the window, divided by the months in the window to give seats a
-- month. max_steps => 1 counts nonstop flights only, 2 adds one-stop
-- itineraries. The sample has no seats, so this returns no rows there.
WITH months AS (
  SELECT count(DISTINCT (year, month)) AS n FROM monthly_routes
), nyc AS (
  SELECT id FROM airports WHERE code IN ('JFK', 'LGA', 'EWR')
), bay AS (
  SELECT id FROM airports WHERE code IN ('SFO', 'OAK', 'SJC')
), flows AS (
  SELECT 1 AS k, 'nonstop' AS trip, max_flow
  FROM max_flow(flights, source => (SELECT id FROM nyc), target => (SELECT id FROM bay),
                capacity => seats, max_steps => 1)
  UNION ALL
  SELECT 2, 'at most one stop', max_flow
  FROM max_flow(flights, source => (SELECT id FROM nyc), target => (SELECT id FROM bay),
                capacity => seats, max_steps => 2)
  UNION ALL
  SELECT 3, 'any number of stops', max_flow
  FROM max_flow(flights, source => (SELECT id FROM nyc), target => (SELECT id FROM bay),
                capacity => seats)
)
SELECT trip, CAST(round(max_flow / (SELECT n FROM months)) AS BIGINT) AS seats_a_month
FROM flows
WHERE (SELECT n FROM months) > 0
ORDER BY k;
