# Session protocol

The browser shell reaches its engine through the session protocol, version 1. The demo's engine runs in a Web Worker (`ursa-wasm`, over `postMessage`); `ursa serve` runs the same engine natively and carries the same messages over a WebSocket. One dispatch, `ursa_shell::session::Session::handle`, answers both, so a page cannot tell them apart. The design is `design/console.md` §4.

## Messages

Every message is one JSON object, plus zero or more binary **parts**.

A **request**, from a client:

```json
{"v": 1, "id": 17, "op": "query", "args": {"sql": "SELECT * FROM pagerank(karate) LIMIT 5", "rows": 1000},
 "parts": []}
```

A **reply**, exactly one per request, with the request's `id`:

```json
{"id": 17, "ok": true, "result": {"result": "r4", "columns": [...], "metadata": {}, "rows": 5, "more": false, "ms": 12, "notices": []},
 "parts": [{"name": "arrow", "kind": "arrow", "bytes": 1832}]}
```

An **error** reply:

```json
{"id": 17, "ok": false, "error": {"kind": "sql", "message": "column \"pagernk\" not found"}}
```

An error about the SQL a `query` gave may say where in it the error is, with `span` (URSA-24):

```json
{"id": 18, "ok": false, "error": {"kind": "sql", "message": "No field named pagernk.",
 "span": {"line": 1, "column": 8, "end_line": 1, "end_column": 15, "start": 7, "end": 14, "start_utf16": 7, "end_utf16": 14}}}
```

Lines and columns count from 1 (columns in characters), and the end is just after the last character; `start` and `end` are bytes of `sql`, `start_utf16` and `end_utf16` UTF-16 code units, as a browser's editor counts. A span may be empty: a place, such as the end of the text. `span` is optional: a client must work without it.

The error kinds:

| kind | meaning |
|---|---|
| `sql` | the statement is wrong (most engine errors are planning errors, "no graph is open" among them) |
| `engine` | it failed while running |
| `cancelled` | `cancel` stopped it |
| `not_found` | a result or graph that has gone |
| `protocol` | a bad request: an unknown op, a missing argument, a request before `hello`, a version the session does not speak |
| `crash` | the engine is in an unknown state (a WebAssembly trap, a closed socket): start a new session |

