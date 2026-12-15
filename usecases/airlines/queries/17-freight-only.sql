-- Question: how much of the freight network has no passenger service at all,
-- and how much freight rides in passenger planes?
-- A freight route is freight-only when no passenger route joins the same two
-- airports in the same direction. belly_freight is the freight on scheduled
-- passenger flights. Empty network in the sample: one row of zeros and NULLs.
WITH r AS (
  SELECT f.src, f.dst, f.freight, f.belly_freight, p.src IS NOT NULL AS has_passengers
  FROM freight_routes f
  LEFT JOIN routes p ON p.src = f.src AND p.dst = f.dst
)
SELECT count(*) AS freight_routes,
       count(*) FILTER (WHERE NOT has_passengers) AS freight_only_routes,
       round(100.0 * sum(freight) FILTER (WHERE NOT has_passengers) / sum(freight), 1)
         AS freight_only_pct,
       round(100.0 * sum(belly_freight) / sum(freight), 1) AS belly_pct,
       (SELECT count(*) FROM freight_airports
        WHERE id NOT IN (SELECT id FROM airports)) AS freight_only_airports
FROM r;
