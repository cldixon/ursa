-- IC3: which friends, or friends of friends, wrote from both of two countries they do not live in?
WITH circle AS (
  SELECT id FROM GRAPH_TABLE (snb
    MATCH ANY SHORTEST (a:person WHERE a.id IN (SELECT ic3_person FROM params))-[e1:knows]->{1,2}(b:person)
    COLUMNS (a.id AS start, b.id)) CROSS JOIN params
  WHERE id <> start
)
SELECT id, first_name, last_name,
       count(*) FILTER (WHERE country = ic3_country_x) AS x_count,
       count(*) FILTER (WHERE country = ic3_country_y) AS y_count,
       count(*) AS total
FROM circle JOIN GRAPH_TABLE (snb
  MATCH (home:place)<-[e1:part_of]-(n1:place)<-[e2:lives_in]-(b:person)<-[e3:has_creator]-(m:message)-[e4:sent_from]->(c:place)
  COLUMNS (b.id, b.first_name, b.last_name, m.created, c.name AS country, home.name AS home)) USING (id)
CROSS JOIN params
WHERE created >= ic3_start AND created < ic3_end
  AND country IN (ic3_country_x, ic3_country_y) AND home NOT IN (ic3_country_x, ic3_country_y)
GROUP BY id, first_name, last_name
HAVING count(DISTINCT country) = 2
ORDER BY total DESC, id LIMIT 20;
