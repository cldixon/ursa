-- Question: does Ursa's PageRank agree with the one Common Crawl publishes?
-- For the published top k: how many are in Ursa's top k too, the rank
-- correlation between the two orders of those k domains (Spearman; 1 is the
-- same order), and the relative difference between the two scores, median and
-- worst, to six decimals. Equal scores go in id order, as Common Crawl puts them.
WITH ours AS (
  SELECT id, pagerank FROM pagerank(web, tol => 1e-10, max_iter => 300)
), ours_top AS (
  SELECT id, row_number() OVER (ORDER BY pagerank DESC, id) AS pos
  FROM (SELECT id, pagerank FROM ours ORDER BY pagerank DESC, id LIMIT 100000)
), theirs AS (
  SELECT d.id, p.pr_pos, p.pr_val, o.pagerank, t.pos
  FROM (SELECT name, pr_pos, pr_val FROM published WHERE pr_pos <= 100000) p
  JOIN domains d ON d.name = p.name
  JOIN ours o ON o.id = d.id
  LEFT JOIN ours_top t ON t.id = d.id
), cuts AS (
  SELECT k, pr_pos, pos, abs(pagerank - pr_val) / pr_val AS gap,
         row_number() OVER (PARTITION BY k ORDER BY pagerank DESC, id) AS our_order
  FROM theirs CROSS JOIN (VALUES (10), (100), (1000), (10000), (100000)) AS c(k)
  WHERE pr_pos <= k
)
SELECT k, count(*) AS compared,
       count(*) FILTER (WHERE pos <= k) AS in_both,
       round(corr(our_order, pr_pos), 6) AS rank_correlation,
       round(median(gap), 6) AS median_gap, round(max(gap), 6) AS worst_gap
FROM cuts GROUP BY k ORDER BY k;
