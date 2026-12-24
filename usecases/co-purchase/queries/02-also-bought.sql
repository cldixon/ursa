-- Question: what would you show next to one product, beyond what its page
-- already lists?
-- 2,000 random walks of eight steps leave the product (links read both ways)
-- and every visit to another product is counted: the more ways lead there,
-- and the shorter they are, the more visits. Beside each product, its rank by
-- the plain two-hop count (neighbours in common). Products the page already
-- lists are left out. links_here: its own page lists the product shown, a link
-- the walk uses and the two-hop count does not see.
WITH visits AS (
  SELECT id, count(*) AS visits
  FROM random_walk(store, seeds => (SELECT id FROM shown), steps => 8,
                   walks_per_node => 2000, direction => 'both', random_seed => 7)
  WHERE id NOT IN (SELECT id FROM shown)
    AND id NOT IN (SELECT dst FROM also_bought WHERE src IN (SELECT id FROM shown))
  GROUP BY id
), two_hop AS (
  SELECT other AS id, shared, row_number() OVER (ORDER BY shared DESC, other) AS two_hop_rank
  FROM node_similarity(store, seeds => (SELECT id FROM shown), metric => 'common_neighbors',
                       top_k => 1000000, direction => 'both')
  WHERE other NOT IN (SELECT dst FROM also_bought WHERE src IN (SELECT id FROM shown))
)
SELECT row_number() OVER (ORDER BY v.visits DESC, v.id) AS walk_rank,
       p.id, p.title, p.category, v.visits, t.shared AS shared_neighbours, t.two_hop_rank,
       b.src IS NOT NULL AS links_here
FROM visits v
JOIN products p ON p.id = v.id
LEFT JOIN two_hop t ON t.id = v.id
LEFT JOIN (SELECT src FROM also_bought WHERE dst IN (SELECT id FROM shown)) b ON b.src = v.id
ORDER BY walk_rank LIMIT 10;
