-- Question: how many pieces is the graph in, ignoring direction, and how big is the largest?
SELECT count(*) AS components, max(size) AS largest,
       count(*) FILTER (WHERE size = 1) AS single_nodes
FROM (SELECT count(*) AS size FROM connected_components(g) GROUP BY connected_components);
