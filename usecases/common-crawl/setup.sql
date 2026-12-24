-- A domain is a node (in the full size, a host); a link runs from src to dst
-- when any page of the one links to any page of the other. Names are reversed,
-- as Common Crawl publishes them: org.commoncrawl is commoncrawl.org.
-- {data} is the size's data directory: sample/ is a generated graph of
-- made-up domains, mid is a real release's domain graph.
CREATE VIEW domains AS FROM '{data}/nodes.parquet';
CREATE VIEW links AS FROM '{data}/edges.parquet';
CREATE PROPERTY GRAPH web
  VERTEX TABLES (domains KEY (id))
  EDGE TABLES (links SOURCE KEY (src) REFERENCES domains (id)
                     DESTINATION KEY (dst) REFERENCES domains (id));

-- Common Crawl's own answer for the same graph: the position and the value of
-- every domain by harmonic centrality (hc) and by PageRank (pr).
CREATE VIEW published AS FROM '{data}/ranks.parquet';

-- The cut: the best domains by published harmonic centrality (1,000 in the
-- sample, 50,000 in mid and full) and the links among them. Small enough for
-- the questions that cost a search per domain, and for a map.
CREATE VIEW top_domains AS FROM '{data}/top_nodes.parquet';
CREATE VIEW top_links AS FROM '{data}/top_edges.parquet';
CREATE PROPERTY GRAPH top_web
  VERTEX TABLES (top_domains KEY (id))
  EDGE TABLES (top_links SOURCE KEY (src) REFERENCES top_domains (id)
                         DESTINATION KEY (dst) REFERENCES top_domains (id));
