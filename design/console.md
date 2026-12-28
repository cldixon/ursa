# The Ursa Console: `ursa serve`, a graph explorer on a live session

> **Status:** design, November 2026, for `ursa` 0.13 and after. Nothing here is built yet.
> **Follows:** [`graph-explorer.md`](graph-explorer.md) (Phases 1–3, shipped in the web shell).
> **Spike:** #536. It tests §4 and §5 before anything else is built.

`ursa serve` starts a local server, opens a browser tab, and gives you a console: an SQL editor, results as tables, a sources panel (local files, object storage, attached databases), and the graph view rendering results from live queries. It is DuckDB's `duckdb -ui` for a graph engine, and Neo4j's Bloom for Ursa.

The engine runs natively in the `ursa` process. The browser runs the interface, the graph's layout and its rendering. They speak one **session protocol** (§4), which the browser demo also speaks to its engine in a Web Worker. The same protocol is what an agent connects to later (§9).

## Summary

1. **One session, several clients.** `ursa serve` holds one engine session: the same `ursa_shell::Shell` the interactive CLI runs, with its tables, attached databases, settings, cached graph indexes and open graph. The browser is a client of it, not a caller of the CLI. Later, an agent is a second client of the same session.
2. **One protocol, two transports.** The session protocol is JSON control messages plus binary payloads (UGR for graphs, Arrow IPC for tables). Over `postMessage` it reaches the wasm engine in the browser demo; over a WebSocket it reaches `ursa serve`. The page doesn't know which.
3. **It grows from what exists.** The web shell already talks to its engine through 15 message operations, with graphs as UGR. The protocol is those operations made explicit and versioned, plus what a console needs that a terminal does not: structured results, a catalog, sources and cancellation.
4. **Local and safe by default.** The server binds to `127.0.0.1`, requires a per-run token, and checks `Origin` and `Host` on every request, because the native engine can read any file the user can.
5. **The browser draws; the engine thinks.** Layout and rendering stay in the browser (`ursa-viz`), as today. The engine answers queries and owns the open graph. Credentials never reach the browser.
6. **The web shell stays the demo.** Its graph view is frozen, not removed. New exploration work goes into the console. Once the console runs in the browser demo too (the wasm transport, phase C4), we decide whether the shell keeps its graph view.

| phase | ships |
|---|---|
| Spike | `ursa serve` runs today's web shell over a WebSocket against a native session, and a bare console page proves structured results (§11) |
| C1 | The protocol in `ursa-shell`, both transports, `ursa serve` with the shell UI, e2e on both |
| C2 | The console: editor, result grid, catalog, the graph pane; local files and object storage |
| C3 | Agent-ready: the skill doc and agent-friendly CLI help; MCP on the session |
| C4 | Paired mode, and the console in the browser demo (wasm transport) |
| later | Database connectors, desktop packaging, hosted options |

## 1. What exists

Read from `main` at `d9496af`.

### The browser shell's engine boundary

The page (`web/public/app.js`) never calls the engine directly. It starts `engine-worker.js` and calls `engine(op, args, transfer)`, which posts `{id, op, ...args}` and resolves with the worker's `{id, ok, ...}` reply. Requests run one at a time, in order. The operations:

| op | what it does | reply |
|---|---|---|
| `start` | a fresh session; registers the page's host commands and shortcuts | version, prompt |
| `feed` | one typed line: SQL or a dot-command | `{out, err, flow, prompt, continuation, pending}`; `out` and `err` are ANSI text for the terminal |
| `cancel` | abandons a statement being typed (not a running query) | prompt |
| `width` | the terminal's width, for table drawing | — |
| `highlight` | ANSI-highlights a line of SQL | text |
| `memory` | the wasm memory's size | bytes |
| `addFile`, `files` | puts a file in `memory://uploads`, lists them | URL, list |
| `export` | the last result as CSV, Parquet, JSON or Arrow | bytes |
| `graph` | `.graph …`: opens a graph | UGR bytes, positions |
| `explore` | `.expand`, `.hide`, `.show`, `.pin`, `.unpin`, `.undo`, `.redo`, `.collapse` | text, a UGR delta |
| `find` | `.find …` | text, selected node slots |
| `notShown` | each node's count of edges not drawn | `Uint32Array` |
| `inspect` | a node's or an edge's row of its table | JSON |
| `closeGraph` | closes the open graph | — |

Behind the worker, `ursa-wasm/src/shell.rs` (`WebShell`) wraps `ursa_shell::shell::Shell`, the type the native CLI's REPL also runs. `WebShell` owns the glue: capturing output into buffers, encoding graphs and deltas as UGR, and inspect's JSON. That glue is the part §3 moves into `ursa-shell`.

The graph view (`graph.js`, `graph-worker.js` and the `ursa-viz` wasm) never touches the engine. It receives UGR and deltas through `app.js`, lays the graph out in its own worker, and renders with wgpu.

### What the terminal shape costs a console

- **Results are text.** `feed` returns what the shell printed, as ANSI. A console needs columns, types, Arrow metadata (`ursa.role` and friends, `docs/sql/reference/metadata.md`) and rows it can page and sort.
- **One result at a time.** `export` and `.graph` work on "the last result". A console keeps several results open, in tabs.
- **No catalog.** The page learns what tables exist only by running `.tables`.
- **No real cancel.** `cancel` drops typed input. A running query in the browser cannot be stopped: the worker is single-threaded.
- **The graph view echoes into the terminal.** A double-click runs `.expand 33` and prints it. In the console, those commands go to a history panel instead.

## 2. Goals and non-goals

**Goals.**

- `ursa serve` starts in under a second and opens a working console.
- Everything the CLI can read, the console can read: local files, `s3://`, `gs://`, `az://` and R2 through the existing `object_store` backends and credential chain, and Ursa database files.
- Graph results render with the full graph view: Phase 1–3's rules, exploration, inspector, aggregation, at native engine speed and without wasm's 4 GB ceiling on the engine.
- The browser demo keeps working, tested by the same e2e suite.
- The protocol is stable enough that an MCP server can be built on it without changing it.

**Not now.**

- Accounts, sign-in, several users or remote access. `ursa serve` is for the person at the machine.
- Hosted or SaaS deployment, or a self-hosted Cloudflare bundle.
- A desktop app. Once `ursa serve` exists, a Tauri wrapper is packaging.
- Database connectors (Postgres and so on). The sources panel is designed for them; they come after C2.
- Replacing the CLI's REPL.

## 3. Architecture

```
          ursa serve (native, one process)                                browser tab
 ┌───────────────────────────────────────────────┐            ┌───────────────────────────────────────┐
 │ axum: static UI, /session (WebSocket)         │◀──────────▶│ console UI                            │
 │   │ token, Origin and Host checks             │  protocol  │   engine client ── SocketTransport    │
 │   ▼                                            │            │   graph pane: graph.js                │
 │ session actor (one thread, LocalSet)          │            │      └── graph-worker.js + ursa-viz   │
 │   ursa_shell::session::Session                │            │          (layout, rendering)          │
 │     └── Shell ── ursa-engine ── object_store  │            └───────────────────────────────────────┘
 │                    (files, S3, GCS, Azure)    │
 └───────────────────────────────────────────────┘

 browser demo (unchanged shape):
 page ── WorkerTransport ── engine-worker.js ── ursa-wasm ── ursa_shell::session::Session ── Shell (wasm)
```

### Crates

- **`ursa-shell`: a new `session` module.** `Session` owns a `Shell`, its output buffers, its results, and the protocol's operations as Rust methods: `Session::handle(Request) -> Reply`. It is target-independent, and both `ursa-wasm` and the server call it. The UGR encoding, inspect JSON and output capture move here from `ursa-wasm/src/shell.rs`. `ursa-wasm` shrinks to wasm-bindgen glue over `Session`.
- **`ursa-server`: a new native-only crate.** It holds axum, the WebSocket, the security checks, the static assets and the session actor. Keeping it out of `ursa-cli` keeps the CLI's dependencies unchanged for people who don't build the UI, and gives MCP (§9) a home beside it.
- **`ursa-cli`: the `serve` subcommand**, behind a `serve` cargo feature (on in release builds) that pulls in `ursa-server`.

### The session actor

