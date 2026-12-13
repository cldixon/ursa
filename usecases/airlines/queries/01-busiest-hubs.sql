-- Question: which airports have the most routes, and which does PageRank rank highest?
-- Degree counts routes in and out (one per airport pair and direction).
-- PageRank also rewards routes from airports that are themselves well connected.
-- tol => 1e-12: run to convergence, not to the default (NetworkX's) looser stop.
SELECT a.code, a.city, a.country,
       d.degree AS routes,
       p.pagerank
FROM degree(flights, direction => 'both') d
JOIN pagerank(flights, tol => 1e-12, max_iter => 1000) p ON p.id = d.id
JOIN airports a ON a.id = d.id
ORDER BY p.pagerank DESC, a.code
LIMIT 10;
