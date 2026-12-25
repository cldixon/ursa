-- Which communities were there at each cut, and which of them were new?
-- A community continues an earlier one when each is the other's best match:
-- the most accounts of the old one went there, and most of its accounts that
-- were already placed came from the old one. Otherwise it is new.
WITH cuts AS (
  SELECT cut, lag(cut) OVER (ORDER BY cut) AS before FROM '{data}/cuts.parquet'),
placed AS (  -- each account's community, and the one it was in at the cut before
  SELECT cut, community, lag(cut) OVER w AS last_cut, lag(community) OVER w AS last_community
  FROM communities WINDOW w AS (PARTITION BY id ORDER BY cut)),
shared AS (
  SELECT p.cut, p.community, c.before,
         CASE WHEN p.last_cut = c.before THEN p.last_community END AS earlier, count(*) AS n
  FROM placed p JOIN cuts c ON c.cut = p.cut
  GROUP BY 1, 2, 3, 4),
matched AS (
  SELECT cut, community, before, earlier, n,
         sum(n) OVER (PARTITION BY cut, community) AS accounts,
         sum(CASE WHEN earlier IS NULL THEN 0 ELSE n END) OVER (PARTITION BY cut, community) AS already_there,
         row_number() OVER (PARTITION BY cut, community
                            ORDER BY earlier IS NULL, n DESC, earlier) AS came,
         row_number() OVER (PARTITION BY cut, earlier ORDER BY n DESC, community) AS went
  FROM shared)
SELECT cut, community, accounts, already_there,
       CASE WHEN before IS NULL THEN 'first cut' WHEN earlier IS NOT NULL AND went = 1
            THEN 'continues' ELSE 'new' END AS status,
       CASE WHEN went = 1 THEN earlier END AS earlier_community,
       CASE WHEN went = 1 AND earlier IS NOT NULL THEN n END AS stayed
FROM matched WHERE came = 1
ORDER BY cut, community;
