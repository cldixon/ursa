-- IC14 (v1): of all the shortest paths between two people, along which do neighbours talk to each other most?
WITH paths AS (
  SELECT array_to_string(people, ';') AS people, people AS stops FROM GRAPH_TABLE (snb
    MATCH p = ALL SHORTEST (a:person WHERE a.id IN (SELECT ic14_person1 FROM params))
                            -[:knows]->*(b:person WHERE b.id IN (SELECT ic14_person2 FROM params))
    COLUMNS (vertices(p) AS people))
), steps AS (
  SELECT people, stops[i] AS src, stops[i + 1] AS dst
  FROM (SELECT people, stops, unnest(range(1, array_length(stops))) AS i FROM paths)
), talk AS (
  SELECT a, b, sum(CASE WHEN is_post THEN 1.0 ELSE 0.5 END) AS weight FROM GRAPH_TABLE (snb
    MATCH (a:person)<-[:has_creator]-(:message)-[:reply_of]->(m:message)-[:has_creator]->(b:person)
    COLUMNS (a.id AS a, b.id AS b, m.is_post))
  GROUP BY a, b
)
SELECT s.people, coalesce(sum(t.weight), 0) AS weight
FROM steps s LEFT JOIN talk t ON (t.a = s.src AND t.b = s.dst) OR (t.a = s.dst AND t.b = s.src)
GROUP BY s.people
ORDER BY weight DESC, s.people;
