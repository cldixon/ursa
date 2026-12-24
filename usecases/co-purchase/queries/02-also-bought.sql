-- Question: what would you show next to a product, beyond what its page
-- already lists?
-- 2,000 random walks of eight steps leave each department's best seller (the
-- shown view) with links read both ways, and every visit to another product is
-- counted: the more ways lead there, and the shorter they are, the more
-- visits. Beside each product, its rank by the plain two-hop count (neighbours
-- in common; ties go to the lower id). Products the page already lists are
-- left out. links_here: its own page lists the product shown, a link the walk
-- uses and the two-hop count does not see.
WITH walks AS (
  SELECT * FROM random_walk(store, seeds => (SELECT id FROM shown), steps => 8,
                            walks_per_node => 2000, direction => 'both', random_seed => 7)
), visits AS (
  SELECT s.id AS start, w.id, count(*) AS visits
  FROM walks w JOIN walks s ON s.walk_id = w.walk_id AND s.step = 0
  LEFT JOIN also_bought l ON l.src = s.id AND l.dst = w.id
  WHERE w.id <> s.id AND l.src IS NULL
  GROUP BY s.id, w.id
), first AS (
  SELECT start, id, visits, row_number() OVER (PARTITION BY start ORDER BY visits DESC, id) AS walk_rank
  FROM visits
), two_hop AS (
  SELECT n.id AS start, n.other AS id, n.shared,
         row_number() OVER (PARTITION BY n.id ORDER BY n.shared DESC, n.other) AS two_hop_rank
  FROM node_similarity(store, seeds => (SELECT id FROM shown), metric => 'common_neighbors',
                       top_k => 1000000, direction => 'both') n
  LEFT JOIN also_bought l ON l.src = n.id AND l.dst = n.other
  WHERE l.src IS NULL
)
SELECT s.title AS product, f.walk_rank, p.id, p.title AS recommended, p.category, f.visits,
       t.shared AS shared_neighbours, t.two_hop_rank, b.src IS NOT NULL AS links_here
FROM first f
JOIN shown s ON s.id = f.start
JOIN products p ON p.id = f.id
LEFT JOIN two_hop t ON t.start = f.start AND t.id = f.id
LEFT JOIN also_bought b ON b.src = f.id AND b.dst = f.start
WHERE f.walk_rank <= 5
ORDER BY s.department, f.walk_rank;
