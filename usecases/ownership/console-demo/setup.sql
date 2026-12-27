-- The database the demo opens (prepare.py runs this in it).
CREATE VIEW companies AS SELECT * FROM 'companies.parquet';
CREATE VIEW parents AS SELECT * FROM 'parents.parquet';
-- Who owns whom: an edge runs from a company to its direct parent, so following
-- the arrows goes up. Keyed by LEI, the company's number in the register.
CREATE VIEW direct_parents AS SELECT src, dst, carries FROM parents WHERE parent = 'direct';
CREATE PROPERTY GRAPH ownership
  VERTEX TABLES (companies KEY (lei))
  EDGE TABLES (direct_parents SOURCE KEY (src) REFERENCES companies (lei)
                              DESTINATION KEY (dst) REFERENCES companies (lei));
-- The register's own answer to "who is at the top": each company's ultimate
-- parent as it was filed. Not in the graph, where it would be a shortcut past the
-- companies in between.
CREATE VIEW filed_heads AS SELECT src AS lei, dst AS head FROM parents WHERE parent = 'ultimate';
