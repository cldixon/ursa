-- IC1: who is called Jose within three steps of this person, how far away are they, and where do they live, study and work?
WITH near AS (
  SELECT * FROM GRAPH_TABLE (snb
    MATCH p = ANY SHORTEST (a:person WHERE a.id IN (SELECT ic1_person FROM params))-[e1:knows]->{1,3}(b:person)
    COLUMNS (a.id AS start, b.id, b.first_name, path_length(p) AS distance))
  WHERE id <> start AND first_name = (SELECT ic1_first_name FROM params)
), studied AS (
  SELECT id, string_agg(school || '|' || class_year || '|' || place, ';' ORDER BY school, class_year) AS universities
  FROM GRAPH_TABLE (snb
    MATCH (b:person)-[s:study_at]->(o:organisation)-[e1:based_in]->(c:place)
    COLUMNS (b.id, o.name AS school, s.class_year, c.name AS place))
  GROUP BY id
), worked AS (
  SELECT id, string_agg(company || '|' || work_from || '|' || place, ';' ORDER BY company, work_from) AS companies
  FROM GRAPH_TABLE (snb
    MATCH (b:person)-[w:work_at]->(o:organisation)-[e1:based_in]->(c:place)
    COLUMNS (b.id, o.name AS company, w.work_from, c.name AS place))
  GROUP BY id
)
SELECT h.id, h.last_name, n.distance, h.birthday, h.created, h.gender, h.browser, h.ip, h.emails, h.languages,
       h.city, s.universities, w.companies
FROM near n
JOIN GRAPH_TABLE (snb
  MATCH (b:person)-[e1:lives_in]->(c:place)
  COLUMNS (b.*, c.name AS city)) h ON h.id = n.id
LEFT JOIN studied s ON s.id = n.id
LEFT JOIN worked w ON w.id = n.id
ORDER BY n.distance, h.last_name, h.id LIMIT 20;
