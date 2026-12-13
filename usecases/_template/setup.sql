-- The views and property graphs every query uses. {data} is the size's data
-- directory (sample/ for the sample).
CREATE VIEW nodes AS FROM '{data}/nodes.parquet';
CREATE VIEW edges AS FROM '{data}/edges.parquet';
CREATE PROPERTY GRAPH g
  VERTEX TABLES (nodes)
  EDGE TABLES (edges SOURCE KEY (src) REFERENCES nodes (id)
                     DESTINATION KEY (dst) REFERENCES nodes (id));
