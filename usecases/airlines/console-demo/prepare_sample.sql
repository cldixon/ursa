-- The demo's tables from the in-repo sample (OpenFlights, 2014, the world).
-- prepare.py runs it with {sample} (usecases/airlines/sample) and {out}
-- filled in. OpenFlights has no passenger counts: they stay NULL, and the
-- agent says so.
--
-- An airport's key is its code, so that a node in the graph reads DEN, a
-- selection is a list of codes, and `.expand DEN` is what one types.
CREATE VIEW n AS SELECT * FROM '{sample}/nodes.parquet';
CREATE VIEW e AS SELECT * FROM '{sample}/edges.parquet';
COPY (SELECT s.code AS src, d.code AS dst, e.passengers, e.distance_km, e.airlines, e.carriers
      FROM e JOIN n s ON s.id = e.src JOIN n d ON d.id = e.dst
      ORDER BY 1, 2)
  TO '{out}/routes.parquet';
COPY (SELECT code, city, name, country, lat, lon, CAST(NULL AS BIGINT) AS passengers
      FROM n ORDER BY code)
  TO '{out}/airports.parquet';
