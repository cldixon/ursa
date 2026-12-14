-- The five members with the highest PageRank, friendships read as undirected.
-- Run as: ursa club.ursa -f top_pagerank.sql
SELECT id, club, pagerank
FROM pagerank(club, direction => 'both') JOIN club.nodes USING (id)
ORDER BY pagerank DESC, id
LIMIT 5;
