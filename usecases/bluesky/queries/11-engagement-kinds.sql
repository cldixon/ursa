-- Which kind of engagement stays closest to who follows whom?
-- For likes, reposts and replies: how many pairs, how often the one engaging
-- had also followed the other in the same window, and how often the pair is
-- in one follow community.
CREATE OR REPLACE VIEW interactions AS FROM '{data}/interactions.parquet';
CREATE OR REPLACE VIEW new_follows AS
  SELECT DISTINCT src, dst FROM interactions WHERE kind = 'follow' AND src <> dst;
CREATE OR REPLACE PROPERTY GRAPH window_follows
  EDGE TABLES (new_follows SOURCE KEY (src) DESTINATION KEY (dst));
WITH pairs AS (
  SELECT kind, src, dst, count(*) AS times FROM interactions
  WHERE kind <> 'follow' AND src <> dst GROUP BY kind, src, dst),
home AS (SELECT id, leiden AS c FROM leiden(window_follows, seed => 1))
SELECT p.kind, CAST(sum(p.times) AS BIGINT) AS events, count(*) AS pairs,
       round(avg(CASE WHEN f.src IS NULL THEN 0.0 ELSE 1.0 END), 4) AS also_followed,
       round(avg(CASE WHEN a.c = b.c THEN 1.0 WHEN a.c IS NULL OR b.c IS NULL THEN NULL
                      ELSE 0.0 END), 4) AS same_follow_community
FROM pairs p
LEFT JOIN new_follows f ON f.src = p.src AND f.dst = p.dst
LEFT JOIN home a ON a.id = p.src LEFT JOIN home b ON b.id = p.dst
GROUP BY p.kind ORDER BY p.kind;
