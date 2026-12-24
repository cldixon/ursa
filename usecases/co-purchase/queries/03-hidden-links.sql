-- Question: which recommender finds links it was not shown?
-- One link of each of up to 500 products is hidden (setup.sql). Each method
-- ranks products for the source from the links left, and scores a hit when the
-- hidden product is in its first ten. Products still linked to the source
-- either way are left out: a hidden link never has a link back (setup.sql), so
-- they cannot be right, and only the walks would waste places on them.
-- scored is how many hidden products the method gave any score at all: a
-- product more than two hops away is out of reach of the shared-neighbour methods.
-- mrr is the mean of 1 / rank, 0 past the tenth. 'most linked-to' shows everyone
-- the ten most linked-to products: the bar any graph method has to clear.
WITH walks AS (
  SELECT 'walk' AS method, * FROM random_walk(store,
    seeds => (SELECT src FROM hidden_links), steps => 8, walks_per_node => 200,
    direction => 'both', random_seed => 7,
    exclude_edges => (SELECT src, dst FROM hidden_links))
  UNION ALL
  SELECT 'walk, stays near (q=4)', * FROM random_walk(store,
    seeds => (SELECT src FROM hidden_links), steps => 8, walks_per_node => 200,
    direction => 'both', random_seed => 7, in_out_factor => 4.0,
    exclude_edges => (SELECT src, dst FROM hidden_links))
  UNION ALL
  SELECT 'walk, roams (q=0.25)', * FROM random_walk(store,
    seeds => (SELECT src FROM hidden_links), steps => 8, walks_per_node => 200,
    direction => 'both', random_seed => 7, in_out_factor => 0.25,
    exclude_edges => (SELECT src, dst FROM hidden_links))
  UNION ALL
  SELECT 'walk, restarts (0.3)', * FROM random_walk(store,
    seeds => (SELECT src FROM hidden_links), steps => 8, walks_per_node => 200,
    direction => 'both', random_seed => 7, restart => 0.3,
    exclude_edges => (SELECT src, dst FROM hidden_links))
), listed AS (
  SELECT src, dst FROM also_bought EXCEPT SELECT src, dst FROM hidden_links
), known AS (
  SELECT src, dst FROM listed UNION SELECT dst, src FROM listed
), scores AS (
  SELECT w.method, s.id AS src, w.id AS dst, CAST(count(*) AS DOUBLE) AS score
  FROM walks w JOIN walks s ON s.method = w.method AND s.walk_id = w.walk_id AND s.step = 0
  WHERE w.step > 0 GROUP BY w.method, s.id, w.id
  UNION ALL
  SELECT 'two hops (shared neighbours)', id, other, similarity FROM node_similarity(store,
    seeds => (SELECT src FROM hidden_links), metric => 'common_neighbors', top_k => 1000,
    direction => 'both', exclude_edges => (SELECT src, dst FROM hidden_links))
  UNION ALL
  SELECT 'Jaccard', id, other, similarity FROM node_similarity(store,
    seeds => (SELECT src FROM hidden_links), metric => 'jaccard', top_k => 1000,
    direction => 'both', exclude_edges => (SELECT src, dst FROM hidden_links))
  UNION ALL
  SELECT 'Adamic-Adar', id, other, similarity FROM node_similarity(store,
    seeds => (SELECT src FROM hidden_links), metric => 'adamic_adar', top_k => 1000,
    direction => 'both', exclude_edges => (SELECT src, dst FROM hidden_links))
  UNION ALL
  SELECT 'most linked-to', h.src, d.id, CAST(d.degree AS DOUBLE) FROM hidden_links h
  CROSS JOIN (SELECT id, degree
              FROM degree(store, direction => 'in',
                          exclude_edges => (SELECT src, dst FROM hidden_links))
              ORDER BY degree DESC, id LIMIT 100) d
), ranked AS (
  SELECT s.method, s.src, s.dst,
         row_number() OVER (PARTITION BY s.method, s.src ORDER BY s.score DESC, s.dst) AS rank
  FROM scores s
  LEFT JOIN known k ON k.src = s.src AND k.dst = s.dst
  WHERE s.src <> s.dst AND k.src IS NULL
)
SELECT m.method, count(*) AS hidden,
       count(r.rank) AS scored,
       count(r.rank) FILTER (WHERE r.rank <= 10) AS found_in_first_ten,
       round(CAST(count(r.rank) FILTER (WHERE r.rank <= 10) AS DOUBLE) / count(*), 4) AS hit_rate,
       round(sum(CASE WHEN r.rank <= 10 THEN 1.0 / r.rank ELSE 0 END) / count(*), 4) AS mrr
FROM (SELECT DISTINCT method FROM scores) m
CROSS JOIN hidden_links h
LEFT JOIN ranked r ON r.method = m.method AND r.src = h.src AND r.dst = h.dst
GROUP BY m.method
ORDER BY hit_rate DESC, mrr DESC, m.method;
