-- Question: for the five closures that strand the most passengers, which
-- towns are cut off?
-- Each closure is one connected_components call with the hub left out, run
-- once per hub by LATERAL. A town is stranded when it is in the main network
-- (the largest component) with every airport open and outside it after.
WITH weights AS (
  SELECT src AS id, sum(passengers) AS passengers FROM routes GROUP BY src
), hubs AS (
  SELECT id AS hub
  FROM articulation_points(flights, values => (SELECT id, passengers FROM weights))
  WHERE articulation_point
  ORDER BY stranded_weight DESC NULLS LAST, stranded DESC, id
  LIMIT 5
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
)
SELECT h.code AS hub, count(*) AS towns,
       CAST(sum(w.passengers) AS BIGINT) AS passengers,
       string_agg(t.code, ' ' ORDER BY t.code) AS stranded
FROM after x
JOIN main_after m ON m.hub = x.hub AND x.c <> m.c
JOIN before b ON b.id = x.id AND b.c = (SELECT c FROM main_before)
JOIN airports h ON h.id = x.hub
JOIN airports t ON t.id = x.id
LEFT JOIN weights w ON w.id = x.id
GROUP BY h.code
ORDER BY passengers DESC NULLS LAST, towns DESC, hub;
