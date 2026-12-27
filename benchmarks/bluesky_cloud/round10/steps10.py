"""The steps of benchmark round 10, in the order they run.

Six databases, so that a step that fails cannot spoil another's:

- ``bsky23`` and ``full``: made by ``run.py``'s own setup, with ``run.py``'s own
  steps (imported, not copied), then the extra steps rounds 8 and 9 timed on the
  same databases. These are the numbers to compare with the earlier rounds.
- ``feat``: the bsky23 follows as a Parquet file of their own (graph ``f``, with
  the accounts that follow or are followed as its vertex table) and graphs over
  filtered views of it. A file of its own, because a graph over a filtered view
  uses the index of the whole table only when there is one (URSA-46), and
  bsky23 in ``run.py`` is itself a filter over the file of 2.4 billion.
- ``small``: the follows before 2023-06-01, one a pair (107,689 accounts and
  5,119,823 follows), where exact closeness is feasible.
- ``string``: bsky23 with ids of 32 characters, as long as Bluesky's own.
- ``full`` again, for the new features at full scale.

A step's SQL gives one row wherever it can: a count, and a checksum of whole
numbers, which does not depend on the order of the rows. A checksum of an integer
column is a hash to compare exactly; a sum of floats can differ in its last digits.
"""

from __future__ import annotations

import sys
from dataclasses import dataclass, field
from pathlib import Path

# The accounts run.py's steps start from; all are in bsky23.
HUB, MID, SRC, DST = 6987779, 33127650, 7078889, 25003023
WEIGHT_R9 = '("from" * 2654435761 + "to") % 100'  # round 9's synthetic weight
WEIGHT = "1 + (src * 2654435761 + dst) % 100"  # the same, never 0


@dataclass
class S:
    name: str
    db: str  # which database, "" for a shell step
    group: str
    sql: str
    timeout: float = 600
    repeat: int = 1
    fn: str = ""  # skip the step, with a note, unless ursa_functions() has it
    setting: str = ""  # skip the step unless this SET statement is accepted
    needs: tuple[str, ...] = ()  # steps that must have ended ok
    slow: bool = False  # expected to reach its timeout; that is its result
    expect: list[str] | None = None
    rel_tol: float = 0.0
    cmd: list[str] = field(default_factory=list)  # a shell step's command
    note: str = ""


def isum(col: str, where: str = "") -> str:
    """A checksum of an integer column by node: exact, in any row order."""
    return f"sum((id % 10007) * (CAST({col} AS BIGINT) % 1000003)){where}"


def esum(col: str) -> str:
    """The same for a result with a row per edge."""
    return f"sum(((src * 31 + dst) % 10007) * (CAST({col} AS BIGINT) % 1000003))"


def per_node(call: str, col: str, isint: bool = False) -> str:
    val = isum(col) if isint else f"sum({col})"
    return f"SELECT count(*) AS n, max({col}) AS top, {val} AS checksum FROM {call}"


# --- the standard steps, and what rounds 8 and 9 added to them ------------------


def standard(run, db: str, before: str | None, data: Path, only_g: bool) -> list[S]:
    """run.py's steps for one database: its setup, then its plan."""
    work = data / db
    nodes, users = work / "data" / run.NODES, work / "users.parquet"
    setup = [
        S("vertex_parquet", db, "setup", f"COPY (FROM read_csv('{nodes}')) TO '{users}'"),
        S(
            "define",
            db,
            "setup",
            "SET ursa.index_storage_limit = '512GiB';" + run.setup_sql(work, before, "parquet"),
            needs=(f"{db}.vertex_parquet",),
        ),
    ]
    out = list(setup)
    for s in run.steps(before):
        if only_g and (s.graph != "g" or s.group == "check"):
            continue
        out.append(
            S(
                s.name,
                db,
                "standard",
                s.sql,
                timeout=3600,  # run.py's default
                needs=(f"{db}.define",),
                expect=s.expect,
                rel_tol=s.rel_tol,
            )
        )
    # At full scale the counts every round since 6 has found.
    if before is None:
        known = {
            "build_g": ["39650447", "2416311437", "3209457", "0"],
            "triangles_g": ["1679343124425"],
            "hop_1": ["3886"],
            "hop_2": ["890250"],
            "match_1edge_g": ["3919"],
            "match_2edge_g": ["2363766"],
            "mutuals": ["2764", "2715"],
            "any_shortest": ["2", f"{SRC} 36081159 {DST}"],
            "hist_1_3": ["3886 886365 15458949"],
        }
        for s in out:
            s.expect = known.get(s.name, s.expect)
    return out


def earlier_rounds(db: str) -> list[S]:
    """What rounds 8 and 9 timed beside run.py's steps, on the same databases."""
    full = db == "full"
    need = (f"{db}.define",)
    n = 1 if full else 3
    path = f"SELECT count(*), max(cost) FROM shortest_path(g, source => {SRC}, target => {DST}"

    def s(name: str, sql: str, **kw) -> S:
        return S(name, db, "earlier", sql, needs=need, **{"timeout": 1800, **kw})

    out = [
        s("pagerank_again", "SELECT count(*), max(pagerank) FROM pagerank(g)", repeat=n),
        # The first run loads the weights and stores them; the later ones read them.
        s(
            "pagerank_weighted",
            f"SELECT count(*), max(pagerank) FROM pagerank(g, weight => {WEIGHT_R9})",
            repeat=2 if full else 3,
        ),
        s(
            "louvain_default",
            "SELECT count(*), count(DISTINCT louvain) FROM louvain(g, seed => 1)",
        ),
        s(
            "label_propagation_parallel",
            "SELECT count(*), count(DISTINCT label_propagation) "
            "FROM label_propagation(g, seed => 1, parallel => true)",
        ),
        s(
            "wcc_distinct",
            "SELECT count(DISTINCT connected_components) FROM connected_components(g)",
        ),
        s(
            "scc_distinct",
            "SELECT count(DISTINCT connected_components) "
            "FROM connected_components(g, mode => 'strong')",
        ),
        s(
            "degree_top",
            "SELECT id, degree FROM degree(g) WHERE degree > 2 ORDER BY degree LIMIT 20",
            repeat=3,
        ),
        s("path_out", path + ")", repeat=2),
        # The first call builds and stores the reverse adjacency.
        s("path_both", path + ", direction => 'both')", repeat=2),
        s(
            "hop_in",
            f"SELECT count(*) FROM hop(g, seeds => [{HUB}], steps => 1, direction => 'in')",
        ),
    ]
    if full:
        out.insert(
            6,
            s(
                "label_propagation_serial",
                "SELECT count(*), count(DISTINCT label_propagation) "
                "FROM label_propagation(g, seed => 1)",
            ),
        )
    else:
        # At full scale run.py's own triangles_g takes 8 minutes; once is enough.
        out.insert(
            0,
            s(
                "triangles_max",
                "SELECT sum(triangle_count), max(triangle_count) FROM triangle_count(g)",
                expect=["3689098854", "8119232"],
                repeat=n,
            ),
        )
        early = "CREATE OR REPLACE VIEW follows_early AS SELECT * FROM follows "
        keys = "SOURCE KEY (from) REFERENCES users (id) DESTINATION KEY (to) REFERENCES users (id)"
        out += [
            s(
                "clustering",
                "SELECT sum(clustering_coefficient) FROM clustering_coefficient(g)",
                expect=["657037.893115"],
                rel_tol=1e-9,
                repeat=3,
            ),
            s(
                "define_early",
                early + "WHERE date_followed < DATE '2023-04-11';"
                "CREATE OR REPLACE PROPERTY GRAPH early VERTEX TABLES (users) "
                f"EDGE TABLES (follows_early {keys});"
                "CREATE OR REPLACE PROPERTY GRAPH early_e EDGE TABLES "
                "(follows_early SOURCE KEY (from) DESTINATION KEY (to))",
            ),
        ]
        for g in ("early", "early_e"):  # round 9's item 3
            for f in ("betweenness", "closeness"):
                step = s(f"{f}_{g}", f"SELECT count(*), sum({f}) FROM {f}({g})", repeat=2)
                step.needs = (f"{db}.define_early",)
                out.append(step)
    return out


