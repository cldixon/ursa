//! An agent on `/mcp` (`design/console.md` §9): who may reach it, MCP's
//! handshake, and its tools on the shared session, as a human on a WebSocket
//! sees them.

mod common;

use std::time::{Duration, Instant};

use common::{call, next_message, Server, Socket};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const EDGES: &str = "SELECT * FROM (VALUES (1, 2), (2, 3), (3, 1), (3, 4)) AS t(src, dst)";
const FOREVER: &str = "SELECT sum(value) AS s FROM range(0, 100000000000)";

/// A request to `/mcp` with these headers beyond `Host`: the status, the
/// head, and the body.
async fn http(
    server: &Server,
    method: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> (u16, String, String) {
    let mut stream = begin(server, method, headers, body).await;
    let mut response = Vec::new();
    stream.read_to_end(&mut response).await.unwrap();
    let response = String::from_utf8(response).unwrap();
    let (head, body) = response.split_once("\r\n\r\n").unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (status, head.to_string(), body.to_string())
}

/// The same, sent and not read.
async fn begin(server: &Server, method: &str, headers: &[(&str, &str)], body: &str) -> TcpStream {
    let mut request = format!(
        "{method} /mcp HTTP/1.1\r\nConnection: close\r\nContent-Type: application/json\r\n\
         Accept: application/json, text/event-stream\r\nContent-Length: {}\r\n",
        body.len()
    );
    if !headers.iter().any(|(name, _)| *name == "Host") {
        request.push_str(&format!("Host: {}\r\n", server.host()));
    }
    for (name, value) in headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    let mut stream = TcpStream::connect(("127.0.0.1", server.port))
        .await
        .unwrap();
    let request = format!("{request}\r\n{body}");
    stream.write_all(request.as_bytes()).await.unwrap();
    stream
}

fn rpc(method: &str, params: Value) -> String {
    json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).to_string()
}

fn hello() -> String {
    rpc(
        "initialize",
        json!({"protocolVersion": "2025-11-25", "capabilities": {},
               "clientInfo": {"name": "claude-code", "title": "Claude Code", "version": "1"}}),
    )
}

/// An agent, connected.
struct Agent<'a> {
    server: &'a Server,
    bearer: String,
    session: String,
    initialized: Value,
}

