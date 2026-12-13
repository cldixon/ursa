-- Members are nodes, friendships are edges. Each friendship is stored once
-- (src < dst) and has no direction, so the queries read edges both ways.
-- {data} is the size's data directory: sample/ is the whole club.
CREATE VIEW members AS FROM '{data}/nodes.parquet';
CREATE VIEW friendships AS FROM '{data}/edges.parquet';
CREATE PROPERTY GRAPH club
  VERTEX TABLES (members)
  EDGE TABLES (friendships SOURCE KEY (src) REFERENCES members (id)
                           DESTINATION KEY (dst) REFERENCES members (id));
