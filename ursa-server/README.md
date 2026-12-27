# ursa-server

`ursa serve`: the Ursa Console (and the Web Shell) in a browser tab, over a
WebSocket to a native engine session in the `ursa` process. It is the native end of the session
protocol the browser demo speaks to its wasm engine; the design is
[`design/console.md`](https://github.com/cldixon/ursa/blob/main/design/console.md)
§3–§5.

```sh
cd web && bun scripts/build.ts --no-engine          # web/dist and web/dist-console
cargo run --release -p ursa-cli --features serve -- serve web/.data --no-open
# Ursa is serving /…/web/.data at
#   http://127.0.0.1:4280/console/?token=…
```

The release binaries build the page in (`--features serve-embed`, after
the same build of the page; `.github/workflows/cli-build.yml`).

As a library:

```rust
let config = ursa_server::Config {
    root: ".".into(),          // the sessions' root
    database: None,            // or Some("club.ursa".into())
    read_only: false,          // true: the sessions write no files
    port: ursa_server::DEFAULT_PORT,
    assets: ursa_server::Assets::Dirs(vec!["web/dist-console".into(), "web/dist".into()]),
    version: "0.18.0".into(),
};
let bound = ursa_server::bind(config).await?;
println!("{}", bound.url());
// Until Ctrl+C, then gracefully. (`ursa serve` installs its handler before
// it binds, so that a Ctrl+C while it starts is not lost: `ctrl_c()`'s is
// installed only when first polled.)
bound.serve_with_shutdown(async { tokio::signal::ctrl_c().await.ok(); }).await?;
```

## The protocol

- **Framing** (§4.2): a message is a JSON text frame, then one binary frame
  per part it lists, each after an 8-byte header (request id `u32`, part
  index `u16`, two reserved zero bytes, little-endian). Requests and replies
  are framed alike. `web/public/socket-transport.js` is the other end.
- **Sessions:** the first request is `hello {protocol: 1}`. `hello {session:
  "new"}` gives the connection a session of its own, as the shell wants a
  session per tab; `hello {session: "shared"}`, the default, attaches it to
  the server's one shared session, which every such connection sees, as the
  console and agents want. `hello`'s result names it: `session: {kind, id,
  cwd}`. With `database: false`, a `"new"` session does not open the served
  database file: the console's examples, which define tables of their own, ask
  for that. The shared session's later `hello`s are answered at once, not
  behind its running request.
- **The session actor:** each session is a thread of its own that owns an
  `ursa_shell::session::Session` (`Handle::block_on` of the server's
  multi-threaded runtime, inside a `LocalSet`, so DataFusion's partitions
  still run on every core). Requests reach it over a channel and run one at
  a time, in the order they came, from every connection attached to it.
- **Events** (§4.4): after each request, the actor sends the events it
  caused (`Session::take_events`: `{"event": "catalog"}` when the catalog
  changed, and `{"event": "activity", …}` for a request that ran something)
  to every connection attached to the session, as text frames of their own,
  and then the request's reply: a connection gets a request's events before
  its reply, and a second tab on the shared session sees another's changes
  and what it ran. Each request carries its connection's `hello` `client`,
  which the actor gives the session (`Session::set_client`) before running
  it, so the shared session's history names who ran what.
- **`cancel {target}`** (native only) and `memory` bypass the queue: the
  server answers them itself.
  `cancel` stops one of the connection's own requests, queued or running,
  which then replies `cancelled`: its future is dropped, which is
  DataFusion's cancellation. A graph kernel that does not yield runs to its
  end first. A closed connection cancels what it had queued or running.
- **Errors** are the protocol's kinds: `sql` and `engine` from the session,
  `protocol` for a bad request (another version, no `hello` first, a part
  that does not match its listing), `cancelled`, and `crash` when the
  session's engine stopped (the page then starts a new one). A request whose
  framing is lost is answered, and the connection closed (code 1002).
- **Stopping:** `Bound::serve_with_shutdown` stops listening, cancels every
  running request, closes each WebSocket (code 1001, "the server stopped")
  and ends the sessions, waiting up to five seconds for them.

## Connecting an agent

An agent such as Claude Code joins the shared session, the Console's, over
MCP at `/mcp` (`src/mcp.rs`). `ursa serve` prints the command, to run in
another terminal:

```sh
claude --mcp-config /tmp/ursa-serve-…/mcp.json
```

The file is the user's alone to read, holds the address and the run's token,
and goes when the server stops: each run has a token of its own, so there is
no configuration to keep. It is the `mcpServers` JSON other clients read too.
To add the server to Claude Code's own configuration instead, which puts the
token on a command line and must be done again for each run (`claude mcp
remove ursa` first):

```sh
claude mcp add --transport http ursa http://127.0.0.1:4280/mcp \
  --header "Authorization: Bearer TOKEN"    # the token in the printed link
