-- months_sample.parquet, from the full months (prepare.py --extract): the
-- routes between the 40 airports with the most passengers, the 60 with the most
-- freight, Florida's and Alaska's larger ones and five that are all season,
-- where a month carried 5,000 passengers or 100,000 pounds. T-100 is a US
-- government work, in the public domain.
COPY (
  WITH airport AS (
    SELECT code, sum(passengers) AS passengers, sum(freight) AS freight
    FROM '{out}/airports_monthly.parquet' GROUP BY code
  ), kept AS (
    SELECT code FROM (SELECT *, rank() OVER (ORDER BY passengers DESC) AS p, rank() OVER (ORDER BY freight DESC) AS f FROM airport)
    WHERE p <= 40 OR f <= 60
       OR code IN ('RSW', 'DJT', 'SRQ', 'EYW', 'PGD', 'PIE', 'SFB', 'JAX', 'PNS', 'VPS', 'ECP')
       OR code IN ('JNU', 'KTN', 'SIT', 'FAI', 'BET', 'ADQ')
       OR code IN ('EGE', 'ASE', 'PSP', 'ACK', 'MVY')
  )
  SELECT month, src, dst, CAST(passengers AS INT) AS passengers, CAST(freight AS INT) AS freight
  FROM '{out}/routes_monthly.parquet'
  WHERE src IN (SELECT code FROM kept) AND dst IN (SELECT code FROM kept)
    AND (passengers >= 5000 OR freight >= 100000)
  ORDER BY src, dst, month
) TO '{to}';