# --- the new features ------------------------------------------------------------


def feature_setup(follows: Path, users: Path, d: Path) -> list[S]:
    edges, accounts = d / "bsky23.parquet", d / "accounts.parquet"
    keys = (
        "SOURCE KEY (src) REFERENCES accounts (id) DESTINATION KEY (dst) REFERENCES accounts (id)"
    )
    views = {
        # URSA-46: about half and about nine tenths of the follows.
        "half": "followed < DATE '2023-10-01'",
        "most": "(src * 31 + dst) % 10 <> 0",
        "dag": "src < dst",  # no cycles, for the dependency functions
        "modes": "src % 2 = 1 AND dst % 2 = 0",  # two sides, for the two-mode ones
    }
    # A mask needs the parent's vertex table, or that neither graph has one.
    whole = {"half", "most"}
    graphs = "".join(
        f"CREATE VIEW follows_{v} AS SELECT * FROM follows WHERE {w};"
        + (
            f"CREATE PROPERTY GRAPH f_{v} VERTEX TABLES (accounts KEY (id)) "
            f"EDGE TABLES (follows_{v} {keys});"
            if v in whole
            else f"CREATE PROPERTY GRAPH f_{v} EDGE TABLES "
            f"(follows_{v} SOURCE KEY (src) DESTINATION KEY (dst));"
        )
        for v, w in views.items()
    )
    return [
        S(
            "make_edges",
            "feat",
            "setup",
            f'COPY (SELECT "from" AS src, "to" AS dst, date_followed AS followed '
            f"FROM '{follows}' WHERE date_followed < DATE '2024-01-01') TO '{edges}'",
            1200,
        ),
        S(
            "make_accounts",
            "feat",
            "setup",
            f'COPY (SELECT u.id, u."date-created" AS created, u.active, u.status '
            f"FROM (SELECT src AS id FROM '{edges}' UNION SELECT dst FROM '{edges}') e "
            f"JOIN '{users}' u ON u.id = e.id ORDER BY u.id) TO '{accounts}'",
            1200,
            needs=("feat.make_edges", "bsky23.vertex_parquet"),
        ),
        S(
            "define",
            "feat",
            "setup",
            f"CREATE VIEW follows AS FROM '{edges}'; CREATE VIEW accounts AS FROM '{accounts}';"
            "CREATE PROPERTY GRAPH f VERTEX TABLES (accounts KEY (id)) "
            f"EDGE TABLES (follows {keys});" + graphs,
            needs=("feat.make_accounts",),
        ),
        S(
            "build",
            "feat",
            "setup",
            "SELECT n_nodes, n_edges, n_components, n_dropped_edges FROM describe(f, full => true)",
            needs=("feat.define",),
        ),
    ]


