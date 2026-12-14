# Agent usability tests

Can a coding agent that has never seen Ursa pick it up from the binary and the
public docs alone, and get the right answer? This directory is a reusable set of
tasks for finding out, a way to set up a clean workspace for each agent, and a
grader. Rerun it after a docs change or a release and compare the scorecards.

| File | What it is |
|---|---|
| [`cases.toml`](cases.toml) | The tasks: prompt, files, answer shape, expected answer, how to check it, and what each one is really testing |
| [`brief.md`](brief.md) | What every agent is told before the tasks: the rules and what to hand back |
| [`prepare.py`](prepare.py) | Builds a fresh workspace: the data files, `TASKS.md`, an empty `answers.json`, a `log.md` template and a copy of the docs |
| [`grade.py`](grade.py) | Checks a workspace's `answers.json` and output files, and prints a scorecard |
| [`reference.py`](reference.py) | Recomputes every expected answer with NetworkX, so the cases also catch Ursa being wrong |
| [`fixtures/`](fixtures/) | Inputs that are not sample datasets: a semicolon-separated route list and a DuckPGQ script |
| [`runs/`](runs/) | One directory per test session: each agent's answers, log and scorecard, and the findings |

## The cases

Sixteen tasks over the sample datasets in [`datasets/`](../../datasets/), from first contact
to workflows. Each is phrased the way a user would ask, not in Ursa's terms, so the agent has to
find the right function and parameters itself.

| Level | Cases | What they test |
|---|---|---|
| 1. Basics | `count-nodes-edges`, `top-degree`, `string-ids-betweenness` | Defining a graph from a file, a first algorithm, string ids, direction |
| 2. Algorithms and joins | `graph-stats`, `pagerank-by-club`, `cross-club-ties`, `weak-points`, `brokers`, `dense-core` | Statistics, vertex tables and joins, picking a measure from a vague question |
| 3. Paths and patterns | `common-friends-pgq`, `weighted-path`, `max-flow`, `duckpgq-port` | `GRAPH_TABLE`, weighted paths, flows, porting a DuckPGQ script |
| 4. Workflow | `persist-db`, `export-parquet`, `messy-routes` | `.ursa` files, scripts, `COPY` to Parquet, a CSV that needs `read_csv` options |

Several cases have a trap on purpose (each case's `traps` field says which). The most common
is direction: the sample edge lists store each undirected tie once, and most
algorithms default to `direction => 'out'`.

## Run it

```bash
cargo build --release -p ursa-cli
sudo ln -sf "$PWD/target/release/ursa" /usr/local/bin/ursa   # or any directory on the agent's PATH

python3 evals/agent-usability/prepare.py /tmp/ursa-agents/sonnet
# Give the agent /tmp/ursa-agents/sonnet/TASKS.md as its task, working in that directory.
python3 evals/agent-usability/grade.py /tmp/ursa-agents/sonnet --json /tmp/ursa-agents/sonnet/grade.json
```

`prepare.py --docs live` points the agent at https://ursagraph.dev/docs/ instead of
copying the docs, for an agent that can browse. `--cases a,b` picks some cases.

Each agent should run in its own workspace, with no access to the Ursa repository, and with a
fresh context: a run is only a fair test of the docs if the agent learns from nothing else. When
the agents run as sub-agents on a machine that has the repository checked out, the brief tells
them not to read it; read their logs to check they kept to that.

After a session, copy each workspace's `answers.json`, `log.md` and scorecard into
`runs/<date>/<model>/`, and write `runs/<date>/FINDINGS.md`.

## Changing a case

Keep the prompt in the user's words. Put the right answer in `expected` from
`reference.py`, never from Ursa's own output, then run `reference.py` and
`grade.py` on a workspace you solved by hand to check the case can pass. Give a
case a new `id` when its meaning changes, so scorecards from different sessions
stay comparable.
