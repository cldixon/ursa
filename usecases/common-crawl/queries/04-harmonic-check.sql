-- Question: on a cut of the web's best-placed domains, does exact harmonic
-- centrality put them in the order Common Crawl publishes?
-- Harmonic centrality adds 1/distance over every domain that can reach this
-- one. Common Crawl estimates it on the whole graph (HyperBall); here it is
-- exact, but on the cut alone, so paths through the rest of the web are
-- missing and the two orders should be close, not equal.
WITH ours AS (
  SELECT h.id, d.hc_pos,
         row_number() OVER (ORDER BY h.harmonic DESC, h.id) AS pos
  FROM harmonic(top_web, direction => 'in') h
  JOIN top_domains d ON d.id = h.id
), cuts AS (
  SELECT k, hc_pos, pos,
         row_number() OVER (PARTITION BY k ORDER BY pos) AS our_order
  FROM ours CROSS JOIN (VALUES (10), (100), (1000), (10000), (50000)) AS c(k)
  WHERE hc_pos <= k
)
SELECT k, count(*) AS compared,
       count(*) FILTER (WHERE pos <= k) AS in_both,
       round(corr(our_order, hc_pos), 6) AS rank_correlation
FROM cuts GROUP BY k ORDER BY k;