def features() -> list[S]:
    out: list[S] = []

    def s(name: str, group: str, sql: str, timeout: float = 600, **kw) -> None:
        kw.setdefault("needs", ("feat.build",))
        out.append(S(name, "feat", group, sql, timeout, **kw))

    # 0.16, rounds 5 to 7: never run on this graph either.
    s("hits", "round 5-7", "SELECT count(*), max(hub), max(authority) FROM hits(f)")
    s("eigenvector", "round 5-7", per_node("eigenvector(f)", "eigenvector"))
    s("katz", "round 5-7", per_node("katz(f, alpha => 0.0001)", "katz"))
    s("strength", "round 5-7", per_node(f"strength(f, weight => {WEIGHT})", "strength"), repeat=2)
    s("robustness", "round 5-7", per_node("robustness(f)", "largest_component", True))
    s("transitivity", "round 5-7", "SELECT * FROM transitivity(f)")
    s("assortativity", "round 5-7", "SELECT * FROM assortativity(f)")
    s("neighbor_degree", "round 5-7", per_node("avg_neighbor_degree(f)", "avg_neighbor_degree"))
    s(
        "clustering_weighted",
        "round 5-7",
        per_node(f"clustering_coefficient(f, weight => {WEIGHT})", "clustering_coefficient"),
        300,
        slow=True,
        note="over 240 s on 20M R-MAT edges with 4 cores, mostly on one",
    )
    s("efficiency_sampled", "round 5-7", "SELECT * FROM efficiency(f, sample => 0.0001)")
    s(
        "personalized_pagerank",
        "round 5-7",
        per_node(f"personalized_pagerank(f, seeds => [{MID}, {SRC}])", "personalized_pagerank"),
    )
    s(
        "max_flow_3_steps",
        "round 5-7",
        f"SELECT * FROM max_flow(f, source => {MID}, target => {HUB}, max_steps => 3)",
    )
    s(
        "exclude_hub",
        "round 5-7",
        "SELECT count(*), count(DISTINCT connected_components) "
        f"FROM connected_components(f, exclude => {HUB})",
    )
    s(
        "close_5_hubs",
        "round 5-7",
        "SELECT h.id, count(DISTINCT c.connected_components) AS parts "
        "FROM (SELECT id FROM degree(f, direction => 'in') ORDER BY degree DESC, id LIMIT 5) h, "
        "LATERAL connected_components(f, exclude => h.id) c GROUP BY h.id ORDER BY h.id",
    )
    s(
        "partition_by_month",
        "round 5-7",
        "SELECT count(*) AS n, count(DISTINCT partition) AS months, sum(pagerank) AS checksum "
        "FROM pagerank(f, partition => extract(month FROM followed))",
    )

    # Round 8.
    s(
        "hop_set",
        "round 8",
        f"SELECT count(*) AS n, {isum('distance')} AS checksum FROM hop(f, seeds => "
        "(SELECT id FROM accounts ORDER BY id LIMIT 1000), steps => 2, per_seed => false)",
    )
    s(
        "hop_each",
        "round 8",
        f"SELECT count(*) AS n, {isum('distance')} AS checksum FROM hop(f, seeds => "
        "(SELECT id FROM accounts ORDER BY id LIMIT 1000), steps => 2)",
    )
    dist = f"SELECT count(*) AS n, max(distance) AS farthest, {isum('distance')} AS checksum "
    dist += "FROM distances"
    s("distances_one", "round 8", f"{dist}(f, source => {SRC}, weight => {WEIGHT})", repeat=2)
    s(
        "distances_set",
        "round 8",
        f"{dist}(f, source => (SELECT id FROM accounts ORDER BY id LIMIT 1000), "
        f"weight => {WEIGHT})",
    )
    sim = "SELECT count(*) AS n, sum(shared) AS shared, sum(similarity) AS checksum"
    s(
        "similarity_seeds",
        "round 8",
        f"{sim} FROM node_similarity(f, seeds => (SELECT id FROM accounts ORDER BY id "
        "LIMIT 100), top_k => 10)",
    )
    s(
        "similarity_pairs",
        "round 8",
        f"{sim} FROM node_similarity(f, metric => 'adamic_adar', pairs => "
        "(SELECT src, dst FROM follows ORDER BY followed, src, dst LIMIT 100))",
    )
    s(
        "similarity_all_cutoff",
        "round 8",
        f"{sim} FROM node_similarity(f, top_k => 10, degree_cutoff => 100)",
    )
    s(
        "topological_sort",
        "round 8",
        f"SELECT count(*) AS n, max(layer) AS layers, {isum('layer')} AS checksum "
        "FROM topological_sort(f_dag)",
    )
    s("find_cycle", "round 8", "SELECT count(*) FROM find_cycle(f)")
    s("longest_path", "round 8", "SELECT count(*), max(cost) FROM longest_path(f_dag)")
    tree = "SELECT count(*) AS n, sum(weight) AS total FROM spanning_tree"
    s("spanning_tree", "round 8", f"{tree}(f)")
    s("spanning_tree_weighted", "round 8", f"{tree}(f, weight => {WEIGHT})", repeat=2)

    # Round 9.
    s(
        "leiden",
        "round 9",
        "SELECT count(*), count(DISTINCT leiden) FROM leiden(f, seed => 1)",
        900,
    )
    s(
        "modularity",
        "round 9",
        "SELECT * FROM modularity(f, communities => (SELECT id, louvain FROM "
        "louvain(f, seed => 1)))",
    )
    s(
        "community_stats",
        "round 9",
        "SELECT count(*), max(size), min(conductance) FROM community_stats(f, communities => "
        "(SELECT id, louvain FROM louvain(f, seed => 1)))",
    )
    paths = "SELECT count(DISTINCT path) AS paths, count(*) AS n, max(cost) AS cost FROM"
    ends = f"source => {SRC}, target => {DST}"
    s("k_paths", "round 9", f"{paths} k_shortest_paths(f, {ends}, k => 20)")
    s(
        "k_paths_weighted",
        "round 9",
        f"{paths} k_shortest_paths(f, {ends}, k => 20, weight => {WEIGHT})",
    )
    s("all_paths", "round 9", f"{paths} all_shortest_paths(f, {ends})")
    s(
        "projection_cutoff",
        "round 9",
        "SELECT count(*) AS n, sum(shared) AS shared, sum(weight) AS checksum "
        "FROM bipartite_projection(f_modes, metric => 'newman', min_shared => 2, "
        "degree_cutoff => 50)",
    )
    s(
        "bipartite_sets",
        "round 9",
        "SELECT side, count(*) FROM bipartite_sets(f_modes) GROUP BY side ORDER BY side",
    )
    s("max_matching", "round 9", "SELECT count(*) FROM max_matching(f_modes)")

    # Round 10.
    few = "(SELECT id FROM accounts ORDER BY id LIMIT 16)"
    s(
        "betweenness_subset",
        "round 10",
        per_node(
            f"betweenness_subset(f, source => {few}, target => [{HUB}, {DST}])",
            "betweenness_subset",
        ),
    )
    s(
        "betweenness_sampled",
        "round 10",
        per_node("betweenness(f, sample => 0.0001, seed => 1, normalized => true)", "betweenness"),
        900,
    )
    s(
        "labels_known",
        "round 10",
        "SELECT count(*), count(label_propagation), count(DISTINCT label_propagation) FROM "
        "label_propagation(f, seed => 1, labels => (SELECT id, id / 1000 % 50 FROM accounts "
        "WHERE id % 1000 = 7))",
    )
    s(
        "labels_weighted",
        "round 10",
        "SELECT count(*), count(DISTINCT label_propagation) FROM "
        f"label_propagation(f, seed => 1, weight => {WEIGHT})",
        900,
    )
    s(
        "louvain_level_0",
        "round 10",
        "SELECT count(*), count(DISTINCT louvain) FROM louvain(f, seed => 1, level => 0)",
    )
    s(
        "louvain_initial",
        "round 10",
        "SELECT count(*), count(DISTINCT louvain) FROM louvain(f, seed => 1, initial => "
        "(SELECT id, connected_components FROM connected_components(f)))",
    )
    s(
        "assortativity_values",
        "round 10",
        "SELECT * FROM assortativity(f, attribute => status)",
    )
    s(
        "mixing_matrix",
        "round 10",
        "SELECT * FROM mixing_matrix(f, attribute => status) ORDER BY 1, 2",
    )
    s("rich_club", "round 10", "SELECT count(*), max(degree), max(rich_club) FROM rich_club(f)")
    walk = (
        "SELECT count(*) AS n, count(DISTINCT id) AS seen FROM random_walk(f, seeds => "
        "(SELECT id FROM accounts ORDER BY id LIMIT 100000), steps => 10, random_seed => 1"
    )
    s("walk", "round 10", f"{walk})")
    s("walk_weighted", "round 10", f"{walk}, weight => {WEIGHT})")
    s("walk_node2vec", "round 10", f"{walk}, return_factor => 0.25, in_out_factor => 4.0)")
    s(
        "walk_restart",
        "round 10",
        f"{walk}, restart => 0.15, direction => 'both')",
    )
    s(
        "group_betweenness",
        "round 10",
        f"SELECT * FROM group_betweenness(f, nodes => [{HUB}, {MID}])",
        120,
        slow=True,
        note="searches from every node outside the set",
    )

    # Round 11.
    edge = "SELECT count(*) AS n, max({0}) AS top, " + esum("{0}") + " AS checksum FROM {1}(f)"
    s("edge_support", "round 11", edge.format("support", "edge_support"), 900)
    s("truss_number", "round 11", edge.format("truss_number", "truss_number"), 1200)
    s(
        "biconnected",
        "round 11",
        "SELECT count(*), count(DISTINCT component) FROM biconnected_components(f)",
    )
    s("node_connectivity", "round 11", f"SELECT * FROM node_connectivity(f, {ends})")
    s("min_node_cut", "round 11", f"SELECT count(*) FROM min_node_cut(f, {ends})")
    s(
        "global_min_cut",
        "round 11",
        "SELECT cut_weight, side, count(*) FROM global_min_cut(f, exclude => "
        "(SELECT id FROM core_number(f) WHERE core_number < 3)) GROUP BY cut_weight, side "
        "ORDER BY side",
    )
    s("reciprocity", "round 11", "SELECT * FROM reciprocity(f)")
    s("node_reciprocity", "round 11", per_node("node_reciprocity(f)", "node_reciprocity"))
    s("dyad_census", "round 11", "SELECT * FROM dyad_census(f) ORDER BY dyad")
    s("triad_census", "round 11", "SELECT * FROM triad_census(f) ORDER BY triad", 900)
    s(
        "directed_triangles",
        "round 11",
        "SELECT count(*), sum(cycles), sum(feed_forward) FROM directed_triangles(f)",
        900,
    )
    s(
        "maximal_cliques",
        "round 11",
        "SELECT count(*), max(size) FROM maximal_cliques(f, max_cliques => 20000000)",
        120,
        slow=True,
        note="most likely an error, as there are more than max_cliques; `small` has its own run",
    )

    # Round 12.
    for weighted in (False, True):
        w = f", weight => {WEIGHT}" if weighted else ""
        tail = "_weighted" if weighted else ""
        s(f"constraint{tail}", "round 12", per_node(f"constraint(f{w})", '"constraint"'), 900)
        s(
            f"effective_size{tail}",
            "round 12",
            per_node(f"effective_size(f{w})", "effective_size"),
            300 if weighted else 900,
            slow=weighted,
            note="128 s on 20M R-MAT edges with 4 cores, mostly on one" if weighted else "",
        )
    s("local_efficiency", "round 12", per_node("local_efficiency(f)", "local_efficiency"), 900)
    s(
        "local_bridges",
        "round 12",
        "SELECT count(*), max(span), count(span) FROM local_bridges(f)",
        900,
    )
    s(
        "rewire",
        "round 12",
        "SELECT count(*) AS n, sum((src * 31 + dst) % 1000003) AS checksum "
        "FROM rewire(f, seed => 1)",
        900,
    )
    s(
        "fastrp",
        "round 12",
        "SELECT count(*), sum(embedding[1]) FROM fastrp(f, dimensions => 128, seed => 1)",
    )
    for name, call in {
        "erdos_renyi": "erdos_renyi(n => 10000000, m => 100000000, seed => 1)",
        "barabasi_albert": "barabasi_albert(n => 10000000, m => 10, seed => 1)",
        "watts_strogatz": "watts_strogatz(n => 10000000, k => 10, p => 0.1, seed => 1)",
        "rmat": "rmat(scale => 23, edge_factor => 12, seed => 1)",
        "block_model": "stochastic_block_model(sizes => [100000, 200000, 300000], "
        "p_in => 0.0005, p_out => 0.00001, seed => 1)",
    }.items():
        s(
            f"make_{name}",
            "round 12",
            f"SELECT count(*) AS n, sum((src * 31 + dst) % 1000003) AS checksum FROM {call}",
        )

    # Round 13.
    s("trophic_level", "round 13", per_node("trophic_level(f_dag)", "trophic_level"))
    s("trophic_level_cyclic", "round 13", per_node("trophic_level(f)", "trophic_level"))
    s("trophic_incoherence", "round 13", "SELECT * FROM trophic_incoherence(f_dag)")
    s("flow_hierarchy", "round 13", "SELECT * FROM flow_hierarchy(f)")
    s("reaching", "round 13", per_node("reaching_centrality(f)", "reaching_centrality"))
    s("reaching_global", "round 13", "SELECT * FROM global_reaching_centrality(f)")
    for how in ("largest_first", "smallest_last", "dsatur"):
        s(
            f"coloring_{how}",
            "round 13",
            per_node(f"coloring(f, strategy => '{how}')", "color", True),
        )
    s(
        "independent_set",
        "round 13",
        "SELECT count(*), count(*) FILTER (WHERE independent_set) FROM independent_set(f)",
    )
    s(
        "algebraic_connectivity",
        "round 13",
        "SELECT * FROM algebraic_connectivity(f, seed => 1, exclude => "
        "(SELECT id FROM connected_components(f) WHERE connected_components <> 0))",
    )
    s(
        "fiedler",
        "round 13",
        "SELECT count(*), count(*) FILTER (WHERE fiedler > 0), max(fiedler) "
        "FROM fiedler(f, seed => 1)",
    )

    # Round 14.
    reach = "SELECT count(*) AS n, max(arrival) AS last, max(hops) AS hops, "
    reach += isum("hops") + " AS checksum FROM temporal_reach(f"
    s("temporal_reach", "round 14", f"{reach}, seeds => {MID}, time => followed)", repeat=2)
    s(
        "earliest_arrival",
        "round 14",
        f"SELECT count(*), max(arrival) FROM earliest_arrival(f, {ends}, time => followed)",
    )
    spread = "seeds => (SELECT id FROM accounts ORDER BY id LIMIT 100), probability => 0.01"
    s(
        "cascade",
        "round 14",
        "SELECT count(*), sum(reached_share), max(mean_step) "
        f"FROM cascade(f, {spread}, runs => 256, seed => 1)",
    )
    s(
        "cascade_size",
        "round 14",
        f"SELECT * FROM cascade_size(f, {spread}, runs => 256, seed => 1)",
    )
    s(
        "sir",
        "round 14",
        "SELECT count(*), max(infected), max(recovered) FROM sir(f, seeds => "
        "(SELECT id FROM accounts ORDER BY id LIMIT 100), beta => 0.01, gamma => 0.2, "
        "steps => 50, runs => 256, seed => 1)",
    )
    s("voterank", "round 14", "SELECT string_agg(id, ' ' ORDER BY rank) FROM voterank(f, k => 10)")
    s(
        "influence",
        "round 14",
        "SELECT string_agg(id, ' ' ORDER BY rank), max(expected_spread) "
        "FROM influence_maximization(f, k => 5, probability => 0.001, runs => 64, seed => 1)",
        900,
    )

    # Closeness on 2.5 million nodes: exact is out of reach; samples of about
    # 1,000, 4,000 and 16,000 against the exact scores of the top 10 (URSA-218).
    s(
        "closeness_exact",
        "closeness",
        "SELECT count(*), max(closeness) FROM closeness(f, direction => 'both')",
        180,
        slow=True,
        note="a search from every node: hours",
    )
    for tag, frac in {"1k": 0.0004, "4k": 0.0016, "16k": 0.0064}.items():
        s(
            f"closeness_sample_{tag}",
            "closeness",
            per_node(
                f"closeness(f, direction => 'both', sample => {frac}, seed => 1)", "closeness"
            ),
            900,
        )
    for f in ("closeness", "harmonic"):
        s(
            f"{f}_top_10",
            "closeness",
            f"SELECT * FROM {f}_top_k(f, k => 10, direction => 'both') ORDER BY rank",
            900,
            fn=f"{f}_top_k",
        )
    s(
        "closeness_top_error",
        "closeness",
        "SELECT count(*) AS n, max(abs(s.closeness - t.closeness) / t.closeness) AS worst, "
        "avg(abs(s.closeness - t.closeness) / t.closeness) AS mean "
        "FROM closeness_top_k(f, k => 100, direction => 'both') t "
        "JOIN closeness(f, direction => 'both', sample => 0.0004, seed => 1) s ON s.id = t.id",
        1200,
        fn="closeness_top_k",
    )

    out += patterns("feat", "f", "accounts", "follows", ("feat.build",), 600)
    out += mask_steps("feat", "f_half", ("feat.build",), 600)
    out += mask_steps("feat", "f_most", ("feat.build",), 600)
    # A repeated call in one session, with the clock before, between and after
    # (URSA-99, if the result cache is in).
    s("pagerank_twice", "repeated", twice("pagerank(f)", "pagerank"), 600)
    s(
        "wcc_twice",
        "repeated",
        twice("connected_components(f)", "connected_components"),
        600,
    )
    # The compressed layout (URSA-83; its faster decode is x86-64 only).
    for name, call, col in (
        ("pagerank", "pagerank(f)", "pagerank"),
        ("wcc", "connected_components(f)", "connected_components"),
    ):
        s(
            f"compressed_{name}",
            "layout",
            f"SET ursa.index_layout = 'compressed'; SELECT count(*), max({col}) FROM {call}",
            repeat=2,
        )
    return out


