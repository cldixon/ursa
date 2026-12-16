-- The sample, from the three raw OpenFlights files, in SQL: nodes.parquet (one
-- row per airport with a route) and edges.parquet (one row per directed
-- airport pair with a nonstop route). prep.py runs it with {raw} (the
-- downloaded files) and {out} (sample/) filled in.
--
-- routes.dat has one row per airline per route, so the edges are an
-- aggregation: GROUP BY the airport pair, counting the airlines and listing
-- their codes. The files have no header row; OpenFlights writes NULL as \N.

CREATE VIEW raw_airports AS
  SELECT CAST(column_1 AS BIGINT) AS id,
         NULLIF(NULLIF(column_5, '\N'), '') AS iata,
         NULLIF(NULLIF(column_6, '\N'), '') AS icao,
         CAST(column_2 AS VARCHAR) AS name,
         CAST(column_3 AS VARCHAR) AS city,
         CAST(column_4 AS VARCHAR) AS country,
         CAST(column_7 AS DOUBLE) AS lat,
         CAST(column_8 AS DOUBLE) AS lon
  FROM read_csv('{raw}/airports.dat', header => false);

-- A route names its airports by id, or by code where the id is \N. A code
-- (IATA or ICAO) belongs to the first airport, by id, that has it.
CREATE VIEW airport_codes AS
  SELECT code, min(id) AS id FROM (
    SELECT iata AS code, id FROM raw_airports WHERE iata IS NOT NULL
    UNION ALL
    SELECT icao, id FROM raw_airports WHERE icao IS NOT NULL)
  GROUP BY code;

CREATE VIEW raw_routes AS
  SELECT CAST(column_1 AS VARCHAR) AS airline,
         CAST(column_3 AS VARCHAR) AS src_code,
         TRY_CAST(column_4 AS BIGINT) AS src_id,
         CAST(column_5 AS VARCHAR) AS dst_code,
         TRY_CAST(column_6 AS BIGINT) AS dst_id,
         CAST(column_8 AS VARCHAR) AS stops,
         -- 'Y' when the airline sells the route but another operates it.
         coalesce(column_7 = 'Y', false) AS codeshare
  FROM read_csv('{raw}/routes.dat', header => false);

CREATE VIEW resolved AS
  SELECT r.airline, r.stops, r.codeshare,
         coalesce(sa.id, sc.id) AS src,
         coalesce(da.id, dc.id) AS dst
  FROM raw_routes r
  LEFT JOIN raw_airports sa ON sa.id = r.src_id
  LEFT JOIN airport_codes sc ON sc.code = r.src_code
  LEFT JOIN raw_airports da ON da.id = r.dst_id
  LEFT JOIN airport_codes dc ON dc.code = r.dst_code;

CREATE VIEW kept AS
  SELECT * FROM resolved
  WHERE stops = '0' AND src IS NOT NULL AND dst IS NOT NULL AND src <> dst;

-- The aggregation: one edge per airport pair and direction. `airlines` and
-- `carriers` are every airline selling the route, codeshares included;
-- `operators` and `operated_by` leave codeshares out (0 and '' when the data
-- has only codeshare rows for the route).
CREATE VIEW pairs AS
  SELECT src, dst,
         CAST(count(DISTINCT airline) AS INT) AS airlines,
         string_agg(DISTINCT airline, ' ' ORDER BY airline) AS carriers,
         CAST(count(DISTINCT airline) FILTER (WHERE NOT codeshare) AS INT) AS operators,
         coalesce(string_agg(DISTINCT airline, ' ' ORDER BY airline)
                  FILTER (WHERE NOT codeshare), '') AS operated_by
  FROM kept GROUP BY src, dst;

CREATE VIEW used AS SELECT src AS id FROM pairs UNION SELECT dst FROM pairs;

COPY (SELECT a.id, CAST(coalesce(a.iata, a.icao, '') AS VARCHAR) AS code,
             CAST(a.name AS VARCHAR) AS name,
             CAST(CASE WHEN a.city = '\N' THEN '' ELSE a.city END AS VARCHAR) AS city,
             CAST(a.country AS VARCHAR) AS country, a.lat, a.lon
      FROM raw_airports a WHERE a.id IN (SELECT id FROM used) ORDER BY a.id)
  TO '{out}/nodes.parquet';

-- Great-circle distance in km (haversine: a sphere of the mean Earth radius,
-- 6371.0088 km).
COPY (SELECT p.src, p.dst, p.airlines, CAST(p.carriers AS VARCHAR) AS carriers,
             p.operators, CAST(p.operated_by AS VARCHAR) AS operated_by,
             round(haversine(a.lat, a.lon, b.lat, b.lon), 1) AS distance_km,
             CAST(NULL AS BIGINT) AS passengers, CAST(NULL AS BIGINT) AS seats
      FROM pairs p
      JOIN raw_airports a ON a.id = p.src
      JOIN raw_airports b ON b.id = p.dst
      ORDER BY p.src, p.dst)
  TO '{out}/edges.parquet';

-- OpenFlights has no freight: an empty freight network, so setup.sql and the
-- freight queries run on either size (T-100's is in prep_mid.sql).
COPY (SELECT CAST(src AS BIGINT) AS src, CAST(dst AS BIGINT) AS dst,
             CAST(NULL AS BIGINT) AS freight, CAST(NULL AS BIGINT) AS belly_freight
      FROM pairs WHERE false)
  TO '{out}/freight.parquet';

-- Nor months: OpenFlights is one snapshot. An empty monthly network, as
-- freight.parquet.
COPY (SELECT CAST(src AS BIGINT) AS src, CAST(dst AS BIGINT) AS dst,
             CAST(NULL AS INT) AS year, CAST(NULL AS INT) AS month,
             CAST(NULL AS BIGINT) AS passengers, CAST(NULL AS BIGINT) AS seats
      FROM pairs WHERE false)
  TO '{out}/monthly.parquet';

-- What was left out, for PROVENANCE.md.
SELECT (SELECT count(*) FROM raw_routes) AS routes_read,
       (SELECT count(*) FROM resolved WHERE stops <> '0') AS with_stops,
       (SELECT count(*) FROM resolved WHERE stops = '0'
          AND (src IS NULL OR dst IS NULL)) AS unknown_airport,
       (SELECT count(*) FROM resolved WHERE stops = '0'
          AND src IS NOT NULL AND src = dst) AS self_loop,
       (SELECT count(*) FROM kept) AS kept,
       (SELECT count(*) FROM kept WHERE codeshare) AS codeshare_rows,
       (SELECT count(*) FROM pairs) AS pairs,
       (SELECT count(*) FROM pairs WHERE operators = 0) AS codeshare_only,
       (SELECT count(*) FROM used) AS airports;
