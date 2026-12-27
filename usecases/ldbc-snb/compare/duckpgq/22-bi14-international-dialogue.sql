-- BI14: for each city of one country, which resident talks most with a friend in another country?
WITH pairs AS (
  SELECT p1, p2, city_id, city FROM GRAPH_TABLE (snb
    MATCH (na:place)<-[e1:part_of]-(ca:place)<-[e2:lives_in]-(a:person)-[e3:knows]->(b:person)
          -[e4:lives_in]->(n1:place)-[e5:part_of]->(nb:place)
    COLUMNS (a.id AS p1, b.id AS p2, ca.id AS city_id, ca.name AS city, na.name AS country1, nb.name AS country2))
  WHERE country1 = (SELECT bi14_country1 FROM params) AND country2 = (SELECT bi14_country2 FROM params)
), replied AS (
  SELECT DISTINCT a, b FROM GRAPH_TABLE (snb
    MATCH (a:person)<-[e1:has_creator]-(n1:message)-[e2:reply_of]->(n2:message)-[e3:has_creator]->(b:person)
    COLUMNS (a.id AS a, b.id AS b))
), liked AS (
  SELECT DISTINCT a, b FROM GRAPH_TABLE (snb
    MATCH (a:person)-[e1:likes]->(n1:message)-[e2:has_creator]->(b:person)
    COLUMNS (a.id AS a, b.id AS b))
), scored AS (
  SELECT p.*, CASE WHEN r1.a IS NULL THEN 0 ELSE 4 END + CASE WHEN r2.a IS NULL THEN 0 ELSE 1 END
            + CASE WHEN l1.a IS NULL THEN 0 ELSE 10 END + CASE WHEN l2.a IS NULL THEN 0 ELSE 1 END AS score
  FROM pairs p
  LEFT JOIN replied r1 ON r1.a = p.p1 AND r1.b = p.p2 LEFT JOIN replied r2 ON r2.a = p.p2 AND r2.b = p.p1
  LEFT JOIN liked l1 ON l1.a = p.p1 AND l1.b = p.p2 LEFT JOIN liked l2 ON l2.a = p.p2 AND l2.b = p.p1
)
SELECT p1, p2, city, score FROM scored
QUALIFY row_number() OVER (PARTITION BY city_id ORDER BY score DESC, p1, p2) = 1
ORDER BY score DESC, p1, p2 LIMIT 100;
