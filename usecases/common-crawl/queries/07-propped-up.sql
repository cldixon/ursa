-- Question: whose PageRank comes from nowhere the web trusts?
-- A link farm is many domains that exist to link to one. PageRank counts
-- them; a walk that starts only from trusted domains never finds them (the
-- idea of TrustRank). Trusted here: the 100 best by published harmonic
-- centrality. Of the 1,000 domains highest by PageRank and linked by at least
-- ten others, the 15 that keep the smallest share of their score when only
-- trusted domains hand it out (trust_kept: above 1, they gain by it).
-- A low share is a reason to look, not proof: a corner of the web that
-- trusted domains do not link to looks the same.
-- PageRank and the count of links in come from one algorithms() call, which
-- reads the graph once and keeps this inside a small machine's memory.
WITH base AS (
  SELECT * FROM algorithms(web,
    pagerank => pagerank(tol => 1e-10, max_iter => 300),
    links_in => degree(direction => 'in'))
), scored AS (
  SELECT * FROM base ORDER BY pagerank DESC, id LIMIT 1000
), trusted AS (
  SELECT id, personalized_pagerank AS trust
  FROM personalized_pagerank(web, tol => 1e-10, max_iter => 300,
    seeds => (SELECT id FROM top_domains WHERE hc_pos <= 100))
)
SELECT d.name, p.pr_pos AS pagerank_position, p.hc_pos AS harmonic_position,
       s.links_in AS linked_by, round(t.trust / s.pagerank, 4) AS trust_kept
FROM scored s
JOIN trusted t ON t.id = s.id
JOIN domains d ON d.id = s.id
JOIN published p ON p.name = d.name
WHERE s.links_in >= 10
ORDER BY trust_kept, p.pr_pos
LIMIT 15;
