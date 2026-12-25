## Against LDBC Graphalytics' reference outputs: wiki-Talk, ursa 0.17.0-dev (579b96504)

The rules are LDBC's own: see `validate.py`. Pass or fail only, no timings.

| Algorithm | Result | |
|---|---|---|
| BFS | pass | exact match, 2,394,385 vertices |
| CDLP | pass | exact match, 2,394,385 vertices; written in SQL |
| LCC | pass | epsilon match, 2,394,385 vertices; written in SQL |
| PR | pass | epsilon match, 2,394,385 vertices |
| WCC | pass | equivalence match, 2,394,385 vertices |