def twice(call: str, col: str) -> str:
    q = f"SELECT count(*) AS n, max({col}) AS top FROM {call}"
    return f"SELECT now() AS t; {q}; SELECT now() AS t; {q}; SELECT now() AS t"


def patterns(db: str, g: str, v: str, e: str, needs: tuple[str, ...], timeout: float) -> list[S]:
    """GRAPH_TABLE at scale: nodes bound by a query or a join (URSA-215), chains
    from a known node (URSA-79), and counts and triangles on the index (URSA-80)."""
    created = "created" if v == "accounts" else '"date-created"'
    ten = f"(SELECT * FROM (VALUES ({MID}), ({SRC}), ({DST})) t(id))"
    bound = {
        # The start is bound by a subquery on its key.
        "anchor_in_values": f"MATCH (a:{v} WHERE a.id IN {ten})-[:{e}]->(b:{v})-[:{e}]->(c:{v})",
        # By a subquery that reads a table.
        "anchor_in_table": f"MATCH (a:{v} WHERE a.id IN (SELECT id FROM {v} ORDER BY id LIMIT 20))"
        f"-[:{e}]->(b:{v})-[:{e}]->(c:{v})",
        # The bound node is at the far end.
        "anchor_at_end": f"MATCH (a:{v})-[:{e}]->(b:{v})-[:{e}]->(c:{v} WHERE c.id IN "
        f"(SELECT {SRC}))",
        # A path pattern goes on from a searched path.
        "anchor_after_search": f"MATCH ANY SHORTEST (a:{v} WHERE a.id IN (SELECT {SRC}))"
        f"-[:{e}]->{{1,2}}(b:{v}), (b)-[:{e}]->(c:{v} WHERE c.id = {DST})",
    }
    out = []

    def s(name: str, group: str, sql: str, t: float = timeout, **kw) -> None:
        out.append(S(name, db, group, sql, t, needs=needs, **kw))

    for name, match in bound.items():
        s(
            name,
            "patterns",
            f"SELECT count(*) AS n, min(c_created) AS first, sum(c % 1000003) AS checksum "
            f"FROM GRAPH_TABLE ({g} {match} COLUMNS (a.id AS a, b.id AS b, c.id AS c, "
            f"c.{created} AS c_created))",
        )
    s(
        "anchor_join",
        "patterns",
        f"SELECT count(*) AS n, sum(p.b % 1000003) AS checksum FROM {ten} w JOIN GRAPH_TABLE "
        f"({g} MATCH (a:{v})-[:{e}]->(b:{v}) COLUMNS (a.id AS a, b.id AS b, b.status AS status)) "
        "p ON p.a = w.id",
        note="the join is outside the pattern, so the pattern itself has no bound node",
    )
    s(
        "anchor_no_expand",
        "patterns",
        "SET ursa.pattern_expand = false; SELECT count(*) AS n, min(c_created) AS first, "
        f"sum(c % 1000003) AS checksum FROM GRAPH_TABLE ({g} {bound['anchor_in_values']} "
        f"COLUMNS (a.id AS a, b.id AS b, c.id AS c, c.{created} AS c_created))",
        note="anchor_in_values planned as before URSA-79",
    )
    chain = f"MATCH (a:{v} WHERE a.id = {MID})-[:{e}]->(b:{v})-[:{e}]->(c:{v})"
    s(
        "chain_property",
        "patterns",
        f"SELECT count(*), min(c_created) FROM GRAPH_TABLE ({g} {chain} "
        f"COLUMNS (c.{created} AS c_created))",
        repeat=2,
    )
    s(
        "chain_limit",
        "patterns",
        f"SELECT count(*) FROM (SELECT * FROM GRAPH_TABLE ({g} {chain} "
        f"COLUMNS (c.id AS c, c.{created} AS c_created)) LIMIT 10)",
        repeat=2,
    )
    s(
        "walks_1_3",
        "patterns",
        f"SELECT steps, count(*) FROM GRAPH_TABLE ({g} MATCH p = (a:{v} WHERE a.id = {MID})"
        f"-[:{e}]->{{1,3}}(b:{v}) COLUMNS (path_length(p) AS steps)) GROUP BY steps ORDER BY steps",
    )
    if db == "feat":
        s(
            "cycles_of_3",
            "patterns",
            f"SELECT count(*) FROM GRAPH_TABLE ({g} MATCH (a:{v})-[:{e}]->(b:{v})-[:{e}]->(c:{v})"
            f"-[:{e}]->(a) COLUMNS (a.id AS a))",
            900,
        )
        s(
            "mutual_pairs",
            "patterns",
            f"SELECT count(*) FROM GRAPH_TABLE ({g} MATCH (a:{v})-[:{e}]->(b:{v})-[:{e}]->(a) "
            "COLUMNS (a.id AS a))",
            900,
            note="the pattern usecases/bluesky warns about for memory",
        )
    return out


