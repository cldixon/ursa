-- Question: which airports are the hubs of the freight network, and where do
-- they rank in the passenger network?
-- PageRank on each network, each route weighted by what it carries: pounds of
-- freight in one, passengers in the other. The freight network is T-100's
-- (every service class); the sample has none, so this returns no rows there.
WITH f AS (
  SELECT id, pagerank, rank() OVER (ORDER BY pagerank DESC) AS r
  FROM pagerank(freight, weight => freight, max_iter => 1000, tol => 1e-12)
), p AS (
  SELECT id, rank() OVER (ORDER BY pagerank DESC) AS r
  FROM pagerank(flights, weight => passengers, max_iter => 1000, tol => 1e-12)
)
SELECT f.r AS freight_rank, a.code, a.city, round(f.pagerank, 4) AS freight_pagerank,
       p.r AS passenger_rank
FROM f JOIN all_airports a ON a.id = f.id
LEFT JOIN p ON p.id = f.id
ORDER BY f.r, a.code
LIMIT 15;
