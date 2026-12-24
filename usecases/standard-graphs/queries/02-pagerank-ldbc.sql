-- Question: PageRank as LDBC Graphalytics defines it: damping 0.85 and exactly ten rounds?
-- tol => 0 never stops early. Ursa then says it did not converge, which is the point.
-- Ten rounds is what Graphalytics sets for its real graphs.
SELECT id, pagerank
FROM pagerank(g, damping => 0.85, max_iter => 10, tol => 0)
ORDER BY pagerank DESC, id
LIMIT 10;