def mask_steps(db: str, g: str, needs: tuple[str, ...], timeout: float) -> list[S]:
    """A graph over a filtered view: from the whole graph's index through a mask
    of its edges, and with the subgraph's own index (URSA-46). The answers must match."""
    calls = {
        "degree": f"SELECT count(*), max(degree), {isum('degree')} FROM degree({g})",
        "wcc": f"SELECT count(*), count(DISTINCT connected_components) "
        f"FROM connected_components({g})",
        "core": f"SELECT count(*), max(core_number), {isum('core_number')} FROM core_number({g})",
    }
    out = [
        S(f"mask_{g}_{name}", db, "mask", sql, timeout, repeat=2, needs=needs)
        for name, sql in calls.items()
    ]
    # Last, as these build and store an index for the subgraph.
    out += [
        S(
            f"own_{g}_{name}",
            db,
            "mask",
            f"SET ursa.subgraph_mask = false; {sql}",
            timeout,
            repeat=2,
            needs=needs,
        )
        for name, sql in calls.items()
    ]
    return out


# --- closeness against exact, on the small cut --------------------------------------


def small(edges: Path, d: Path) -> list[S]:
    target = d / "edges.parquet"
    err = "abs(s.closeness - e.closeness) / e.closeness"
    compare = (
        "WITH e AS (SELECT id, closeness, row_number() OVER (ORDER BY closeness DESC, id) AS r "
        "FROM '{0}/exact.parquet'), s AS (SELECT id, closeness, row_number() OVER "
        "(ORDER BY closeness DESC, id) AS r FROM closeness(s, direction => 'both', "
        "sample => {1}, seed => 1)) "
        f"SELECT count(*) AS n, avg({err}) AS mean, approx_percentile_cont({err}, 0.5) AS median, "
        f"approx_percentile_cont({err}, 0.99) AS p99, max({err}) AS worst, "
        f"max({err}) FILTER (WHERE e.r <= 100) AS worst_of_top_100, "
        "count(*) FILTER (WHERE e.r <= 100 AND s.r <= 100) AS top_100_found "
        "FROM e JOIN s ON s.id = e.id WHERE e.closeness > 0"
    )
    out = [
        S(
            "make_edges",
            "small",
            "setup",
            f"COPY (SELECT src, dst, min(followed) AS followed FROM '{edges}' "
            "WHERE followed < DATE '2023-06-01' AND src <> dst GROUP BY src, dst "
            f"ORDER BY src, dst) TO '{target}'",
            needs=("feat.make_edges",),
        ),
        S(
            "define",
            "small",
            "setup",
            f"CREATE VIEW ties AS FROM '{target}';"
            "CREATE PROPERTY GRAPH s EDGE TABLES (ties SOURCE KEY (src) DESTINATION KEY (dst));"
            "SELECT n_nodes, n_edges FROM describe(s)",
            needs=("small.make_edges",),
        ),
        S(
            "closeness_exact",
            "small",
            "closeness",
            "COPY (SELECT id, closeness FROM closeness(s, direction => 'both')) "
            f"TO '{d}/exact.parquet'",
            1800,
            needs=("small.define",),
        ),
    ]
    for tag, frac in {"250": 0.00232, "1k": 0.0093, "4k": 0.037}.items():
        call = f"closeness(s, direction => 'both', sample => {frac}, seed => 1)"
        out += [
            S(
                f"closeness_sample_{tag}",
                "small",
                "closeness",
                f"SELECT count(*), max(closeness) FROM {call}",
                repeat=2,
                needs=("small.define",),
            ),
            S(
                f"closeness_error_{tag}",
                "small",
                "closeness",
                compare.format(d, frac),
                needs=("small.closeness_exact",),
            ),
        ]
    for k in (10, 100):
        out.append(
            S(
                f"closeness_top_{k}",
                "small",
                "closeness",
                "SELECT count(*) AS n, count(*) FILTER (WHERE e.closeness = t.closeness) AS same, "
                f"min(t.closeness) AS last FROM closeness_top_k(s, k => {k}, "
                "direction => 'both') t "
                f"JOIN '{d}/exact.parquet' e ON e.id = t.id",
                fn="closeness_top_k",
                needs=("small.closeness_exact",),
            )
        )
    out.append(
        S(
            "maximal_cliques",
            "small",
            "round 11",
            "SELECT count(*), max(size) FROM maximal_cliques(s, min_size => 5, "
            "max_cliques => 100000000)",
            300,
            slow=True,
            needs=("small.define",),
        )
    )
    out.append(
        S(
            "group_betweenness",
            "small",
            "round 10",
            f"SELECT * FROM group_betweenness(s, nodes => [{HUB}, {MID}], direction => 'both')",
            600,
            needs=("small.define",),
        )
    )
    out.append(
        S(
            "eccentricity",
            "small",
            "round 5-7",
            "SELECT count(*), max(eccentricity) FROM eccentricity(s, direction => 'both')",
            600,
            needs=("small.define",),
        )
    )
    return out


