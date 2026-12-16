-- Question: which hub closures would cut off the towns whose air service the
-- federal government pays for?
-- Essential Air Service communities (eas.csv) joined to the towns each
-- single airport closure strands: every articulation point is closed in turn
-- (LATERAL), and a town counts when it is in the main network with every
-- airport open and outside it after. Each row is a hub: the EAS towns it
-- strands, their annual subsidy, and the passengers boarding there.
WITH weights AS (
  SELECT src AS id, sum(passengers) AS passengers FROM routes GROUP BY src
), hubs AS (
  SELECT id AS hub FROM articulation_points(flights) WHERE articulation_point
), before AS (
  SELECT id, connected_components AS c FROM connected_components(flights)
), main_before AS (
  SELECT c FROM before GROUP BY c ORDER BY count(*) DESC LIMIT 1
), after AS (
  SELECT h.hub, c.id, c.connected_components AS c
  FROM hubs h, LATERAL connected_components(flights, exclude => h.hub) c
), sizes AS (
  SELECT hub, c, count(*) AS n FROM after GROUP BY hub, c
), main_after AS (
  SELECT hub, c FROM (
    SELECT hub, c, row_number() OVER (PARTITION BY hub ORDER BY n DESC, c) AS rn FROM sizes)
  WHERE rn = 1
), stranded AS (
  SELECT x.hub, x.id
  FROM after x
  JOIN main_after m ON m.hub = x.hub AND x.c <> m.c
  JOIN before b ON b.id = x.id AND b.c = (SELECT c FROM main_before)
)
SELECT h.code AS hub, count(*) AS eas_towns,
       CAST(sum(e.annual_subsidy_usd) AS BIGINT) AS annual_subsidy_usd,
       CAST(sum(w.passengers) AS BIGINT) AS passengers,
       string_agg(t.code, ' ' ORDER BY t.code) AS towns
FROM stranded s
JOIN airports h ON h.id = s.hub
JOIN airports t ON t.id = s.id
JOIN eas e ON e.code = t.code
LEFT JOIN weights w ON w.id = s.id
GROUP BY h.code
ORDER BY eas_towns DESC, annual_subsidy_usd DESC, hub
LIMIT 10;
