## Against LDBC Graphalytics' reference outputs: wiki-Talk, ursa 0.18.0-dev (ec5b85fb9)

The rules are LDBC's own: see `validate.py`. Pass or fail only, no timings.

| Algorithm | Result | |
|---|---|---|
| BFS | pass | exact match, 2,394,385 vertices |
| CDLP | pass | exact match, 2,394,385 vertices |
| LCC | pass | epsilon match, 2,394,385 vertices |
| PR | pass | epsilon match, 2,394,385 vertices |
| WCC | pass | equivalence match, 2,394,385 vertices |
