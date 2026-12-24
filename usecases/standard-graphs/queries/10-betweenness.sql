-- Question: which nodes do the most shortest paths run through? Exact, unweighted.
-- On an undirected graph each pair counts from both ends: twice the usual value.
SELECT id, betweenness
FROM betweenness(g)
ORDER BY betweenness DESC, id
LIMIT 10;
