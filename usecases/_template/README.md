# Example

<!-- The story: who asks these questions and why. -->

## The graph

<!-- Nodes, edges, direction, weights, and the columns of nodes.parquet and
edges.parquet. What was left out, and why. -->

## Questions

| Query | Question |
|---|---|
| `01-example.sql` | Which ten nodes have the most edges? |

## Run it

```bash
python3 usecases/example/run.py --size sample            # the committed sample, checked
python3 usecases/example/fetch.py                        # mid and full: download once
python3 usecases/example/prep.py --size mid
python3 usecases/example/run.py --size mid --report
```

## Data and licence

<!-- Each source, its licence, and what the sample redistributes. If the data
can name people, say how the sample and the post keep names out. -->
