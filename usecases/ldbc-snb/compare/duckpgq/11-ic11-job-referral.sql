-- IC11: which friends or friends of friends have worked longest at a company in a given country?
WITH circle AS (
  SELECT id FROM GRAPH_TABLE (snb
    MATCH ANY SHORTEST (a:person WHERE a.id IN (SELECT ic11_person FROM params))-[e1:knows]->{1,2}(b:person)
    COLUMNS (a.id AS start, b.id)) CROSS JOIN params
  WHERE id <> start
)
SELECT id, first_name, last_name, company, work_from
FROM circle JOIN GRAPH_TABLE (snb
  MATCH (b:person)-[w:work_at]->(o:organisation)-[e1:based_in]->(c:place)
  COLUMNS (b.id, b.first_name, b.last_name, o.name AS company, w.work_from, c.name AS country)) USING (id)
JOIN params ON country = ic11_country
WHERE work_from < ic11_before_year
ORDER BY work_from, id, company DESC LIMIT 10;
