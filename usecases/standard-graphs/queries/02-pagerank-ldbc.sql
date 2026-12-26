-- Question: PageRank as LDBC Graphalytics defines it: damping 0.85 and exactly ten rounds?
-- tol => 0 never stops early: it asks for a fixed number of rounds, max_iter.
-- Ten rounds is what Graphalytics sets for its real graphs.
SELECT id, pagerank
FROM pagerank(g, damping => 0.85, max_iter => 10, tol => 0)
ORDER BY pagerank DESC, id
LIMIT 10;
