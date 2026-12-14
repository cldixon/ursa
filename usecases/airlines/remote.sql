-- The T-100 graph read straight from object storage, no download: run with
--   ursa -f usecases/airlines/remote.sql
-- Each month is one Parquet file under https://data.ursagraph.dev/usecases/airlines/v1/
-- (manifest.json lists them). HTTPS cannot list a directory, so the months are named;
-- the view still gets year and month columns from the year=/month= directories.
-- What is read is kept in Ursa's local cache, so a second run reads nothing remote.

-- A year of US domestic flights, read straight from R2: one Parquet file per month.
CREATE VIEW segments AS
  SELECT * FROM read_parquet([
    'https://data.ursagraph.dev/usecases/airlines/v1/t100/segment/year=2025/month=10/data.parquet',
    'https://data.ursagraph.dev/usecases/airlines/v1/t100/segment/year=2025/month=11/data.parquet',
    'https://data.ursagraph.dev/usecases/airlines/v1/t100/segment/year=2025/month=12/data.parquet',
    'https://data.ursagraph.dev/usecases/airlines/v1/t100/segment/year=2026/month=01/data.parquet',
    'https://data.ursagraph.dev/usecases/airlines/v1/t100/segment/year=2026/month=02/data.parquet',
    'https://data.ursagraph.dev/usecases/airlines/v1/t100/segment/year=2026/month=03/data.parquet',
    'https://data.ursagraph.dev/usecases/airlines/v1/t100/segment/year=2026/month=04/data.parquet',
    'https://data.ursagraph.dev/usecases/airlines/v1/t100/segment/year=2026/month=05/data.parquet',
    'https://data.ursagraph.dev/usecases/airlines/v1/t100/segment/year=2026/month=06/data.parquet',
    'https://data.ursagraph.dev/usecases/airlines/v1/t100/segment/year=2026/month=07/data.parquet',
    'https://data.ursagraph.dev/usecases/airlines/v1/t100/segment/year=2026/month=08/data.parquet',
    'https://data.ursagraph.dev/usecases/airlines/v1/t100/segment/year=2026/month=09/data.parquet'
  ]);

-- Scheduled passenger flights, one edge per airport pair, weighted by passengers.
CREATE VIEW routes AS
  SELECT origin AS src, dest AS dst, sum(passengers) AS passengers, sum(departures_performed) AS flights
  FROM segments
  WHERE service_class = 'F' AND passengers > 0 AND origin <> dest
  GROUP BY origin, dest;
CREATE VIEW airports AS
  SELECT code, min(city) AS city FROM (
    SELECT origin AS code, origin_city_name AS city FROM segments
    UNION ALL SELECT dest, dest_city_name FROM segments)
  WHERE code IN (SELECT src FROM routes UNION SELECT dst FROM routes)
  GROUP BY code;

CREATE PROPERTY GRAPH us_flights
  VERTEX TABLES (airports KEY (code))
  EDGE TABLES (routes SOURCE KEY (src) REFERENCES airports (code)
                      DESTINATION KEY (dst) REFERENCES airports (code));

SELECT count(*) AS airports FROM airports;
SELECT count(*) AS routes, sum(passengers) AS passengers FROM routes;

-- Which airports hold the network together, weighting each route by its passengers?
SELECT a.code, a.city, round(p.pagerank, 4) AS pagerank
FROM pagerank(us_flights, weight => passengers) p JOIN airports a ON a.code = p.id
ORDER BY p.pagerank DESC LIMIT 10;

-- Which airports sit on the most shortest trips between other airports (the bridges)?
SELECT a.code, a.city, CAST(b.betweenness AS BIGINT) AS betweenness
FROM betweenness(us_flights) b JOIN airports a ON a.code = b.id
ORDER BY b.betweenness DESC LIMIT 10;
