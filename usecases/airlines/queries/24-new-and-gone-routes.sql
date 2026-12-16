-- Question: which were the busiest routes that appeared, and that
-- disappeared, from one year to the next?
-- The same months as 23-year-over-year; the five busiest each way, counting
-- an airport pair once (both directions summed). With PBI and DJT one
-- airport (code_changes.csv), Palm Beach's renamed routes are not "new".
WITH latest AS (
  SELECT max(year) AS y FROM monthly_routes
), months AS (
  SELECT DISTINCT month FROM monthly_routes
  WHERE year = (SELECT y FROM latest)
    AND month IN (SELECT month FROM monthly_routes WHERE year = (SELECT y FROM latest) - 1)
), pairs AS (
  SELECT least(src, dst) AS a, greatest(src, dst) AS b, year, sum(passengers) AS passengers
  FROM monthly_routes
  WHERE year >= (SELECT y FROM latest) - 1 AND month IN (SELECT month FROM months)
  GROUP BY 1, 2, 3
), y AS (
  SELECT a, b,
         sum(CASE WHEN year = (SELECT y FROM latest) - 1 THEN passengers ELSE 0 END) AS before,
         sum(CASE WHEN year = (SELECT y FROM latest) THEN passengers ELSE 0 END) AS after
  FROM pairs GROUP BY a, b
), ranked AS (
  SELECT CASE WHEN before = 0 THEN 'appeared' ELSE 'disappeared' END AS change, a, b,
         CAST(before + after AS BIGINT) AS passengers,
         row_number() OVER (PARTITION BY before = 0 ORDER BY before + after DESC, a, b) AS r
  FROM y WHERE before = 0 OR after = 0
)
SELECT r.change, x.code AS airport_a, z.code AS airport_b, r.passengers
FROM ranked r JOIN airports x ON x.id = r.a JOIN airports z ON z.id = r.b
WHERE r.r <= 5
ORDER BY r.change, r.passengers DESC, airport_a, airport_b;