# --- string ids ---------------------------------------------------------------------


def string_ids(edges: Path, d: Path) -> list[S]:
    target = d / "edges.parquet"
    q = "'did:plc:' || lpad(CAST({0} AS VARCHAR), 24, '0')"
    key = {k: f"did:plc:{v:024d}" for k, v in {"src": SRC, "dst": DST, "mid": MID}.items()}
    need = ("string.build",)
    path = (
        "SELECT steps, array_to_string(path, ' ') AS path FROM GRAPH_TABLE (t MATCH p = ANY "
        f"SHORTEST (a WHERE a.id = '{key['src']}')-[e]->*(b WHERE b.id = '{key['dst']}') "
        "COLUMNS (path_length(p) AS steps, vertices(p) AS path))"
    )
    queries = {
        # Every id leaves the engine, so its output type shows.
        "pagerank_ids": "SELECT count(*), min(id), max(id), max(pagerank) FROM pagerank(t)",
        "any_shortest": path,
        "search_ids": "SELECT count(*), min(b), max(b) FROM GRAPH_TABLE (t MATCH ANY SHORTEST "
        f"(a WHERE a.id = '{key['mid']}')-[e]->{{1,3}}(b) COLUMNS (b.id AS b))",
        "sort_all": "SELECT count(*), min(r), max(id) FROM (SELECT id, row_number() OVER "
        "(ORDER BY id) AS r FROM degree(t))",
        "sort_top": "SELECT id, degree FROM degree(t) ORDER BY id LIMIT 10",
        "group_ids": "SELECT count(*), max(n) FROM (SELECT id, count(*) AS n FROM degree(t) "
        "GROUP BY id)",
    }
    out = [
        S(
            "make_edges",
            "string",
            "setup",
            f"COPY (SELECT {q.format('src')} AS src, {q.format('dst')} AS dst, followed "
            f"FROM '{edges}') TO '{target}'",
            1200,
            needs=("feat.make_edges",),
        ),
        S(
            "define",
            "string",
            "setup",
            f"CREATE VIEW follows AS FROM '{target}';"
            "CREATE PROPERTY GRAPH t EDGE TABLES (follows SOURCE KEY (src) DESTINATION KEY (dst))",
            needs=("string.make_edges",),
        ),
        S(
            "build",
            "string",
            "setup",
            "SELECT n_nodes, n_edges, n_components, n_dropped_edges FROM describe(t, full => true)",
            needs=("string.define",),
        ),
    ]
    for mode in ("default", "utf8", "view", "dictionary"):
        for name, sql in queries.items():
            if mode == "utf8" and name != "pagerank_ids":
                continue  # the default by its own name: one step shows they are the same
            setting = "" if mode == "default" else f"SET ursa.id_output = '{mode}'"
            out.append(
                S(
                    f"{name}_{mode}",
                    "string",
                    "string ids",
                    f"{setting}; {sql}" if setting else sql,
                    repeat=3,
                    setting=setting,
                    needs=need,
                )
            )
    return out


