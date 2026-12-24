-- Question: what is the longest chain of ADs, each superseding the one before?
-- longest_path needs a graph with no cycle; prep.py keeps it so. The most
-- steps is not the same as the most history: see 02.
SELECT p.step + 1 AS step, p.src AS ad, p.dst AS replaced, a.effective_date, a.subject
FROM longest_path(chains) p
JOIN ad a ON a.id = p.src
ORDER BY step;
