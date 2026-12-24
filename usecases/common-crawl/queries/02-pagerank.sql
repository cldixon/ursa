-- Question: which domains does the web hold up as important?
-- PageRank, the ranking invented for this graph, beside the positions Common
-- Crawl publishes. A domain high by PageRank and far down by harmonic
-- centrality is worth a second look: see 07-propped-up.sql.
WITH leaders AS (
  SELECT id, pagerank FROM pagerank(web, tol => 1e-10, max_iter => 300)
  ORDER BY pagerank DESC, id LIMIT 20
)
SELECT row_number() OVER (ORDER BY l.pagerank DESC, l.id) AS position,
       d.name, l.pagerank, p.pr_pos AS published_position,
       p.hc_pos AS harmonic_position
FROM leaders l
JOIN domains d ON d.id = l.id
JOIN published p ON p.name = d.name
ORDER BY position;
