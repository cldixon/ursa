-- Question: which hubs matter most when a route counts for as many airlines as fly it?
-- PageRank with each route weighted by its number of airlines, beside the
-- unweighted rank from 01-busiest-hubs. A route with six airlines is a
-- busier, more competitive link than a route with one. tol => 1e-12: run to
-- full convergence, beyond the default's (NetworkX's, before URSA-132's fix,
-- was loose enough here to swap Beijing and Singapore).
WITH weighted AS (
  SELECT id, pagerank,
         row_number() OVER (ORDER BY pagerank DESC, id) AS rank_weighted
  FROM pagerank(flights, weight => airlines, tol => 1e-12, max_iter => 1000)
), plain AS (
  SELECT id, row_number() OVER (ORDER BY pagerank DESC, id) AS rank_unweighted
  FROM pagerank(flights, tol => 1e-12, max_iter => 1000)
)
SELECT w.rank_weighted, a.code, a.city, p.rank_unweighted, w.pagerank
FROM weighted w JOIN plain p USING (id) JOIN airports a USING (id)
WHERE w.rank_weighted <= 10
ORDER BY w.rank_weighted;
