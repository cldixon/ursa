"""From the raw OpenFlights files to two answers, with pandas and igraph:
the ten airports with the highest PageRank (each route weighted by how many
airlines fly it), and the airports that lose every connection when Denver
closes. Run it in the directory holding airports.dat and routes.dat."""

import igraph as ig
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

# handoff: DataFrame -> graph (igraph numbers the vertices; names go in "name")
g = ig.Graph.DataFrame(edges, directed=True, use_vids=False)

pr = g.pagerank(weights="airlines", directed=True)
# handoff: list by vertex index -> DataFrame, to sort and print
top = pd.DataFrame({"code": g.vs["name"], "pagerank": pr})
print(top.sort_values(["pagerank", "code"], ascending=[False, True]).head(10).to_csv(index=False))


# Close Denver: the components of the graph without it. Deleting a vertex
# renumbers the rest, so compare by name, not by index.
def main_component(graph):
    biggest = max(graph.connected_components(mode="weak"), key=len)
    return {graph.vs[i]["name"] for i in biggest}


open_g = g.copy()
open_g.delete_vertices(open_g.vs.find(name="DEN"))
stranded = sorted(main_component(g) - main_component(open_g) - {"DEN"})
print("code")
print("\n".join(stranded))
