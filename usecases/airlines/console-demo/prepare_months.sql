-- The tables behind the month slider and the passengers / freight toggle:
-- routes_monthly, airports_monthly and places. prepare.py runs it after
-- prepare_full.sql or prepare_sample.sql, with months (a query for month,
-- src, dst, passengers and freight: T-100's exports, or months_sample.parquet),
-- and the paths filled in.
--
-- Where each airport is on the map: OpenFlights' coordinates in the usual
-- projection of the US (Albers), with Alaska (at 0.4 of the scale), Hawaii and
-- Puerto Rico beside the rest. y grows upwards. Its name is its city, with the
-- code where a city has several. An airport OpenFlights doesn't have, and the
-- Pacific territories, have no place.
COPY (
  WITH changes AS (
    SELECT CAST(old_code AS VARCHAR) AS old_code, CAST(new_code AS VARCHAR) AS new_code
    FROM read_csv('{code_changes}', header => true)
  ), at AS (
    SELECT coalesce(c.new_code, n.code) AS code, min(n.city) AS city, min(n.lat) AS lat, min(n.lon) AS lon
    FROM '{sample}/nodes.parquet' n LEFT JOIN changes c ON c.old_code = n.code
    WHERE n.country IN ('United States', 'Puerto Rico', 'Virgin Islands')
    GROUP BY 1
  ), part AS (
    SELECT *, CASE WHEN lat > 50 AND (lon < -129 OR lon > 170) THEN 'Alaska'
                   WHEN lat BETWEEN 18 AND 23 AND lon BETWEEN -161 AND -154 THEN 'Hawaii'
                   WHEN lat BETWEEN 17 AND 19 AND lon BETWEEN -68 AND -64 THEN 'Puerto Rico'
                   WHEN lat BETWEEN 24 AND 50 AND lon BETWEEN -125 AND -66 THEN 'the rest' END AS part
    FROM at
  ), frames (part, lat1, lat2, lat0, lon0, scale, dx, dy) AS (
    VALUES ('the rest', 29.5, 45.5, 38.7, -96.6, 1.0, 0.0, 0.0),
           ('Alaska', 55.0, 65.0, 60.0, -154.0, 0.4, -0.33, -0.23),
           ('Hawaii', 8.0, 18.0, 20.5, -157.5, 1.0, -0.17, -0.255),
           ('Puerto Rico', 8.0, 18.0, 18.2, -66.0, 1.0, 0.36, -0.255)
  ), angles AS (
    SELECT p.code, p.city, f.scale, f.dx, f.dy,
           (sin(radians(lat1)) + sin(radians(lat2))) / 2 AS n,
           power(cos(radians(lat1)), 2) + (sin(radians(lat1)) + sin(radians(lat2))) * sin(radians(lat1)) AS c,
           sin(radians(lat)) AS s, sin(radians(lat0)) AS s0,
           -- (The Aleutians go on past the date line.)
           radians(CASE WHEN lon > 170 THEN lon - 360 ELSE lon END - lon0) AS turn
    FROM part p JOIN frames f ON f.part = p.part
  )
  SELECT code,
         city || CASE WHEN count(*) OVER (PARTITION BY city) > 1 THEN ' ' || code ELSE '' END AS name,
         round(1000 * (dx + scale * sqrt(c - 2 * n * s) / n * sin(n * turn)), 2) AS x,
         round(1000 * (dy + scale * (sqrt(c - 2 * n * s0) - sqrt(c - 2 * n * s) * cos(n * turn)) / n), 2) AS y
  FROM angles
  ORDER BY code
) TO '{out}/places.parquet';
-- One row per route, direction and month, between airports on the map.
COPY (
  SELECT m.src, m.dst, m.month, m.passengers, m.freight
  FROM ({months}) m
  WHERE m.src IN (SELECT code FROM '{out}/places.parquet') AND m.dst IN (SELECT code FROM '{out}/places.parquet')
  ORDER BY m.src, m.dst, m.month
) TO '{out}/routes_monthly.parquet';
-- One row per airport and month: what its routes carried, both ways. Its
-- season is 'high season' in a month in which its share of the whole country's
-- traffic is at least 1.15 times its average share (so a summer in which all
-- of them are busier is nobody's), and NULL otherwise, and for an airport too
-- small to have one (under 5,000 passengers, or 500,000 pounds, a month).
COPY (
  WITH ends AS (
    SELECT month, src AS code, passengers, freight FROM '{out}/routes_monthly.parquet'
    UNION ALL
    SELECT month, dst, passengers, freight FROM '{out}/routes_monthly.parquet'
  ), airport AS (
    SELECT month, code, sum(passengers) AS passengers, sum(freight) AS freight FROM ends GROUP BY 1, 2
  ), share AS (
    SELECT *, passengers * 1.0 / sum(passengers) OVER (PARTITION BY month) AS p,
           freight * 1.0 / sum(freight) OVER (PARTITION BY month) AS f
    FROM airport
  ), usual AS (
    SELECT s.code, sum(p) / n.months AS p, sum(f) / n.months AS f,
           sum(passengers) / n.months AS passengers, sum(freight) / n.months AS freight
    FROM share s CROSS JOIN (SELECT count(DISTINCT month) AS months FROM airport) n
    GROUP BY s.code, n.months
  )
  SELECT s.code, q.name, s.month, s.passengers, s.freight,
         CASE WHEN u.passengers >= 5000 AND s.p >= 1.15 * u.p THEN 'high season' END AS season_passengers,
         CASE WHEN u.freight >= 500000 AND s.f >= 1.15 * u.f THEN 'high season' END AS season_freight
  FROM share s JOIN usual u ON u.code = s.code JOIN '{out}/places.parquet' q ON q.code = s.code
  ORDER BY s.code, s.month
) TO '{out}/airports_monthly.parquet';
