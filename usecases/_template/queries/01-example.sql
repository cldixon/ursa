-- Question: which ten nodes have the most edges?
-- One question per file, in plain words on the first line. The file is the doc
-- example, so keep it readable. Order the result fully (break ties), so the
-- answer in expected/ is the same on every run.
SELECT n.id, d.degree
FROM degree(g, direction => 'both') d JOIN nodes n ON n.id = d.id
ORDER BY d.degree DESC, n.id
LIMIT 10;
