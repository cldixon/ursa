-- Question: which airports rise and fall with the seasons?
-- Each month's passenger-weighted PageRank (as 20-monthly-network), ranked.
-- Among airports with a route in every month, 100,000 passengers or more
-- boarding over the window, and a place in the top 60 at least once, the
-- widest gaps between their best and worst month. (A seaplane base can top a
-- small Alaskan component's PageRank for a month; the passenger floor keeps
-- those out.)
WITH months AS (
  SELECT DISTINCT year, month FROM monthly_routes
), ranks AS (
  SELECT m.year, m.month, p.id,
         rank() OVER (PARTITION BY m.year, m.month ORDER BY p.pagerank DESC) AS r
  FROM months m,
       LATERAL pagerank(
         monthly,
         weight => CASE WHEN year = m.year AND month = m.month THEN passengers ELSE 0 END,
         exclude => (SELECT id FROM airports
                     WHERE id NOT IN (SELECT src FROM monthly_routes x WHERE x.year = m.year AND x.month = m.month)
                       AND id NOT IN (SELECT dst FROM monthly_routes x WHERE x.year = m.year AND x.month = m.month)),
         max_iter => 1000, tol => 1e-12) p
), span AS (
  SELECT id, min(r) AS best, max(r) AS worst, count(*) AS months FROM ranks GROUP BY id
), swing AS (
  -- The first month at the best rank and the first at the worst, so ties
  -- give the same answer every run.
  SELECT s.id, s.best, s.worst, s.months,
         min(CASE WHEN k.r = s.best THEN k.year * 100 + k.month END) AS best_month,
         min(CASE WHEN k.r = s.worst THEN k.year * 100 + k.month END) AS worst_month
  FROM span s JOIN ranks k ON k.id = s.id
  GROUP BY s.id, s.best, s.worst, s.months
)
SELECT a.code, a.city, s.best, s.best_month, s.worst, s.worst_month
FROM swing s JOIN airports a ON a.id = s.id
WHERE s.best <= 60 AND s.months = (SELECT count(*) FROM months)
  AND s.id IN (SELECT src FROM monthly_routes GROUP BY src HAVING sum(passengers) >= 100000)
ORDER BY s.worst - s.best DESC, a.code
LIMIT 15;
