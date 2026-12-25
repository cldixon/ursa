-- Question: how big is the catalogue's graph, and how is it wired?
-- linked: products on at least one link. two_way: the share of links whose
-- target links back. closed: the share of connected triples that are
-- triangles. largest_component: products in the largest connected piece.
SELECT (SELECT count(*) FROM products) AS products,
       (SELECT count(*) FROM products WHERE department IS NULL) AS no_metadata,
       (SELECT count(*) FROM also_bought) AS links,
       (SELECT count(*) FROM degree(store, direction => 'both') WHERE degree > 0) AS linked,
       (SELECT max(degree) FROM degree(store, direction => 'in')) AS most_links_in,
       (SELECT round(reciprocity, 4) FROM reciprocity(store)) AS two_way,
       (SELECT round(transitivity, 4) FROM transitivity(store)) AS closed,
       (SELECT max(n) FROM (SELECT count(*) AS n FROM connected_components(store)
                            GROUP BY connected_components)) AS largest_component;
