-- Question: how does the network change month by month, and does its top
-- airport?
-- One row per month: airports with a route, routes, passengers, and the
-- airport with the highest passenger-weighted PageRank on that month's graph
-- (a LATERAL call per month; see monthly in setup.sql). T-100 only: no rows
-- in the sample.
WITH months AS (
  SELECT DISTINCT year, month FROM monthly_routes
), ranks AS (
  SELECT m.year, m.month, p.id, p.pagerank,
         row_number() OVER (PARTITION BY m.year, m.month ORDER BY p.pagerank DESC, p.id) AS r
  FROM months m,
       LATERAL pagerank(
         monthly,
         weight => CASE WHEN year = m.year AND month = m.month THEN passengers ELSE 0 END,
         exclude => (SELECT id FROM airports
                     WHERE id NOT IN (SELECT src FROM monthly_routes x WHERE x.year = m.year AND x.month = m.month)
                       AND id NOT IN (SELECT dst FROM monthly_routes x WHERE x.year = m.year AND x.month = m.month)),
         max_iter => 1000, tol => 1e-12) p
), sizes AS (
  SELECT year, month, count(*) AS routes, sum(passengers) AS passengers,
         count(DISTINCT src) AS origins
  FROM monthly_routes GROUP BY year, month
)
SELECT s.year, s.month, s.origins AS airports, s.routes, s.passengers,
       string_agg(a.code, ' ' ORDER BY r.r) AS top5
FROM sizes s
JOIN ranks r ON r.year = s.year AND r.month = s.month AND r.r <= 5
JOIN airports a ON a.id = r.id
GROUP BY s.year, s.month, s.origins, s.routes, s.passengers
ORDER BY s.year, s.month;
