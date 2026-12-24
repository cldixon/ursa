-- Question: what does the graph know about each product that a model could use?
-- One row per product, written next to the size's data as features.parquet:
-- links in and out, PageRank, community (as the themes view) and its size, clustering
-- coefficient, core number, and the share of neighbours on the same shelf.
COPY (
  WITH f AS (
    SELECT * FROM algorithms(store,
      links_in => degree(direction => 'in'),
      links_out => degree(direction => 'out'),
      pagerank => pagerank(direction => 'out', tol => 1e-12, max_iter => 1000),
      community => leiden(seed => 1, objective => 'cpm', resolution => 0.01),
      clustering => clustering_coefficient(),
      core => core_number())
  ), touch AS (
    SELECT src AS id, dst AS other FROM also_bought UNION SELECT dst, src FROM also_bought
  ), same AS (
    SELECT t.id, avg(CASE WHEN a.category = b.category THEN 1.0 ELSE 0.0 END) AS same_shelf
    FROM touch t JOIN products a ON a.id = t.id JOIN products b ON b.id = t.other
    WHERE a.category IS NOT NULL AND b.category IS NOT NULL
    GROUP BY t.id
  )
  SELECT f.id, f.links_in, f.links_out, f.pagerank, f.community,
         count(*) OVER (PARTITION BY f.community) AS community_size,
         f.clustering, f.core, s.same_shelf
  FROM f LEFT JOIN same s ON s.id = f.id
  ORDER BY f.id
) TO '{data}/features.parquet';