```

The agent is a client of kind `agent`, named as its MCP client names itself
("Claude Code"), so its steps are in the Record and it is in the presence as
any client is (§4.8). `--read-only` is worth giving when pairing: without it
an agent's SQL can write files under the root and change the database.

| tool | what it does |
|---|---|
| `query` | runs SQL: columns, row count, the first 20 rows (`rows`: up to 200), how it can be drawn |
| `catalog`, `sources` | the tables and graphs; the files under the root |
| `clients`, `graphs`, `selection` | who is here, the graph tabs, the nodes the human selected, by key |
| `graph_open`, `graph_explore`, `graph_find`, `graph_close` | draws in tabs of the agent's own; marks nodes in any tab |
| `note`, `finding`, `propose`, `withdraw` | speaks, posts a claim with its evidence and its key number, proposes a step on the human's tab, takes the proposal back |
| `title` | names the session, for everyone in it |
| `record`, `wait_for_human` | what everyone ran and said; the human's next note or decision |

- **The human in control:** the session refuses an agent's step on a tab it
  does not own. Paused, an agent's calls wait ten seconds to be resumed, then
  fail with `paused`, never having run. The human's Stop, MCP's
  `notifications/cancelled` and a closed connection all cancel a query.
- **Listening:** while an agent is in `wait_for_human`, and for 30 seconds after
  one that heard nothing, its presence is `listening`: the human sees that it
  waits for them.
- **Presence:** the server hears that an agent has gone by its event stream
  (`GET /mcp`, which carries no events), and takes it out of the presence
  five seconds later; a client that opened none, after 15 minutes without a
  request. Its MCP session stays: its next call brings it back as the same
  client, its tabs still its own. `DELETE` ends it.
- **The protocol** is MCP's Streamable HTTP, revisions 2025-06-18 and
  2025-11-25, answering in JSON. Revision 2026-07-28 has no sessions; its
  clients that also speak an earlier one fall back to it.

## Security

The native engine reads any file and any bucket the user's credentials
reach, so only the user's own browser tab may reach it (§5):

- it listens on `127.0.0.1` and `::1` only;
- a token, 32 random bytes made at startup, is in the printed link. A
  page (`/console/` or `/`) takes it once: it answers with an `HttpOnly`, `SameSite=Strict` cookie
  named for the port (`ursa_token_4280`; cookies are shared across a host's
  ports) and a redirect to the same address without it, so it never ends up
  in a shared link. The WebSocket and `/data/` need it: the cookie, or
  `?token=` for clients that are not browsers. `ursa serve` never puts the
  link on a command line, where every user of the machine can read it: it
  opens the browser with a redirect file only the user can read (URSA-20,
  `ursa-cli/src/serve.rs`). The response to `?token=` sets the cookie even
  when the navigation started from that `file://` page;
- every request's `Host` must be one of the server's own names
  (`127.0.0.1:PORT`, `localhost:PORT`, `[::1]:PORT`), against DNS
  rebinding, and every WebSocket upgrade's `Origin` the server's own page;
- `/mcp` takes the token as `Authorization: Bearer` only, never the cookie or
  `?token=`. A browser sends neither that header nor a cross-origin request
  with it unasked (the preflight is not answered), so a request with no
  `Origin`, as programs send, is let in; one with an `Origin` that is not the
  server's own is refused;
- every response has the deploy's security headers (`src/headers.rs`, which
  a test checks against `web/src/headers.ts`).

## Files

- **The pages** need no token: they hold no data. The console is at
  `/console/` (`web/dist-console/console/`), and the full console, which
  that is the core of, at `/console/full/`. `Bound::url()`, the link `ursa
  serve` prints, opens the first when the assets have it; the Web Shell is at
  `/` (`web/dist`), where the demo's addresses and share links have it. Both
  are built by `bun run build`, the console into a directory of its own so
  the deployed `web/dist` has none of it. With the `embed` feature both are
  built into the binary (`rust-embed`, without the wasm engine's files; a
  build without `web/dist-console` serves the shell alone), which builds
  only from a checkout after `bun run build`: the published crate has no
  assets. Without it, `Assets::Dirs` (`ursa serve --assets DIR`, repeated:
  `web/dist-console`, then `web/dist`) serves them from directories. Each
  page is served with `<meta name="ursa-transport" content="socket">`, which
  makes it talk to the server, and takes the token from its address as `/`
  does; `/console` redirects to `/console/`.
- **`/data/PATH`** serves a file under the served directory (no `..`, no
  hidden names) to a page with the token, with `HEAD` and a byte range, read
  from the file as it is sent.

## Sessions

- **Their root** is the served directory (`Config::root`,
  `ursa_shell::session::Options::root`): relative paths in queries, `.read`
  and `ATTACH` resolve against it, and writes (`COPY … TO`, `.output`,
  `.once`, `INSERT INTO` a table of files) go only under it. The process's
  working directory is left alone.
- **`COPY … TO 'name'`:** a session of a page's own (`hello {session:
  "new"}`, the shell's) keeps its copies in memory, at `memory://uploads/`,
  as the browser demo does, so the shell's page behaves alike on both
  transports (`.files` lists them, and the e2e suite checks both alike).
  The shared session (the console's and agents') writes them to disk under
  the root (`Options::copy_to_disk`).
- **A database file** (`Config::database`, `ursa serve club.ursa`) is
  opened by every session as the CLI opens one, before its first request
  after `hello`, and again after each `start`. Its directory is the root.
  One session at a time has it for writing; another, meanwhile, opens it
  read-only and says so in its next output.
- **`Config::read_only`** (`ursa serve --read-only`) makes every session
  write no files (`ursa_engine::paths::set_read_only`): `COPY … TO` (also
  to the session's files in memory), `INSERT INTO` a table that is not in
  memory, `.output`, `.once`, and `ATTACH` of a database that does not
  exist are refused, and a database is opened read-only, so what changes
  it is refused too. Views and tables in memory still work.

## Tests

`cargo test -p ursa-server` runs the security tests (`tests/security.rs`: no
token, a wrong token or cookie, a foreign `Origin`, a wrong `Host`, loopback
only, `/data/`), the protocol's (`tests/protocol.rs`: the shell over a
socket, sessions, `cancel`, stopping), the agent's (`tests/mcp.rs`: `/mcp`
over HTTP, beside a human on a WebSocket), and the sessions' (`tests/roots.rs`:
the root, a database file, and each write `--read-only` refuses). In `web/`,
`bun scripts/e2e-serve.ts PORT` runs the browser e2e suite against `ursa
serve`, as CI does on every change to this crate
(`.github/workflows/shell-e2e.yml`).
