## Against LDBC Graphalytics' reference outputs: datagen-7_5-fb, ursa 0.17.0-dev (579b96504)

The rules are LDBC's own: see `validate.py`. Pass or fail only, no timings.

| Algorithm | Result | |
|---|---|---|
| BFS | pass | exact match, 633,432 vertices |
| CDLP | pass | exact match, 633,432 vertices; written in SQL |
| LCC | pass | epsilon match, 633,432 vertices |
| PR | pass | epsilon match, 633,432 vertices |
| SSSP | pass | epsilon match, 633,432 vertices |
| WCC | pass | equivalence match, 633,432 vertices |
