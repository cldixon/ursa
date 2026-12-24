-- Every graph has the same files, whatever format it was published in:
-- nodes (id), edges (src, dst, weight), roots (n, id), params (one row).
-- An undirected graph has each edge both ways. No self-loops, no duplicates.
CREATE VIEW nodes AS FROM '{data}/nodes.parquet';
CREATE VIEW edges AS FROM '{data}/edges.parquet';
CREATE VIEW roots AS FROM '{data}/roots.parquet';
CREATE VIEW params AS FROM '{data}/params.parquet';
CREATE PROPERTY GRAPH g
  VERTEX TABLES (nodes KEY (id))
  EDGE TABLES (edges SOURCE KEY (src) REFERENCES nodes (id)
                     DESTINATION KEY (dst) REFERENCES nodes (id));
