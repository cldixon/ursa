# Ursa Web Shell

A web page where anyone can run Ursa SQL in their browser, over sample graphs
stored in R2 (#279, part of #277). It is the `ursa` shell itself, in a
terminal, as DuckDB's web shell is DuckDB's CLI: the shell (dot-commands, SQL a
line at a time, DuckDB-style tables) is the `ursa-shell` crate, compiled into
`ursa-wasm` as `WebShell` and run in a Web Worker; the page draws it with
xterm.js. Above it is a bar laid out as the docs' header: "Ursa Shell", then
an Examples menu, Upload and Reset, and on the right Docs and GitHub.
The shell is dark only.

Ursa Shell is the CLI in a page. The graph view still works (`.graph`), but
the page does not offer it: no button, no mention in `.help`, the tour or
the examples, and the shell is started with the graph commands hidden
(`HIDDEN_COMMANDS` in `shell/src/lib/commands.ts`). The console
(`ursa serve`) is where the graph view belongs. The engine reads Parquet and
CSV over HTTP with range requests. The Worker here serves files and does no
query work.

The setup follows the Plain Text site's (`cldixon/plane-text`, `site/cloudflare/`):
bun for the scripts, the `cf` CLI to build and deploy, a Worker in front of
static assets and an R2 bucket.

## Layout

- `shell/`: the page, a Svelte 5 app built with Vite (`vite.config.ts`; no
  SvelteKit). `index.html` links the styles and mounts `src/App.svelte` in
  the body: `Bar.svelte` (Examples, Upload, Reset, Docs, GitHub),
  `ExamplesMenu.svelte` and `Terminal.svelte` (xterm.js, with the page's
  cell widths). What has no UI is plain TypeScript in `src/lib/`, without
  Svelte: `shell.ts` (the session: the queue of jobs, feeding the shell,
  the page's own dot-commands, Share, Upload, the Graph view's sink and
  `window.ursaShell`), `line-editor.ts` (what each key does to what is
  typed, and the escapes that draw it), `cells.ts` (cell widths and
  graphemes), `history.ts`, `share-link.ts`, `text.ts`, `theme.ts`,
  `commands.ts` and `engine.ts`; `bun test tests/shell-lib.test.ts` tests
  them. The build writes `dist/index.html` and its script and styles,
  hashed, under `dist/assets/`: one module script and one stylesheet, no
  inline script, so the Content Security Policy is unchanged.
- `public/`: what the page loads as plain files, copied into `dist/` as is,
  and shared with the Console at the same URLs: `style.css`, `theme.js`, the
  examples (`examples.js`), the engine's client, transports and Web Worker
  (`engine-client.js`, `engine-worker.js`, ...) and the graph pane and its
  modules. The page imports `/engine-client.js`, `/graph-pane.js` and
  `/examples.js` from their URLs at run time (Vite leaves them out of the
  bundle), so there is one copy of each.
  - **Styles** come from the design system, `ursa-design/` (its README):
    the page links its `fonts.css` and `tokens.css` (copied into `dist/` by
    the build) before `style.css`, which styles the bar and the terminal
    with its roles only (`--ursa-bg`, `--ursa-fg`, `--ursa-rule`,
    `--ursa-surface`, `--ursa-primary`, `--ursa-code-*`, ...), in the Night
    palette. The roles flip with `data-theme`, so light and dark need no
    rules of their own. The bar is in Geist, the terminal in Geist Mono.
    `style.css` keeps the names the console and the graph view's styles use
    (`--bg`, `--fg`, `--muted`, `--border`, `--accent`, `--dot`, ...) as
    aliases of the roles, and the graph view's own `--graph-*` hues.
  - **The terminal's colours** are the `--ursa-code-*` tokens, read from the
    page by `shell/src/lib/theme.ts` (`xtermTheme`) when it starts,
    and handed to xterm.js. The ANSI colours `ursa-shell` prints map onto
    them: 256-colour 208 is the prompt (`--ursa-code-prompt`, the light
    violet by night), yellow strings (`-string`), blue dot-commands
    (`-command`), bright black comments, types and nulls (`-comment`), red
    errors (`-error`); keywords are bold in the text's colour. The page
    draws a table's lines (box drawing) in bright black, so the values stand
    out from the grid.
  - **The graph pane** (`graph-pane.js`) is the Graph view for any host:
    `createPane({container, engine, commands, status, focus?, inspector?})` adds the
    pane's markup to `container`, runs the graph commands (`pane.exec(line)`:
    `.graph`, `.find`, `.expand`, `.path`, `.collapse`, `.hide`, `.show`,
    `.pin`, `.unpin`, `.undo`, `.redo`) through the engine client, and owns the search box, the
    not-shown counts, Esc and the theme. What the view asks to run (a
    double-click's `.expand 33`, the inspector's buttons, the search's
    `.find`) goes to the host's `commands(command, {via, current})` sink.
    The shell's sink is its terminal (`shell.ts`: typed, echoed and kept in the
    history, then run by `pane.exec`); `.graph echo` is the shell's own. The
    e2e test also drives `tests/pane-host/`, a second host with no terminal
    whose sink is a History list; it is served by the test, never built or
    deployed. `inspector`, an element, docks the inspector there instead of
    floating it over the view (the console's Inspector panel, URSA-23): the
    same panel and buttons, with no close button, and the view keeps no room
    for it; the element hears `inspectorchange` (detail `{kind, title}`, or
    null once nothing is shown). The shell passes none.
  - **The engine boundary** is the session protocol (`design/console.md`
    §4): the page calls the engine only through `engine-client.js`
    (`connect(transport, client, {session}).call(op, args, parts)`, which
    sends `hello` first and asks for a `new` session), whose `WorkerTransport`
    posts `{v, id, op, args, parts}` to `engine-worker.js` and reads back
    `{id, ok, result, parts}`, binary parts (UGR graphs and deltas, `f32` and
    `u32` arrays, files) transferred. The worker hands every operation to
    `WebShell.handle`, which runs `ursa_shell::session::Session`: the
    operations are listed in `docs/reference/protocol.md`, generated from
    `ursa_shell::session::OPS` (the shell's own are `start`, `feed`,
    `cancelInput`, `width`, `highlightAnsi` and `memory`). Events
    (`{event: "catalog"}`) come before the reply of the request that caused
    them: the worker posts each as a message of its own, and
    `client.on(name, fn)` hears them on either transport. A
    WebAssembly trap fails its request with kind `crash`, and the page
    connects again to a fresh session.
  - **The graph pane's styles** are `graph-pane.css`, which a host links
    after `style.css` (whose tokens it uses): the shell, the console and the
    pane host.
  - **`ursa serve`** (`ursa-server`) serves the same page with
    `<meta name="ursa-transport" content="socket">` in its index (put
    after the `<head>` tag of `dist/index.html`, which the Vite build
    keeps as written), and `engine-client.js`, connecting as the page
    starts, then picks `SocketTransport` (`socket-transport.js`):
    the same messages over a WebSocket at `/session` to a native session,
    the JSON in a text frame and each part in a binary frame after an 8-byte
    header (`design/console.md` §4.2). The socket is held in a worker of its
    own (`socket-worker.js`), so a large part (`.graph rmat`'s 8.4 MB of
    UGR) is received off the page's thread and reaches the page in one
    `postMessage`, its buffer transferred and not copied: a part is its
    frame's buffer, from byte 8 (URSA-7). The page's token travels in an
    `HttpOnly` cookie, which the script never sees. `bun
    scripts/e2e-serve.ts PORT` runs the e2e suite that way (see Test).
  - **The terminal** is xterm.js (`@xterm/xterm`, bundled by Vite; its
    licence is copied to `dist/vendor/`), with a line editor (`shell.ts`
    and `line-editor.ts`): Enter sends the line to the
    shell, which runs a statement once it ends with `;` and shows the
    continuation prompt meanwhile; Shift+Enter adds a line to what is typed;
    ↑/↓ recall history (kept in this browser); a finger's drag scrolls the
    scrollback and a flick glides (`touch-scroll.ts`: xterm.js 6 scrolls by
    the wheel only); Ctrl+C copies a selection, or
    drops what was typed; Ctrl+L clears; Tab and Shift+Tab move the focus out
    of the terminal, to the bar (there is no completion); `.help shortcuts`
    lists every key (the `SHORTCUTS` text in `shell/src/lib/commands.ts`, which the e2e test
    checks against the keys). The cursor moves and deletes by the character
    as seen (an emoji sequence, a flag, a letter and its accent), and CJK and
    emoji take two cells, by the width table `cells.ts` gives xterm. Keys pressed while a
    line runs wait for it. What the shell prints (tables, errors, colour) is written to the
    terminal as is, so a selection copies as the text on screen.
  - **Dot-commands** are the CLI's (`.help`, `.tables`, `.describe`,
    `.functions`, `.maxrows`, `.maxwidth`, `.timer`, `.mode`, …; `.help graph`
    is a page on the graph SQL, whose forms the e2e test runs), and the page's
    own, which the shell lists in `.help` (all but the hidden `.graph`) and
    hands back to the page:
    `.clear`, `.example ?NAME?` (`.dataset`, its older name, still works,
    unlisted), `.export FORMAT` (downloads the last result as
    CSV, Parquet, JSON or Arrow), `.files ?add?`, `.graph ?QUERY|NAME? ?AS …? ?SIZE BY x? ?COLOR BY y?`
    (`.help graph` lists every clause),
    `.history ?N?` and `.share`. The explore commands (`.expand`, `.find`, `.hide`, `.show`,
    `.undo`, `.redo`, `.graph history`) are the shell's own list
    (`ursa-shell`'s `EXPLORE_COMMANDS`), handed back the same way; the page
    hides them (`start`'s `hidden`), so `.help` and completion leave them out.
  - **Examples** (`public/examples.js`). Each says what it does ("PageRank
    on a karate club", "Shortest paths"), with its dataset under it: the
    tour first, then four groups (graph algorithms, patterns and paths, at
    scale, and the use cases, below). Picking one starts a fresh session and sets up its dataset (the
    views and `CREATE PROPERTY GRAPH`) without showing it: one dimmed line
    says what is there. Then its own commands run at the prompt, as if typed,
    each after `--` comments that say what it shows (keep the explanations in
    the commands, not in JS comments). The setup still counts for Share, and
    an error in it is printed. The tour sets up its own data, as steps. Long
    lines are broken at spaces to fit the terminal. `?example=pagerank` in
    the URL runs one on open; `?dataset=karate`, the older form, still works,
    and a dataset's name (karate, lesmis, florentine, rmat) picks its first
    example. The menu works from the keyboard as a menu button (arrows, Home,
    End, Enter, Escape).
  - **Use cases** are examples too, the menu's last group: every directory of
    `usecases/` with a `usecase.toml` (not `_template` or the others that start
    with `_`). `scripts/usecases.ts` makes them from the directories when the
    page is built: `dist/usecases.js`, which `examples.js` imports (the name,
    the story, `setup.sql` and the queries), and `dist/usecases/<slug>/`, the
    files of `sample/` that the SQL reads and its `PROVENANCE.md`. A sample
    file over 5 MB, a use case with no query to run, a file `sample/` does not
    have and a query that writes into `{data}` each fail the build. Picking one
    starts a fresh session, runs its setup quietly (one dimmed line: its name
    and story), types and runs its first query, and lists its other questions
    in half the screen at most. `.example airlines 7` runs query 7
    (`07-regions`, by its number or name) in the same session,
    `.example airlines list` lists every question and `.example airlines all`
    runs every query in order. `?example=airlines&query=07-regions` opens at a
    query. A query's opening comment is filled to the terminal's width, up to
    100 columns, the question on a line of its own. `[shell]` in
    `usecase.toml` leaves a use case out of the menu (`menu = false`; its link
    still works) or skips queries that cannot run in a browser
    (`usecases/_template/usecase.toml`). In the SQL `{data}` becomes
    `<origin>/usecases/<slug>`, an address the engine reads by range, so the
    Worker, `bun run preview` and `ursa serve` answer ranges there. `karate` is
    both a use case and a dataset: `?example=karate` is the use case,
    `?dataset=karate` (and `.dataset karate`) the dataset's first example.
  - **Share** (`.share`, a command: the bar has no button for it, since it
    shares the whole session and uploaded files do not travel) copies a link
    whose fragment holds the session's commands;
    opening it lists them, with control characters shown as escapes, and asks
    `Run N shared commands? [y/N]`: only `y` replays them, and a link's
    `.export` is skipped, so a link never downloads files. **Upload** adds
    files from this computer (`WebShell.addFile`, at `memory://uploads/<name>`,
    where characters other than ASCII letters, digits, `.`, `_` and `-` become
    `_` and a name so changed gets a hash of the original) and defines a view
    over each, named after the file and quoted (`"données"`, `"order"`).
  - **`COPY … TO 'name.parquet'` writes a file in the session** (#517), at
    `memory://uploads/name.parquet`, beside the uploaded ones: a browser has
    no disk. `FROM 'name.parquet'` then reads it (a session file is found by
    its name before the datasets' files are), and `.files` lists it as
    `written here`. `.csv`, `.json` and `.arrow` are written too, with
    `STORED AS` and the options the CLI takes. The name is ASCII letters,
    digits, `.`, `_` and `-`, with no folder; any other target (a path, an
    `https://` URL), `PARTITIONED BY`, compressed CSV or JSON, and an
    `INSERT INTO` a table of files are refused with a message that says
    what works. The engine writes the file itself
    (`ursa_engine::session_files`): DataFusion's file sinks start tokio
    tasks, and the browser has no tokio runtime, so they ended the engine.
    The files last as long as the session; `.export` downloads a result.
    **Reset** starts a fresh session. The shell is dark only: no toggle,
    and neither the system's theme nor a saved one (the console's, on the
    same origin under `ursa serve`) changes it; it does not load
    `public/theme.js`. The console keeps its light and dark themes.
    A click on a bar button hands the focus back to the terminal; pressed from
    the keyboard, the button keeps it. The bar starts with its name, "Ursa
    Shell", in the docs' "Ursa Docs" size and weights, "Ursa" linking to
    ursagraph.dev; past a rule are the shell's actions. Its right side is the
    ways out, Docs and GitHub, as on the landing page; every link out opens a new tab, since leaving the page would lose the
    session. Its icons are Lucide's (`@lucide/svelte`) and the GitHub mark
    Simple Icons', as on the landing page and the docs, and its styles are
    scoped to `Bar.svelte`: the console shares `style.css`'s class names.
    Under 640px the bar is one row: "Ursa" without "Shell", Docs and
    GitHub as icons; under 420px icons for Upload and Reset too; under
    360px no Docs and GitHub.
  - **The Graph view** (`public/graph.js`, `public/graph-worker.js`):
    `.graph` (typed: the page offers no button for it) draws the last result as a graph in a
    pane beside the terminal, or under it under 640px; `.graph QUERY` draws a
    query's and `.graph NAME` a property graph's (or a table's). The engine
    makes the graph (`ursa-engine`'s `graph::view`, through `WebShell.graph`
    and the `graph` op of the worker; see "The engine's graph" below), at
    most `ursa.graph_max_edges` edges (5,000,000; 500,000 on a phone, see
    "Saved positions and the edge cap" below) and 4,000,000 nodes. `ursa-viz` draws it (WebGPU,
    else WebGL2) with its ForceAtlas2 layout running in `graph-worker.js`,
    nodes sized by degree unless asked otherwise.
  - **What a result is drawn as** (#433, design §3): rows are drawn by the
    first result → graph rule that matches them. The engine reads what each
    column is from its `ursa.*` metadata (`docs/sql/reference/metadata.md`),
    which the graph functions and `GRAPH_TABLE` write, and else from its
    name and type:
    1. **Paths**: a path column (`vertices(p)`, with `edges(p)` or
       `element_id(p)`), the steps of `shortest_path()`, or, unmarked, a list
       of ids. Each row is a path; the drawing is their union, each edge
       once, and the paths are the result's highlights.
    2. **Rings**: `seed`, `id` and `distance`, a `hop` result. The seeds and
       the nodes reached, with the graph's real edges among them
       (`induced_edges`), coloured by distance.
    3. **Edges**: `src` and `dst` by role, two node variables of a pattern,
       or by name `src`/`dst`, `source`/`target`, `from`/`to`, or else the
       first two columns when both are ids of one kind. A row an edge, as
       before; a numeric `weight` is an edge column.
    4. **Pattern matches**: three or more node variables of `GRAPH_TABLE`.
       One edge for each edge of the pattern whose two ends are in `COLUMNS`,
       each distinct edge once; `a.club` is a column of `a`'s nodes; nodes
       of two vertex tables are two labels, coloured by label.
    5. **Nodes**: one node key (`pagerank`, `algorithms`, a vertex table's
       `id`). The nodes, and the graph's edges among them; the first metric
       sizes them and the first category colours them, unless `SIZE BY` or
       `COLOR BY` says otherwise.
    6. **Not a graph**: the error names the columns and their types and what
       would draw them.

    An id is an integer, a string or a date: a float or a list is never a
    node (#427). The graph a hop's or a node table's edges are read from is
    the one its columns name (`ursa.graph`), or else the session's only
    property graph; with none the nodes are drawn without edges (a hop's with
    its seeds' edges one step away), and the status line says so. The pane's
    status line says what the result was drawn as (`34 nodes · 78 edges ·
    drawn as nodes of karate (id, pagerank, community) · Done`), with what
    was left out and what else it could have been, and so does the
    terminal's line (`Drawing 5 edges, 6 nodes as a path on karate (members,
    ties) (Esc closes)`). The messages name the `AS …` clause that overrides
    the rules (below). The result also carries what a
    later view draws: the paths, the seeds, each node's level (a hop's
    distance, a path's step) and the layout the rule asks for (rings or
    layers), which `graph-data.js` reads as `graph.layout = {kind, level}`.
  - **Saying what a result is** (#434): `.graph [SOURCE] [ON graph] [AS
    edges(src, dst [, weight]) | nodes(id) | path(nodes [, edges]) |
    hops(seed, id, distance)] [NODES (query)] [SIZE BY x] [COLOR BY y]
    [LABEL BY n] [WEIGHT BY w] [GROUP BY z] [LAYOUT force|rings|layers] [POSITIONS (query)]`, the
    clauses in any order after the source.
    - **`AS …` is rule 0**: it says what the rows are and names the columns,
      and nothing is inferred, so a result whose columns have any names is
      drawn: `.graph SELECT a.id AS x, b.id AS y FROM … AS edges(x, y)`.
      `AS edges` draws a row an edge (its optional weight is an edge
      column), `AS nodes` the nodes with the graph's edges among them, `AS
      path` a list of ids a row (with a list of the edges' rows), and `AS
      hops` a hop's rings. A name is matched as SQL matches it (in any case
      unless quoted). A column that is missing, or is not what the shape
      needs (an id for a node, a list of ids for a path, a whole number for
      a distance, a number for a weight), is an error that names it and
      lists the result's columns with their types.
    - **`ON graph`** names the property graph the ids belong to, where the
      columns do not say (`ursa.graph`) or say otherwise: the graph `AS
      nodes` and `AS hops` read their edges from, and the one `SIZE BY
      pagerank` runs on for rows drawn as edges.
    - **`LAYOUT`** sets the result's `encodings.layout`, whatever the rule
      chose: `LAYOUT force` lays a hop result out by its edges, `LAYOUT
      layers` puts its rings in rows. Rings and layers place a node by its
      level (a hop's distance, a path's step), so a drawing without one
      (edges, nodes, a property graph) refuses them and says what has one.
    - A property graph is drawn whole: `.graph karate AS …` and `.graph
      karate ON …` say so. SQL's own `AS` and `ON` stay the query's (an
      alias, a join's condition); only `FROM t AS edges(a, b)`, a table
      alias named for a form (or `edge`, `node`, `paths`, `hop`, which are
      told the form they meant) with a column list, is read as the clause.
      After a source that is one name, everything is clauses, so `.graph
      karate LAYOUT spiral` is told what `LAYOUT` takes, not handed to SQL.
    - `.help graph` lists the clauses (the shell adds them to the page where
      the host has a `.graph` command).
  - **`GROUP BY`** (#499): `.graph karate GROUP BY club` draws a disc for
    each club in place of its members, and the ties between the clubs,
    counted; `.graph rmat GROUP BY louvain` draws a million edges as their
    communities.
    - **What groups the nodes** is found as `COLOR BY` finds its values: a
      column of `NODES (query)`, a column of the result's own rows, a
      vertex column, `degree`, or an algorithm (`louvain`,
      `connected_components`, `label_propagation`), run as `COLOR BY` runs
      it (`direction => 'both'`, `seed => 1`). Nodes with no value are one
      group, `NULL`, as SQL's `GROUP BY` has it.
    - **The result** (`ursa-engine`'s `graph::view::groups`) has a node for
      each group, of the label `group`, keyed `0`, `1`, … from the largest;
      a column named as the clause names it (`club`) with the group's
      value, `members` and `edges inside`; an edge for each two groups
      with edges between them, with their `count`; and encodings that size
      by `members` and group by the column. The members and the edges
      inside a group are not in it. More than 2,000 groups: the largest
      2,000 are drawn, and the rest as one, `other (N groups)`.
    - **Drawing** (`graph-groups.js`): the whole result is one scene of
      the view's level renderer (`setCut`, as the aggregated view's cuts,
      with a disc for each node): a disc's area is its group's share of the
      nodes, its colour the group's (the eight largest; the rest grey), an
      edge's width and darkness its count. Each disc says its group and
      its members (`Mr. Hi · 17`), and the twelve heaviest edges their
      counts, where they are long enough. The layout worker lays out the
      groups by the edges between them, and `pack` then moves the discs
      apart until none covers another, each two at least 8 pixels (and 35%
      of their radii) apart: the layout says which group is beside which,
      the packing how far. The status line says `grouped by club: 2 groups
      of 34 nodes`, and so does the legend, with the largest groups'
      colours.
    - **Opening a group**: a double-click on its disc (a double tap, or
      Enter with it selected) runs `.expand group:N`, as a double-click on
      a node runs `.expand ID`. The engine adds the group's members and the
      graph's edges among the members of every open group (`induced_edges`),
      each member with its place in the unit disc (`group x`, `group y`:
      the group's own coarse-to-fine layout, spread to fill the disc). The
      group's disc becomes a rim of the radius it had, fixed in the
      layout's units from then on, so zooming in spreads its members; they
      are points inside it, and their edges are drawn over its tint. The
      camera does not move: it fits the groups. A double-click on an open
      group, or `.collapse group:N`, closes it (its members are hidden,
      and opening it again runs no query); `.undo` of the step that opened
      it takes them away. A click selects a group or a member, and the
      inspector says the group's values, with **expand** or **collapse**.
    - `GROUP BY` is SQL's own at the end of a bare query. It is the clause
      after a source that is one name, with no source, after another
      clause, or after a query in parentheses: `.graph (SELECT * FROM
      louvain(g)) GROUP BY louvain`. With `SIZE BY`, `COLOR BY`, `LAYOUT`
      or `POSITIONS` it is refused: a disc is sized by its members and
      coloured by its group, and the groups are laid out by their edges.
    - `graph-groups.js` has no DOM, no wasm and no worker in it: `bun test
      tests/graph-groups.test.ts` checks what a result's groups are, the
      scene, each member's place and the packing.
    - In a grouped drawing `.expand` opens groups only, a group of more
      than 100,000 members is not opened, and a group opens only where the
      drawing names a property graph to read the edges from.
  - **Saved positions and the edge cap** (#502):
    - **`POSITIONS (SELECT id, x, y …)`** draws the nodes where the query
      puts them, and no layout runs: `CREATE TABLE pos AS SELECT * FROM
      layout_fa2(rmat, compact => true);` once, then `.graph rmat POSITIONS (SELECT * FROM
      pos)`. The query's `id` column (or else its first) is matched to the
      drawing's keys, as `NODES (query)`'s is, and `x` and `y` (or else the
      next two columns) are numbers. The engine answers with the positions
      beside the graph (`WebShell.graph`'s `GraphData.takePositions()`, `x`
      then `y` in a `Float32Array`; the worker's `graph` op gives
      `positions`), not in the UGR result: an explore session's deltas are
      of a result without positions. `graph.js` sets them on the view as
      soon as it is made and draws: the first frame waits for no worker (on
      rmat, 0.35 to 0.47 s after the engine's answer, against 0.9 to 1.0 s
      for a coarse level of a live layout and 5 to 6 s for its end). The
      layout worker is started with `positions` and runs nothing: its
      layout is at them (`Layout.fromPositions`) for an `.expand` to grow
      from, and it sends the edges' drawing order, by degree, since there
      is no hierarchy to order them by. The status line says `· saved
      positions · Done`.
    - **They are the live layout's end state.** `layout_fa2(g, compact => true)` and the
      view's own layout are the same coarse-to-fine ForceAtlas2 on the same
      node numbering, so its rows are where `.graph g` leaves each node, to
      the bit, less the picture's centroid (`layout_fa2` centres what it
      returns; a view fits the picture, so it is the same frame). The e2e
      test reads both back on rmat, and `ursa-engine`'s `graph_view` test
      checks the same without a browser.
    - **A node with no saved position** (no row, or a NULL or a non-finite
      `x` or `y`) is placed by one warm pass in the engine
      (`ursa_core::algo::fa2_grow`): beside the placed node it is tied to,
      then a short ForceAtlas2 schedule in which only such nodes move. The
      placed nodes stay where the query put them, to the bit, and the
      status line says how many were placed. Rows of no node drawn are
      counted and said too; a query that places none of the nodes is an
      error. `POSITIONS` with `LAYOUT` is refused: both say where the nodes
      go.
    - **The edge cap is the setting `ursa.graph_max_edges`**: 5,000,000 by
      default (`0` for no limit), and a refusal names it and the `SET` that
      lets the result through. On a phone the page starts the session at
      500,000 (`shell.ts`'s `onPhone`: the device reports a coarse pointer,
      and at most 4 GB of memory or none at all, the test #448 names), by
      a `SET` in the worker's `start` op, so `SHOW` shows it and `SET`
      raises it.
    - **Above 2,000,000 edges with no `POSITIONS`**, the status line says,
      while the layout runs, that the fine level takes about a minute and
      offers `COPY (SELECT * FROM layout_fa2(g, compact => true)) TO 'pos.parquet'`, and the
      terminal prints the statements: that `COPY` and `.graph g POSITIONS
      (SELECT * FROM 'pos.parquet')` first (the file is kept in the
      session, #517), then the same as a table (`CREATE TABLE pos AS …`,
      `.graph g POSITIONS (SELECT * FROM pos)`), and that the `ursa` CLI
      runs the `COPY` on every core, for `.files add` to bring here.
    - `bun tests/graph-positions-bench.ts [url] [edges] [scale]` is the
      benchmark at 5M edges: it generates an R-MAT graph for the run (a CSV
      in the temporary directory, deleted at the end), draws it live and
      from saved positions, and prints the times and the memory;
      `ursa-viz/BENCH.md` has its numbers.
  - **Names, arrows and weights** (URSA-26, URSA-27): `LABEL BY n` names the
    nodes on the canvas by a column (of `NODES`, the vertex tables or the
    rule), and `WEIGHT BY w` draws the edges as wide as a numeric column of
    the rows or the edge tables. Without `LABEL BY`, a text column that names
    things does (`label`, `name`, `title` and so on, or the first whose values
    mostly differ), and a node with no name shows its id; without `WEIGHT BY`,
    `AS edges(…, w)`'s third column or a `weight` column does. ursa-viz
    chooses which names fit: the hovered and the selected node's always, then
    the largest nodes', none over another (`graph-labels.js` measures and
    places them, as elements over the canvas). A directed graph's edges end in
    an arrowhead, where the edge is long enough on the canvas to carry one.
    `.graph flights LABEL BY code WEIGHT BY airlines` shows all three.
  - **Sizes, colours and the legend** (#389): `.graph [SOURCE] [NODES
    (query)] [SIZE BY x] [COLOR BY y]`, the clauses in any order after the
    source. `.graph karate SIZE BY pagerank COLOR BY louvain` sizes Karate's
    members by PageRank and colours them by Louvain community. A name is, in
    turn: a column of `NODES (SELECT id, … FROM …)` (its `id` column, or else
    its first, joined to the drawing's node ids); a column of the property
    graph's vertex tables (`COLOR BY club`); `degree` (of the drawing); or a
    per-node algorithm run on the property graph with the view's defaults
    through `algorithms(G, …)` (`direction => 'both'` where it has one,
    `seed => 1` where it is random): `pagerank`, `louvain`, `betweenness`,
    `closeness`, `label_propagation`, `connected_components`,
    `triangle_count`, `clustering_coefficient`. A source that is rows (a
    query, a table, the last result) takes `NODES` and `degree` only, unless
    its graph is known: by its columns, or by `ON graph`.
    `SIZE BY` needs numbers; `COLOR BY` colours the eight largest
    categories, the rest "other", and refuses a fractional column with more
    than eight values or any with more than eight that are over half the
    nodes (it suggests `SIZE BY`). The engine parses and resolves it all
    (`ursa-engine/src/graph/view/`) into two node columns of the result,
    from which the page reads each node's size and colour index and the
    legend's labels and counts. The legend, under the pane's
    header, names what sizes the nodes (with its range) and each colour's
    category and count, in text.
  - **The explore session** (#440, design §4): the engine keeps the graph
    `.graph` opened (`ursa-engine`'s `graph::view::Session`: the graph as it
    stands, what is shown, and the history), and the commands change it:
    `.expand ID [in|out|both] [LIMIT n]` adds a node's neighbours that are
    not shown (the 100 of highest degree, then by key, so it is the same
    every time; again for the next ones) and the graph's edges among every
    node; `.hide ID…` and `.show ID…|all`; `.undo` and `.redo`, with no
    query; `.graph history` lists the steps; `--sql` prints a command's SQL
    and changes nothing. The page hands each to the worker's `explore` op
    (`WebShell.explore`), which answers `{out, err, delta, nodes, edges}`:
    the line to print (`+16 nodes, +41 edges`), the change as one UGR delta
    buffer (transferred; `null` for none), and how many nodes and edges the
    engine shows after it. Closing the pane closes the engine's graph
    (`closeGraph`), after which the commands say none is open.
    `window.ursaShell.explored()` gives the last command's
    `{command, nodes, edges, deltaBytes, drawn}`, which the e2e test reads.
  - **Search and focus** (#445, design §6): `.find TEXT` selects the nodes
    of the graph drawn whose key starts with TEXT, then those whose label
    column (the vertex table's first text column that is not its key)
    contains it, whatever the letters' case; `.find WHERE condition` those
    the vertex table's rows satisfy (`.find WHERE club = 'Officer'`). The
    engine answers (`ursa-engine`'s `graph::view::find`: one statement for
    each vertex table, which `--sql` prints; it reads the explore session
    and changes nothing, so it is no step for `.undo`), through the worker's
    `find` op (`WebShell.find`): `{out, err, selected, matches, notShown,
    notShownTotal}`. `selected` is the view's indexes of the matches it
    shows, the best first and at most 1,000; `matches` is how many there
    are, which the status says past the cap (`Selected 1,000 of 2,345
    matching nodes: …`). `graph.js`'s `selectFound` selects them and fits
    them: the camera moves over 200 ms until the selection fills 80% of the
    canvas (zooming in by 8 at most; one node is centred at the zoom the
    view has), or at once under `prefers-reduced-motion`. `f` in the pane
    fits the selection again (`0` the whole graph). `/` in the pane, or the
    header's magnifier, opens a search box in the header
    (`graph-search.js`); Enter there types `.find` and the text into the
    shell, so a search is in the terminal like any command, and Esc closes
    the box alone. The matches the view does not show (`notShown`, the
    first 20) are listed under the header: a hidden node with a "show"
    button, which runs `.show KEY`; a node of the graph that was never
    drawn is named only, until `.graph +` can add it. A search that
    matches nothing in the view leaves the selection as it was.
    `window.ursaShell.found()` gives the last search's `{command, ms,
    matched, selected, notShown, notShownTotal}`, `ms` being the engine's
    round trip, which the e2e test holds to 50 ms on rmat.
  - **Click to expand, and the deltas drawn** (#443). The pane's view is
    made from the graph result itself (`createViewFromResult`), so it
    changes in place: `graph.js`'s `applyDelta` gives each explore
    command's delta to the view (`view.applyDelta`), which writes only what
    changed.
    - **The result's highlights are drawn**, as `ursa-viz` reads a
      result: a path's route is highlighted, a `hop`'s seeds are ringed,
      and the rest is dimmed. They follow the deltas (a hidden node's
      route edge is not drawn).
    - **What it costs** (#501, #492). A view made from a result holds
      the result, and the edges once. On `.graph rmat` (1M edges) the
      view's WebAssembly memory is 17.9 MiB (it was 59.6 when the view
      kept a graph beside the result, and 16 for the edge-list view of
      #426), and the result is decoded in pieces, out of the page's
      buffer, so no task while the view is made is over 60 ms (decoding
      was one of 63 to 92). What draws the layout's coarse levels is made
      a piece at a time too, and the page takes the view in a task of its
      own (#520: together they were one of 51 to 80 ms). The layout worker holds 55.7 MB (it was 101):
      it builds the adjacency a layout reads and no topology, and holds a
      dense coarse level's weights only while it lays that level out.
      Positions come from the worker in an array filled once from the
      layout and transferred, and the view copies it once.
      `tests/graph-timing.ts` fails if the view is over 20 MiB or the
      worker over 60 MB.
    - **What the page knows** (each node's id, its degree among what is
      shown, the legend, the counts in the header) is read again from the
      view's own result (`view.resultBytes()`) after each delta, and the
      page sets every node's size and colour again, as it does for the
      first drawing: sizes in CSS pixels, eight colours and "other".
    - **The layout grows.** The worker gets `{type: "grow", n, src, dst}`
      (the edges shown) and calls `Layout.grow`: new nodes start beside
      their neighbours, and the nodes there were are held or slow. The
      header reads `Placing the new nodes`, then `Done`. Each message of
      the worker carries the `epoch` of the delta it follows, and the page
      drops positions of a graph it no longer draws.
    - **Undo and redo put every node back.** The page keeps the positions
      before each step (up to 16 million numbers; older steps then undo
      where the nodes are) and hands them back with the inverse delta, so
      `.undo` is one frame with no layout, the same pixels as before the
      step, and `.redo` draws the step where it had settled. The worker is
      told where the nodes are (`{type: "place", …}`, `Layout.fromPositions`).
    - **A double-click on a node** (a double tap, or Enter in the pane with
      nodes selected) runs `.expand ID` through the terminal's queue, as a
      typed line runs: echoed after the prompt with a dimmed `from the
      graph` before it, answered in one line (`+16 nodes, +41 edges`), kept
      in `.history`. With Shift it is `.expand ID LIMIT 5000`. A
      double-click on empty space still fits. `.graph echo off` runs these
      commands without writing them or their answers (an error is still
      written, and `.history` still lists them); `.graph echo on` shows
      them again.
    - **The inspector does not take the second click or tap.** Its panel
      (#444) opens at once, on the side of the view away from the node, and
      the camera waits 450 ms before it makes room for the panel (#493,
      below): nothing moves under a double-click or a double tap.
    - **While a command runs** the next ones wait their turn (the engine
      runs one at a time), and each node waiting carries a busy ring: an
      element over the canvas (`.graph-busy`), moved with its node as each
      frame is drawn, still under `prefers-reduced-motion`.
    - **`+N`.** There is no label overlay yet to draw a badge, so the
      tooltip (`not shown +4`) and the header (`Selected node 2: degree 6,
      +4 not shown`) say it. N is the engine's count
      (`Session::not_shown`, the worker's `notShown` op): the node's degree
      in the property graph, both directions, less its edges shown here. It
      counts edges, as `degree` does, so parallel edges count each. The
      page asks for it after each drawing and each delta, without waiting.
    - **Timings and sharing.** Each expansion is an action of
      `graphTimings()`: `{command: ".expand 33", at, engine, delta, frame}`,
      from the double-click to the frame that drew its delta. On the
      million-edge R-MAT graph, from a `hop` result, ten double-clicks took
      118 to 190 ms each from click to frame (50 to 100 ms of it in the
      engine; headless Chromium, software WebGL2, 2026-11-22). A drawing
      (`.graph …`) and each explore command that changed it are now part
      of what Share replays, so a shared link draws the same exploration.
  - **The engine's graph** (#425): `.graph` is resolved in `ursa-engine`
    (`graph::view`: the clauses, the source, the ids as dense node indexes,
    `SIZE BY`, `COLOR BY` and `NODES`), not in `ursa-wasm`, so the CLI and
    the notebook can draw what the shell draws. It makes a graph result
    (`ursa-viz`'s `model`), which `WebShell.graph` hands the worker as one
    UGR buffer (`ursa-viz/UGR.md`), and the worker transfers it to the page:
    `{ugr, skipped}`. `graph.js` reads it with `ursa-viz/ui/ugr.js`
    (`build.ts` copies it to `dist/ugr.js`), as typed arrays over the buffer
    with no copy, and `public/graph-data.js` makes it the drawing: `n`,
    `src`, `dst`, each node's id (decoded when asked for), the size column
    as it is, and the colour column, a dictionary whose values are the
    categories by rank, as colour indexes and the legend. The result's
    provenance says the SQL, the rule that drew it (`graph` for a property
    graph, `path`, `rings`, `edges`, `pattern` or `nodes` for rows), the
    columns the rule read and its notes; `graph-data.js`'s `drawnAs` makes
    them the words the status line and the terminal show (#433).
    `bun test tests/graph-data.test.ts` runs that path without a browser,
    on the fixtures `ursa-engine`'s `tests/graph_view.rs` writes.
  - **Theme:** `ursa-viz` draws in the page's `--graph-*` tokens
    (`style.css`: background, edge ink, plain nodes, eight categorical hues
    and "other", stepped for each theme; and `--graph-highlight`,
    `--graph-selection` and `--graph-pin` for the view's highlight layer,
    #435: a selection's rings and edges, and, since the view is made from
    the result, #443, the result's own highlights, a path's route, with the rest
    dimmed, and a hop's seeds ringed), set with `view.setTheme(…)`; the
    console's theme toggle (or the system's) recolours an open view. No
    CSS filter.
  - **Progress** (#390): the pane opens with "Loading graph view…" as soon
    as the engine takes more than 150 ms (not at all, for a quick error).
    The view's code (`graph.js` and `ursa-viz`) is first downloaded once the
    engine has the graph, so a `.graph` that fails downloads none of it,
    however long the engine took to say so (URSA-11); after that, the pane
    starts a layout worker with `ursa-viz` loaded as it opens, while the
    engine still runs the query. Until the graph comes the
    worker lays out a small random graph a few times, so that the browser
    has compiled the layout's code well by then (#525; `graph-worker.js`,
    `warm`). The graph goes to the worker
    before the page builds its view, and nothing is drawn before the
    layout's first positions. The header then reads `… · Laying out · level
    k of n` (and, while a coarse level is drawn, `· G groups`), then
    `N nodes · M edges · Done`. `window.ursaShell.graphTimings()`
    gives when each step ended, and `bun tests/graph-timing.ts [url] [runs]`
    times `.graph rmat` (1M edges): in headless Chromium, the first drawing
    went from 4.6 s after Enter to 0.95 s, and the layout's end from 12.1 s
    to 6.0 s.
  - **Timings** (#430): `graphTimings()` also says what the view costs to
    use, so the targets of `design/graph-explorer.md` §9 can be read from
    the page:

    | field | what |
    |---|---|
    | `frames` | `count`, the frames drawn since the page loaded; `render`, the time in `view.render()` of the last 120; `interval`, the time from one frame's start to the next's, of the last 120 frames that input asked for (a drag, a wheel, a key) and that began within 100 ms of the page's thread being free of the frame before: the view moving. It is the frame's whole cost; `render` is only the call. Each is `{count, p50, p95, max}` in ms. |
    | `pick` | `{count, last, p95}`: the time in `view.pick()` of a click or a hover, over the last 120. With the layout at rest a pick reads the view's spatial grid (#500), not every node. |
    | `actions` | the last 32, oldest first: `{command, at, engine, delta, frame}`. `command` is what was typed (`.graph karate`) or the input (`click`, `fit`, `key +`); `at` is when the input arrived, in ms after the last `.graph`'s Enter; `engine` is the ms the engine took and `delta` the ms applying its answer to the view (both `null` for an input that needs neither); `frame` is the ms from the input to when the page's thread was free of the frame that showed it: with no GPU the browser rasterises a frame on that thread after `render()` returns (4 s at a million edges), so this is when the pixels are there, where `firstDraw` is when `render()` returned. A click that changes no selection draws nothing, and is shown by the next frame the browser paints. |
    | `longTasks` | the page's last 64 tasks over 50 ms: `{start, duration}`, `start` in ms after Enter. |

    `graphTimings().memory` is `{edges, view, layout}` (#501): the edge
    slots of what is drawn, and for the view and for the layout worker
    `{bytes, perEdge}`, its WebAssembly memory and those bytes an edge. A
    WebAssembly memory only grows, so each is the most its instance has
    held: the worker is new with each drawing, the view's module is the
    page's.

    `await window.ursaShell.graphMemory()` gives `wasm.engine`, `wasm.view`
    and `wasm.layout`, the bytes of each WebAssembly instance's memory (the
    engine's worker, the view on the page, the layout's worker), and
    `userAgent`, `performance.measureUserAgentSpecificMemory()`'s answer for
    the page and its workers (`{bytes, breakdown}`), which the cross-origin
    isolation of #429 allows. The browser answers after a garbage collection
    of its choosing, so after `timeoutMs` (10 s) `userAgent` is `null` and
    `userAgentError` says so.

    Keeping these costs a frame three clock reads, a timer and two writes
    into arrays made once (`graph-timings.js`): under a microsecond, and no
    allocation.
    Percentiles are worked out when `graphTimings()` is read.
    `tests/graph-timing.ts` prints all of it: the steps, the `.graph`
    action, the long tasks (and the longest while the view was made, which
    fails the run over 60 ms: the view builds no topology, #426), the frame times of a scripted wheel zoom, a pick
    and the heaps (on rmat it fails if the view holds over 20 MiB or the
    layout worker over 60 MB, #501). It runs the full Chromium (`channel: "chromium"`), since
    Playwright's headless shell has no `measureUserAgentSpecificMemory`;
    `CHANNEL=shell` runs the shell. Against `ursa serve`, set
    `URSA_SERVE_TOKEN` to the token of the link it printed; `FIRST_ONLY=1`
    ends each run at the first frame, which is what comparing the worker and
    the socket needs (URSA-7). `bun test tests/graph-timings.test.ts`
    tests the arithmetic.

    On `.graph rmat` (1M edges, headless Chromium, software WebGL2, median
    of three, 2026-11-21): `firstDraw` 1.28 s after Enter, but the `.graph`
    action's `frame` 5.85 s, since the browser spends 4.5 to 6.3 s
    rasterising that first frame on the page's thread after `render()`
    returns (0.7 ms); frames while a wheel zoom runs are 3.4 s apart at the
    p95; a pick takes 2.3 ms and a click is shown 16 ms after it; the wasm
    heaps are 49 MiB (engine), 52 MiB (view) and 97 MiB (layout worker),
    of 219 MiB for the page and its workers. On karate: frames 16.7 ms
    apart (p95 20 ms), `render()` 1.4 ms, a pick 0.2 ms.

  - **The field of dots**: where edges crowd they are drawn as dots on a
    lattice, each as large as the edges through it are many, with the largest
    nodes over them; where they are few, as after zooming in or on a small
    graph, as lines (`ursa-viz`'s `setField`; its README says how). A graph of
    a million edges is drawn whole this way.
    - **Its colours** are `COLOR BY`'s or `mark()`'s, or else, on a drawing of
      200 nodes or more with no groups and no fixed layout, the graph's
      communities: the layout worker finds them after its first positions
      (`{type: "communities", of}`), and `graph-communities.js` (no DOM, no
      wasm) names each by its largest node for the tooltip; the legend is for
      the colours a query asked for. A graph that does not fall into
      communities, or whose eight largest hold less than half of it, keeps the
      plain colour. A
      node added by a step takes a neighbour's.
    - **Its shape** is the layout's with what lies far out drawn in
      (`Layout.setCompact`), so that a few long arms do not leave the rest in
      a corner.
    - `window.ursaShell.graph()` gives `field`: `{on, shown, edges,
      landmarks, bytes, communities}`, `shown` from 0 (lines) to 1 (dots).

  - **The aggregated view** (#498): asked for (`a` in the pane, or `.graph
    detail off`), or from the start where the browser cannot draw the field
    of dots, a graph of 200,000 nodes and edges or more is drawn, once it is
    laid out, as a cut through its layout's
    hierarchy: a disc for each group of nodes (area by mass, the colour of
    most of its nodes, at most 12 CSS pixels in radius), the coarsest
    groups whose discs stand 20 CSS pixels apart on screen, and the 16,384
    heaviest merged edges between them. The header says it first, where a
    narrow pane does not cut it off: `aggregated: 92 groups of 46,318
    nodes · 1,000,000 edges · …`; the largest groups carry their node
    counts (`.graph-group` labels over the canvas, at most 24, none over
    another). `graph.js` asks the layout worker for a cut when the layout
    is done and whenever the camera has then been still for 150 ms
    (`{type: "cut", id, camera}`; `graph-worker.js` answers with
    `Layout.cut`'s typed arrays, transferred, and what it took), and draws
    the answer (`setCut`); until it comes, the last cut is drawn, moved as
    the camera is. Only the groups in view are opened, so zooming in
    reaches the graph's own nodes: the worker's answer then says `detail`,
    and the graph itself is drawn (`clearLevel`), the same frame as with no
    cut. `graph-cut.js` (no DOM, no wasm) is which cut is asked for and
    what is made of an answer.
    - A click on a group selects its nodes (Shift+click adds another
      group's, or takes a selected group's out), with the header and the
      inspector as for any selection; a disc holding a selected node
      carries a ring, so a `.find` shows where its matches are. A node or
      an edge is picked once the view is zoomed in to the graph itself.
    - `a` in the pane aggregates, and `a` again draws every node and edge;
      `.graph detail off|on` is the same from the terminal, and `.graph
      detail` says which. The choice is kept from one drawing to the next.
    - A step (`.expand`, `.hide`, `.undo`) ends the aggregation for that
      drawing: the layout's hierarchy is of the graph before it.
    - The worker keeps the hierarchy's members through the layout and
      makes a forest of them when it is done (5.2 MB at a million edges,
      in memory the layout has let go of: its WebAssembly memory stays at
      55.6 MB).
    `window.ursaShell.graph()` gives `cut` (what is drawn of the cut, or
    null), `cuts` (`{on, large, detail, waiting, ms, last, prepared}`),
    `groupLabels` and `camera`. On `.graph rmat` (headless Chromium,
    software WebGL2, 2026-11-24): 92 discs and 2,389 merged edges at the
    fitted zoom; a cut takes the worker 10 to 12 ms at the median (the
    slowest of 39 took 35 ms), after 44 to 48 ms once for the forest; a
    wheel zoom over cuts is drawn in frames 26 to 29 ms apart at the p95; nine zoom steps of 1.35 reach the graph itself.

  - **The first paint** (#497): a graph of 200,000 nodes and edges or more
    is first drawn as the coarsest level of its layout's hierarchy, laid
    out: a few dozen discs, each with area by the mass of the nodes it
    stands for, and the merged edges between them, as wide as their weights
    say. Then each level the layout comes to, twice the discs each time,
    their nodes moving out from their parents over 150 ms (at once under
    `prefers-reduced-motion`), the header counting them: `… · Laying out ·
    level 3 of 11 · 110 groups`. The graph's own nodes and edges are first
    drawn when the layout reaches them. `graph-worker.js` sends each level
    as it reaches it (`level`: masses, parents, the 16,384 heaviest merged
    edges and positions, as transferred typed arrays, read before the
    hierarchy lets the level go; then `levelPositions` after each batch)
    in place of every node's position; `graph-levels.js` keeps them
    (`levels[l]`, for whoever cuts through the hierarchy later) and says
    where the nodes are on their way; the view draws the level
    (`ursa-viz`'s `setLevel`). Nothing is picked while a level is drawn.
    The layout's final positions are the same bits, and the worker holds
    what it held (55.6 MB at a million edges).
    `window.ursaShell.graph()` gives `coarse` (what is drawn of the
    level, or null), `hierarchy` (`[level, nodes]` of the levels that
    arrived) and `levelFrames` (what the levels' frames cost);
    `graphTimings().graphDrawn` is when the graph itself was first drawn.
    On `.graph rmat` (headless Chromium, software WebGL2, three runs,
    2026-11-23) the first frame is shown 941 to 953 ms after Enter (1,130
    to 1,230 ms before), the levels' frames are 33 ms apart at the p95 and
    50 ms at most, and the graph itself is first drawn at 4.2 to 4.5 s.
    The 600 ms #497 asks for is not met: the engine answers at 345 to
    366 ms, and the worker's hierarchy is built 520 to 540 ms after that.

  - **The frame budget** (#495): while the view moves (a pan, a zoom, a
    layout still running) a frame draws only what fits in one: a prefix of
    the edges, most important first, and the largest nodes if the nodes are
    too many as well. Once nothing has moved for 200 ms, and the layout is
    done, a frame draws everything. `graph.js` draws with
    `view.renderFrame(now)`, tells the view what each moving frame cost (the
    time to the next animation frame: `view.frameCost`), and sets a timer
    for the frame at rest when one left something out. The layout worker
    posts the edges' importance order once, after its first positions
    (`{type: "order", order, ms}`, from the layout's hierarchy:
    `Layout.edgeOrder`), and the view writes it to the GPU a piece a task.
    A result that comes with removed nodes or edges is drawn in index
    order: the worker is sent only the edges shown, so its numbering is not
    the view's. `window.ursaShell.graph().frame` says what the budget is
    doing: `{k, nodes, edges, ordered, p95, frames, limit, partial,
    orderMs}` (the edges and nodes the last moving frame drew, the edges
    there are, how many are in importance order, the p95 and count of the
    moving frames' costs, the ms a frame is held to, whether the last frame
    left anything out, and the ms the worker took to order the edges).

    On `.graph rmat` (1M edges, headless Chromium, software WebGL2, three
    runs, 2026-11-22), frames of the scripted wheel zoom are 26, 26 and
    31 ms apart at the p95 (3.3 s before), each with 512 to 1,081 edges and
    170 to 360 nodes, which is what that renderer shows in a frame; the
    first frame is shown 1.3 s after Enter (6.0 s) and the layout is done at
    5.6 s (10.6 s). `tests/graph-timing.ts` starts its
    zoom from rest and fails a run whose p95 is over 50 ms; the e2e allows
    100 (`ursa-viz/BENCH.md` has the runs, and what a busy machine does to
    them).

  - **Refinement at rest** (#496): where everything does not fit in a
    frame, the frame at rest is not drawn at once (with no GPU that was
    2.5 to 6 s of drawing after the layout, after each movement and for
    each click, and a zoom begun under it waited). `renderFrame` leaves the
    canvas as it is, and `graph.js` calls `view.refine(performance.now())`
    a task at a time while `view.refining`: each call sends the GPU one
    slice of the edges or the nodes, drawn offscreen into a texture the
    size of the canvas, once the GPU has finished the last but one. Then a
    frame, which is that texture under the highlighted edges and the nodes
    in front, and so is every frame at rest after it: a hover or a click
    draws no edge. A pan or a zoom stops the slices and waits for two of
    them at most; its frames draw the texture under their own edges, moved
    and scaled with the camera, so the whole picture stays on screen while
    it moves. The status line ends in ` · refining…` while slices remain.
    `ursaShell.graph().frame` gains `refining`, `refined` and `refinement`
    (`{ms, slices, longestSliceMs, sliceEdges, sliceNodes}` of the last one
    finished), and `partial` stays true until the refined frame is drawn.

    On `.graph rmat` (1M edges, headless Chromium, software WebGL2,
    2026-11-23, three runs at a load of 4): the slices take 2.2, 2.4 and
    2.9 s (137 to 177 of them), so everything is shown 2.5 to 3.1 s after a
    zoom's last event, with no task of the page over 50 ms meanwhile; a
    click on the view at rest is shown 90 to 140 ms after it (2.2 to 2.9 s
    on main in the same hour); and the wheel zoom's frames are as far apart
    as before (p95 26 to 27 ms; main 25 to 26). On a busier machine (a
    load of 5 to 7) the slices took 2.3 to 4.6 s. `tests/graph-timing.ts` fails a run with a task
    over 50 ms while the slices are drawn, or slices that take over 5 s.
    Not measured on a GPU, where the target is 0.3 s.

    The layout worker (`graph-worker.js`) also lays out **rings and layers**
    (#436): a graph that carries `layout: {kind: "rings" | "layers", level}`,
    each node's distance from a seed or its layer, is laid out in one
    message, with no levels to wait for. Nothing sets it yet: the rules
    that draw a `hop` result as rings and paths as layers are #433.
    `graph.js` is imported on the first `.graph`, and it loads `ursa-viz`
    (about 1 MB gzipped), so a session that draws nothing downloads neither.
    The terminal keeps the focus and refits to its half (xterm's fit addon,
    then the engine's width); Esc (in the terminal or the pane) or the
    close button closes the pane, and Reset or an example does too. In the
    pane, drag or the arrow keys pan, the wheel or `+`/`-` zoom, a
    double-click on empty space or `0` fits, and a double-click on a node
    expands it (#443, above). A click on a node selects it (#438):
    it carries a ring, its edges are drawn wide, and the pane's header, a
    live region, reads `Selected node 33: degree 17, club Officer`. Shift+click adds a node (or takes it out), a click on empty
    space clears the selection, and so does Esc, which closes the pane only
    when nothing is selected. A mouse or a pen over a node rings it and
    shows a tooltip beside it: its key, its label (when the result names
    one: the engine names none yet), `SIZE BY` and `COLOR BY` values and
    degree; the pointer is looked up once a frame at most. The
    selection set is `ursa-viz`'s (`interact`); `graph.js` tells it what
    was clicked. A click within 4 px of an edge, with no node under it,
    selects the edge (`Selected edge 0 → 1`).

    **The inspector** (#444, `graph-inspector.js` and `graph-inspector.css`)
    shows what is known of the selection, in a panel over the top right of
    the view (the top left when what was selected is drawn on the right).
    In a window under 640 px wide it is a sheet across the bottom of the
    view, at most 45% of its height (across the top when what was selected
    is drawn low). While it is open it stays on its side if it can.

    **The view keeps clear of the panel** (#493), so every node in sight
    can be clicked and double-clicked. 450 ms after the selection last
    changed, and with no pointer down, the camera moves what was in sight
    into the part of the canvas the panel leaves clear (the panel's width
    or height and a gap of 24 px): over 200 ms, or in one step under
    `prefers-reduced-motion`. A camera that follows the layout is fitted
    to the clear part (`GraphView.setFitInset`) and goes on following; one
    that was panned or zoomed shows what it showed, smaller. Closing the
    panel (Esc, a click on empty space, or its ×) moves the camera back
    the same way. While the panel is open, `0`, `f`, `+`, `-` and a
    double-click on empty space work in the clear part. A pan can still
    put nodes under the panel. `window.ursaShell.graph().room` gives the
    pixels kept clear (`inset`: left, top, right, bottom, in canvas
    pixels), whether the camera follows the layout, and whether a move is
    waiting.

    The panel shows:
    - **a node:** its key and label, its degree as drawn and how many
      neighbours it has in the whole graph, the values drawn (`SIZE BY`,
      `COLOR BY`, a hop's distance), and its row of the vertex table, read
      with one query by key (`SELECT * FROM members WHERE id = 33`, which
      the panel shows). Buttons run commands in the terminal, as if typed:
      **expand** (`.expand 33`), **hide** (`.hide 33`), and **path from
      here**, which waits for a second node and then draws
      `shortest_path` between the two. **pin** marks the node with the
      pin ring. Where the drawing is a property graph itself (`.graph
      NAME`), each property has **colour by** (and **size by**, if it is
      numeric), which run the `.graph` command again with that clause.
    - **an edge:** its two ends (each with a button that selects it), its
      edge columns, and its row of the edge table, found by its ends;
      where several rows join them, by its row number if the drawing knows
      it, and else all of them are shown, with a note. The rows are found
      through the graph's index (#489), not by a scan of the table: the
      index gives the numbers of the rows between the two ends, and they
      are read by number, from a Parquet file with a row selection. A
      table of the two keys alone, as rmat's is, is not read at all.
      `bun tests/inspector-timing.ts [url] [runs] [clicks]` clicks edges
      of a hop on rmat and prints the time from click to row, the
      inspector's own `rowMs` and the engine's part; `TABLE=wide` runs it
      on a view of rmat with a third column, whose rows are read.
    - **several nodes:** how many, the edges drawn among them, and a
      `WHERE id IN (…)` clause with a copy button.

    A drawing that is not of a property graph has no row to show, and the
    panel says so. `i` in the view moves the focus into the panel and Esc
    there moves it back; Esc in the view clears the selection, which closes
    the panel. Every value is set with `textContent` and wraps: nothing
    from the data is ever HTML. The rows come from the worker's `inspect`
    op (`WebShell.inspectNode`, `WebShell.inspectEdge`), which prints
    nothing and leaves the last result alone. The module imports nothing
    and takes its data and callbacks from `graph.js`, so it can move to
    `ursa-viz/ui/` as it is. `window.ursaShell.graphInspector()` gives
    what it shows, and `graphEdgeAt(x, y)` the edge a click would pick.
    On a touch screen (#428) one finger pans and two pinch: the
    view zooms by the change in the fingers' distance around the point
    between them, and pans as that point moves, so what is between the
    fingers stays there. A tap names a node (a second finger cancels it),
    and a double tap expands the node under it, or fits. The canvas draws at most 2 pixels for each CSS
    pixel, whatever the screen's ratio. A lost WebGL context or GPU device, or a layout that stops,
    closes the pane with an error in the terminal.
- `src/analytics.ts`: visitor analytics, counted by the Worker. The page runs
  no analytics script (the policy below allows none, and the terminal holds
  what visitors query and upload). Each page load on shell.ursagraph.dev, a
  browser's GET of `/`, writes one data point to the Workers Analytics Engine
  dataset `ursa_shell_views` (binding `ANALYTICS`): the entry (`shell`,
  `tour` or `dataset:<name>`), the country, the referring host and phone or
  desktop. No IP address, cookie, user agent or identifier; a shared link's
  commands are in the URL's fragment, which never reaches the Worker. The
  module's comment has a query for page loads per day. `tests/analytics.test.ts`.
- `src/index.ts`: the Worker. `/data/<file>` serves `datasets/<file>` from the
  bucket with HEAD, byte ranges and validators; `/usecases/<slug>/<file>` serves
  a use case's sample with HEAD and byte ranges from the static assets, which by
  themselves answer a `Range` with 200 and the whole file, and with `no-store`
  and no validator, so the browser keeps no copy to check again; `/engine/<hash>.wasm` serves the
  engine; everything else is a static asset. A path that does not decode is
  404. `src/headers.ts` holds the security headers every response carries, from
  the Worker and `bun run preview` alike: a Content Security Policy (the page's
  own scripts, worker, fetches, fonts and images; WebAssembly compiles under
  `'wasm-unsafe-eval'`; `style-src` allows `'unsafe-inline'` for the `<style>`
  elements xterm.js adds; no framing), `X-Content-Type-Options: nosniff`,
  `Referrer-Policy: no-referrer`, and the three that make the page
  cross-origin isolated (#429): `Cross-Origin-Opener-Policy: same-origin`,
  `Cross-Origin-Embedder-Policy: require-corp` and
  `Cross-Origin-Resource-Policy: same-origin`. So `crossOriginIsolated` is
  true on the page and in the engine's and the layout's workers: timers are
  precise, `performance.measureUserAgentSpecificMemory()` works, and a
  `SharedArrayBuffer` can be made, which a threaded build would need. Every
  resource is same-origin, as the policy requires, so nothing else changes;
  a cross-origin resource could only be added if it sends CORP or CORS
  headers. The page has no inline script (Vite's build emits one module
  script and one stylesheet under `/assets/`): the shell's theme is its
  `<html data-theme="dark">`, and the console's is set before the first paint
  by `public/theme.js`.
- `demo/`: the hosted Console, https://console.ursagraph.dev (live, but not
  linked from the site, and `noindex`, until it is announced), which this Worker
  serves too (`/` on that host, `/console/` on a preview or `bun run preview`).
  It is `console/`'s page over the wasm engine, the same for every dataset, with
  one row added (`demo.ts`): which dataset is open and a menu of examples on it.
  `datasets.ts` has all that differs (`?dataset=`; to add one, add it there and
  its files to `FILES` in `scripts/demo.ts`, under 5 MB, from the repository).
  A scripted agent (`agent.ts`: one script for every dataset) answers one
  question about the nodes selected, what is cut off without them, and says so;
  `hub.ts` has it and the person share the tab's one session, as `ursa serve`
  does for its clients. `scripts/demo.ts` builds it into `dist/console/`; `ursa
  serve`'s own page has none of it. There is no Cancel (the engine is one
  thread): reload the page for a fresh session.
  `bun test tests/hub.test.ts tests/demo.test.ts`, and, with `bun run preview`
  up, `bun run test:console-hosted http://localhost:8788/console/full/ [shots]`.
- `console/core.*`: the Console's core, version 0.1 (`design/console.md` §6.1),
  the page at `/console/` in both the hosted Console and `ursa serve`:
  `core.html`, `core.js`, `core.css`, `core-layout.js` (what lies over the
  result: opened, minimized and cleared), `core-history.js` (the session's
  queries) and `encoding.js` (what a result's columns draw), over the full Console's session, editor, table and graph pane. It is
  the same for any data. The menu of example data is a layer around it,
  `demos.js` and `demos.css`, over `demo/datasets.ts` (built by
  `scripts/examples.ts`). Test:
  `bun run test:console-core -- 8987 ../target/debug/ursa [shots]` over `ursa
  serve`, or `bun run test:console-core http://localhost:8788/console/ [shots]`
  for the hosted page.
- `console/`: the full Ursa Console (`design/console.md` §6), `ursa serve`'s
  page at `/console/full/` (the shell stays at `/`). Plain modules, no framework:
  `console.html` (the page), `layout.js` (three columns of panels, the
  splitters, folding, the drawers under 1024px, skip links and F6),
  `session.js` (one engine client on the shared session, reconnecting when
  it goes, and the requests running, which `cancel` stops) and
  `console.js` (the theme and the status bar: the connection, the engine,
  the session's root, and the running request with Cancel), styled by
  `console.css` over the shell's `style.css` and `graph-pane.css`. Each
  panel's body is a mount point for the issue named in its placeholder
  (`window.ursaConsole.panels`). The Results panel (URSA-14) is
  `results.js` (a tab per kept result, the ARIA tabs pattern; Graph, Plan,
  Export, Run again for a result that has gone; the page's one graph pane,
  moved to the tab whose graph is shown, its commands to the sink History
  takes with `results.setCommandsSink`) and `table.js` (the virtual
  table: Arrow IPC decoded in the page, paged with `fetch`, typed headers
  with the `ursa.*` role, sorting the loaded rows, copying a range), styled
  by `results.css`. `ursaConsole.run(sql)` is the run function
  the editor calls.
  The Editor panel is `editor.js` (URSA-13):
  CodeMirror 6 coloured by the session's `highlight` (the shell's colours,
  `editor.css`) and completed by its `complete`; Ctrl/Cmd+Enter runs the
  statement at the cursor or the selection (`statements.js` splits them),
  Shift with it every statement until one fails; SQL goes to
  `ursaConsole.run(sql)` (the Results panel's) or else `query`, dot-commands
  to `feed`; errors show at their statement; the text is kept per server
  port. Other panels put SQL (or a dot-command) in it with
  `ursaConsole.editor.insert(text, {statement, run})`; as a statement, SQL
  ends with `;` and a dot-command with none. The Catalog panel is
  `catalog.js` (URSA-15): the session's tables, views, columns and property
  graphs as an ARIA tree, refetched on the `catalog` event, with a filter;
  the Sources panel is `sources.js` (URSA-16): the root's folders and files
  (`sources.list`), buckets added by prefix (kept per port), and Attach for
  `.ursa` files. Both hand their queries to the editor through
  `actions.js` (or run them with `query` when there is no editor), and
  share `panels.css`. The History panel is `history.js` (URSA-17,
  `history.css`): the session's history, not the page's, from the
  `activity` event and, on every connect, the `history` op, so every tab on
  the shared session (and an agent's steps) shows the same list, live. Each
  entry has its statement or command, its client, when it ran, how long it
  took and its rows or error; graph steps are grouped under their drawing,
  and a drawing under its query. Choosing an entry shows its result's tab,
  or offers to run it again; Copy as SQL copies a script the shell replays.
  It takes the graph pane's commands (`results.setCommandsSink`), so the
  Results panel's Steps list under the graph shows only without it. In paired mode (`design/console.md` §4.8),
  `paired.js` keeps the session's clients, graph tabs, selections, findings
  and proposals; `presence.js` shows the agents in the header, with Pause;
  and the Results panel draws each graph tab with its owner, the agent's
  selection as halos, and a proposal's preview (`results.previewProposal`).
  `bun run build` (or
  `bun run console` alone) copies it, with apache-arrow bundled as
  `vendor/arrow.mjs` and CodeMirror (MIT, pinned in `package.json`, from
  `scripts/codemirror.ts`) as `vendor/codemirror.mjs`, their licences
  beside them, into
  `dist-console/console/`; what is deployed is `dist/console/`, the hosted one. `bun run
  preview` serves it too, over the wasm engine (no Cancel there).
- `scripts/`: building the engine, assembling `dist/`, and uploading to R2.
  `build.ts` first builds the page with Vite (`vite.config.ts`), which
  empties `dist/` and copies `public/` into it, then adds the rest below, and
  the use cases (`scripts/usecases.ts`; see Examples, above).
  `build.ts` also builds the graph view (`scripts/viz.ts`: `ursa-viz` with
  its `web` feature and the `wasm-viz` profile, then wasm-bindgen) into
  `dist/viz/<hash>/`, a static asset of about 4 MB (1 MB gzipped) named by
  a hash of its glue and `.wasm`; `dist/viz/viz.json` names the build.
  The build also copies the design system's `tokens.css` and `fonts.css`,
  and its fonts, Geist and Geist Mono (SIL OFL 1.1), from `../ursa-design`
  into `dist/` and `dist/fonts/`, so the page loads nothing from other
  hosts; the console's monospace is Geist Mono too. `Terminal.svelte` waits for Geist Mono
  (regular, bold, italic and its box-drawing subset) before xterm.js
  measures its cell, and `index.html` preloads those files. Geist Mono has
  its own box-drawing characters, on the same advance as every other glyph,
  whose vertical stroke spans 1.31em: a table's lines join in xterm's cell
  (a line height of 1), with no font of their own.
- `cloudflare.config.ts`: the Worker (name `ursa-shell`, the `ursa-graph` bucket
  as `DATA`, on `workers.dev` for now). `wrangler.config.ts` is the setting for
  the asset bundler `cf build` uses internally; deploys use `cf` only.

**Why the engine is in R2:** Workers static assets are limited to 25 MiB a file,
and the engine is about 31 MB. It is stored brotli-compressed (about 5 MB) under
its content hash, `engine/<hash>.wasm.br`, and the Worker sends it as is with
`Content-Encoding: br`. `dist/engine/engine.json` names the build the page loads,
so a deploy switches engines atomically and old builds stay valid for open tabs.

## Build and deploy

Needs bun, the `wasm32-unknown-unknown` target and `wasm-bindgen-cli` 0.2.126
(see `ursa-wasm/README.md`), and `CLOUDFLARE_API_TOKEN` / `CLOUDFLARE_ACCOUNT_ID`
for the account.

```sh
bun install
bun run engine          # build ursa-wasm into .engine/ (a few minutes: fat LTO)
bun run upload:engine   # put engine/<hash>.wasm.br in the bucket
bun run upload:data     # stage the sample datasets (CSV + Parquet) and upload them
bun run build           # assemble dist/
bun run release <dir> <version>   # put the latest release's dist/, built from its tag, in dist/release/
bun run deploy          # package dist/ (cf-wrangler build) and deploy it (cf deploy --prebuilt)
```

`bun run deploy` stops if `dist/release/` is not there, as shell.ursagraph.dev
would have no page.

Upload the engine before deploying the page that names it. The datasets only
need uploading when they change.

**Two sites, one Worker.** https://shell.ursagraph.dev is the latest release's
shell, so what people try is what they can install. https://console.ursagraph.dev
is the hosted Console, from main. The Worker picks by the host asked for: on
shell.ursagraph.dev every static asset comes from `dist/release/`, the release's
own `dist/`, and on any other host from `dist/`. So main's shell can still be
opened, at https://ursa-shell.cl-dixon.workers.dev. The bucket is shared: each
engine is under its own content hash, but the datasets are one set, so a
dataset's file must keep working with the latest release's examples.

**From GitHub Actions.** `.github/workflows/shell-deploy.yml` runs when a release
is made (`release-cli.yml` starts it), after the "Ursa Shell e2e" workflow passes
on a push to main, or by hand from the Actions tab, with an option to upload the
datasets. It builds the latest release from its tag (once: the result is cached)
and main at a commit whose e2e is green, uploads both engines, puts the
release's page in `dist/release/` (`scripts/release.ts`), deploys the Worker with
`cf`, and runs the release's e2e suite against the live shell and main's against
the live Console. `.github/workflows/shell-preview.yml`: each pull
request that changes the shell is uploaded as a preview version of the Worker
(`cf workers versions create --preview-alias pr-<number>`), not deployed, at
`https://pr-<number>-ursa-shell.cl-dixon.workers.dev`, updated on each push
and linked in a comment on the PR. Both build with
`.github/actions/shell-build` and need the secrets `CLOUDFLARE_API_TOKEN`
(Workers Scripts: Edit, Workers R2 Storage: Edit) and `CLOUDFLARE_ACCOUNT_ID`.
Pull requests from forks get no preview.

**The version it names.** The banner and `.version` name the engine's own
version: a release (`0.17.0`) on shell.ursagraph.dev, a development one
(`0.18.0-dev`) on a build of main.

## Local

`bun run dev` (`cf-wrangler dev`) serves main's build and simulates the bucket under
`.wrangler/state`; seed it with `--local`. (With `--host shell.ursagraph.dev` in
place of `localhost`, it answers as that site does, from `dist/release/`.)

```sh
bun run engine && bun run upload:engine -- --local && bun run upload:data -- --local
bun run dev
```

Or without Cloudflare: `bun run preview` serves `dist/`, `.data/` (with byte
ranges) and the engine from `.engine/` as the Worker does, at
http://localhost:8788.

## Test

`tests/e2e.ts` drives the page in headless Chromium against a running site
(`bun run preview`, `bun run dev` or a deploy): every example in the menu (each
checked for errors, its tables and its dataset's views), `?example=`, `?dataset=`,
`.example` and `.dataset`, every use case by its link (each query run and its
whole answer, downloaded as CSV, held against `usecases/<slug>/expected/`; a
link to one query, `all` and `list`; a phone; its sample's ranges), SQL typed
at the prompt (one line, several, an error), every dot-command, a long table,
downloads in each format, Upload (with awkward file names), a shared link
replayed in a fresh page (answered y and N, and a crafted one with escape
sequences and `.export`), Reset, the dark-only theme and history; the Graph view
(`.graph` on a result, a query and a property graph, its errors, pixels drawn
on the shell's dark ground; `SIZE BY` and `COLOR BY` from an algorithm, a vertex column and
`NODES (…)`, each of their errors, at least two palette colours read back in
the dark ground with no inversion, the legend's
text, and the status from Enter to Done, within a second for rmat; click to
expand (a double-click, Shift, Enter and a double tap each running `.expand`,
its echo and `.graph echo off`, the new nodes drawn and picked, `+N` in the
header and the tooltip, the busy rings of queued commands, `.undo` restoring
the frame's pixels and `.redo` the settled places, `.hide` and `.show` drawn,
ten double-clicks on rmat with a median click-to-frame time within 250 ms, and a shared link replaying the
exploration to the same counts; the coarse levels on rmat, #497: the status counting each level's groups, coarsest first, every level of the hierarchy reaching the page, and their frames at most 100 ms apart at the p95 before the graph itself is drawn; `GROUP BY`, #499: karate by club as two discs and one edge, their labels the counts SQL's `GROUP BY` gives, the frame read back (each disc its share of the canvas), a double-click running `.expand group:0` with every member inside its disc and the disc the size it was, `.undo` restoring the closed frame to the pixel count, both groups open with every tie drawn, `.collapse`, a click and Enter on a group, the refusal of `SIZE BY`, `GROUP BY louvain` and a query in parentheses, and on rmat the communities drawn within 2 s of the engine's answer, a disc for each, and the largest opened with its members in its disc; the aggregated view on rmat, #498: at most 20,000 discs and 100,000 merged edges at the fitted zoom, the status saying `aggregated: G groups of N nodes`, the groups holding every node and labelled with their counts, a cut within 60 ms in the worker, a click on a group selecting its nodes, `a` and `.graph detail on|off`, and zooming in reaching the graph's own nodes; the frame budget on rmat, in full detail, #495: the worker's order of the million edges in the view, a wheel zoom drawn in frames at most 100 ms apart at the p95, each a prefix of the edges, and a frame with everything at rest; refinement at rest, #496: that frame drawn in slices with the status saying `refining…` and no task of the page over 50 ms, a click at rest drawing no slices, and a zoom begun under the slices stopping them); a node's tooltip on hover, a click selecting it and the status naming it, Shift+click, a click on empty space and Esc clearing the selection, typing while it shows, Esc and the close
button, the terminal refitting beside it and under it on a phone, a pinch, a
one-finger drag, a tap and a double tap from Chromium's touch input with each
node's place read back, the Graph button, and `ursa-viz` not downloaded until `.graph`); the keyboard and
phone checks: Tab out of the terminal, the menu's keys, the focus after a
click, no mid-word wraps and a one-row bar at 320px, a 16px input, and the grey
text's contrast; and the security headers, cross-origin isolation (its headers
on every kind of response, a dataset's ranges included, and
`crossOriginIsolated` on the page and in both workers), 404s for malformed and traversing
paths, and no Content Security Policy violation in the console.

```sh
bun run preview                               # in one terminal
bun run test:e2e                              # in another; or: bun tests/e2e.ts <url> [screenshot dir]
```

It needs Playwright and Chromium (`bun add --no-save playwright && bunx playwright install chromium`).

Over `ursa serve`'s socket in place of the worker:

```sh
cargo build --release -p ursa-cli --features serve
bun scripts/e2e-serve.ts 8901                 # [port] [ursa binary]; URSA_BIN= also names it
```

It starts `ursa serve .data --port PORT --no-open --assets dist`, reads the token from
the link it prints, and runs the suite with `URSA_SERVE_TOKEN` set: every
browser context gets the token's cookie, and the suite skips (printing `skip`)
the 6 checks of what only the browser demo has: the engine's crash (a
WebAssembly trap) and recovery, the wasm instances' memory, the cross-origin
isolation headers of the wasm engine's files, and its worker. Those 6 are
listed in the suite (`SOCKET_SKIPS`), and its last check fails a socket run
that skipped any other, or a worker run that skipped any at all. At the end it
stops the server with Ctrl+C (SIGINT) and fails if it does not stop
gracefully.

CI runs it over both transports, so the browser demo and `ursa serve` stay one
product: `.github/workflows/shell-e2e.yml` has a leg per transport, the
"Ursa Shell (browser e2e)" job (the worker, as deployed) and "Ursa Shell
(browser e2e over ursa serve)" (the socket). They run on pull requests and
pushes to `main` that touch `web/`, the crates built into the page
(`ursa-wasm`, `ursa-shell`, `ursa-viz` and the engine crates under them),
`ursa-server` or `ursa-cli/src/serve.rs`, the Cargo files, the use cases'
SQL, samples and answers, or the datasets' inputs; they can also be started by hand (Run workflow). The worker leg does
what is above, with no Cloudflare credentials:
`bun run engine`, `bun run build`, `bun run upload:data -- --dry` (which only
stages `.data/`), then `bun scripts/preview.ts` and the suite against it, with
Playwright pinned in the workflow (`PLAYWRIGHT_VERSION`) and its own Chromium.
Cargo's dependencies are cached; so are `.engine/`, keyed by the engine's
sources, and `.data/`, keyed by the bundled CSVs, `gen.py` and
`upload-data.ts` (a miss builds the native `ursa` in release, several
minutes). The socket leg restores the same `.engine/` and `.data/`, builds
the page the same way, builds `ursa-cli --features serve` (a debug build: with
the dependencies cached it takes a couple of minutes, where a release build
takes about 25, for a suite about a minute slower), and runs
`bun scripts/e2e-serve.ts` with it. Each leg keeps its own
cargo cache. A failed run uploads the screenshots and the server's and suite's
logs as the `shell-e2e` artifact (the worker) or `shell-e2e-serve` (the
socket).

The console's own test, `tests/console.ts`, starts `ursa serve` itself
(it stops and restarts it), with `dist-console` and `dist`:

```sh
bun run build && cargo build --release -p ursa-cli --features serve
bun run test:console -- 8981                  # [port] [ursa binary] [screenshot dir]
```

It opens the link `ursa serve` prints and checks that the console connects
to the shared session and names the engine and the session's root; the six
panels with their labels and mount points, in both themes; the skip links,
F6, the focus order and rings, the splitters' keys and drag, folding, the
side columns' buttons, and the layout kept across a reload; a phone's
drawers with no sideways scroll; Cancel stopping a long query, with the
session going on; the page saying the server stopped, then that it was
restarted with a new link, and reconnecting once the link is opened; the
shell still at `/`; and no page error or Content Security Policy violation.
`tests/console-results.ts`, which it runs, checks the result tabs: DDL's
notices, typed columns with their roles (`pagerank(karate)`), the tabs'
keys, 100,000 rows paged and scrolled to the last, a sort of the loaded
rows, copying, the Graph view of karate with a double-click's `.expand`
reaching the commands sink, the Plan, a CSV export, and a result that has
gone offering Run again. With a screenshot dir it saves `results-*.png`.

`tests/console-panels.ts` (`bun run test:console-panels -- 9061`, the same
arguments) tests the Catalog and Sources panels over `ursa serve` with a
root of its own in a temp directory (reached through a symbolic link): a
CREATE TABLE showing on this page and a second one without a reload, what
was open and the scroll kept across a refetch, kinds and types, the tree's
ARIA attributes and keys, the filter, a table's query and a graph's
`.graph` going to the editor (and running with no editor); browsing into
folders and back up, formats and sizes, a Parquet file's query running,
attaching a `.ursa` file and seeing its views and graph, a bucket that
cannot be reached showing its error in the panel, buckets kept across a
reload, and the panel without the `sources` capability. With a screenshot
dir it saves `panels-light.png` and `panels-dark.png`.

`tests/console-editor.ts` (`bun run test:console-editor -- 8982`, the same
arguments) tests the SQL editor the same way: its colour spans are
`highlight`'s and each kind looks as the shell's terminal draws it, in both
themes; completing a table's name, Tab, and Ctrl+Enter running it; the
statement at the cursor, the selection, and Shift+Ctrl+Enter stopping at the
first error; errors at their statement with the engine's hint; a
dot-command through `feed`; the running mark and Cancel; Esc then Tab
leaving the editor; `insert()`; and the text kept across a reload. With a
screenshot dir it saves `editor-*.png`.

`tests/console-all.ts` runs these four (with `tests/console-history.ts`,
`tests/console-inspector.ts` and `tests/console-paired.ts`, below) in turn, each a process of its own
with its own `ursa serve` (the first on PORT, the next on PORT + 1, ...),
then prints a summary of each suite's checks and every failed one, and exits
1 if any check failed or any suite stopped early:

```sh
bun run test:console-all -- 9100 ../target/debug/ursa e2e-out   # [port] [ursa binary] [out dir]
bun run test:console-all -- 9100 "" "" --only panels             # or --skip editor
```

With an out dir, each suite's screenshots and output go to
`OUT/<suite>/` (`console`, `editor`, `panels`, `history`, `inspector`, `paired`). Each runs in a process
group of its own, killed once it exits, so a suite that throws cannot leave
its server running. CI runs it as a third leg of `shell-e2e.yml`, "Ursa
Console (browser e2e over ursa serve)", built exactly as the socket leg is
(the same `.engine/`, `.data/` and cargo caches, `bun run build` and a debug
`ursa-cli --features serve`), and uploads `e2e-out/`, the console's
screenshots in light and dark and the logs, as the `console-e2e` artifact
on every run, passed or failed.

`tests/console-history.ts` (`bun run test:console-history -- 9121`, the
same arguments) tests the History panel over `ursa serve` with a root of its
own: two queries and a double-click's `.expand` listed and attributed to
the console, the step under its drawing under its query; a second page on
the shared session seeing them live, and its own query showing on the
first; a page opened later reading them with `history`; an agent's query
marked as the agent's; choosing an entry re-opening its tab, or offering
Run again once it is closed; the keyboard; and Copy as SQL giving a script
that, run line by line in a session of its own as a share link runs, draws
the same graph. With a screenshot dir it saves `history-light-1440x900.png`,
`history-dark-1440x900.png` and History's column in each theme.

`tests/console-inspector.ts` (`bun run test:console-inspector -- 9131`, the
same arguments) tests the Inspector panel: its empty state; a node selected
in a Graph view shown in the panel (docked, none floating over the view)
with its row, degree and buttons; `i` into it and Esc back; an edge with its
ends and row; expand from the panel listed in History, from the inspector,
and growing the graph; a table row picked by the pointer and the keyboard
shown whole, one field a line, a long value wrapped in full, NULL as NULL;
the polite announcements; and the fallback to the other selection, then the
empty state. It waits for conditions, never a fixed time. With a screenshot
dir it saves `inspector-node-{light,dark}-1440x900.png` and
`inspector-row-{light,dark}-1440x900.png`.

`tests/console-paired.ts` (`bun run test:console-paired -- 9141`, the same
arguments) tests paired mode at the protocol, with no browser: a human
client opens a tab of Mr. Hi's circle and the scripted agent runs
`scripts/agent-demo.json`. It checks client ids and presence; that the agent
cannot explore the human's tab (`forbidden`), pause the agents or stop the
human; that the demo's note, finding (drafting, then new) and proposal are
in the Record; that nothing the agent does changes the human's tab; that a
preview replies with a delta and changes nothing, and applying it bumps the
tab's version as the human's step; and `cancel {client}`, `agent.pause` and
`agent.resume`. With an out dir it saves the agent's transcript,
`agent.log`. The console page's side of it (the agent's tab and presence on
screen) is a TODO in the suite, for when that UI lands.

### The scripted agent

`scripts/agent.ts` is a client of `ursa serve`'s shared session that says
hello as `{name: "Claude", kind: "agent"}` and runs a script of protocol
steps, logging each reply and the events it hears, one line each:

```sh
ursa serve .data                      # prints http://127.0.0.1:4280/console/?token=…
bun scripts/agent.ts "http://127.0.0.1:4280/console/?token=…"            # runs scripts/agent-demo.json
bun scripts/agent.ts 4280 my-script.json --step-ms 0 --token "$TOKEN"   # or URSA_TOKEN=
```

A client that is not a browser gets in as the page does, with two
differences: it sends the token as `?token=` in the socket's address
(`ws://127.0.0.1:PORT/session?token=…`) instead of in the page's cookie, and
it must send the page's `Origin` itself (`http://127.0.0.1:PORT`), as
`/session` refuses an upgrade without it. The link `ursa serve` prints has
the token; the agent reads it from there.

A script is `{name, about, steps}`. A step is one request, `{op, args}`,
with `say` (a line for the log), `pause` (ms after it; `--step-ms` by
default, 800), `save` (keep its result under a name, with `entry`, the id of
the Record entry it made) and `expect` (an error kind it should fail with).
In `args`, `"$name.path"` is a saved value: `"$found.selected"`, or
`"$who.clients[kind=human].graph"` for the tab the human shows.

The demo, "Bridges", needs the karate club's graph and a tab the human
shows. In the console, run

```sql
CREATE VIEW members AS SELECT * FROM 'karate_nodes.parquet';
CREATE VIEW ties AS SELECT * FROM 'karate_edges.parquet';
CREATE PROPERTY GRAPH karate VERTEX TABLES (members KEY (id)) EDGE TABLES (ties SOURCE KEY (src) REFERENCES members (id) DESTINATION KEY (dst) REFERENCES members (id));
SELECT * FROM hop(karate, seeds => [0], steps => 1, direction => 'both');
```

and draw the last result, then start the agent. It looks up who is here and
which tab the human shows, counts the ties that cross from Mr. Hi's side to
the Officer's, opens a tab of its own on the Officer's circle, expands 32
(which brings in 2), finds Mr. Hi's members there and keeps them as its
selection, checks betweenness, posts a note on the selection, drafts a
finding and makes it new ("Member 2 is the club's bridge"), and proposes
`.expand 2` in the human's tab, with a note on what the preview will show.

## Datasets

- The library's bundled sample graphs (`datasets/`), each as
  CSV and as Parquet. They are redistributed from NetworkX under its 3-clause BSD
  licence (see `datasets/LICENSES.md`).
- `rmat_1m_edges.parquet`: a seeded R-MAT graph with 1,000,000 edges over
  46,318 nodes, made by `benchmarks/sql_scale/gen.py`. Generated here, so it is
  ours to publish (CC0).

`manifest.json` lists every file with its size, source and licence.
