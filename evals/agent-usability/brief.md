# Using Ursa: a task set

You are a coding agent. A user has asked you to answer some questions about
graph data using **Ursa**, a SQL engine for graph analytics. You have not used
Ursa before. Work the way you would for a real user: read the docs you need,
run `ursa`, check your results, and give answers you would stand behind.

## What you have

- The `ursa` command-line tool, installed and on your `PATH`.
- The data files for each task, in this directory.
- {{DOCS}}

Use only these. Do not read Ursa's source code, do not look for its repository on
this machine, and do not install other graph libraries (NetworkX, igraph, DuckDB,
...) to compute or check answers. If Ursa cannot do something, say so in your
answer rather than working around Ursa.

Work in this directory. Never start the interactive shell (`ursa` with no `-c`,
`-f` or piped input): it waits for input forever.

## What to hand back

1. **answers.json**: one key per task id, its value an object in the task's
   answer shape. Leave a task out if you could not answer it. If you answer but
   are unsure, add `"note": "..."` to the object.
2. **log.md**: fill in the template for every task, honestly. Count each `ursa`
   run as an attempt. List each error message you hit, word for word. Name the
   doc pages and sections that helped, and the ones that were wrong, unclear or
   missing what you needed. This log matters as much as the answers.
3. Any files a task asks you to create, in this directory.

Finish with a short summary of what was easy, what was hard, and what you would
change about Ursa or its docs to make it easier for an agent.
