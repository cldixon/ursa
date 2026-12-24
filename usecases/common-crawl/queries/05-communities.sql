-- Question: what neighbourhoods does the web fall into, and which domains
-- stand at the front of each?
-- Louvain, reading links both ways. For the 15 largest communities: how many
-- domains, the top-level domain most of them share and its share, and the
-- five domains with the best published PageRank.
WITH placed AS (
  SELECT l.louvain AS community, d.name, d.tld, p.pr_pos
  FROM louvain(web, seed => 1) l
  JOIN domains d ON d.id = l.id
  JOIN published p ON p.name = d.name
), largest AS (
  SELECT community, count(*) AS domains, min(pr_pos) AS best
  FROM placed GROUP BY community
  ORDER BY domains DESC, best LIMIT 15
), tlds AS (
  SELECT community, tld, count(*) AS n,
         row_number() OVER (PARTITION BY community ORDER BY count(*) DESC, tld) AS r
  FROM placed JOIN largest USING (community) GROUP BY community, tld
), fronts AS (
  SELECT community, string_agg(name, ', ' ORDER BY pr_pos) AS top_domains
  FROM (SELECT community, name, pr_pos,
               row_number() OVER (PARTITION BY community ORDER BY pr_pos) AS r
        FROM placed JOIN largest USING (community))
  WHERE r <= 5 GROUP BY community
)
SELECT l.domains, t.tld AS main_tld,
       round(CAST(t.n AS DOUBLE) / l.domains, 3) AS tld_share, f.top_domains
FROM largest l
JOIN tlds t ON t.community = l.community AND t.r = 1
JOIN fronts f ON f.community = l.community
ORDER BY l.domains DESC, l.best;
