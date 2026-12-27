-- Question: what neighbourhoods does the web fall into, and which domains
-- stand at the front of each?
-- Louvain, reading links both ways. For the 15 largest communities: how many
-- domains, the top-level domain most of them share and its share, and the
-- five domains with the best published PageRank.
-- Louvain is named once and the rest is window functions, on purpose: Ursa runs
-- an algorithm again for every reference to its CTE, all at the same time.
WITH placed AS (
  SELECT l.louvain AS community, d.name, d.tld, p.pr_pos
  FROM louvain(web, seed => 1) l
  JOIN domains d ON d.id = l.id
  JOIN published p ON p.name = d.name
), counted AS (
  SELECT community, name, tld, pr_pos,
         row_number() OVER (PARTITION BY community ORDER BY pr_pos) AS r,
         count(*) OVER (PARTITION BY community, tld) AS n
  FROM placed
), leading AS (
  SELECT community, name, pr_pos, r, n,
         first_value(tld) OVER (PARTITION BY community ORDER BY n DESC, tld) AS main_tld
  FROM counted
)
SELECT count(*) AS domains, min(main_tld) AS main_tld,
       round(CAST(max(n) AS DOUBLE) / count(*), 3) AS tld_share,
       string_agg(name, ', ' ORDER BY pr_pos) FILTER (WHERE r <= 5) AS top_domains
FROM leading GROUP BY community
ORDER BY domains DESC, min(pr_pos)
LIMIT 15;
