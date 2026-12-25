-- Question: does Ursa's PageRank agree with the one Common Crawl publishes?
-- For the published top k: how many are in Ursa's top k too, the rank
-- correlation between the two orders of those k domains (Spearman; 1 is the
-- same order), and the relative difference between the two scores, median and
-- worst, to six decimals. Equal scores go in id order, as Common Crawl puts them.
-- On a cut of the web (mid) this is a comparison and not a check: the published
-- PageRank also counted the links from every domain outside the cut. Published
-- positions are counted among the domains in the graph.
WITH ours AS (
  SELECT id, pagerank FROM pagerank(web, tol => 1e-10, max_iter => 300)
), ours_top AS (
  SELECT id, row_number() OVER (ORDER BY pagerank DESC, id) AS pos
  FROM (SELECT id, pagerank FROM ours ORDER BY pagerank DESC, id LIMIT 1000000)
), theirs_top AS (
  SELECT id, pr_val, row_number() OVER (ORDER BY pr_pos) AS pr_pos
  FROM (SELECT d.id, p.pr_pos, p.pr_val
        FROM published p JOIN domains d ON d.name = p.name
        ORDER BY p.pr_pos LIMIT 1000000)
), theirs AS (
  SELECT p.id, p.pr_pos, p.pr_val, o.pagerank, t.pos
  FROM theirs_top p
  JOIN ours o ON o.id = p.id
  LEFT JOIN ours_top t ON t.id = p.id
), cuts AS (
  SELECT k, pr_pos, pos, abs(pagerank - pr_val) / pr_val AS gap,
         row_number() OVER (PARTITION BY k ORDER BY pagerank DESC, id) AS our_order
  FROM theirs
  CROSS JOIN (VALUES (10), (100), (1000), (10000), (100000), (1000000)) AS c(k)
  WHERE pr_pos <= k
)
SELECT k, count(*) AS compared,
       count(*) FILTER (WHERE pos <= k) AS in_both,
       round(corr(our_order, pr_pos), 6) AS rank_correlation,
       round(median(gap), 6) AS median_gap, round(max(gap), 6) AS worst_gap
FROM cuts GROUP BY k ORDER BY k;
