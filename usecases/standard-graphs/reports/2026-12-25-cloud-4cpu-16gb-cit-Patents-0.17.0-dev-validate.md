## Against LDBC Graphalytics' reference outputs: cit-Patents, ursa 0.17.0-dev (579b96504)

The rules are LDBC's own: see `validate.py`. Pass or fail only, no timings.

| Algorithm | Result | |
|---|---|---|
| BFS | pass | exact match, 3,774,768 vertices |
| CDLP | pass | exact match, 3,774,768 vertices; written in SQL |
| LCC | pass | epsilon match, 3,774,768 vertices; written in SQL |
| PR | pass | epsilon match, 3,774,768 vertices |
| WCC | pass | equivalence match, 3,774,768 vertices |
