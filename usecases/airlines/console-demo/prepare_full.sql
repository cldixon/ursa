-- The demo's tables from BTS T-100 Domestic Segment (every US domestic
-- flight). prepare.py runs it with {t100} (one db28seg*.asc export, twelve
-- months, as downloaded from BTS), {sample} (usecases/airlines/sample, for the
-- airports' names and coordinates), {code_changes} and {out} filled in.
--
-- One export is one year, so its sums are passengers a year. The rows kept are
-- prep_mid.sql's: scheduled passenger service (class 'F') with passengers
-- carried, and an airport whose code changed inside the window under its newest
-- code. The fields are t100_segment.sql's.
CREATE VIEW code_changes AS
  SELECT CAST(old_code AS VARCHAR) AS old_code, CAST(new_code AS VARCHAR) AS new_code
  FROM read_csv('{code_changes}', header => true);
CREATE VIEW seg AS
  SELECT coalesce(o.new_code, CAST(s.column_3 AS VARCHAR)) AS origin,
         CAST(s.column_6 AS VARCHAR) AS origin_city,
         coalesce(d.new_code, CAST(s.column_7 AS VARCHAR)) AS dest,
         CAST(s.column_10 AS VARCHAR) AS dest_city,
         CAST(s.column_11 AS VARCHAR) AS carrier,
         CAST(s.column_14 AS DOUBLE) AS miles,
         CAST(s.column_23 AS BIGINT) AS passengers
  FROM read_csv('{t100}', header => false, delim => '|') s
  LEFT JOIN code_changes o ON o.old_code = CAST(s.column_3 AS VARCHAR)
  LEFT JOIN code_changes d ON d.old_code = CAST(s.column_7 AS VARCHAR)
  WHERE s.column_15 = 'F' AND s.column_23 > 0
    AND coalesce(o.new_code, CAST(s.column_3 AS VARCHAR)) <> coalesce(d.new_code, CAST(s.column_7 AS VARCHAR));
COPY (SELECT origin AS src, dest AS dst, sum(passengers) AS passengers,
             round(max(miles) * 1.609344, 1) AS distance_km,
             CAST(count(DISTINCT carrier) AS INT) AS airlines,
             string_agg(DISTINCT carrier, ' ' ORDER BY carrier) AS carriers
      FROM seg GROUP BY 1, 2 ORDER BY 1, 2)
  TO '{out}/routes.parquet';
-- T-100 has no coordinates: OpenFlights gives them, by code, for US airports
-- (an FAA code such as 06A can be another country's IATA code). An airport it
-- doesn't have, a small Alaskan strip mostly, has none.
COPY (WITH ends AS (
        SELECT code, min(city) AS city, sum(boarded) AS passengers FROM (
          SELECT origin AS code, origin_city AS city, passengers AS boarded FROM seg
          UNION ALL SELECT dest, dest_city, 0 FROM seg)
        GROUP BY code),
      places AS (
        SELECT code, min(name) AS name, min(country) AS country, min(lat) AS lat, min(lon) AS lon
        FROM '{sample}/nodes.parquet'
        WHERE country IN ('United States', 'Puerto Rico', 'Virgin Islands', 'Guam',
                          'Northern Mariana Islands', 'American Samoa')
        GROUP BY code)
      SELECT e.code, e.city, coalesce(p.name, e.city) AS name, coalesce(p.country, 'United States') AS country,
             p.lat, p.lon, e.passengers
      FROM ends e
      LEFT JOIN code_changes c ON c.new_code = e.code
      LEFT JOIN places p ON p.code = coalesce(c.old_code, e.code)
      ORDER BY e.code)
  TO '{out}/airports.parquet';
