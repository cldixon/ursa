-- Question: by which line does that AD go back to its very first AD?
-- shortest_path from chosen_ad to the lowest-numbered AD behind it, one row
-- per step. stated_by says which of the two ADs the link was read from.
SELECT p.step + 1 AS step, p.src AS ad, p.dst AS replaced, old.effective_date AS replaced_dated,
       old.subject AS replaced_subject, s.stated_by
FROM shortest_path(chains,
       source => (SELECT id FROM chosen_ad),
       target => (SELECT min(id) FROM hop(chains, seeds => (SELECT id FROM chosen_ad), steps => 1000))
     ) p
JOIN supersedes s ON s.src = p.src AND s.dst = p.dst
JOIN ad old ON old.id = p.dst
ORDER BY step;
