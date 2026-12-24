-- Question: what shape is this graph?
-- `edges` counts stored rows, so an undirected edge counts twice.
SELECT p.name, p.directed, p.weighted,
       count(*) AS nodes,
       sum(o.degree) AS edges,
       max(o.degree) AS most_out,
       max(i.degree) AS most_in,
       count(*) FILTER (WHERE o.degree = 0) AS nothing_out,
       count(*) FILTER (WHERE o.degree = 0 AND i.degree = 0) AS isolated
FROM degree(g) o
JOIN degree(g, direction => 'in') i ON i.id = o.id
CROSS JOIN params p
GROUP BY p.name, p.directed, p.weighted;
