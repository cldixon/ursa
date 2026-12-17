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
COPY (SELECT origin AS src, dest AS dst FROM segments WHERE origin <> dest GROUP BY origin, dest ORDER BY 1, 2) TO '/tmp/airlines/routes.csv';
