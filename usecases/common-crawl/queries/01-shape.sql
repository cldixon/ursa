-- Question: how big is this web, and how much of it can you get around in?
-- dangling domains link nowhere (nobody crawled a link out of them);
-- unlinked ones are linked by nobody. The strong core is the largest set of
-- domains that can all reach each other by following links. Common Crawl
-- publishes the same counts for each release (usecase.toml, [published]).
WITH per_domain AS (
  SELECT * FROM algorithms(web,
    links_out => degree(direction => 'out'),
    links_in => degree(direction => 'in'),
    weak => connected_components(),
    strong => connected_components(mode => 'strong'))
), weak AS (
  SELECT count(*) AS pieces, max(n) AS largest
  FROM (SELECT count(*) AS n FROM per_domain GROUP BY weak)
), strong AS (
  SELECT count(*) AS pieces, max(n) AS largest
  FROM (SELECT count(*) AS n FROM per_domain GROUP BY strong)
)
SELECT count(*) AS domains, sum(links_out) AS links,
       count(*) FILTER (WHERE links_out = 0) AS dangling,
       count(*) FILTER (WHERE links_in = 0) AS unlinked,
       max(links_in) AS most_linked,
       max(weak.pieces) AS weak_components, max(weak.largest) AS largest_weak,
       max(strong.pieces) AS strong_components, max(strong.largest) AS strong_core
FROM per_domain CROSS JOIN weak CROSS JOIN strong;