# --- the use case ---------------------------------------------------------------------


def usecase(repo: Path, raw: Path, d: Path, ursa: str) -> list[S]:
    """usecases/bluesky at `mid` (its cut bsky-5m). Straight from its own scripts:
    `bench-cloud.sh --usecase bluesky --size mid` refuses, as usecase.toml calls
    the size bsky-5m and usecase_cloud.py knows only sample, mid and full."""
    u, py = repo / "usecases" / "bluesky", sys.executable
    cache = ["--cache", str(d / "cache")]
    ursa_arg = ["--ursa", ursa]
    return [
        S(
            "fetch",
            "",
            "use case",
            "",
            1200,
            cmd=[py, str(u / "fetch.py"), "--from", str(raw), *cache],
        ),
        S(
            "prep",
            "",
            "use case",
            "",
            1800,
            cmd=[py, str(u / "prep.py"), "--size", "mid", *cache, *ursa_arg],
            needs=("usecase.fetch",),
        ),
        S(
            "run",
            "",
            "use case",
            "",
            5400,
            cmd=[
                *(py, str(u / "run.py"), "--size", "mid", *cache, *ursa_arg),
                *("--timeout", "900", "--out", str(d / "out")),
            ],
            needs=("usecase.prep",),
            note="each of its queries is a step of its own: usecase.run/NN-name",
        ),
    ]


# --- the new features on the full graph ---------------------------------------------


