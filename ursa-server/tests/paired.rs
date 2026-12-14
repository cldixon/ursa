//! Paired mode on `ursa serve`'s WebSocket (`design/console.md` §4.8): a
//! human and an agent in one shared session, with client ids, presence,
//! graph tabs each client owns, cancel by client, and pause.

mod common;

use std::time::{Duration, Instant};

use common::{call, next_message, receive, send, Server, Socket};
use serde_json::{json, Value};

/// A statement that runs until it is cancelled: a sum over 10^11 rows.
const FOREVER: &str = "SELECT sum(value) AS s FROM range(0, 100000000000);";

const EDGES: &str = "SELECT * FROM (VALUES (1, 2), (2, 3), (3, 1), (3, 4)) AS t(src, dst)";

/// A connection to the shared session, saying hello as `name` of `kind`.
async fn join(server: &Server, name: &str, kind: &str) -> (Socket, Value) {
    let mut socket = server.connect().await;
    let args = json!({"protocol": 1, "session": "shared", "client": {"name": name, "kind": kind}});
    let (hello, _) = call(&mut socket, 0, "hello", args, &[]).await;
    assert_eq!(hello["ok"], true, "{hello}");
    (socket, hello["result"]["client"].clone())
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

fn ids(presence: &Value) -> Vec<String> {
    presence["clients"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn each_connection_is_a_client_with_presence() {
    let server = Server::start().await;
    let (mut you, me) = join(&server, "You", "human").await;
    assert_eq!(me["kind"], "human");
    let mine = me["id"].as_str().unwrap().to_string();
    let (claude, agent) = join(&server, "Claude", "agent").await;
    let theirs = agent["id"].as_str().unwrap().to_string();
    assert_ne!(mine, theirs);
    // The human hears the agent join...
    let presence = event(&mut you, "presence", |p| ids(p).len() == 2).await;
    assert_eq!(ids(&presence), [mine.clone(), theirs.clone()]);
    let (listed, _) = call(&mut you, 1, "clients", json!({}), &[]).await;
    assert_eq!(
        listed["result"]["clients"].as_array().unwrap().len(),
        2,
        "{listed}"
    );
    // ...and leave, when its connection closes.
    drop(claude);
    let presence = event(&mut you, "presence", |p| ids(p).len() == 1).await;
    assert_eq!(ids(&presence), [mine]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_explores_only_its_own_tabs() {
    let server = Server::start().await;
    let (mut you, _) = join(&server, "You", "human").await;
    let (mut claude, _) = join(&server, "Claude", "agent").await;
    call(&mut you, 1, "start", json!({}), &[]).await;
    let (opened, _) = call(
        &mut you,
        2,
        "graph.open",
        json!({"text": EDGES, "new": true}),
        &[],
    )
    .await;
    assert_eq!(opened["ok"], true, "{opened}");
    let tab = opened["result"]["graph"].clone();
    let (refused, _) = call(
        &mut claude,
        1,
        "graph.explore",
        json!({"graph": tab, "command": ".hide 1"}),
        &[],
    )
    .await;
    assert_eq!(refused["error"]["kind"], "forbidden", "{refused}");
    assert!(refused["error"]["message"]
        .as_str()
        .unwrap()
        .contains("proposal.post"));
    // Its own tab is its to change.
    let (own, _) = call(
        &mut claude,
        2,
        "graph.open",
        json!({"text": EDGES, "new": true}),
        &[],
    )
    .await;
    assert_eq!(own["ok"], true, "{own}");
    let (step, _) = call(
        &mut claude,
        3,
        "graph.explore",
        json!({"command": ".hide 1"}),
        &[],
    )
    .await;
    assert_eq!(step["ok"], true, "{step}");
    assert_eq!(step["result"]["graph"], own["result"]["graph"], "{step}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_step_is_heard_running_before_it_is_done() {
    let server = Server::start().await;
    let (mut you, _) = join(&server, "You", "human").await;
    let (mut claude, _) = join(&server, "Claude", "agent").await;
    send(
        &mut claude,
        1,
        "query",
        json!({"sql": "SELECT 41 + 1 AS answer"}),
        &[],
    )
    .await;
    let running = event(&mut you, "activity", |a| a["state"] == "running").await;
    let id = running["id"].clone();
    let done = event(&mut you, "activity", |a| a["state"] == "done").await;
    assert_eq!(done["id"], id, "{done}");
    let (reply, _) = receive(&mut claude).await;
    assert_eq!(reply["ok"], true, "{reply}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_human_stops_an_agents_request() {
    let server = Server::start().await;
    let (mut you, _) = join(&server, "You", "human").await;
    let (mut claude, agent) = join(&server, "Claude", "agent").await;
    send(
        &mut claude,
        1,
        "query",
        json!({"sql": FOREVER.trim_end_matches(";")}),
        &[],
    )
    .await;
    event(&mut you, "activity", |a| a["state"] == "running").await;
    let started = Instant::now();
    let (stopped, _) = call(&mut you, 1, "cancel", json!({"client": agent["id"]}), &[]).await;
    assert_eq!(stopped["result"]["stopped"], true, "{stopped}");
    let (reply, _) = receive(&mut claude).await;
    assert_eq!(reply["error"]["kind"], "cancelled", "{reply}");
    assert!(started.elapsed() < Duration::from_secs(10));
    // Its entry ends, cancelled, and it is no longer running.
    let done = event(&mut you, "activity", |a| a["state"] == "done").await;
    assert_eq!(done["error"], "cancelled", "{done}");
    let idle = event(&mut you, "presence", |p| {
        p["clients"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["id"] == agent["id"] && c["state"] == "idle")
    })
    .await;
    assert!(idle["clients"].is_array());
    // An agent may not stop another client.
    let (refused, _) = call(&mut claude, 2, "cancel", json!({"client": "c1"}), &[]).await;
    assert_eq!(refused["error"]["kind"], "forbidden", "{refused}");
}

#[tokio::test(flavor = "multi_thread")]
async fn pause_holds_an_agents_requests_until_resume() {
    let server = Server::start().await;
    let (mut you, _) = join(&server, "You", "human").await;
    let (mut claude, _) = join(&server, "Claude", "agent").await;
    let (paused, _) = call(&mut you, 1, "agent.pause", json!({}), &[]).await;
    assert_eq!(paused["ok"], true, "{paused}");
    send(
        &mut claude,
        1,
        "query",
        json!({"sql": "SELECT 1 AS one"}),
        &[],
    )
    .await;
    // Held: no reply yet, and the human's requests still run.
    let held = tokio::time::timeout(Duration::from_millis(500), receive(&mut claude)).await;
    assert!(held.is_err(), "an agent's request ran while paused");
    let (mine, _) = call(&mut you, 2, "query", json!({"sql": "SELECT 2 AS two"}), &[]).await;
    assert_eq!(mine["ok"], true, "{mine}");
    let (resumed, _) = call(&mut you, 3, "agent.resume", json!({}), &[]).await;
    assert_eq!(resumed["ok"], true, "{resumed}");
    let (reply, _) = receive(&mut claude).await;
    assert_eq!(reply["id"], 1);
    assert_eq!(reply["ok"], true, "{reply}");
}
