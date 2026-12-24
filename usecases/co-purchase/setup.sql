-- The catalogue: one row per product, and "customers who bought this also
-- bought" links from a product's page to the products it lists. {data} is
-- the size's data directory; sample/ is a GENERATED network, not Amazon's.
CREATE VIEW products AS FROM '{data}/nodes.parquet';
CREATE VIEW also_bought AS FROM '{data}/edges.parquet';
CREATE PROPERTY GRAPH store
  VERTEX TABLES (products)
  EDGE TABLES (also_bought SOURCE KEY (src) REFERENCES products (id)
                           DESTINATION KEY (dst) REFERENCES products (id));

-- The dated snapshots of the same kind of link, all in one edge table. Its
-- nodes are the ends of its links. Each of SNAP's files numbers its products
-- on its own (12-snapshot-links.sql shows it), so nothing joins a snapshot to
-- the catalogue, or to another snapshot, to learn about a product.
CREATE VIEW snapshot_links AS FROM '{data}/snapshots.parquet';
CREATE PROPERTY GRAPH snapshots
  EDGE TABLES (snapshot_links SOURCE KEY (src) DESTINATION KEY (dst));

-- The products the recommendation query starts from: in each department, the
-- best seller among those with five links out and at least 20 pages listing it.
CREATE VIEW shown AS
SELECT id, department, title, salesrank FROM (
  SELECT p.id, p.department, p.title, p.salesrank,
         row_number() OVER (PARTITION BY p.department ORDER BY p.salesrank, p.id) AS r
  FROM products p
  JOIN (SELECT src AS id FROM also_bought GROUP BY src HAVING count(*) >= 5) o ON o.id = p.id
  JOIN (SELECT dst AS id FROM also_bought GROUP BY dst HAVING count(*) >= 20) i ON i.id = p.id
  WHERE p.salesrank IS NOT NULL AND p.department IS NOT NULL) best
WHERE r = 1;

-- Links hidden from the recommenders and then looked for: one link of each
-- of up to 500 products, chosen by a fixed arithmetic hash, among products
-- with at least four links out and links with no link back (a link back
-- would give the answer away).
CREATE VIEW hidden_links AS
SELECT src, dst FROM (
  SELECT src, dst,
         row_number() OVER (PARTITION BY src ORDER BY (src * 7919 + dst * 104729) % 1000003, dst) AS pick,
         count(*) OVER (PARTITION BY src) AS links
  FROM also_bought) e
WHERE pick = 1 AND links >= 4
  AND NOT EXISTS (SELECT 1 FROM also_bought b WHERE b.src = e.dst AND b.dst = e.src)
ORDER BY (src * 7919) % 1000003, src
LIMIT 500;

-- What shoppers buy together, as groups of products: Leiden communities. A
-- group has to hold at least 1% of the links its products could have among
-- themselves (objective 'cpm'), which means the same in a small catalogue and
-- a large one. The density sets the size of a group, and is a choice:
-- 04-communities.sql has it beside ten times less, ten times more, and the
-- usual objective, modularity.
CREATE VIEW themes AS
SELECT id, leiden AS theme
FROM leiden(store, seed => 1, objective => 'cpm', resolution => 0.01);