An **event**, from the session, unprompted: `{"event": "catalog"}`. Events are listed [below](#events).

## Parts

A part is a binary payload of a request or a reply. The JSON lists them in order, each with a `name`, a `kind` and its length in `bytes`:

| kind | holds |
|---|---|
| `ugr` | a `GraphResult` or a `GraphDelta` (`ursa-viz/UGR.md`) |
| `arrow` | an Arrow IPC stream: the schema, with its `ursa.*` metadata, then the record batches |
| `f32`, `u32` | a bare little-endian array |
| `bytes` | a file |

The name says which part is which: a reply can carry two parts of one kind, and some parts are there only sometimes (`graph.open`'s `positions`, `graph.explore`'s `delta`). A client that reads the reply as one object puts each part under its name; `engine-client.js` gives `ugr` and `bytes` parts as a `Uint8Array`, `f32` as a `Float32Array` and `u32` as a `Uint32Array`.

Requests carry parts the same way: `addFile` sends its file as one.

Over `postMessage`, a part's `bytes` is the `ArrayBuffer` itself, transferred. Over the WebSocket, the JSON goes in a text frame, with each part's length in `bytes`, and each part follows in its own binary frame, in order, after an 8-byte header:

| offset | size | what |
|---|---|---|
| 0 | 4 | the request's `id`, `u32` little-endian (for a reply too) |
| 4 | 2 | the part's index in `parts`, `u16` |
| 6 | 2 | reserved, zero |
| 8 | … | the part's bytes |

A message is complete when its text frame and every part it lists have arrived.

## Results

`query` keeps the result it gives, by an id such as `"r4"`, so that a client can keep several open: `fetch` pages through one, `export` writes it, `graph.open` draws it, and `close` drops it. Each session keeps its last 16 results, within 256 MB, and drops the oldest first; ids are not reused. A result over 256 MB on its own keeps only the rows `query` sent; `fetch` past them, and `export` or `graph.open` of it, fail with `not_found` and say to run the query again, as they do for a result that was closed or dropped. A result's size is what its Arrow buffers hold, each counted once: 1M rows of two `Int64`s is 16 MB.

The shell's last result is apart from these: `feed`'s statements and `query` both set it, and `export` and `graph.open` without a `result` use it, as `.export` and `.graph` do.

## Order

One request runs at a time, in arrival order. A reply comes after every event its request caused: over `postMessage`, the worker posts them first; over the WebSocket, each is a text frame of its own, written before the reply's. `cancel` and `hello` go ahead of the queue on a host that can cancel (capability `cancel`); the browser demo cannot.

## Versions

The first request is `hello`, with `protocol: 1`; the session refuses any other request before it, and refuses a `protocol` it does not speak, with a `protocol` error. Additions (new ops, new optional fields, new events) keep the version and add a capability to `hello`'s `capabilities`; a change that breaks a client increments it.

`hello`'s `session` asks for a session: `new` for one of the client's own (the shell, whose `start` replaces its session), `shared` for the one the console and agents share. The browser demo has one session per page either way.

## Operations

The table is generated from `ursa_shell::session::OPS`, and a test keeps the two equal; another runs each listed operation through `Session::handle`.

<!-- ops: generated from ursa_shell::session::OPS -->
| op | args | result; parts (kind) | what it does |
|---|---|---|---|
| `hello` | `protocol`, `client?: {id?, name, kind}`, `session?: "new" \| "shared"`, `database?: false` | `{protocol, version, transport, capabilities, session: {kind}, client}` | Must be the first request: any other before it fails with `protocol`. Refuses a `protocol` other than 1. `session` asks the host for a session of its own (`new`, the shell's) or the one it shares (`shared`, the default: the console's and agents'). `database: false`, with `new` and a host of capability `detach`, asks for one that leaves the host's database file unopened. `client` is the client as the session names it, with the `id` its host gave it (or `c1`, `c2`, …). |
| `cancel` | `target` or `client` | `{}` | Stops the running request `target`, which then fails with `cancelled`. A host with capability `cancel` answers it ahead of the queue; a request that reaches the session has nothing running, so it answers `{}`. |
| `history` | `limit?` (500) | `{entries: [{id, at, client, op, summary, ms, state, result?, rows?, drawing?, graph?, nodes?, edges?, error?, proposed?, note?, finding?, proposal?, read?}], limit}` | What the session's clients ran, oldest first: the last `limit` of the entries the `activity` event sent. The session keeps its last 500 (`limit` in the result); a client that joins late reads what came before here, and its `id`s tell it which events it has already. |
| `start` | `commands?`, `hidden?`, `shortcuts?`, `graphMaxEdges?`, `version?` | `{version, prompt, promptColor}` | A fresh shell, with the host's dot-commands (`[[name, args, help]]`), the commands that run but are not offered (`[name]`: `.help`, completion and suggestions leave them out), its `.help shortcuts` text, its default `ursa.graph_max_edges`, and the version `.version` names (the engine's own if left out; the web shell gives the latest release's, as its engine built from main is a development version). |
| `feed` | `line` | `{out, err, flow, command, prompt, continuation, pending}` | Runs one typed line, as the CLI does. `flow` is `continue`, `exit` (`.quit`) or `host` (a host's dot-command, in `command`). |
| `cancelInput` | — | `{prompt}` | Drops a half-typed statement (Ctrl-C at the prompt); `cancel` stops a running request. |
| `width` | `columns` | `{}` | The terminal's width: tables are drawn no wider (0: no limit). |
| `highlightAnsi` | `text`, `alone?` | `{text}` | `text` coloured as the shell colours what is typed: after what is pending, or with `alone`, as a statement of its own. |
| `memory` | — | `{bytes, kind: "wasm" \| "rss"}` | The engine's memory: its WebAssembly memory in the browser, the process's resident set natively (`bytes` is `null` where it cannot be read). |
| `query` | `sql`, `rows?` (1,000) | `{result, columns, metadata, rows, more, ms, notices, graph}`; `arrow` (`arrow`) | Runs `sql` for the console. The last statement's result is kept as `result` (`"r4"`; `null` for a statement with no columns) for `fetch`, `export` and `graph.open`, and becomes the last result too. `columns` are `[{name, type, nullable, metadata}]`, `metadata` is the schema's (`ursa.pattern`), `rows` the whole result's count, `graph` the rule `graph.open` would draw it by (`"nodes"`, `"edges"`, `"path"`, `"rings"`, `"pattern"`), read from its columns, or `null` for a result that is not a graph; the part holds the first `rows` rows as an Arrow IPC stream. The session keeps its last 16 results, within 256 MB, and drops the oldest first; a result over 256 MB on its own keeps only the rows the reply sent. An error may have `span`: where in `sql` it is. |
| `explain` | `sql` | `{plan, ms}` | The plan of `sql`'s last statement, as `EXPLAIN` prints it: the logical plan, then the physical plan, as text. Nothing is run, the statements before the last included. |
| `fetch` | `result`, `offset?` (0), `rows?` (1,000) | `{rows, more}`; `arrow` (`arrow`) | A page of a kept result: `rows` rows from `offset`, as an Arrow IPC stream, and whether more follow. `not_found` for a result closed or dropped, or for rows past those a result over the cap kept: run the query again. |
| `close` | `result` | `{}` | Drops a kept result; `not_found` if it has gone already. |
| `addFile` | `name`; the file as the request's one part | `{url}` | Puts a file in the session's files, at `memory://uploads/`. |
| `files` | — | `{files: [{name, url, bytes}]}` | The session's files: added ones, and those `COPY … TO 'name'` wrote. |
| `export` | `format`, `result?` | `{}`; `bytes` (`bytes`) | A kept result, or without `result` the last result, every row, as `csv`, `json`, `arrow` or `parquet`. `not_found` for a result that has gone, or that kept only its first rows. |
| `catalog` | — | `{databases: [{name, schemas: [{name, tables: [{name, kind, columns: [{name, type, nullable}]}]}]}], graphs: [{name, vertices, edges}]}` | What the session has defined, read from its catalog without running a query. A database is one of the session's catalogs; `kind` is `table`, `view` or `external` (a table of files); `information_schema` and the graphs' own schemas (`<graph>.nodes`) are left out. A graph's `vertices` are `[{name, table, key}]` and its `edges` `[{name, table, source, destination}]`; a graph of the database that could not be defined has none, and its `error`. The `catalog` event says when this has changed. |
| `sources.list` | `url` | `{entries: [{name, url, kind: "dir" \| "file", format, bytes}]}` | Capability `sources`. The entries of a directory under the session's root (a path relative to it, or a `file://` URL) or of a bucket prefix (`s3://`, `gs://`, `az://`), directories first, then by name. `format` is `parquet`, `csv`, `json`, `arrow`, `ursa` or `null`, from the extension; `bytes` is `null` for a directory. A path outside the root, there or through a symbolic link, fails with `protocol`; hidden files, and entries whose links lead outside, are left out. URLs carry no credentials. |
| `sources.attach` | `url`, `as?` | `{}` | Capability `sources`. Runs `ATTACH 'url' [AS name]`, as a statement would (a `file://` URL as its path). |
| `complete` | `sql`, `cursor` | `{from, to, items: [{label, kind, detail}]}` | Completions for the word at `cursor`, which replace `from`..`to`: after `t.`, the columns of the table `t` names or aliases (or the tables of the schema `t`); else the statement's tables' columns, tables and views, property graphs, functions (DataFusion's and the graph functions) and keywords; at the start of a line, dot-commands. `kind` is `column`, `table`, `view`, `external`, `schema`, `graph`, `function`, `keyword` or `command`. Offsets are UTF-16 code units, as JavaScript counts them. Runs no query. |
| `highlight` | `sql` | `{spans: [{from, to, kind}]}` | The shell's colouring of `sql` (`ursa_shell::highlight::pieces`) as spans: `kind` is `keyword`, `string`, `number`, `comment`, `command` or `arguments`; plain text has none. Offsets are UTF-16 code units. |
| `graph.open` | `text?`, `result?`, `graph?`, `new?`, `title?` | `{skipped, graph, owner, title, version}`; `ugr` (`ugr`), `positions?` (`f32`) | Opens a graph to draw (`.graph TEXT`). A `text` that names no source draws the kept `result`, or without it the last result. `positions`, every `x` then every `y`, only with `POSITIONS`. With `new`, in a graph tab of its own; else in `graph`, or the client's focused tab (an agent only in its own). With `graph` alone, sends that tab as it is and changes nothing. |
| `graph.explore` | `command`, `graph?` | `{out, err, nodes, edges, delta: null, graph, version}`; `delta?` (`ugr`) | Runs `.expand`, `.path`, `.collapse`, `.hide`, `.show`, `.pin`, `.unpin`, `.undo`, `.redo` or `.graph history` on a graph tab (the client's focused one without `graph`); `delta` only when the graph changed. An agent may change only its own tabs: on another's it fails with `forbidden`. |
| `graph.find` | `command`, `graph?` | `{out, err, matches, notShown, notShownTotal}`; `selected` (`u32`) | Runs `.find`: the matches shown, as node slots, the best first. |
| `graph.notShown` | `graph?` | `{}`; `counts` (`u32`) | For each node slot, its edges to nodes not shown: the view's `+N`. |
| `graph.inspect` | `node, key, neighbours?` or `edge, src, dst`, `graph?` | inspect's JSON, with `ms` | What the graph's tables say of a node or an edge. |
| `graph.close` | `graph?` | `{}` | Closes a graph tab (an agent only its own), and makes its proposals stale. |
| `clients` | — | `{clients: [{id, name, kind, state, doing?, since?, graph?, waiting?, listening?}]}` | Who is attached to the session and what each is doing, as the `presence` event says it. `state` is `idle`, `running`, `paused`, `waiting` (an agent whose proposals wait on a human) or `listening` (an agent with none, that waits to hear from the human). `listening` is true for an agent that waits so, whatever its `state`. |
| `agent.pause` | — | `{paused: true}` | Holds every agent client's requests that have not started (a human only). The host runs them, in order, after `agent.resume`. |
| `agent.resume` | — | `{paused: false}` | Releases the agents' held requests (a human only). |
| `graphs` | — | `{graphs: [{id, owner, title, result, nodes, edges, version}], limit}` | The open graph tabs: at most `limit` (8); opening one more closes the least recently used one that no client shows. |
| `graph.focus` | `graph` | `{graph}` | Says which graph tab the client shows (`null`: none). The graph operations act on it when they name none. Never changes another client's. |
| `selection.set` | `nodes`, `graph?` | `{graph}` | Sets the client's selection in a graph tab, as node slots, and sends a `selection` event. `explorer.selection` lists every client's; `explorer.nodes` and `explorer.edges` list what each tab shows. |
| `selections` | `graph?` | `{graph, selections: [{client, nodes, keys}]}` | Every client's selection in a graph tab: its node slots, and those nodes' keys as text. |
| `title` | — | `{title, by}` | The session's title, such as the question it is about (empty: none), and the client that wrote it. |
| `title.set` | `title` | `{title, by}` | Writes the session's title, for every client (a human or an agent), and sends a `title` event. One line, cut to 200 characters; empty takes it away. |
| `read` | `notes?`, `selections?: [{graph, nodes}]` | `{entry}` | An agent says what of the human's it read: notes, by their entries' ids, and the nodes they have selected. What is new to it makes an entry with `op: "read"` (`entry` is `null` for nothing new). `ursa serve` says it for an agent on `/mcp`. |
| `note.post` | `text`, `anchor?` | `{id}` | Adds a note to the Record: an entry with `op: "note"`. `anchor` says what it is about (`{selection: {graph, nodes}}`, `{result}`, `{finding}`, `{proposal}`); the entry's `selection` has its nodes' `keys` too. |
| `finding.post` | `claim`, `body?`, `steps?`, `graph?`, `state?`, `figure?: {value, label, nodes?}` | `{id, entry}` | Adds a finding to the Record: a claim, the entries that support it (`steps`, their ids: queries and graph steps) and the graph tab that shows it. `state` is `new` (the default) or `drafting`. `figure` is its key number: `value` as it is written (`"71%"`), `label` what it is, and `nodes` the keys of the nodes it is about, which a console draws it beside. |
| `finding.set` | `id`, `state?`, `claim?`, `body?`, `steps?`, `graph?`, `figure?`, `note?` | `{finding}` | Changes a finding and sends a `finding` event. Its author changes what it says, and moves it from `drafting` to `new`; a human sets `opened`, `kept`, `dismissed` or `new` (Undo). A `null` `figure` takes it away. |
| `proposal.post` | `summary`, `command`, `graph`, `version?` | `{id, entry, state}` | An agent proposes a graph step on a graph tab: `.expand`, `.path`, `.collapse`, `.hide`, `.show`, `.pin`, `.unpin`, or a `.graph` that opens a tab. Made for an older `version` of the tab, it is `stale` at once if it no longer applies, and else `pending` on the tab as it is. A human posting one fails with `forbidden`. |
| `proposal.preview` | `id`, `on?` | `{proposal, nodes, edges}`; `delta` or `graph` (`ugr`) | A human previews a proposal: its step run on a copy of the tab, which changes nothing, as a delta (or, for a `.graph`, the drawing) and the nodes and edges it adds. One at a time; `on: false` ends it. |
| `proposal.apply` | `id` | `graph.explore`'s or `graph.open`'s result, with `proposal` | A human applies a proposal: its step runs as theirs, and its entry names the proposal (`proposed`). Fails if it is stale. |
| `proposal.decline` | `id`, `note?` | `{proposal}` | A human declines a proposal, with a note for the agent if they add one. |
| `proposal.restore` | `id` | `{proposal}` | A human takes back declining a proposal (Undo): pending again, or stale if it no longer applies to its tab. |
| `proposal.withdraw` | `id` | `{proposal}` | The proposal's author takes it back (`withdrawn`), if no human has applied or declined it. |
<!-- /ops -->

## Events

An event is `{"event": name, ...fields}`, with no `id`. The session sends it to every client attached to it, whichever client's request caused it, and before that request's reply. `engine-client.js` gives them to `client.on(name, fn)`. The table is generated from `ursa_shell::session::EVENTS`; a host gets a request's events from `Session::take_events`.

<!-- events: generated from ursa_shell::session::EVENTS -->
| event | fields | when |
|---|---|---|
| `catalog` | — | After a request that changed what `catalog` answers: `CREATE`, `DROP`, `ALTER`, `ATTACH`, `CREATE PROPERTY GRAPH`, `.open`, a loaded dataset, a `start`, through `feed`, `query` or `sources.attach`. Every client attached to the session gets it, before the reply to the request that caused it; clients fetch `catalog` again. |
| `activity` | `id`, `at`, `client`, `op`, `summary`, `ms?`, `state`, `result?`, `rows?`, `drawing?`, `graph?`, `nodes?`, `edges?`, `error?`, `proposed?`, `note?`, `finding?`, `proposal?`, `read?` | After each request that ran something: a `query`, a statement `feed` completed (not a host's command, whose own requests make theirs), `sources.attach`, and the graph steps `graph.open`, `graph.explore` and `graph.find`; failed or cancelled ones too, with `error`. `client` is the `{name, kind}` its client gave `hello` (`null` if none); `at` is when it started (ms since the Unix epoch) and `ms` how long it took; `summary` what ran, as typed (`SELECT …`, `.expand 33`); `result` the kept result a query made or a drawing drew, `rows` a query's row count. `drawing` numbers the drawings: a `graph.open` starts one, and the graph steps after it belong to it; `nodes` and `edges` are what it shows after the step. Every client attached to the session gets it, after the request's other events and before its reply; `history` gives the last 500. Sent when the request starts too, with `state: "running"` and no `ms`, and when it ends with `state: "done"` and the same `id`. Notes, findings and proposals are entries too (`op` `note`, `finding`, `proposal`); a step a proposal made names it in `proposed`. So is what an agent read of the human's (`op` `read`): `read` is `{notes?, selection?}`, the notes' entries and how many nodes were selected. |
| `presence` | `clients: [{id, name, kind, state, doing?, since?, graph?, waiting?, listening?}]` | Whenever who is attached or what they do changes: a client joins or leaves, a request starts or ends, the agents are paused, a client shows another graph tab, an agent's proposals start or stop waiting, an agent starts or stops listening for the human. |
| `graphs` | `graphs: [{id, owner, title, result, nodes, edges, version}]`, `limit` | A graph tab opened, closed or changed. |
| `graph` | `graph`, `by`, `version`, `nodes`, `edges` | A graph tab's drawing changed: a step, an undo, a new drawing in it. No delta: a client showing that tab redraws it when its user asks, with `graph.open {graph}`. |
| `selection` | `client`, `graph`, `nodes` | A client's selection in a graph tab changed: `selection.set`, or an agent's `graph.find`. |
| `finding` | `finding: {id, claim, body, steps, graph, state, by, figure?, kept_by?, note?}` | A finding changed (`finding.set`); its entry in `history` changes with it. |
| `title` | `title`, `by` | A client wrote another title for the session (`title.set`). |
| `proposal` | `proposal: {id, summary, command, graph, version, state, by, decided_by?, note?}` | A proposal changed state: previewed, applied, declined, restored or withdrawn. And, after a step on its tab, each one still open: `pending` on the tab's new `version` if it still applies there (its preview is another now, and one shown is over), else `stale`. It applies if its step does something to what is drawn. |
<!-- /events -->
