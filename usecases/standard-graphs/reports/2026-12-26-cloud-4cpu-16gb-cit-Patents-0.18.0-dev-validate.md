## Against LDBC Graphalytics' reference outputs: cit-Patents, ursa 0.18.0-dev (ec5b85fb9)

The rules are LDBC's own: see `validate.py`. Pass or fail only, no timings.

| Algorithm | Result | |
|---|---|---|
| BFS | pass | exact match, 3,774,768 vertices |
| CDLP | pass | exact match, 3,774,768 vertices |
| LCC | pass | epsilon match, 3,774,768 vertices |
| PR | pass | epsilon match, 3,774,768 vertices |
| WCC | pass | equivalence match, 3,774,768 vertices |