`Shell` is built around single-threaded state (`Rc`, `RefCell`, boxed closures), and the engine runs one statement at a time anyway. So the server gives the session its own OS thread running a Tokio `LocalSet`. Clients talk to it through an `mpsc` channel of `(Request, reply sender)`. The engine still uses the multi-threaded runtime for DataFusion's work, so queries are parallel; only the session's bookkeeping is single-threaded. This avoids making `Shell` `Send`, and serializes requests, which the protocol requires anyway (§4.5).

### The web side

- **`engine-client.js`:** `connect(transport)` returns `{call(op, args), on(event, fn), close()}`. `WorkerTransport` wraps today's worker; `SocketTransport` opens `ws://127.0.0.1:PORT/session`. `app.js`'s `engine()` becomes a call to this client, with no other change.
- **The console:** a second entry point beside the shell (`web/console/`, served at `/console/`; URSA-12), sharing `engine-client.js` and the graph modules. The graph modules stop writing to the terminal directly: they call a `commands` sink the host provides (the terminal in the shell, the history panel in the console). Done in C1 (URSA-8): `graph-pane.js`'s `createPane({container, engine, commands, status})` is the pane for any host. It owns its markup, search, Esc, the not-shown counts and the theme, and runs the graph commands itself (`pane.exec(line)`); the sink, `commands(command, {via, current})`, receives what the view, the inspector and the search ask to run, and the host hands each back to `pane.exec` once it has shown it.

## 4. The session protocol

Version 1, as the spike amended it (`console-spike.md`, "What didn't fit") and URSA-2 made it. The reference, generated from `ursa_shell::session::OPS` and tested against `Session::handle`, is `docs/reference/protocol.md`; what is built so far is there, and the tables below are the whole design.

### 4.1 Messages

Every message is one JSON object, plus zero or more binary **parts**.

A **request**, from a client:

```json
{"v": 1, "id": 17, "op": "query", "args": {"sql": "SELECT * FROM pagerank(karate) LIMIT 5", "rows": 1000}}
```

A **reply**, from the session, exactly one per request, with the same `id`:

```json
{"id": 17, "ok": true, "result": {"result": "r4", "columns": [...], "metadata": {}, "rows": 5, "more": false, "ms": 12},
 "parts": [{"name": "arrow", "kind": "arrow", "bytes": 1832}]}
```

An **error** reply:

```json
{"id": 17, "ok": false,
 "error": {"kind": "sql", "message": "column \"pagernk\" not found", "hint": "did you mean pagerank?"}}
```

`kind` is one of:
- `sql`: the statement is wrong;
- `engine`: it failed while running;
- `cancelled`;
- `not_found`: a result or graph id that has gone;
- `protocol`: a bad request;
- `crash`: the engine is in an unknown state, and the client should start a new session.

An error about the SQL a `query` gave may carry `span`: where in `sql` it is, as lines and columns, bytes and UTF-16 offsets (URSA-24; `docs/reference/protocol.md` has the fields). It is optional, and the editor underlines the error by it when it is there.

An **event**, from the session, unprompted:

```json
{"event": "progress", "for": 17, "phase": "scan", "rows": 4200000}
```

### 4.2 Binary parts

