-- Question: from one year to the next, how many routes appeared and how many
-- disappeared?
-- The months of the latest year that the year before has too (July to
-- September on the 15 published months), compared route by route. A route
-- is an airport pair and direction with passengers in those months.
WITH latest AS (
  SELECT max(year) AS y FROM monthly_routes
), months AS (
  SELECT DISTINCT month FROM monthly_routes
  WHERE year = (SELECT y FROM latest)
    AND month IN (SELECT month FROM monthly_routes WHERE year = (SELECT y FROM latest) - 1)
), before AS (
  SELECT src, dst, sum(passengers) AS passengers FROM monthly_routes
  WHERE year = (SELECT y FROM latest) - 1 AND month IN (SELECT month FROM months)
  GROUP BY src, dst
), after AS (
  SELECT src, dst, sum(passengers) AS passengers FROM monthly_routes
  WHERE year = (SELECT y FROM latest) AND month IN (SELECT month FROM months)
  GROUP BY src, dst
)
SELECT (SELECT string_agg(CAST(month AS VARCHAR), ' ' ORDER BY month) FROM months) AS months,
       (SELECT count(*) FROM before) AS routes_before,
       (SELECT count(*) FROM after) AS routes_after,
       (SELECT count(*) FROM after WHERE (src, dst) NOT IN (SELECT src, dst FROM before)) AS appeared,
       (SELECT count(*) FROM before WHERE (src, dst) NOT IN (SELECT src, dst FROM after)) AS disappeared,
       (SELECT CAST(sum(passengers) AS BIGINT) FROM before) AS passengers_before,
       (SELECT CAST(sum(passengers) AS BIGINT) FROM after) AS passengers_after;
