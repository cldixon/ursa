-- Question: who are the club's leaders?
-- Friends counted, and PageRank, which also rewards friends who are themselves
-- well connected. Friendships have no direction, so both read edges both ways.
-- tol => 1e-12: run PageRank to convergence, not to the default's looser stop.
SELECT m.id, m.club, d.degree AS friends, p.pagerank
FROM degree(club, direction => 'both') d
JOIN pagerank(club, direction => 'both', tol => 1e-12, max_iter => 1000) p USING (id)
JOIN members m USING (id)
ORDER BY p.pagerank DESC, m.id
LIMIT 5;
