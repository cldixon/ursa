-- What share of follows are returned? As a pattern, and by the built-in functions.
WITH returned AS (
  SELECT count(*) AS n FROM GRAPH_TABLE (bsky
    MATCH (a)-[]->(b)-[]->(a) COLUMNS (a.id AS a, b.id AS b))),
dyads AS (
  SELECT max(CASE WHEN dyad = 'mutual' THEN pairs END) AS mutual,
         max(CASE WHEN dyad = 'asymmetric' THEN pairs END) AS one_way
  FROM dyad_census(bsky))
SELECT (SELECT count(*) FROM follows) AS follows, r.n AS returned_follows,
       d.mutual AS mutual_pairs, d.one_way AS one_way_pairs,
       round(1.0 * r.n / (SELECT count(*) FROM follows), 6) AS share_returned,
       round((SELECT reciprocity FROM reciprocity(bsky)), 6) AS reciprocity
FROM returned r CROSS JOIN dyads d;
