-- Five members with the highest PageRank, friendships read as undirected.
SELECT id, pagerank
FROM pagerank(club, direction => 'both')
ORDER BY pagerank DESC
LIMIT 5;
