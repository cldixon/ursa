-- Question: is the features file what a model expects to read?
-- Read back from Parquet and joined to the catalogue: one row per product, no
-- gaps, PageRank summing to 1; then per department, the averages.
SELECT coalesce(p.department, '(no metadata)') AS department,
       count(*) AS products, count(DISTINCT f.id) AS ids,
       sum(CASE WHEN f.pagerank IS NULL OR f.community IS NULL OR f.clustering IS NULL
                THEN 1 ELSE 0 END) AS gaps,
       round(sum(sum(f.pagerank)) OVER (), 6) AS pagerank_total,
       round(avg(f.links_in), 3) AS links_in,
       round(avg(f.clustering), 4) AS clustering,
       round(avg(f.same_shelf), 4) AS same_shelf
FROM '{data}/features.parquet' f JOIN products p ON p.id = f.id
GROUP BY p.department
ORDER BY products DESC, department;