def full_features() -> list[S]:
    need = ("full.build_g",)
    out: list[S] = []

    def s(name: str, group: str, sql: str, timeout: float = 600, **kw) -> None:
        kw.setdefault("needs", need)
        out.append(S(f"new_{name}", "full", group, sql, timeout, **kw))

    ends = f"source => {SRC}, target => {DST}"
    seeds = "(SELECT id FROM users ORDER BY id LIMIT 1000)"
    s("hits", "round 5-7", "SELECT count(*), max(hub), max(authority) FROM hits(g)", 900)
    s(
        "personalized_pagerank",
        "round 5-7",
        per_node(f"personalized_pagerank(g, seeds => [{MID}, {SRC}])", "personalized_pagerank"),
    )
    s("neighbor_degree", "round 5-7", per_node("avg_neighbor_degree(g)", "avg_neighbor_degree"))
    s(
        "exclude_hub",
        "round 5-7",
        "SELECT count(*), count(DISTINCT connected_components) "
        f"FROM connected_components(g, exclude => {HUB})",
    )
    s(
        "hop_set",
        "round 8",
        f"SELECT count(*) AS n, {isum('distance')} AS checksum FROM hop(g, seeds => {seeds}, "
        "steps => 2, per_seed => false)",
    )
    s(
        "distances_weighted",
        "round 8",
        f"SELECT count(*), max(distance), {isum('distance')} FROM distances(g, source => {SRC}, "
        f"weight => {WEIGHT_R9})",
        repeat=2,
        note="round 9's weight, stored by pagerank_weighted if it fitted",
    )
    s("find_cycle", "round 8", "SELECT count(*) FROM find_cycle(g)")
    s(
        "similarity_seeds",
        "round 8",
        "SELECT count(*), sum(shared), sum(similarity) FROM node_similarity(g, seeds => "
        "(SELECT id FROM users ORDER BY id LIMIT 100), top_k => 10)",
    )
    paths = "SELECT count(DISTINCT path) AS paths, count(*) AS n, max(cost) AS cost FROM"
    s("k_paths", "round 9", f"{paths} k_shortest_paths(g, {ends}, k => 20)")
    s("all_paths", "round 9", f"{paths} all_shortest_paths(g, {ends})")
    s(
        "betweenness_subset",
        "round 10",
        per_node(
            "betweenness_subset(g, source => (SELECT id FROM users ORDER BY id LIMIT 16), "
            f"target => [{HUB}, {DST}])",
            "betweenness_subset",
        ),
    )
    s(
        "walk",
        "round 10",
        "SELECT count(*) AS n, count(DISTINCT id) AS seen FROM random_walk(g, seeds => "
        "(SELECT id FROM users ORDER BY id LIMIT 1000000), steps => 10, random_seed => 1)",
    )
    s("rich_club", "round 10", "SELECT count(*), max(degree), max(rich_club) FROM rich_club(g)")
    s("node_connectivity", "round 11", f"SELECT * FROM node_connectivity(g, {ends})")
    s("reciprocity", "round 11", "SELECT * FROM reciprocity(g)")
    s("dyad_census", "round 11", "SELECT * FROM dyad_census(g) ORDER BY dyad")
    s(
        "fastrp_16",
        "round 12",
        "SELECT count(*), sum(embedding[1]) FROM fastrp(g, dimensions => 16, seed => 1)",
        900,
        note="16 numbers a node, not 128: up to three times 128 would be 61 GB",
    )
    s("flow_hierarchy", "round 13", "SELECT * FROM flow_hierarchy(g)")
    s("reaching", "round 13", per_node("reaching_centrality(g)", "reaching_centrality"), 900)
    s("coloring", "round 13", per_node("coloring(g)", "color", True), 900)
    s(
        "independent_set",
        "round 13",
        "SELECT count(*), count(*) FILTER (WHERE independent_set) FROM independent_set(g)",
    )
    s(
        "temporal_reach",
        "round 14",
        "SELECT count(*), max(arrival), max(hops) FROM temporal_reach(g, "
        f"seeds => {MID}, time => date_followed)",
        repeat=2,
    )
    s(
        "cascade_size",
        "round 14",
        "SELECT * FROM cascade_size(g, seeds => (SELECT id FROM users ORDER BY id LIMIT 100), "
        "probability => 0.001, runs => 64, seed => 1)",
    )
    s("voterank", "round 14", "SELECT string_agg(id, ' ' ORDER BY rank) FROM voterank(g, k => 10)")
    # 0.000025 of 39.65 million nodes is 991 sources.
    s(
        "closeness_sample_1k",
        "closeness",
        per_node("closeness(g, direction => 'both', sample => 0.000025, seed => 1)", "closeness"),
        1800,
    )
    s(
        "closeness_sample_256",
        "closeness",
        per_node("closeness(g, direction => 'both', sample => 0.0000065, seed => 1)", "closeness"),
        900,
    )
    for f in ("closeness", "harmonic"):
        s(
            f"{f}_top_10",
            "closeness",
            f"SELECT * FROM {f}_top_k(g, k => 10, direction => 'both') ORDER BY rank",
            1200,
            fn=f"{f}_top_k",
        )
    s("pagerank_twice", "repeated", twice("pagerank(g)", "pagerank"))
    for p in patterns("full", "g", "users", "follows", need, 600):
        p.name = f"new_{p.name}"
        out.append(p)
    # The follows before 2024-11-25 are about 983 million, two in five.
    s(
        "define_cut",
        "setup",
        "CREATE OR REPLACE VIEW follows_cut AS SELECT * FROM follows "
        "WHERE date_followed < DATE '2024-11-25';"
        "CREATE OR REPLACE PROPERTY GRAPH g_cut VERTEX TABLES (users) EDGE TABLES (follows_cut "
        "SOURCE KEY (from) REFERENCES users (id) DESTINATION KEY (to) REFERENCES users (id))",
    )
    for m in mask_steps("full", "g_cut", ("full.new_define_cut",), 900):
        m.name = f"new_{m.name}"
        out.append(m)
    # In place of 3 more on the whole graph: what needs a pass over an edge list
    # or a row an edge (edge_support, truss_number, triad_census, constraint,
    # leiden, rewire, biconnected_components, spanning_tree with a weight) is on
    # bsky23 only. See the runbook.
    s("spanning_tree", "round 8", "SELECT count(*), sum(weight) FROM spanning_tree(g)", 900)
    # Round 10 found label propagation at twice round 8's time: its default
    # went from 20 sweeps to 100 (URSA-132). These are round 8's 20.
    for name, how in (("parallel", ", parallel => true"), ("serial", "")):
        s(
            f"label_propagation_{name}_20",
            "after round 10",
            "SELECT count(*), count(DISTINCT label_propagation) "
            f"FROM label_propagation(g, seed => 1, max_iter => 20{how})",
            3600,
        )
    # A GROUP BY of more groups than its memory limit holds, which spills
    # (URSA-231): every follow of bsky23 is a group.
    out.append(
        S(
            "new_group_by_spill_2g",
            "bsky23",
            "after round 10",
            "SET datafusion.runtime.memory_limit = '2G';"
            'SELECT count(*), max(n) FROM (SELECT "from", "to", count(*) AS n FROM follows '
            "GROUP BY 1, 2)",
            1200,
            needs=("bsky23.define",),
        )
    )
    out.append(
        S(
            "new_show_memory_limit",
            "bsky23",
            "after round 10",
            "SHOW datafusion.runtime.memory_limit",
            60,
            needs=("bsky23.define",),
        )
    )
    return out


# --- all of it, in order ---------------------------------------------------------------


def plan(run, repo: Path, work: Path, raw: Path, ursa: str) -> list[S]:
    """Every step. ``run`` is benchmarks/bluesky_cloud/run.py, imported."""
    follows, edges = raw / run.FOLLOWS, work / "feat" / "bsky23.parquet"
    stages = {
        "bsky23": [
            *standard(run, "bsky23", "2024-01-01", work, only_g=False),
            *earlier_rounds("bsky23"),
        ],
        "full": [*standard(run, "full", None, work, only_g=True), *earlier_rounds("full")],
        "feat": [
            *feature_setup(follows, work / "bsky23" / "users.parquet", work / "feat"),
            *features(),
        ],
        "small": small(edges, work / "small"),
        "string": string_ids(edges, work / "string"),
        "usecase": usecase(repo, raw, work / "usecase", ursa),
        "full-new": full_features(),
    }
    out: list[S] = []
    for stage, steps in stages.items():
        for s in steps:
            s.name = f"{stage.removesuffix('-new')}.{s.name}"
            out.append(s)
    names = [s.name for s in out]
    twice_named = {n for n in names if names.count(n) > 1}
    if twice_named:
        raise ValueError(f"steps with the same name: {sorted(twice_named)}")
    unknown = {n for s in out for n in s.needs} - set(names)
    if unknown:
        raise ValueError(f"needs steps that do not exist: {sorted(unknown)}")
    # The steps expected to time out go last, so they cannot cost the others their time.
    return [s for s in out if not s.slow] + [s for s in out if s.slow]
