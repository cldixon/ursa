"""From the raw OpenFlights files to two answers, with pandas and NetworkX:
the ten airports with the highest PageRank (each route weighted by how many
airlines fly it), and the airports that lose every connection when Denver
closes. Run it in the directory holding airports.dat and routes.dat."""

import networkx as nx
import pandas as pd

# routes.dat: one row per airline per route; no header; \N for NULL.
# handoff: files -> DataFrames
airports = pd.read_csv(
    "airports.dat", header=None, usecols=[1, 4], names=["name", "code"], na_values="\\N"
).dropna(subset=["code"])
routes = pd.read_csv(
    "routes.dat", header=None, usecols=[0, 2, 4, 7], names=["airline", "src", "dst", "stops"]
)

# The aggregation: one edge per airport pair, weighted by its airlines.
routes = routes[(routes.stops == 0) & (routes.src != routes.dst)]
routes = routes[routes.src.isin(airports.code) & routes.dst.isin(airports.code)]
edges = routes.groupby(["src", "dst"]).airline.nunique().reset_index(name="airlines")

# handoff: DataFrame -> graph
g = nx.from_pandas_edgelist(edges, "src", "dst", edge_attr="airlines", create_using=nx.DiGraph)

# NetworkX stops when the L1 change is below n * tol; tol / n matches Ursa's tol.
pr = nx.pagerank(g, weight="airlines", max_iter=100, tol=1e-6 / g.number_of_nodes())
# handoff: dict -> DataFrame, to sort and print
top = pd.Series(pr, name="pagerank").rename_axis("code").reset_index()
print(top.sort_values(["pagerank", "code"], ascending=[False, True]).head(10).to_csv(index=False))

# Close Denver: the components of the graph without it.
main_before = max(nx.weakly_connected_components(g), key=len)
open_g = g.subgraph(n for n in g if n != "DEN")
main_after = max(nx.weakly_connected_components(open_g), key=len)
stranded = sorted(main_before - main_after - {"DEN"})
print("code")
print("\n".join(stranded))