impl<'a> Agent<'a> {
    async fn connect(server: &'a Server) -> Agent<'a> {
        let bearer = format!("Bearer {}", server.token);
        let (status, head, body) =
            http(server, "POST", &[("Authorization", &bearer)], &hello()).await;
        assert_eq!(status, 200, "{body}");
        let session = head
            .lines()
            .find_map(|l| l.strip_prefix("mcp-session-id: "))
            .expect(&head)
            .to_string();
        let initialized: Value = serde_json::from_str(&body).unwrap();
        Agent {
            server,
            bearer,
            session,
            initialized: initialized["result"].clone(),
        }
    }

    fn headers(&self) -> [(&str, &str); 3] {
        [
            ("Authorization", &self.bearer),
            ("Mcp-Session-Id", &self.session),
            ("MCP-Protocol-Version", "2025-11-25"),
        ]
    }

    async fn rpc(&self, method: &str, params: Value) -> Value {
        let (status, _, body) =
            http(self.server, "POST", &self.headers(), &rpc(method, params)).await;
        assert_eq!(status, 200, "{body}");
        serde_json::from_str(&body).unwrap()
    }

    /// Call a tool: its text, and whether it failed.
    async fn tool(&self, name: &str, args: Value) -> (String, bool) {
        let reply = self
            .rpc("tools/call", json!({"name": name, "arguments": args}))
            .await;
        let result = &reply["result"];
        let text = result["content"][0]["text"].as_str().expect("text");
        (text.to_string(), result["isError"].as_bool().unwrap())
    }

    /// Call a tool that works: what it answers.
    async fn ok(&self, name: &str, args: Value) -> Value {
        let (text, failed) = self.tool(name, args).await;
        assert!(!failed, "{name}: {text}");
        serde_json::from_str(&text).unwrap()
    }

    /// Call a tool that fails: why.
    async fn fails(&self, name: &str, args: Value) -> String {
        let (text, failed) = self.tool(name, args).await;
        assert!(failed, "{name}: {text}");
        text
    }
}

/// The human, on the Console's WebSocket.
async fn human(server: &Server) -> Socket {
    let mut socket = server.connect().await;
    let args = json!({"protocol": 1, "session": "shared",
                      "client": {"name": "You", "kind": "human"}});
    let (hello, _) = call(&mut socket, 0, "hello", args, &[]).await;
    assert_eq!(hello["ok"], true, "{hello}");
    socket
}

/// A request of the human's that works: its result.
async fn does(socket: &mut Socket, op: &str, args: Value) -> Value {
    let (reply, _) = call(socket, 9, op, args, &[]).await;
    assert_eq!(reply["ok"], true, "{op}: {reply}");
    reply["result"].clone()
}

/// Read messages until an event named `name` that `keep` accepts.
async fn event(socket: &mut Socket, name: &str, keep: impl Fn(&Value) -> bool) -> Value {
    let wait = async {
        loop {
            let message = next_message(socket).await;
            if message["event"] == name && keep(&message) {
                break message;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(20), wait)
        .await
        .unwrap_or_else(|_| panic!("no {name} event"))
}

fn agents(presence: &Value) -> usize {
    let clients = presence["clients"].as_array().unwrap();
    clients.iter().filter(|c| c["kind"] == "agent").count()
}

#[tokio::test(flavor = "multi_thread")]
async fn it_needs_the_token_as_a_bearer_and_no_other_page() {
    let server = Server::start().await;
    let bearer = format!("Bearer {}", server.token);
    let wrong = format!("Bearer {}", "A".repeat(server.token.len()));
    let cookie = server.cookie();
    // No token, a wrong one, and the cookie a browser would send by itself.
    for headers in [
        vec![],
        vec![("Authorization", wrong.as_str())],
        vec![("Authorization", server.token.as_str())],
        vec![("Cookie", cookie.as_str())],
    ] {
        for method in ["POST", "GET", "DELETE"] {
            let (status, head, _) = http(&server, method, &headers, &hello()).await;
            assert_eq!(status, 401, "{method} {headers:?}");
            assert!(head.contains("www-authenticate: Bearer"), "{head}");
        }
    }
    // Another site's page, even with the token; this server's own is let in.
    for (origin, expected) in [
        ("http://evil.example", 403),
        ("null", 403),
        ("http://127.0.0.1:1", 403),
        (server.origin().as_str(), 200),
    ] {
        let headers = [("Authorization", bearer.as_str()), ("Origin", origin)];
        let (status, _, _) = http(&server, "POST", &headers, &hello()).await;
        assert_eq!(status, expected, "{origin}");
    }
    // A name that rebinds to 127.0.0.1.
    let rebound = format!("evil.example:{}", server.port);
    let headers = [
        ("Authorization", bearer.as_str()),
        ("Host", rebound.as_str()),
    ];
    let (status, _, _) = http(&server, "POST", &headers, &hello()).await;
    assert_eq!(status, 403);
    // A preflight is granted nothing.
    let headers = [("Origin", "http://evil.example")];
    let (status, head, _) = http(&server, "OPTIONS", &headers, "").await;
    assert_ne!(status, 200);
    assert!(!head.contains("access-control-allow"), "{head}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_handshake_is_mcps() {
    let server = Server::start().await;
    let agent = Agent::connect(&server).await;
    let init = &agent.initialized;
    assert_eq!(init["protocolVersion"], "2025-11-25", "{init}");
    assert_eq!(init["serverInfo"]["name"], "ursa");
    assert!(init["capabilities"]["tools"].is_object());
    let told = init["instructions"].as_str().unwrap();
    assert!(told.contains("\"Claude Code\""), "{told}");
    assert!(told.contains(&server.dir.path().display().to_string()));
    let (status, _, body) = http(
        &server,
        "POST",
        &agent.headers(),
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
    )
    .await;
    assert_eq!((status, body.as_str()), (202, ""));
    assert_eq!(agent.rpc("ping", json!({})).await["result"], json!({}));
    let unknown = agent.rpc("resources/list", json!({})).await;
    assert_eq!(unknown["error"]["code"], -32601, "{unknown}");
    let tools = agent.rpc("tools/list", json!({})).await["result"]["tools"].clone();
    let names: Vec<&str> = tools
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "query",
            "catalog",
            "sources",
            "clients",
            "graphs",
            "selection",
            "graph_open",
            "graph_explore",
            "graph_find",
            "graph_close",
            "note",
            "finding",
            "propose",
            "withdraw",
            "title",
            "record",
            "wait_for_human"
        ]
    );
    for tool in tools.as_array().unwrap() {
        assert_eq!(tool["inputSchema"]["type"], "object", "{tool}");
        assert!(tool["description"].as_str().unwrap().len() > 20, "{tool}");
    }
    let unknown = agent.rpc("tools/call", json!({"name": "nope"})).await;
    assert_eq!(unknown["error"]["code"], -32602, "{unknown}");

    // Out of a session, of another's, of a revision it does not speak (what
    // a newer client tries first, and then goes back to initialize), and
    // not JSON.
    let bearer = ("Authorization", agent.bearer.as_str());
    let list = rpc("tools/list", json!({}));
    for (headers, body, expected) in [
        (vec![bearer], list.as_str(), 400),
        (vec![bearer, ("Mcp-Session-Id", "nope")], &list, 404),
        (
            vec![bearer, ("MCP-Protocol-Version", "2026-07-28")],
            &rpc("server/discover", json!({})),
            400,
        ),
        (vec![bearer], "{", 400),
        (vec![bearer], "[]", 400),
    ] {
        let (status, _, said) = http(&server, "POST", &headers, body).await;
        assert_eq!(status, expected, "{body}: {said}");
        let said: Value = serde_json::from_str(&said).unwrap();
        assert!(said["error"]["message"].is_string(), "{said}");
    }
    // A revision it does not speak, asked for in initialize: its newest.
    let old = rpc("initialize", json!({"protocolVersion": "2024-11-05"}));
    let (_, _, said) = http(&server, "POST", &[bearer], &old).await;
    let said: Value = serde_json::from_str(&said).unwrap();
    assert_eq!(said["result"]["protocolVersion"], "2025-11-25");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_query_is_a_summary_and_the_human_sees_it_run() {
    let server = Server::start().await;
    let mut you = human(&server).await;
    let agent = Agent::connect(&server).await;
    let said = agent
        .ok(
            "query",
            json!({"sql": "SELECT value AS n, 'x' AS t FROM range(0, 50) ORDER BY n"}),
        )
        .await;
    assert_eq!(said["rows"], 50, "{said}");
    assert_eq!(said["columns"][0]["name"], "n");
    assert_eq!(said["columns"][0]["type"], "Int64");
    assert_eq!(said["sample"].as_array().unwrap().len(), 20);
    assert_eq!(said["sample"][3], json!({"n": 3, "t": "x"}));
    assert_eq!(said["graph"], Value::Null);
    assert_eq!(said["left_out"], 30);
    // In the human's Record, as the agent's.
    let entry = event(&mut you, "activity", |a| a["state"] == "done").await;
    assert_eq!(entry["client"]["name"], "Claude Code", "{entry}");
    assert_eq!(entry["client"]["kind"], "agent");
    assert_eq!(entry["id"], said["entry"]);
    let whole = agent
        .ok(
            "query",
            json!({"sql": "SELECT value AS n FROM range(0, 50)", "rows": 60}),
        )
        .await;
    assert_eq!(whole["sample"].as_array().unwrap().len(), 50);
    assert!(whole.get("left_out").is_none(), "{whole}");
    // Two columns of one type are not edges for that alone.
    let said = agent
        .ok("query", json!({"sql": "SELECT 'a' AS code, 'b' AS city"}))
        .await;
    assert_eq!(said["graph"], Value::Null, "{said}");
    // A file of the root, and one that can be drawn.
    let said = agent
        .ok("query", json!({"sql": "SELECT src, dst FROM 'ties.csv'"}))
        .await;
    assert_eq!(said["graph"], "edges", "{said}");
    // No columns; no rows; wrong SQL; a wrong argument.
    let made = agent
        .ok(
            "query",
            json!({"sql": "CREATE VIEW ties AS SELECT * FROM 'ties.csv'"}),
        )
        .await;
    assert_eq!(made["ok"], true, "{made}");
    let none = agent
        .ok("query", json!({"sql": "SELECT * FROM ties WHERE src > 9"}))
        .await;
    assert_eq!(
        (&none["rows"], &none["sample"]),
        (&json!(0), &json!([])),
        "{none}"
    );
    let why = agent
        .fails("query", json!({"sql": "SELECT nope FROM ties"}))
        .await;
    assert!(why.starts_with("sql: ") && why.contains("nope"), "{why}");
    let why = agent.fails("query", json!({"query": "SELECT 1"})).await;
    assert!(why.contains("it takes sql"), "{why}");
    let catalog = agent.ok("catalog", json!({})).await;
    assert_eq!(catalog["tables"][0]["name"], "ties", "{catalog}");
    assert_eq!(catalog["tables"][0]["columns"]["src"], "Int64", "{catalog}");
    let sources = agent.ok("sources", json!({})).await;
    let files = sources["entries"].as_array().unwrap();
    assert!(files.iter().any(|f| f["name"] == "ties.csv"), "{sources}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_finding_and_a_proposal_reach_the_human_and_the_answers_come_back() {
    let server = Server::start().await;
    let mut you = human(&server).await;
    let agent = Agent::connect(&server).await;
    let why = agent
        .fails("propose", json!({"command": ".hide 1", "summary": "s"}))
        .await;
    assert!(why.contains("no human is looking"), "{why}");
    let tab = does(&mut you, "graph.open", json!({"text": EDGES, "new": true})).await;
    let tab = tab["graph"].clone();

    // Its own tab, and a step in it; not in the human's.
    let mine = agent
        .ok("graph_open", json!({"text": EDGES, "title": "Mine"}))
        .await;
    assert_ne!(mine["graph"], tab);
    assert_eq!(mine["nodes"], 4, "{mine}");
    let step = agent
        .ok("graph_explore", json!({"command": ".hide 1"}))
        .await;
    assert_eq!(
        (&step["graph"], &step["nodes"]),
        (&mine["graph"], &json!(3)),
        "{step}"
    );
    let why = agent
        .fails("graph_explore", json!({"command": ".hide 1", "graph": tab}))
        .await;
    assert!(why.starts_with("forbidden: "), "{why}");
    assert!(why.contains("use the propose tool"), "{why}");
    let why = agent
        .fails("graph_explore", json!({"command": ".hide 99"}))
        .await;
    assert!(!why.contains('\x1b') && why.contains("99"), "{why}");
    let found = agent.ok("graph_find", json!({"text": "4"})).await;
    assert_eq!(found["marked"], json!(["4"]), "{found}");
    assert_eq!(found["graph"], mine["graph"]);

    // A finding, drafted and then posted.
    let draft = agent
        .ok(
            "finding",
            json!({"state": "drafting", "graph": mine["graph"], "steps": [mine["entry"]]}),
        )
        .await;
    let posted = agent
        .ok(
            "finding",
            json!({"id": draft["id"], "state": "new", "claim": "4 hangs off 3"}),
        )
        .await;
    assert_eq!(posted["state"], "new", "{posted}");
    let entry = event(&mut you, "activity", |a| a["op"] == "finding").await;
    assert_eq!(entry["client"]["kind"], "agent", "{entry}");
    assert_eq!(entry["finding"]["steps"], json!([mine["entry"]]));
    let heard = event(&mut you, "finding", |_| true).await;
    assert_eq!(heard["finding"]["claim"], "4 hangs off 3", "{heard}");

    // A proposal for the tab the human is looking at.
    let proposal = agent
        .ok(
            "propose",
            json!({"command": ".hide 4", "summary": "Without 4"}),
        )
        .await;
    assert_eq!(
        (&proposal["graph"], &proposal["state"]),
        (&tab, &json!("pending")),
        "{proposal}"
    );
    let entry = event(&mut you, "activity", |a| a["op"] == "proposal").await;
    assert_eq!(entry["proposal"]["command"], ".hide 4", "{entry}");
    let nothing = agent.ok("wait_for_human", json!({"seconds": 0})).await;
    assert_eq!(nothing["heard"], json!([]), "{nothing}");

    // The human applies it, dismisses the finding, and asks about what they
    // selected.
    does(&mut you, "proposal.apply", json!({"id": proposal["id"]})).await;
    does(
        &mut you,
        "finding.set",
        json!({"id": draft["id"], "state": "dismissed", "note": "obvious"}),
    )
    .await;
    let nodes = json!([0, 1]);
    does(
        &mut you,
        "selection.set",
        json!({"graph": tab, "nodes": nodes}),
    )
    .await;
    does(
        &mut you,
        "note.post",
        json!({"text": "Why these?", "anchor": {"selection": {"graph": tab, "nodes": nodes}}}),
    )
    .await;
    let mut heard = Vec::new();
    while heard.len() < 3 {
        let more = agent.ok("wait_for_human", json!({"seconds": 10})).await;
        let more = more["heard"].as_array().unwrap().clone();
        assert!(!more.is_empty(), "{heard:?}");
        heard.extend(more);
    }
    assert_eq!(
        (&heard[0]["proposal"], &heard[0]["state"]),
        (&proposal["id"], &json!("applied"))
    );
    assert_eq!(heard[1]["state"], "dismissed");
    assert_eq!(heard[1]["note"], "obvious");
    assert_eq!(heard[2]["note"], "Why these?");
    assert_eq!(heard[2]["by"], "You");
    let picked = agent.ok("selection", json!({})).await;
    let keys = &picked["selections"][0]["nodes"];
    assert_eq!(keys.as_array().unwrap().len(), 2, "{picked}");
    assert_eq!(&heard[2]["about"]["selection"]["keys"], keys);
    assert!(heard[2]["about"]["selection"].get("nodes").is_none());

    // The agent answers on that selection.
    agent
        .ok(
            "note",
            json!({"text": "A triangle.", "about": {"selection": tab}}),
        )
        .await;
    let entry = event(&mut you, "activity", |a| {
        a["op"] == "note" && a["client"]["kind"] == "agent"
    })
    .await;
    assert_eq!(entry["note"]["anchor"]["selection"]["nodes"], nodes);
    let record = agent.ok("record", json!({"limit": 3})).await;
    let entries = record["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 3, "{record}");
    assert_eq!(entries[2]["summary"], "A triangle.");
    assert!(record["earlier"].as_u64().unwrap() > 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn waiting_ends_when_the_human_speaks() {
    let server = Server::start().await;
    let mut you = human(&server).await;
    let agent = Agent::connect(&server).await;
    let started = Instant::now();
    let (heard, ()) = tokio::join!(agent.ok("wait_for_human", json!({"seconds": 30})), async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        does(&mut you, "note.post", json!({"text": "Look at 3"})).await;
    });
    assert_eq!(heard["heard"][0]["note"], "Look at 3", "{heard}");
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_human_sees_that_it_listens() {
    let server = Server::start().await;
    let mut you = human(&server).await;
    let agent = Agent::connect(&server).await;
    let state = |p: &Value, state: &str| {
        let clients = p["clients"].as_array().unwrap();
        clients
            .iter()
            .any(|c| c["kind"] == "agent" && c["state"] == state)
    };
    // A look is no wait.
    agent.ok("wait_for_human", json!({"seconds": 0})).await;
    let clients = agent.ok("clients", json!({})).await;
    assert!(state(&clients, "idle"), "{clients}");
    // A wait that hears something: it listens until then.
    tokio::join!(agent.ok("wait_for_human", json!({"seconds": 30})), async {
        event(&mut you, "presence", |p| state(p, "listening")).await;
        does(&mut you, "note.post", json!({"text": "Look at 3"})).await;
    });
    let seen = does(&mut you, "clients", json!({})).await;
    assert!(state(&seen, "idle"), "{seen}");
    // One that hears nothing: still so, until its next call.
    agent.ok("wait_for_human", json!({"seconds": 1})).await;
    let seen = does(&mut you, "clients", json!({})).await;
    assert!(state(&seen, "listening"), "{seen}");
    agent.ok("query", json!({"sql": "SELECT 1 AS a"})).await;
    let seen = does(&mut you, "clients", json!({})).await;
    assert!(state(&seen, "idle"), "{seen}");
    // Paused, it may still listen; its connection closed, it does not.
    let wait = rpc(
        "tools/call",
        json!({"name": "wait_for_human", "arguments": {"seconds": 30}}),
    );
    let stream = begin(&server, "POST", &agent.headers(), &wait).await;
    event(&mut you, "presence", |p| state(p, "listening")).await;
    drop(stream);
    event(&mut you, "presence", |p| state(p, "idle")).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_proposal_is_for_the_humans_tab_whatever_they_look_at() {
    let server = Server::start().await;
    let mut you = human(&server).await;
    let agent = Agent::connect(&server).await;
    let tab = does(&mut you, "graph.open", json!({"text": EDGES, "new": true})).await;
    let mine = agent.ok("graph_open", json!({"text": EDGES})).await;
    // They opened the agent's tab, from a finding.
    does(&mut you, "graph.focus", json!({"graph": mine["graph"]})).await;
    let step = json!({"command": ".hide 4", "summary": "Without 4"});
    let said = agent.ok("propose", step.clone()).await;
    assert_eq!(said["graph"], tab["graph"], "{said}");
    let mut own = step.clone();
    own["graph"] = mine["graph"].clone();
    let why = agent.fails("propose", own).await;
    assert!(why.contains("graph_explore"), "{why}");
    assert!(why.contains(tab["graph"].as_str().unwrap()), "{why}");
    let back = agent.ok("withdraw", json!({"proposal": said["id"]})).await;
    assert_eq!(back["state"], "withdrawn", "{back}");
    // For a version that has gone, and with nothing to do on this one.
    let mut old = step.clone();
    old["version"] = json!(7);
    old["command"] = json!(".show 4");
    let said = agent.ok("propose", old).await;
    assert_eq!(said["state"], "stale", "{said}");
    assert!(
        said["why"].as_str().unwrap().contains("version 1"),
        "{said}"
    );
    // With two tabs of theirs, the one they look at, or else it asks.
    does(&mut you, "graph.open", json!({"text": EDGES, "new": true})).await;
    does(&mut you, "graph.focus", json!({"graph": mine["graph"]})).await;
    let why = agent.fails("propose", step).await;
    assert!(why.contains("name one with graph"), "{why}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_learns_the_title_and_what_it_reads_shows() {
    let server = Server::start().await;
    let mut you = human(&server).await;
    does(&mut you, "graph.open", json!({"text": EDGES, "new": true})).await;
    let question = json!({"title": "Who bridges \"these\"?"});
    does(&mut you, "title.set", question.clone()).await;
    // Paused or not, it is told as it joins.
    does(&mut you, "agent.pause", json!({})).await;
    let agent = Agent::connect(&server).await;
    does(&mut you, "agent.resume", json!({})).await;
    let told = agent.initialized["instructions"].as_str().unwrap();
    let title = r#"title, which the human wrote: "Who bridges \"these\"?""#;
    assert!(told.contains(title), "{told}");

    let read = |a: &Value| a["op"] == "read";
    let anchor = json!({"selection": {"graph": "g1", "nodes": [0, 1]}});
    let note = json!({"text": "Why these?", "anchor": anchor});
    let note = does(&mut you, "note.post", note).await;
    agent.ok("wait_for_human", json!({"seconds": 5})).await;
    let seen = event(&mut you, "activity", read).await;
    assert_eq!(seen["read"], json!({"notes": [note["id"]], "selection": 2}));
    // It is in the Record already: read once.
    let record = agent.ok("record", json!({})).await;
    assert_eq!(record["title"], question["title"], "{record}");
    assert_eq!(record["titled_by"], "You", "{record}");
    // It writes one too, and the human has it.
    let said = agent.ok("title", json!({"title": "The bridges"})).await;
    assert_eq!(said, json!({"title": "The bridges"}));
    let seen = event(&mut you, "title", |t| t["title"] == "The bridges").await;
    assert_eq!(seen["by"]["kind"], "agent", "{seen}");
    let entries = record["entries"].as_array().unwrap();
    assert!(!entries.iter().any(|e| e["op"] == "read"), "{record}");
    does(
        &mut you,
        "selection.set",
        json!({"graph": "g1", "nodes": [2]}),
    )
    .await;
    agent.ok("selection", json!({})).await;
    let seen = event(&mut you, "activity", read).await;
    assert_eq!(seen["read"], json!({"selection": 1}), "{seen}");

    // A finding with its key number.
    let step = agent.ok("query", json!({"sql": "SELECT 2 AS n"})).await;
    let figure = json!({"value": "2", "label": "of them", "nodes": [1, 2]});
    let finding = json!({"claim": "Two", "steps": [step["entry"]], "figure": figure});
    agent.ok("finding", finding).await;
    let posted = event(&mut you, "activity", |a| a["op"] == "finding").await;
    assert_eq!(posted["finding"]["figure"]["nodes"], json!(["1", "2"]));
    let why = agent
        .fails("finding", json!({"claim": "x", "figure": {"value": "2"}}))
        .await;
    assert!(why.contains("label"), "{why}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pause_holds_the_agent_and_a_long_one_is_told() {
    let server = Server::start().await;
    let mut you = human(&server).await;
    let agent = Agent::connect(&server).await;
    // Short: it runs once they are resumed.
    does(&mut you, "agent.pause", json!({})).await;
    let started = Instant::now();
    let (said, ()) = tokio::join!(agent.ok("query", json!({"sql": "SELECT 1 AS a"})), async {
        tokio::time::sleep(Duration::from_millis(700)).await;
        does(&mut you, "agent.resume", json!({})).await;
    });
    assert_eq!(said["rows"], 1);
    assert!(started.elapsed() >= Duration::from_millis(700));
    // Long: it is told, and the query never runs.
    does(&mut you, "agent.pause", json!({})).await;
    let why = agent.fails("query", json!({"sql": "SELECT 2 AS b"})).await;
    assert!(why.starts_with("paused: "), "{why}");
    let heard = agent.ok("wait_for_human", json!({"seconds": 0})).await;
    assert!(heard["paused"].is_string(), "{heard}");
    does(&mut you, "agent.resume", json!({})).await;
    let heard = agent.ok("wait_for_human", json!({"seconds": 10})).await;
    assert_eq!(heard["heard"], json!([{"resumed": true}]), "{heard}");
    let record = agent.ok("record", json!({})).await;
    let entries = record["entries"].as_array().unwrap();
    assert!(
        !entries.iter().any(|e| e["summary"] == "SELECT 2 AS b"),
        "{record}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_query_stops_for_the_human_a_cancel_and_a_closed_connection() {
    let server = Server::start().await;
    let mut you = human(&server).await;
    let agent = Agent::connect(&server).await;
    let running = |a: &Value| a["state"] == "running";
    let stopped = |a: &Value| a["state"] == "done" && a["error"] == "cancelled";
    let forever = json!({"sql": FOREVER});
    // The human stops it.
    let (why, ()) = tokio::join!(agent.fails("query", forever.clone()), async {
        let entry = event(&mut you, "activity", running).await;
        let said = does(&mut you, "cancel", json!({"client": entry["client"]["id"]})).await;
        assert_eq!(said["stopped"], true, "{said}");
    });
    assert!(why.starts_with("cancelled: "), "{why}");
    // notifications/cancelled, with the request's id.
    let (why, ()) = tokio::join!(agent.fails("query", forever.clone()), async {
        event(&mut you, "activity", running).await;
        let cancel = json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
                            "params": {"requestId": 1}});
        let (status, _, _) = http(&server, "POST", &agent.headers(), &cancel.to_string()).await;
        assert_eq!(status, 202);
    });
    assert!(why.starts_with("cancelled: "), "{why}");
    event(&mut you, "activity", stopped).await;
    // The connection closes.
    let call = rpc("tools/call", json!({"name": "query", "arguments": forever}));
    let stream = begin(&server, "POST", &agent.headers(), &call).await;
    event(&mut you, "activity", running).await;
    drop(stream);
    event(&mut you, "activity", stopped).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_is_here_while_its_stream_is_open_and_comes_back() {
    let server = Server::start().await;
    let mut you = human(&server).await;
    let agent = Agent::connect(&server).await;
    event(&mut you, "presence", |p| agents(p) == 1).await;
    let mut stream = begin(&server, "GET", &agent.headers(), "").await;
    let mut head = [0u8; 512];
    let n = stream.read(&mut head).await.unwrap();
    let head = String::from_utf8_lossy(&head[..n]).to_lowercase();
    assert!(head.contains("200 ok"), "{head}");
    assert!(head.contains("text/event-stream"), "{head}");
    let tab = agent.ok("graph_open", json!({"text": EDGES})).await;
    // It closes: the agent has gone, a few seconds after.
    drop(stream);
    event(&mut you, "presence", |p| agents(p) == 0).await;
    // Its next call brings it back, the same client: its tab is still its.
    let step = agent
        .ok(
            "graph_explore",
            json!({"command": ".hide 1", "graph": tab["graph"]}),
        )
        .await;
    assert_eq!(step["nodes"], 3, "{step}");
    // It says goodbye: gone at once, and its session with it.
    let (status, _, _) = http(&server, "DELETE", &agent.headers(), "").await;
    assert_eq!(status, 204);
    event(&mut you, "presence", |p| agents(p) == 0).await;
    let list = rpc("tools/list", json!({}));
    let (status, _, _) = http(&server, "POST", &agent.headers(), &list).await;
    assert_eq!(status, 404);
}

#[tokio::test(flavor = "multi_thread")]
async fn read_only_is_the_agents_too() {
    let server = Server::start_with(|_, config| config.read_only = true).await;
    let agent = Agent::connect(&server).await;
    let told = agent.initialized["instructions"].as_str().unwrap();
    assert!(told.contains("read-only"), "{told}");
    let why = agent
        .fails("query", json!({"sql": "COPY (SELECT 1 AS a) TO 'out.csv'"}))
        .await;
    assert!(why.contains("read-only"), "{why}");
    assert!(!server.dir.path().join("out.csv").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn it_stops_with_an_agent_attached() {
    let mut server = Server::start().await;
    let (stream, held);
    {
        let agent = Agent::connect(&server).await;
        stream = begin(&server, "GET", &agent.headers(), "").await;
        let wait = rpc(
            "tools/call",
            json!({"name": "wait_for_human", "arguments": {"seconds": 50}}),
        );
        held = begin(&server, "POST", &agent.headers(), &wait).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let started = Instant::now();
    server.stop();
    server.served.take().unwrap().await.unwrap().unwrap();
    // Well within the grace: nothing had to be given up on.
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "{:?}",
        started.elapsed()
    );
    drop((stream, held));
}
