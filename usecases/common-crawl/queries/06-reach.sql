-- Question: how far does one site's linking go? How many domains can you get
-- to from it in one, two and three clicks across sites?
-- Three sites down the published harmonic ranking: the 1st, 10th and 100th of
-- those that link out at all (most domains do not, in the crawl).
WITH linking AS (
  SELECT t.id, t.name, t.hc_pos, row_number() OVER (ORDER BY t.hc_pos) AS r
  FROM top_domains t JOIN degree(web, direction => 'out') o ON o.id = t.id
  WHERE o.degree > 0
), sites AS (
  SELECT id, name, hc_pos FROM linking WHERE r IN (1, 10, 100)
), reached AS (
  SELECT seed, distance, count(*) AS n
  FROM hop(web, seeds => (SELECT id FROM sites), steps => 3)
  GROUP BY seed, distance
)
SELECT s.hc_pos AS harmonic_position, s.name,
       sum(r.n) FILTER (WHERE r.distance = 1) AS linked,
       sum(r.n) FILTER (WHERE r.distance <= 2) AS within_two,
       sum(r.n) AS within_three
FROM sites s JOIN reached r ON r.seed = s.id
GROUP BY s.hc_pos, s.name
ORDER BY s.hc_pos;
