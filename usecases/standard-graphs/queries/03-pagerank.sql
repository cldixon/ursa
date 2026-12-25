-- Question: PageRank run until it settles (total change under 1e-6): who is on top?
SELECT id, pagerank
FROM pagerank(g, damping => 0.85, max_iter => 100, tol => 1e-6)
ORDER BY pagerank DESC, id
LIMIT 10;
