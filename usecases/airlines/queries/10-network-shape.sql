-- Question: how big is the world, in flights?
-- The network's shape in one row: airports and routes, the share of possible
-- routes that exist, the longest and the average fewest-flights trip between
-- two airports that are connected at all (following routes in their
-- direction), and the average clustering (how often two of an airport's
-- neighbours are linked to each other).
SELECT d.n_nodes AS airports, d.n_edges AS routes, d.n_components AS components,
       round(d.density, 6) AS density,
       (SELECT diameter FROM diameter(flights, approximate => false)) AS diameter,
       (SELECT round(avg_path_length, 4) FROM avg_path_length(flights)) AS avg_flights,
       (SELECT round(avg(clustering_coefficient), 4)
          FROM clustering_coefficient(flights)) AS avg_clustering
FROM describe(flights, full => true) d;