Each part is listed in the JSON as `{name, kind, bytes}`. The name says which is which: a reply can carry two parts of one kind, and some are optional (`graph.open`'s `positions`, `graph.explore`'s `delta`). A client reading a reply as one object puts each part under its name. Requests carry parts the same way (`addFile`'s file), with the same framing; the header's id is the request's.

Over `postMessage`, `parts` hold the `ArrayBuffer`s themselves, transferred, not copied, as `engine-worker.js` does today.

Over the WebSocket, the JSON goes in a text frame, and each part follows in its own binary frame, in the order `parts` lists them. Each binary frame starts with 8 bytes:

| offset | size | what |
|---|---|---|
| 0 | 4 | the request's `id`, `u32` little-endian |
| 4 | 2 | the part's index in `parts`, `u16` |
| 6 | 2 | reserved, zero |
| 8 | … | the part's bytes |

A reply is complete when its text frame and every part it lists have arrived. Frames of different replies don't interleave: the session sends one reply at a time.

The page holds the socket in a worker of its own (`web/public/socket-worker.js`, URSA-7), not on its own thread: a large part is received there, and the complete reply is posted to the page with its parts' buffers transferred, as `engine-worker.js` posts its own. A part is not copied out of its frame: the client gives it as the frame's buffer with an `offset` of 8 (`engine-client.js`'s header).

Part kinds:
- **`ugr`:** a `GraphResult` or a `GraphDelta`, as `ursa-viz/UGR.md` defines them. No change to UGR.
- **`arrow`:** an Arrow IPC stream (schema, then record batches), which the console decodes with `apache-arrow`'s JS reader. The `ursa.*` field metadata travels inside the schema.
- **`f32`, `u32`:** a bare little-endian array, for positions, node slots or counts.
- **`bytes`:** a file, for exports.

### 4.3 Operations

**Session.**

| op | args | result | notes |
|---|---|---|---|
| `hello` | `protocol: 1`, `client: {name, kind}`, `session: "new" \| "shared"`, `database?: false` | `{protocol: 1, version, transport: "native" \| "wasm", capabilities: [...], session: {kind, id?, database?, cwd?}}` | Must be first: the session refuses any other request before it, and a `protocol` it doesn't speak. `kind` is `"human"` or `"agent"` (§9). The shell asks for a `new` session (its `start` replaces it); the console and agents for the `shared` one. |
| `cancel` | `target: id` | `{}` | Stops the running request `target`: it replies `cancelled`. Capability `cancel`, native only. The shell's dropping of typed input is `cancelInput`. |
| `settings` | `set?: {name: value}` | all settings | The same as `SET` and `RESET` statements. |

**The console's own operations.**

| op | args | result, parts |
|---|---|---|
| `query` | `sql`, `rows` (default 1,000), `params?` | `{result, columns, metadata, rows, more, ms, notices, graph}`; `arrow`: the first `rows` rows; `graph` the rule the result draws by, or `null` (URSA-14) |
| `fetch` | `result`, `offset`, `rows` | `{rows, more}`; `arrow` |
| `export` | `result?`, `format` (`csv`, `parquet`, `json`, `arrow`) | `bytes`; without `result`, the last result |
| `close` | `result` | `{}` |
| `explain` | `sql` | `{plan, ms}`: the last statement's plans as text (URSA-14) |
| `complete` | `sql`, `cursor` | `{from, to, items: [{label, kind, detail}]}`: tables, columns (qualified after `t.`), functions, graphs, keywords, dot-commands |
| `highlight` | `sql` | `{spans: [{from, to, kind}]}`, from `ursa_shell::highlight::pieces` |

- `columns` gives each column's `{name, type, nullable, metadata}`; `metadata` is the schema's own, where `ursa.pattern` sits for a `GRAPH_TABLE` result.
- `result` is an id such as `"r4"` (`null` for a statement with no columns). The session keeps its last 16 results, within 256 MB, and drops the oldest first. A result over 256 MB on its own keeps only the rows `query` sent: `fetch` past them, `export` and `graph.open` of it fail with `not_found` and say to run the query again (the spike's measure: rmat's whole edge table is 16 MB, PageRank's result 0.7 MB). `close` of a result that has gone is `not_found` too.
- `query` collects every row before it replies, as its reply gives the whole result's count and the shell's last result holds every row. Sending the first rows sooner needs `rows` to come later (an event, or `fetch`'s `more`): C2.
- `.graph` of a result, export and paging all name it, instead of "the last result".
- A statement with no rows (`CREATE`, `SET`) gives `columns: []` and a `notices` line.
- `complete` and `highlight` count offsets (`cursor`, `from`, `to`) in UTF-16 code units, as JavaScript strings and CodeMirror do. `complete`'s items replace `from`..`to`, the word at the cursor; it reads the catalog and the function registry and runs no query. `highlight` gives no span for plain text. *(URSA-13.)*

**Catalog and sources.**

| op | args | result |
|---|---|---|
| `catalog` | — | `{databases: [{name, schemas: [{name, tables: [{name, kind, columns: [{name, type, nullable}]}]}]}], graphs: [{name, vertices, edges}]}` |
| `sources.list` | `url`: a directory or a bucket prefix (`file:///data/`, `s3://bucket/prefix/`) | `{entries: [{name, url, kind: "dir" \| "file", format, bytes}]}` |
| `sources.attach` | `url`, `as?` | `{}`: the same as `ATTACH` |
| `files`, `addFile` | as today | as today, for uploads into `memory://uploads` |

`catalog` changes are announced: after any statement that changes the catalog, the session sends `{"event": "catalog"}`, and clients refetch.

As built *(URSA-15, URSA-16)*:
- `catalog`'s databases are the session's catalogs. `kind` is `table`, `view` or `external` (a table of files, DataFusion's `ListingTable`). `information_schema` and the graphs' own schemas (`<graph>.nodes`, `<graph>.edges`) are left out: graphs are under `graphs`, each `{name, vertices: [{name, table, key}], edges: [{name, table, source, destination}]}`; a graph of the database that could not be defined has no tables and an `error`.
- The `catalog` event is found by comparing a fingerprint of what `catalog` answers before and after each request that may change it (`start`, `feed`, `query`, `sources.attach`), not by reading statements. That catches `CREATE`, `DROP`, `ALTER`, `ATTACH`, `CREATE PROPERTY GRAPH`, `.open`, `.read` scripts and dataset loads alike, and a request that failed or was cancelled halfway. `Session::take_events` gives a request's events; the host sends them before its reply.
- `sources.list` and `sources.attach` need capability `sources`, which a session with a directory root has (`ursa serve DIR`); the browser demo has none. A local directory is listed only under the root: the path asked for is resolved through its symbolic links and refused (`protocol`) outside the root, and entries whose links lead outside, and hidden ones, are left out. Local directories are read with `std::fs`, to resolve each entry's links; bucket prefixes (`s3://`, `gs://`, `az://`) with `object_store`'s `list_with_delimiter`, through the session's object-store registry and its credential chain. Entries are directories first, then by name; `format` (`parquet`, `csv`, `json`, `arrow`, `ursa` or `null`) is from the extension, and `bytes` is `null` for a directory. A URL in a reply is `scheme://bucket/key` or `file:///path`: no credentials, query strings or signatures.
- `sources.attach {url, as?}` runs `ATTACH 'url' [AS as]` (a `file://` URL as its path). `ATTACH … AS` is not supported yet, so `as` fails as the statement does.

**Graphs.**

| op | args | result, parts |
|---|---|---|
| `graph.open` | `text`: `.graph`'s arguments, or `result` | `{graph, nodes, edges, skipped, rule}`; `ugr`, and `f32` positions if placed |
| `graph.explore` | `command`: `.expand 33`, `.undo`… | `{out, err, nodes, edges}`; `ugr` delta |
| `graph.find` | `command` | `{matches, notShown, notShownTotal}`; `u32` selected slots |
| `graph.notShown` | — | `u32` counts |
| `graph.inspect` | `node, key` or `edge, src, dst`, `neighbours?` | inspect's JSON, unchanged |
| `graph.close` | — | `{}` |

These are today's `graph`, `explore`, `find`, `notShown`, `inspect` and `closeGraph` under one prefix, with the same payloads. The session has one open graph, as today. Several graphs, in tabs, are a later change: `graph` ids are in the protocol from the start so that it is additive.

**The shell's compatibility operations.**

| op | args | result |
|---|---|---|
| `start` | `commands`, `shortcuts`, `graphMaxEdges` | a fresh session: `{version, prompt, promptColor}` |
| `feed` | `line` | as today |
| `cancelInput` | — | drops a half-typed statement: `{prompt}` |
| `width` | `columns` | `{}` |
| `highlightAnsi` | `text`, `alone` | `{text}` |
| `memory` | — | `{bytes, kind: "wasm" \| "rss"}`: what it measured |

The terminal UI runs on these over either transport.

### 4.4 Events

| event | when | fields |
|---|---|---|
| `progress` | while a request runs, at most every 250 ms | `for`, `phase`, `rows?`, `bytes?` |
| `notice` | the engine reports something (an index built, a setting adjusted) | `text`, `for?` |
| `catalog` | the catalog changed (built: URSA-15; the Catalog panel refetches on it) | — |
| `graph` | the open graph changed | `by: client`, `nodes`, `edges`; with a `ugr` part, a delta |
| `activity` | a client ran something (§9); built: URSA-17 | `id`, `at`, `client`, `op`, `summary`, `ms`, `result?`, `rows?`, `drawing?`, `nodes?`, `edges?`, `error?` |

The `graph` and `activity` events matter once a second client is attached. With one client they are sent and can be ignored.

*As built (URSA-17):* `activity` is sent after every request that runs something, to every client, the one that ran it included, so History is the session's and not the page's: `query`, a statement `feed` completes (a host's command, such as the shell's `.graph`, is left to the requests its host then sends), `sources.attach`, and the graph steps `graph.open`, `graph.explore` and `graph.find`; failed ones with `error`, cancelled ones with `error: "cancelled"` (`Session::take_events` sends what a dropped request began). `client` is the `{name, kind}` the client gave `hello`: a session serving several connections (`ursa serve`'s shared one) is told whose each request is (`Session::set_client`), since a shared session's later `hello`s never reach it. `at` is when it started (ms since the epoch), `ms` how long it took, `summary` what ran as typed. `drawing` numbers the session's drawings: a `graph.open` that drew starts one, and the steps after it carry its number, so a client groups steps under their drawing; `result` ties a drawing to the query whose result it drew. The session keeps the last 500 entries, and the op `history {limit?}` gives them, so a page that joins late sees what came before; an entry's `id` tells a client that reads `history` while events arrive which it has. History is kept across `start`.

Every event goes to every connection attached to the session, whichever one's request caused it. Over the WebSocket, an event is a text frame of its own, never between a reply's frames; over `postMessage`, the worker posts it as a message of its own. `engine-client.js` hands it to `client.on(name, fn)`.

### 4.5 Ordering and concurrency

- **One request runs at a time per session.** Others queue in arrival order, across all clients. The engine is not re-entrant, and a single order is what makes undo, history and paired work make sense.
- **`cancel` and `hello` bypass the queue.** Natively, `memory` does too. `cancel {target}` names one of the same connection's requests, queued or running; it replies `cancelled`, and a request that has already replied makes `cancel` a no-op, not an error. A closed connection cancels what it had queued or running. Cancelling drops the request's future, which is DataFusion's cancellation; a graph kernel that does not yield finishes first. *(URSA-3.)*
- **The reply to a request comes after every event it caused.**
- **The browser demo's worker keeps the same order** as today.

### 4.6 Versioning

`hello`'s reply carries `protocol: 1` and a `capabilities` list, for example `cancel`, `sources`, `arrow`, `multi-client`. Additions are new ops, new optional fields or new events, all marked by a new capability. A change that breaks a client increments `protocol`, and the server refuses a client that asks for a version it doesn't speak. The browser demo's worker reports `transport: "wasm"` and has no `cancel` and no `sources`.

### 4.7 Why not something else

- **Plain HTTP requests:** progress, cancel, and pushing another client's activity all need a channel the server can write to. HTTP would need a second, streaming channel for those anyway.
- **Arrow Flight SQL:** browsers can't speak gRPC without a proxy, and it has no notion of graphs, the open graph, or events. A Flight SQL endpoint for BI tools could be added to `ursa-server` later, beside this protocol.
- **Server-rendered graphs:** the graph view's interactivity (picking, camera, aggregation as you zoom) needs the scene in the browser, and the layout already runs well there.

### 4.8 Paired mode: clients, graph tabs, the Record

C4's additions (URSA-88; the design is the Linear document *Console design: humans and agents in one session*, and its boards in Paper). Each is additive and behind a capability in `hello`'s reply: `clients`, `graphs`, `selection`, `record` (notes and findings), `proposals`, `pause`, `title` and `read`. A client that knows none of them, such as the shell's page, works as before.

**Clients and presence** (capability `clients`).

- A request that makes an entry in the Record says which in its reply, as `entry`: a client cites it (a finding's `steps`) without waiting for its `activity`.
- Each connection is a client with an `id` the server gives it (`c1`, `c2`, …). `hello`'s reply says it: `client: {id, name, kind}`. A session with one client (the browser demo's) calls it `c1`.
- `activity` entries and every event below name a client as `{id, name, kind}`.
- `clients` gives `{clients: [presence]}`, and a `presence` event `{clients: [presence]}` is sent whenever it changes: a client joins or leaves, a request starts or ends, the agents are paused, a client focuses a graph, an agent's proposals start or stop waiting.
- A presence is `{id, name, kind, state, doing?, since?, graph?, waiting?}`:
  - `state` is `idle`, `running`, `paused` (an agent whose requests are held) or `waiting` (an agent with proposals waiting on a human, and nothing running);
  - `doing` is what runs, as its `activity` summary; `since` is when it started (ms since the epoch), so a page shows "running louvain · 4.2 s";
  - `graph` is the graph tab the client shows; `waiting` counts its pending proposals.

**Running steps.** `activity` is sent when a request that makes an entry starts, with `state: "running"`, and again when it ends, with `state: "done"` and the same `id`. A client keeps the later one. A cancelled request ends with `error: "cancelled"`.

**Cancelling and pausing** (capability `pause`).

- `cancel {client}` (instead of `target`) stops the request that client is running now. Only a human may cancel another client's request, and only an agent's. Natively only, like `cancel {target}`.
- `agent.pause` holds every request from an agent client that has not started; `agent.resume` runs them, in the order they came, before anything newer. Only a human may pause or resume. Both send `presence`. A held request may still be cancelled by its own client. While agents are paused, a human's requests run as they come: they overtake the held ones, which is the one exception to §4.5's single order.

**Graph tabs** (capability `graphs`). The session keeps up to 8 open graphs, each a drawing with its own expansions, hides, undo and version.

- A graph is `{id, owner, title, result?, nodes, edges, version}`. `id` is `g1`, `g2`, …; `owner` is the client that opened it.
- `graph.open` takes `new: true` to open a graph in a tab of its own; without it, it replaces the drawing in the client's focused graph, as before (the shell's page). With `graph` and no `text` or `result`, it changes nothing and sends that graph as it is now: how a page draws a tab it did not open, or redraws one another client changed. Its result gains `graph`, `owner`, `version`, and the drawing's `nodes` and `edges`.
- `graph.explore`, `graph.find`, `graph.notShown`, `graph.inspect` and `graph.close` take `graph`. Without it, they act on the client's focused graph; a client that has focused none acts on the graph open now, except that an agent never falls back to a graph it did not open.
- `graph.focus {graph}` says which tab a client shows. `graph.open` focuses the client on the graph it opened. Focus is the client's own: it never changes another's.
- `graphs` lists the open graphs, and a `graphs` event `{graphs: [...]}` is sent when one opens, closes or is renamed.
- A `graph` event `{graph, by, version, nodes, edges}` is sent when a graph's drawing changes. It carries no delta: a page showing that graph says it changed and redraws it when its user asks (P3), with `graph.open {graph}`.
- **Ownership.** A human may explore any graph. An agent's `graph.explore` on a graph it does not own fails with kind `forbidden`, saying to post a proposal.
- **Limits.** Opening a ninth graph closes the least recently used one that no client is focused on; if every graph is focused, the opening fails. Closing a graph sends `graphs`, and makes its proposals stale.
- `version` starts at 1 and counts the drawing's changes: a step that changed what is shown, an undo, a redo, a new drawing in the same tab.

**Selections** (capability `selection`).

- `selection.set {graph?, nodes}` sets the client's selection in a graph (node slots, as the view numbers them) and sends a `selection` event `{client, graph, nodes}`.
- `selections {graph?}` gives every client's selection in a graph: `{graph, selections: [{client, nodes}]}`.
- An agent's `graph.find` selects what it found in the agent's own selection, and sends `selection`. A human's selection is set by the page, as the user clicks.
- `explorer.selection` is a table of every selection in the session: `client`, `client_name`, `graph` and `id` (the node's key, as text). It changes as selections do, and is never stored in a database.
- `explorer.nodes` and `explorer.edges` (URSA-29) are what each graph tab shows, as tables: a node's `graph`, `id` (its key, as text), `label` (its vertex table), `selected` (by any client) and `pinned`; an edge's `graph`, `src`, `dst` (its ends' keys) and `edge` (its edge table). A hidden node or edge is not in them, so `SELECT count(*) FROM explorer.nodes WHERE graph = 'g1'` is tab g1's node count. The three views are built again after each step or selection, are there only while a graph tab is open, and are never stored in a database. Positions are the page's (its layout places the nodes), so `x` and `y` wait until the page reports them; pins are the session's (URSA-28).
- **Acting on the nodes (URSA-28).** Every action that changes a drawing is a command, whether it is typed, dragged, chosen from the menu or pressed: it is in the Record, every client of the tab sees it, and `.undo` takes it back.
  - `.pin ID [AT x y]…` holds nodes where they are drawn, or at a place in the layout's units; `.unpin ID…` and `.unpin all` let them go. A mouse or a pen that drags a node pins it where it is dropped (`.pin ID AT x y`); a finger still pans. The session keeps the pins as two columns of the graph result (`pin x`, `pin y`), so an undo, a second client and a tab drawn again have them. A grouped drawing has none.
  - `.hide others ID…` keeps only the nodes named. The pane fills in the selection when none is named, so the command kept in the Record can be replayed.
  - A right click, the menu key or Shift+F10 opens the menu (`graph-menu.js`): of the selection, or of the view on empty space. `?` lists the keys; `GRAPH_KEYS` is that list. Up to 200 nodes are also a listbox after the canvas, with the same keys.
  - None of these moves the camera, but for the keys that select a node out of view, which bring it in.
  - A delta that does not fit the drawing leaves it as it was, with the pane open, and the error is said over the view. When that is a proposal just applied, the Console draws the tab again from the session.
- `.path FROM TO [in|out|both]` adds one shortest path between two nodes to a tab and highlights it, keeping the drawing: the path's hidden nodes are shown, the ones not drawn are added with the graph's edges among every node (as `.expand` adds them), and `.undo` takes it back. Either end may be a key that is not drawn. The Inspector's "path between" and "path from here" buttons run it.

**Notes and findings** (capability `record`). They are entries in the Record: the `history` op gives them, and `activity` sends them, with `op` `note` or `finding`.

- `note.post {text, anchor?}` adds a note and gives `{id}`. `anchor` is what it is about: `{selection: {graph, nodes}}`, `{result}`, `{finding}` or `{proposal}`. Anyone may post one.
- `finding.post {claim, body?, steps, graph?, state?, figure?}` adds a finding and gives `{id}`. `steps` are the ids of the entries that support it; `graph` the tab that shows it. `state` is `new` or `drafting` (the claim may then be empty).
- `figure` is a finding's key number, `{value, label, nodes?}`: `value` as it is written (`"71%"`, at most 24 characters), `label` what it is (at most 120), and `nodes` the keys of the nodes it is about (at most 100). The Console heads the finding's card with it and draws it on the finding's graph: beside its nodes while they stand close together, else at the canvas's corner.
- `finding.set {id, state?, claim?, body?, steps?, figure?, note?}` changes one (a `null` `figure` takes it away). Its author may change the claim, the body, the steps and the figure, and move it from `drafting` to `new`. A human may set `opened`, `kept`, `dismissed`, or `new` again (Undo).
- A finding's entry carries `finding: {id, claim, body, steps, graph, state, by, figure?, kept_by?}`, updated in place, and each change sends a `finding` event `{finding}`.

**The title** (capability `title`). The session has one title, such as the question it is about. `title` gives `{title, by}`; `title.set {title}` writes it, from either side, and sends a `title` event to every client. It is one line, cut to 200 characters; empty takes it away. It lasts as long as the session. The log layout's head shows it and edits it. An agent on `/mcp` is told it as it joins, has it from `record`, and writes it with the `title` tool.

**What an agent read** (capability `read`). `read {notes?, selections?}` (an agent) says which human notes it was given, and which selections. What is new to it makes an entry with `op` `read` and `read: {notes?, selection?}`; reading the same again makes none. `ursa serve` says it for an agent on `/mcp`, when `wait_for_human`, `record` or `selection` gives it one. It means that the agent was given the words, not that it acts on them. The log says it beside the agent's steps ("read your note and selection"), the workspace on the note ("read by Claude"). Nothing says what a human read: the states of findings and proposals do.

**Proposals** (capability `proposals`).

- `proposal.post {summary, command, graph, version?}` proposes a graph step on a graph: an explore command (`.expand 33 …`), or a `.graph …` that opens a new tab. Only an agent may post one. `version` defaults to the graph's version now. It gives `{id}`.
- `proposal.preview {id, on?}` (a human): with `on` (the default), it runs the step on a copy of the graph and replies with its delta (part `delta`, UGR) and `{nodes, edges}` counts, without changing anything. One proposal at a time is previewing; `on: false` ends it.
- `proposal.apply {id}` (a human) runs the step on the graph as the human who applied it. Its `activity` entry credits both: `client` is the human, and `proposed: {id, client}` names the agent's proposal.
- `proposal.decline {id, note?}` (a human) declines it; `proposal.restore {id}` (a human) makes a declined one pending again (Undo), or stale if it no longer applies.
- States: `pending`, `previewing`, `applied`, `declined`, `stale`. After a step on its graph, an open proposal is run on a copy of the graph as it is now. If it still does something there, it is `pending` on the new `version` (a preview of it ends: it was of the old graph); else it is `stale`, as when its node is hidden or the step was already taken. A proposal is stale too when its graph closes or draws something else, where the same key may be another node, and an `.undo` or `.redo` when anything changes. A stale proposal cannot be previewed or applied; it is never made pending again but by a human's Undo of declining it.
- A proposal's entry carries `proposal: {id, summary, command, graph, version, state, by, decided_by?, note?}`, updated in place, and each change sends a `proposal` event `{proposal}`.

**Errors.** A new kind, `forbidden`: the client may not do this (an agent applying a proposal, a human posting one, an agent exploring a graph it does not own).

## 5. `ursa serve`

```
ursa serve [DATABASE | DIRECTORY] [--port N] [--no-open] [--read-only]
```

- **The argument** is a database file, opened as the CLI opens one, or a directory. Relative paths in queries resolve against it, and the sources panel starts there. With no argument, it is an in-memory session rooted at the current directory. The session's root is the directory (a database file's own directory), set with `ursa_shell::session::Options::root`, not by changing the process's working directory. A rooted session reads any file, as the CLI does, but writes only under its root: `COPY … TO` (to disk, `Options::copy_to_disk`), `.output` and `.once` take a relative path with no `..` and no symbolic link out of the root, and `INSERT INTO` a table of files must be into files under it (`ursa_engine::paths`). `memory://uploads` holds the files a page adds, and the copies of a session of a page's own: the shell's page (`hello {session: "new"}`) keeps `COPY … TO 'name'` in memory, as the browser demo does, so it behaves alike on both transports and the e2e suite checks both alike; the shared session (the console's and agents') writes its copies to disk under the root. *(Decided in URSA-4.)* Every session opens the database file; one at a time has it for writing, and another meanwhile opens it read-only and says so.
- **The port** is a fixed default (proposed 4280), so bookmarks work. If it's taken, the server uses the next free port and says so.
- **Startup** prints the URL with its token and opens it in the default browser unless `--no-open`, by way of a redirect file (Security, below). Ctrl+C stops the server and closes the session.
- **The pages:** the console at `/console/`, which the printed link opens, and the web shell at `/`, where the demo's addresses and share links have it. *(Decided in URSA-12: the console as the index would have moved the shell, its share links and its e2e suite; a path of its own moves nothing.)*
- **`--read-only`** refuses statements that write: `COPY TO`, `CREATE` in an attached database, `INSERT`, and the rest. It is meant for pairing with an agent (§9).
- **`--read-only`** refuses statements that write: `COPY TO`, `CREATE` in an attached database, `INSERT`, and the rest. It is meant for pairing with an agent (§9). *(URSA-4:)* the engine refuses them (`ursa_engine::paths::set_read_only`, `ursa_shell::session::Options::read_only`): `COPY … TO` (to disk or to the session's files), `INSERT INTO` a table that is not in memory, `.output`, `.once`, `ATTACH` of a database that does not exist, and, the database being opened read-only, whatever would change it. Views and tables in memory still work.
- **Sessions:** `hello {session: "new"}` (the shell's choice) gives a tab a session of its own; `hello {session: "shared"}` (the default) attaches it to the server's one shared session, which every tab and agent that asks for it sees (§9). A shared session's requests from every connection run in one queue. *(Changed by the spike, #536, and URSA-3: one session per process did not fit the shell, whose `start` replaces its session.)*
- **Ctrl+C stops it gracefully:** no new connections, every running request cancelled, every WebSocket closed (code 1001, "the server stopped"), and the sessions ended.

### Security

The native engine reads any file and any bucket the user's credentials reach, so the server must be reachable only by the user's own browser tab.

- **Bind to `127.0.0.1` and `::1` only.** There is no flag to bind elsewhere in v1.
- **A token:** 32 random bytes, base64url, made at startup, in the printed link (`/console/?token=…`; either page takes it). The server takes it from the URL once: it answers with an `HttpOnly`, `SameSite=Strict` cookie named for its port (`ursa_token_4280`; cookies are shared across a host's ports) and a redirect to the same address without it, so the token never reaches the page's scripts or its share links. The WebSocket (`/session`) and the served directory's files (`/data/`, with byte ranges) need it: the cookie, or `?token=` for clients that are not browsers. Such a client must still send an `Origin` the server allows (`http://127.0.0.1:PORT`), as the scripted agent does (`web/scripts/agent.ts`): an upgrade without one is refused. The page's own files need no token: they hold no data. *(Changed by the spike, #536: it was kept in `sessionStorage`.)*
- **The token is on no command line.** A process's arguments are visible to every user of the machine (`ps`), and `open`, `xdg-open` or `cmd /C start` may run as long as the browser it starts, so the browser is not given the link. `ursa serve` writes a page that redirects to it (`<meta http-equiv="refresh">`, with a link), `open.html` in a new directory in the temporary directory, which only the user can read (on Unix, mode 0700 and the file 0600; on Windows, `%TEMP%` is under the user's profile, and the directory and file inherit its permissions), opens that file, and removes it when the server stops. The browser reads the link from the file. A navigation from a `file://` page is cross-site, so the redirect's request to the page carries no `SameSite=Strict` cookie, but it needs none: the response to `?token=` sets the cookie (a top-level navigation may set one, whatever its initiator), and the page's own requests, its WebSocket and `/data/`, are same-site and carry it. Checked in headless Chromium given the file as its argument, as `xdg-open` gives it. *(URSA-20. A one-time code in the opened URL was the other way: it would still be on a command line, and whoever read it first could redeem it, so the file it is, as Jupyter does. A browser that cannot read the temporary directory, such as Ubuntu's snap Firefox with its own /tmp, shows an error, and the printed link still works.)*
- **`Origin` must be the server's own,** `http://127.0.0.1:PORT` or `http://localhost:PORT`, on every WebSocket upgrade. This stops other sites' pages from connecting, even ones that learned the token.
- **`Host` must be `127.0.0.1:PORT` or `localhost:PORT`.** This stops DNS rebinding.
- **The same security headers as the deploy:** `web/src/headers.ts` (a CSP with `connect-src 'self'`, COOP, COEP and CORP). The console works cross-origin isolated, as the shell does.
- **Credentials stay in the process.** `sources.list` shows names and sizes, never credentials or signed URLs.

### Shipping the UI

The UI's files (about 3–4 MB, most of it the graph view's wasm) are embedded in the binary with `rust-embed`, behind `ursa-server`'s `embed` feature (ursa-cli's `serve-embed`), built by `bun run build` before `cargo build`; the wasm engine's files are left out. Release binaries have it on (URSA-4): `cli-build.yml` builds the page once (`bun scripts/build.ts --no-engine`, which is `bun run build` without the wasm engine) and each platform's build embeds it. The repository has no Homebrew formula yet; one that installs the release archives gets it too. *Decided by the spike (§12, question 1):* the published crates ship no assets. `ursa-server` is published without them, and `ursa-cli`'s `serve` feature, from crates.io, serves the page from a directory (`--assets DIR`, a `web/dist` its user built). `ursa-server` is published with the other crates, before `ursa-cli`: `cargo publish` of `ursa-cli` fails while an optional dependency is not on crates.io, even with the feature off.

## 6. The console

The console is what the shell can't be: several results, a real editor, panels.

```
┌───────────┬───────────────────────────────────────────────┬────────────────┐
│ Sources   │ editor (SQL, with completion and highlight)   │ Inspector      │
│  files    ├───────────────────────────────────────────────┤  the selected  │
│  buckets  │ result tabs:  Table │ Graph │ Plan            │  node's or     │
│  attached │                                               │  edge's row    │
│ Catalog   │  table: paged, sortable, typed                │                │
│  tables   │  graph: the graph view, with its legend,      ├────────────────┤
│  graphs   │         search, aggregation, expand           │ History        │
│           │                                               │  queries and   │
│           │                                               │  graph steps   │
└───────────┴───────────────────────────────────────────────┴────────────────┘
```

- **A result opens as a table,** and as a graph when its columns say it can be one, by the Phase 1 rules.
- **The graph pane is the shell's graph view,** with the same keys, inspector and exploration. Its commands (`.expand 33`) appear in History, not a terminal, and replay like the shell's share links.
- **History lists queries and graph steps,** each with who ran it (§9). *(Built: URSA-17, below.)*
- **The sources panel lists files and buckets.** Clicking a file inserts `SELECT * FROM 'path' LIMIT 100`, and clicking a graph inserts `.graph name`.
- **The editor is CodeMirror 6.** It's small and modular, and the `complete` and `highlight` operations feed it.

The console is plain JavaScript modules served as they are, like the shell, with no framework. The spike's console page is far smaller than this sketch (§11).

**The frame (URSA-12).** `web/console/`: `console.html` (the page), `layout.js`, `session.js` and `console.js`, with `console.css` over the shell's `style.css` (its tokens, fonts, bar and theme button) and `graph-pane.css`. `bun run build` copies them, with apache-arrow bundled as one module, into `web/dist-console/console/`: a directory of its own, so the deployed `web/dist/` gains nothing, which `ursa serve` serves ahead of `web/dist/` (and embeds beside it).

- **Panels:** each panel's body is a mount point (`window.ursaConsole.panels.editor` and the rest) labelled with its issue: the editor (URSA-13), the result tabs (URSA-14), the catalog (URSA-15), the sources (URSA-16), History (URSA-17) and the inspector (URSA-23). Splitters (`role="separator"`) resize the side columns and share each column between its two panels, by pointer or arrow keys; a panel's title folds it; the header's buttons show and hide the side columns, which are drawers under 1024px. Skip links and F6 move between panels. Sizes are kept in the browser.
- **The session:** `session.js` holds one engine client on the shared session, and connects again when it goes (after 0.5 s, then longer, up to every 10 s), saying why when it can tell: the server is not running (no answer), or it was restarted (its `/data/` answers 401 to this page's token, so its new link must be opened). Later panels listen with `session.on("connect", fn)`, for every (re)connection, and `session.onEvent(event, fn)`.
- **The status bar:** the connection, the engine (`hello`'s `version` and `transport`), the session's root (`session.cwd`), and the console's running request (the oldest it waits for) with its time and Cancel, which sends `cancel {target}` (`engine-client.js`'s `cancel(reply)`) where `hello`'s capabilities list `cancel`.
- **The editor (URSA-13):** `editor.js`, CodeMirror 6 (pinned, bundled as `vendor/codemirror.mjs`, MIT). No CodeMirror language: `highlight` colours it after each pause in typing (about 40 ms), as decorations by kind in the terminal's palette, kept and mapped through edits until the next reply, and saved with the text so a reload paints at once. `complete` feeds its completion list. Ctrl/Cmd+Enter runs the statement at the cursor or the selection; Shift with it, every statement until one fails. The statements are split in the page (`statements.js`: `;` outside strings, quoted names, dollar quotes and comments; a dot-command is a line where a statement starts). SQL goes to `ursaConsole.run(sql)` (the Results panel's), dot-commands to `feed`. The protocol's errors carry no position, so an error is placed at the line and column a parse error names, else at the first word it quotes that the statement has, else across the statement. Other panels insert SQL or a dot-command with `ursaConsole.editor.insert(text, {statement, run})` (as a statement, SQL gets a `;`, a dot-command none). Tab takes the completion list whenever it is shown, even within CodeMirror's 75 ms `interactionDelay` after it opens, when its `acceptCompletion` declines (Enter keeps that guard). `highlight` and `complete` wait in the session's queue behind a running query, so while one runs, new text stays uncoloured and completion waits.
- **The catalog (URSA-15):** `catalog.js`, a tree: databases, schemas, tables and views (marked by kind: a view and a table of files carry a chip, and each kind has its icon), columns with their types (shortened: `bigint`, `varchar`, …, the full type in the tooltip); property graphs in a tree of their own, with their vertex and edge tables. It fetches `catalog` on every connect and every `catalog` event, coalescing those that come while one is fetched; what was open and the scroll are kept. It draws only the rows that are open, as one flat list of treeitems with `aria-level`, `-setsize` and `-posinset` (the ARIA tree pattern's keys, one Tab stop per tree). A filter keeps the names that have its text, with the rows above them opened. Choosing a table puts `SELECT * FROM <name> LIMIT 100` in the editor (`insert(text, {statement: true})`), a graph `.graph <name>`; the name is bare in the default database and schema (`datafusion.public`), qualified elsewhere. *(Decided in URSA-15: the catalog's tables wait in the editor to be run or edited; the Sources panel's files run, since their query is a look at the file.)*
- **The sources (URSA-16):** `sources.js`, shown where `hello`'s capabilities list `sources` (else it says there is no folder to browse, and shows nothing else). Places: the session's root, then the buckets added (an `s3://`, `gs://` or `az://` prefix, kept in localStorage per server port). A folder's entries, folders first, with their format and size; a path above the list goes back up, as Backspace does. Choosing a file puts `SELECT * FROM '<path>' LIMIT 100` in the editor and runs it (`{statement: true, run: true}`), by its path relative to the root where it is under it; a `.ursa` file's Attach runs `sources.attach`. What fails shows in the panel, with Try again (and Remove for a bucket); a store's XML error is shown as its code and message. With neither the editor nor the Results panel, both panels run SQL through `query` and say how many rows came back (`actions.js`, the one place that decides).

- **History (URSA-17):** `history.js`, with `history.css`. The session's history, from the `activity` event and, on every (re)connect, `history`, merged by `id`: a second tab on the shared session and an agent's steps (C4) show in it as they happen. Each entry: the statement or command (mono, two lines at most), the client (an agent's marked as one), the time it started, how long it took, and its rows, nodes and edges, or its error. Drawings sit under the query whose result they drew, and graph steps under their drawing, on a guide line; the list is oldest first, scrolled to its end as entries come. Choosing an entry shows its result's tab if this page still has it (a drawing's or a step's: that tab's Graph view); else it offers Run again (and Put in the editor), with why: closed, dropped, run elsewhere, failed or cancelled. Copy as SQL copies a script the shell replays, as its share link keeps one: the statements and graph steps that succeeded and changed something, in order, without `.tables` and the other commands that only look; a drawing is `.graph`, or `.graph <query>` when it is not of the result just before it. It is an `<ol>` (nested for the groups) with one Tab stop, Up, Down, Home and End, Enter to choose and Escape to close an offer; new entries are said in a polite live region. It takes the graph pane's commands (`results.setCommandsSink`): each runs in the pane, and its entry says what asked for it. *(Decided in URSA-17: the Results panel's Steps list under the graph is kept only for a page without History, as a fallback; with History it would show the same steps twice and take room from the graph.)* Choosing an entry whose result another page made offers Run again rather than opening that result: the Results panel opens tabs for what it ran.

- **Paired mode, as built (C4: URSA-90, URSA-93, URSA-94, URSA-97):**
  - *The state* is `paired.js`: this page's client, presence, the graph tabs, every client's selection, findings and proposals, asked for again on each reconnect. The page joins as "You", or the name in `ursa-console-name`.
  - *Graph tabs* (`results.js`): a result's first drawing opens a tab of its own (`graph.open {result, new: true}`), and every step names its `graph`. Switching tabs keeps each one's positions and camera on the page (the pane's `snapshotState`, `restoreState`), with no request. An agent's tabs are tabs here too, with a mint dot (yours violet). A change another client made never redraws a tab: a shown one gets "Claude changed this graph · Update", a hidden one an unread dot.
  - *Presence* (`presence.js`): the header's chip, "Claude · running … · 4.2 s" with Cancel, "waiting on you · N proposals", "idle" or "paused", with Pause or Resume, and your initial. The status bar says how many are in the session.
  - *The agent's selection* is dashed mint halos with a "Claude is looking at N" label that follows the camera, and a legend.
  - *Previews*: `results.previewProposal`, `exitPreview` and `applyProposal` draw a proposal's delta as ghosts under a dashed banner; Esc leaves it. A `.graph` proposal is previewed in a temporary tab.
  - *The Record* (`history.js`, `mountRecord`; History renamed): author bars, violet for you and mint for an agent; filters All, You, the agent, Findings; a running entry with its time and Cancel, replaced in place when done; notes with their anchors; finding cards (drafting, new, opened, kept, dismissed) and proposal cards (pending, previewing, declined, stale; an applied one is its step, crediting both); a composer for SQL, a dot-command or a note, which can attach your selection. Copy as SQL keeps kept findings as comments and applied steps.
  - *The scripted agent* (`web/scripts/agent.ts`, the Bridges demo in `agent-demo.json`) drives a session from a script, for the demo and the suites `paired`, `workspace` and `record`.
  - *Not yet:* an agent's turn as a thing of its own in the protocol (the log groups adjacent steps itself); the session's title in the workspace layout (the log layout's head has it).
  - *The log layout (URSA-95, board H2):* `log.js`, with `log.css`. A rail (Log, Graph, Files, Search), a log of about 540px over the Record's own state, cards, composer and previews, and a canvas whose header names the focused entry, with a Graph, Table and SQL switch. The canvas changes only when the person focuses an entry. An agent's adjacent steps fold into one line. `?layout=log` opens it, and the browser remembers the choice.
  - *The stage layout:* `stage.js`, with `stage.css`; `?layout=stage`. The graph has the page, and what a person does with it is in one panel. It is the default of the hosted Console at every width, and of `ursa serve` under 1024px; above that `ursa serve` still opens the workspace. The layout a person chooses is kept. Its rules:
    - **The canvas comes first.** At least 60% of the screen's area at 1440x900 and 55% of its height at 390x664, as it opens (`tests/console-stage.ts` holds it to both). What stands over the canvas (the head with Graph, Table and SQL, the legend, the line of counts, a drawer, the phone's sheet) tells the graph view how much it covers, in `--graph-clear-*`, and the drawing is fitted to what is left.
    - **Ask and SQL are two ways into one session,** as two tabs of one panel. Ask is the Record as a conversation: notes, findings, proposals, and what agents ran. SQL is the editor, over what the person ran. Both show their results on the same canvas.
    - **An agent's SQL is one press away, never in the way.** Each thing it ran is one line: what it did in words, its rows or nodes and edges, and its time. The words are the statement's own first comment where it has one, else made from the statement. The line opens to the exact SQL, with Copy. A proposal's command is behind its SQL button.
    - **The rest is behind the rail:** Sources and Catalog, the Inspector, and the whole Record with its filters and Copy as SQL. Each is a drawer over the canvas, closed at first, one at a time.
    - **Under 840px the panel is a sheet:** a bar with the two tabs, half the screen, or all of it. The bar covers none of the canvas. The rail is a menu, and the legend folds to a Key button.
    - **Nothing in it knows the data.** It is the same panels as the other layouts', moved, not copies: the Record is mounted three times over one set of entries (`mountRecord`'s `follow`).
- **The inspector (URSA-23):** `inspector.js`, with `inspector.css`. It shows what was selected last, in full: a node or an edge in a Graph view, or a table's row. The graph's is the graph pane's own inspector (`graph-inspector.js`), docked in the panel through `createPane`'s `inspector` option rather than floating over the view: the same label, degree, row or rows, and buttons (expand, hide, pin, path from here), whose commands go through the sink to History, marked as from the inspector; docked, it has no close button and the view keeps no room for it, and it tells its host what it shows (an `inspectorchange` event). The shell passes no mount, so its floating inspector is as it was. A table's selected row is its active cell's (`table.js`: picked by the pointer or the keyboard, marked in the gutter), shown one field a line, its name and type beside its whole value. When the selection shown goes (cleared, its drawing or its tab closed), the panel shows the other if there is one, and else says what to select. The fields are one Tab stop; `i` in the graph moves into the panel and Esc goes back; what it shows is said politely. *(Decided in URSA-23: one inspector, in the panel, not one over the graph and one beside it. A page that hides the right column hides the inspector with it.)*

- **The metrics (URSA-30):** in the Inspector while a graph is shown and nothing is selected; in the log layout, the canvas's corner line opens to them. Two parts:
  - *Rank by* (`rank.js`): a metric of the whole property graph, picked and run by the person. It is one of the engine's graph table functions as an ordinary `query`, so it is their entry in the Record; its result is closed once read, so it takes none of the 16 kept. Edges are read both ways, as `SIZE BY` and `COLOR BY` read them. Nodes are listed by value; communities and components by size, each called by its best connected member. "Size nodes" and "Colour nodes" mark the drawing in the page (`graph.js`'s `mark`, `graph-data.js`'s `dressed`), with the legend. *(Decided: a mark, not a new `.graph … SIZE BY`, which would lose the steps explored and the layout. So it is not in the session: an agent does not see it, Copy as SQL has the metric's query but not the sizes, and a reload drops it.)* A view of a query's own edges has no property graph, and says so.
  - *This view* (`metrics.js`): nodes, edges, density, components, a degree histogram and the categories' sizes, worked out in the page from the drawing, each with SQL over `explorer.nodes` and `explorer.edges` to copy. They run nothing, so they add nothing to the Record. Above 200,000 edges they wait to be asked for.

**The result tabs (URSA-14).** `results.js` and `table.js`, with `results.css`.

- **A tab per kept result,** labelled with its statement (shortened) and its row count, in the ARIA tabs pattern; closing one sends `close {result}`. A statement with no columns says its notices over the tabs, not a tab. A result the session has dropped (`not_found` from `fetch`, `export` or `graph.open`) says so and runs its statement again in the tab's place.
- **The table** decodes the Arrow IPC parts in the page (apache-arrow) and pages with `fetch`, 1,000 rows a request, one request at a time, for the rows on screen; it draws only those (a pool of row elements, translated), so its cost does not grow with the result. Past 6 million pixels of rows the scrollbar maps to rows in proportion. Sorting sorts the rows loaded, and says so: the whole result stays in the session, and `ORDER BY` sorts it all.
- **The Graph view** is offered when `query`'s `graph` names a rule: the engine reads the columns with the Phase 1 rules (`rules::rule_of`, which reads the schema only, so it costs nothing and needs no `graph.check` op). graph.js draws one view per page, so the page has one graph pane, which moves to the tab whose Graph view is shown and draws that tab's result (`graph.open {result}`); another tab's Graph view draws its own when shown. The pane's commands go to the commands sink, `results.setCommandsSink(fn)`, which History (URSA-17) takes; without History a list under the graph shows them.
- **The Plan view** is `explain {sql}`: the last statement's logical and physical plans as text.
- **The SQL box** in the Editor panel is temporary, until URSA-13; `ursaConsole.run(sql)` is the run function the editor calls.

### 6.1 The core, and the layers on it

The page at `/console/` is the Console's core (`web/console/core.html`, `core.js`); everything above is the full Console, at `/console/full/`. The core is what is left when nothing more can be taken away, and each layer comes back on top of it once the one below is right:

| Layer | What it adds |
|---|---|
| **0.1 Look** | Data, a query, its result as a graph or a table, what is selected, and what ran before |
| **0.2 Keep** | Several results, saving and sharing |
| **0.3 Your data** | Browsing files and buckets, the catalog, importing |
| **0.4 Explore** | Expanding, hiding, pinning and searching the graph; paths and metrics |
| **0.5 Together** | The agent, the Record, notes and proposals |

What 0.1 decides:

- **One loop:** pick data, run a query, see the result, select something. There is one query box, one result and one selection, which the graph and the table share. Neither has a menu, a drag or an inspector (`graph.js`'s and `graph-pane.js`'s `explore: false`).
- **The result is the background, and everything else lies over it** (`core-layout.js`). At the left, a column: the query, then Data and History under it when they are opened, since one reads from the query to its result and a query grows downwards. The query collapses to one small line that still runs and opens again where it was, by its button or Mod-E, and its edge drags it wider. At the right, what is selected, while something is; a selected area of the graph would go there too, later. One button, or Mod-\, clears all of it, down to the graph, and brings it back; a node picked meanwhile still shows its values. The graph is independent of all this: it rests in the middle of the window, and nothing opened over it moves it (`--graph-clear-*` are fixed). A table is for reading, so it alone keeps clear of what is open. What is open is kept in the browser.
- **History is the session's list, not the page's** (`core-history.js`): `history` and the `activity` event, so another tab's queries are in it and an agent's will be. An entry pressed goes back in the query and does not run until Run is pressed, since it may change data. It lasts as long as the session. Replaying a session, or going back to the data as it was, is for a later layer, over the same list.
- **The columns say how a graph is drawn.** For rows that are nodes, the first number sizes them, the first category colours them (an algorithm's groups, or text whose values repeat), and `name` or `title` labels them (`encoding.js`). A result that is a graph only by a guess opens as a table, with Graph there to press.
- **It is the same for any data.** The page says nothing about the data that the session did not, and nothing about itself: it has names, values, states and errors, and no captions on how to read the drawing or what to press. Its list is `catalog`'s tables and graphs; one pressed is queried in the box, a table's first 100 rows or a graph's first 1,000 edges, after whatever a person has written there.
- **Example data is a layer around it.** `web/console/demos.js` adds one menu to the header and starts the Console (`core.js`'s `start()`), which knows nothing of it. A dataset (`?dataset=karate`; `web/demo/datasets.ts`, `web/scripts/examples.ts`) opens on its first graph, as if pressed in the list. Under `ursa serve` it is in a session of the page's own that does not open the served database (`hello {session: "new", database: false}`), so its tables never meet yours. With no dataset the page is the shared session: your data.
- **Nothing else.** No completion, no dot-commands, no layouts and no agent, until their layer.

## 7. The web shell

The shell stays the demo of the CLI: a real engine in a tab, with the tour, share links and sample datasets.

- **Its graph view is frozen.** It keeps working and keeps its e2e tests, but new exploration features go into the console.
- **It moves onto `engine-client.js` in C1,** so it runs over either transport. That is also how the spike tests the protocol: today's e2e suite, unchanged, run against `ursa serve`.
- **The console runs in the browser at console.ursagraph.dev (C4; `web/demo/`),** served by the shell's Worker: the same console on each of six example datasets, with a scripted agent in the page that answers one question on any of them. Then we decide whether the shell's graph view stays, as the quick look, or goes, leaving the shell a pure CLI demo.

Removing it sooner would lose the only place the graph view is deployed and tested, before its replacement exists.

## 8. Data sources

| source | browser demo | `ursa serve` |
|---|---|---|
| Sample datasets | R2 over HTTP | the same URLs, or local copies |
| Local files | uploads into `memory://uploads` | the disk, by path; `COPY … TO` writes under the root |
| `s3://` (and R2), `gs://`, `az://` | no (no wasm backend, #278) | yes: `object_store` with the CLI's credential chain |
| Ursa database files | uploads | open or `ATTACH` by path |
| Postgres and other databases | no | later: a connector, credentials in a local config file |

`sources.list` on a bucket prefix lists objects with `object_store`'s `list_with_delimiter`, the same call the engine uses to read a prefix.

## 9. Agents

The protocol makes an agent a second client of the same session. That gives the human and the agent equal seats.

- **C3, without new protocol:**
  - **The skill doc,** which starts from `ursa-cli/src/ursa-sql-skill.md`.
  - **Agent-friendly CLI help:** `ursa --help-agent` prints a short orientation; dot-command help can be read as JSON; and errors name the fix.
  - **An MCP server in `ursa-server`,** speaking MCP to the agent and the session protocol to the session. *(Built: `/mcp`, `ursa-server/src/mcp.rs` and its README. It takes the token only as a bearer header, and allows a request with no `Origin`, as a client that is not a browser sends none. Built without `graph_snapshot` and without `query`'s graph statistics; it adds `record`, `note`, `finding`, `propose`, `withdraw` and `wait_for_human` for paired mode. A proposal has a `withdrawn` state, and presence a `listening` one, for an agent that waits for a note.)* Its tools:
    - `query`, which returns a summary, not the rows: columns, row count, a 20-row sample, and for graphs the node and edge counts, degree spread and component sizes;
    - `catalog`, `sources`, `graph_open` and `graph_explore`;
    - `graph_snapshot`, a PNG of the graph view as the human sees it, through the view's offscreen read-back (`ursa-viz`'s snapshot), which the page sends on request;
    - `selection`, the nodes the human has selected.
- **C4, paired mode** (§4.8 has the protocol):
  - The agent's requests run on the human's session. They appear in the console's Record (History, renamed) as they happen, marked as the agent's. The agent draws in graph tabs of its own, and changes one of the human's only through a proposal the human applies: the human's view changes only when the human acts.
  - The human can pause the agent's queue, and the session can be `--read-only`.
  - `explorer.selection` (graph-explorer.md §4, #447) lets the agent query what the human picked: "why are these five connected?"

## 10. Phases

| phase | contents | done when |
|---|---|---|
| **Spike** | §11 | its report says go or no-go, with numbers |
| **C1** | `ursa_shell::session` with the protocol's ops; `ursa-wasm` on it; `engine-client.js` with both transports; the shell on it; `ursa-server` with the security model; `ursa serve` with the shell's UI | The e2e suite passes on both transports in CI; the browser demo is unchanged |
| **C2** | The console UI: editor, results, catalog, sources, the graph pane, history; `query`, `fetch`, `catalog` and `sources` ops; object storage | A user can open a bucket of Parquet files, query them, and explore the result as a graph, all in the console |
| **C3** | The skill doc; agent CLI help; MCP in `ursa-server` | An agent with only the skill doc and MCP can load a dataset, run PageRank and send the human a graph snapshot |
| **C4** | Paired mode; the console in the browser demo over the wasm transport | A human and an agent work in one session, each seeing the other's steps |

## 11. The spike

Time-boxed to a week. It answers whether this architecture holds, before C1 commits to it.

1. **Extract `Session` into `ursa-shell`,** with just enough of the ops for the shell: `feed`, `graph.*`, `export`, `files`. `ursa-wasm` calls it, and the browser demo's e2e still passes.
2. **Add `engine-client.js` with both transports,** and port `app.js` to it.
3. **Build a minimal `ursa-server`:** axum, the WebSocket framing of §4.2, the session actor, the token, `Origin` and `Host` checks, and the static `web/dist`. `ursa serve DIR` runs the shell's UI against a native session.
4. **Run the existing e2e suite against `ursa serve`.** It must pass, apart from tests of browser-only features: uploads into the wasm session and `memory`.
5. **Build a bare console page** (no editor beyond a `<textarea>`): `query` with an Arrow IPC part, rendered as a table with its column types; and a "Graph" button that opens the result in the existing graph pane.
6. **Measure, on the 1M-edge R-MAT graph, worker against socket:**
   - `.graph rmat`: the time from Enter to the first frame;
   - `query` round trips for 1, 1,000 and 100,000 rows;
   - the bytes on the wire;
   - the server's memory.
7. **Write a report** (`design/console-spike.md`): the numbers, what didn't fit the protocol, the answers to §12, and C1's issue list.

## 12. Open questions

1. **Shipping the UI:** prebuilt assets inside the published crate, or `serve` only in release binaries? The spike measures the crate's size each way.
2. **The name:** `ursa serve` or `ursa ui`. DuckDB uses `-ui`, and `serve` says what it does. This design uses `serve`.
3. **Results kept per client:** 16 results and 256 MB are guesses. The spike measures real result sizes in the console.
4. **The graph view's coupling to the terminal:** how much of `graph.js` (2,336 lines) assumes a terminal. The spike finds out when it adds the console's graph pane.
5. **Windows:** the WebSocket, the browser opening and the paths need a CI job. When?

## 13. Risks

- **Two transports drift apart.** The mitigation is one e2e suite run on both in CI, from C1.
- **The graph view's coupling to the shell's page.** It may cost more to separate than the spike shows. The mitigation is the spike's console page, which reuses the graph pane in a second host.
- **Security mistakes in a local server** expose the user's files and credentials. The mitigation is the checks in §5, tested in CI with a request from a foreign `Origin`, a wrong `Host` and a missing token.
- **Scope.** A console invites features. The phases end at C4, and database connectors, desktop and hosting are out until then.
