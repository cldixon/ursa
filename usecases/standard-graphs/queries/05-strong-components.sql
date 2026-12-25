-- Question: how many pieces, when a round trip has to follow the edges?
SELECT count(*) AS components, max(size) AS largest,
       count(*) FILTER (WHERE size = 1) AS single_nodes
FROM (SELECT count(*) AS size FROM connected_components(g, mode => 'strong')
      GROUP BY connected_components);
