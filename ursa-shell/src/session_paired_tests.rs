//! Paired mode (`design/console.md` §4.8, URSA-89, URSA-97): a human and an
//! agent on one session, as `ursa serve` runs them: each request is its
//! client's ([`Session::set_client`]).

use super::*;

const EDGES: &str = "CREATE VIEW ties AS SELECT * FROM (VALUES (1, 2), (2, 3), (3, 1), (3, 4), (4, 5), (5, 6)) AS t(src, dst); \
                     CREATE PROPERTY GRAPH club EDGE TABLES (ties SOURCE KEY (src) DESTINATION KEY (dst))";

/// A shared session with a human (`c1`, "You") and an agent (`c2`,
/// "Claude") attached, and the graph `club` defined.
struct Pair {
    session: Session,
    you: Value,
    claude: Value,
}

impl Pair {
    async fn new() -> Pair {
        let mut session = Session::new(Options::default());
        let you = json!({"id": "c1", "name": "You", "kind": "human"});
        let claude = json!({"id": "c2", "name": "Claude", "kind": "agent"});
        session
            .handle("hello", json!({"protocol": 1, "client": you}), Vec::new())
            .await
            .unwrap();
        session.join(&claude);
        let mut pair = Pair {
            session,
            you,
            claude,
        };
        pair.you("query", json!({"sql": EDGES})).await.unwrap();
        let _ = pair.session.take_events().await;
        pair
    }

    async fn run(&mut self, who: Value, op: &str, args: Value) -> Result<Value, Error> {
        self.session.set_client(Some(who));
        self.session
            .handle(op, args, Vec::new())
            .await
            .map(|r| r.result)
    }

    async fn you(&mut self, op: &str, args: Value) -> Result<Value, Error> {
        self.run(self.you.clone(), op, args).await
    }

    async fn claude(&mut self, op: &str, args: Value) -> Result<Value, Error> {
        self.run(self.claude.clone(), op, args).await
    }

    /// The events since the last call, as the protocol's JSON.
    async fn events(&mut self) -> Vec<Value> {
        self.session
            .take_events()
            .await
            .iter()
            .map(Event::to_json)
            .collect()
    }

    async fn named(&mut self, name: &str) -> Vec<Value> {
        self.events()
            .await
            .into_iter()
            .filter(|e| e["event"] == name)
            .collect()
    }

    /// How many rows the human's query `sql` gives.
    async fn rows(&mut self, sql: &str) -> u64 {
        let r = self.you("query", json!({"sql": sql})).await.unwrap();
        r["rows"].as_u64().unwrap()
    }

    async fn shown(&mut self, graph: &str) -> (u64, u64) {
        let graphs = self.you("graphs", json!({})).await.unwrap();
        let g = graphs["graphs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["id"] == graph)
            .cloned()
            .unwrap();
        (g["nodes"].as_u64().unwrap(), g["edges"].as_u64().unwrap())
    }
}

fn forbidden(outcome: Result<Value, Error>) -> String {
    match outcome {
        Err(e) if e.kind == "forbidden" => e.message,
        other => panic!("expected forbidden, got {other:?}"),
    }
}

#[tokio::test]
async fn clients_have_ids_and_presence() {
    let mut session = Session::new(Options::default());
    let hello = session
        .handle(
            "hello",
            json!({"protocol": 1, "client": {"name": "You", "kind": "human"}}),
            Vec::new(),
        )
        .await
        .unwrap();
    // A host that gave no id: the session gives one.
    assert_eq!(
        hello.result["client"],
        json!({"id": "c1", "name": "You", "kind": "human"})
    );
    let joined = session.join(&json!({"name": "Claude", "kind": "agent"}));
    assert_eq!(joined["id"], "c2");
    let events: Vec<_> = session
        .take_events()
        .await
        .iter()
        .map(Event::to_json)
        .collect();
    let presence = events.iter().find(|e| e["event"] == "presence").unwrap();
    let clients = presence["clients"].as_array().unwrap();
    assert_eq!(clients.len(), 2);
    assert_eq!(clients[1]["kind"], "agent");
    assert_eq!(clients[1]["state"], "idle");
    assert_eq!(clients[1]["waiting"], 0);

    session.leave("c2");
    let events: Vec<_> = session
        .take_events()
        .await
        .iter()
        .map(Event::to_json)
        .collect();
    let presence = events.iter().find(|e| e["event"] == "presence").unwrap();
    assert_eq!(presence["clients"].as_array().unwrap().len(), 1);
    let listed = session
        .handle("clients", json!({}), Vec::new())
        .await
        .unwrap();
    assert_eq!(listed.result["clients"][0]["id"], "c1");
}

#[tokio::test]
async fn a_step_is_sent_as_running_when_it_starts() {
    let mut pair = Pair::new().await;
    // A host's notify hears it at once, before the request's other events.
    let heard = Rc::new(RefCell::new(Vec::new()));
    let into = Rc::clone(&heard);
    pair.session
        .set_notify(Box::new(move |e| into.borrow_mut().push(e.to_json())));
    pair.claude("query", json!({"sql": "SELECT * FROM pagerank(club)"}))
        .await
        .unwrap();
    let heard = heard.borrow().clone();
    let running = heard.iter().find(|e| e["event"] == "activity").unwrap();
    assert_eq!(running["state"], "running");
    assert_eq!(running["client"]["id"], "c2");
    assert!(running.get("ms").is_none());
    // Someone else is attached, so who is doing what is said too.
    let presence = heard.iter().find(|e| e["event"] == "presence").unwrap();
    let claude = &presence["clients"][1];
    assert_eq!(claude["state"], "running");
    assert_eq!(claude["doing"], "SELECT * FROM pagerank(club)");
    assert!(claude["since"].is_u64());

    let after = pair.events().await;
    let done = after.iter().find(|e| e["event"] == "activity").unwrap();
    assert_eq!(
        (done["state"].as_str(), &done["id"]),
        (Some("done"), &running["id"])
    );
    let presence = after.iter().find(|e| e["event"] == "presence").unwrap();
    assert_eq!(presence["clients"][1]["state"], "idle");
}

#[tokio::test]
async fn graph_tabs_keep_their_own_drawings() {
    let mut pair = Pair::new().await;
    let a = pair
        .you("graph.open", json!({"text": "club", "new": true}))
        .await
        .unwrap();
    let b = pair
        .you("graph.open", json!({"text": "club", "new": true}))
        .await
        .unwrap();
    assert_eq!(
        (a["graph"].as_str(), b["graph"].as_str()),
        (Some("g1"), Some("g2"))
    );
    assert_eq!(a["owner"]["id"], "c1");
    let before = pair.shown("g2").await;

    // Hide a node in g1 only.
    let hidden = pair
        .you(
            "graph.explore",
            json!({"graph": "g1", "command": ".hide 1"}),
        )
        .await
        .unwrap();
    assert_eq!(
        (hidden["graph"].as_str(), hidden["version"].as_u64()),
        (Some("g1"), Some(2))
    );
    assert_eq!(pair.shown("g2").await, before);
    assert_ne!(pair.shown("g1").await, before);
    // Undo is the tab's own: g2 has nothing to undo.
    let undone = pair
        .you("graph.explore", json!({"graph": "g2", "command": ".undo"}))
        .await
        .unwrap();
    assert!(
        undone["out"].as_str().unwrap().contains("othing"),
        "{undone}"
    );
    assert_eq!(undone["version"], 1);

    // The `graph` event names the tab and its new version.
    pair.you("graph.explore", json!({"graph": "g1", "command": ".undo"}))
        .await
        .unwrap();
    let graph = pair.named("graph").await;
    assert_eq!(graph.last().unwrap()["graph"], "g1");
    assert_eq!(graph.last().unwrap()["version"], 3);

    // Sent as it is: no change, and no entry in the history.
    let entries = pair.you("history", json!({})).await.unwrap()["entries"]
        .as_array()
        .unwrap()
        .len();
    let as_is = pair
        .you("graph.open", json!({"graph": "g1"}))
        .await
        .unwrap();
    assert_eq!(as_is["version"], 3);
    let now = pair.you("history", json!({})).await.unwrap()["entries"]
        .as_array()
        .unwrap()
        .len();
    assert_eq!(now, entries);
}

#[tokio::test]
async fn without_new_a_tab_is_drawn_again_as_the_shell_does() {
    let mut pair = Pair::new().await;
    pair.you("graph.open", json!({"text": "club"}))
        .await
        .unwrap();
    let again = pair
        .you("graph.open", json!({"text": "club"}))
        .await
        .unwrap();
    assert_eq!(
        (again["graph"].as_str(), again["version"].as_u64()),
        (Some("g1"), Some(2))
    );
    let graphs = pair.you("graphs", json!({})).await.unwrap();
    assert_eq!(graphs["graphs"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn an_agent_changes_only_its_own_tabs() {
    let mut pair = Pair::new().await;
    pair.you("graph.open", json!({"text": "club", "new": true}))
        .await
        .unwrap();
    let message = forbidden(
        pair.claude(
            "graph.explore",
            json!({"graph": "g1", "command": ".hide 1"}),
        )
        .await,
    );
    assert!(message.contains("proposal.post"), "{message}");
    assert!(pair
        .claude("graph.open", json!({"graph": "g1", "text": "club"}))
        .await
        .is_err());
    assert!(pair
        .claude("graph.close", json!({"graph": "g1"}))
        .await
        .is_err());
    // Reading is anyone's.
    pair.claude("graph.notShown", json!({"graph": "g1"}))
        .await
        .unwrap();

    let own = pair
        .claude("graph.open", json!({"text": "club", "new": true}))
        .await
        .unwrap();
    assert_eq!(own["owner"]["kind"], "agent");
    pair.claude("graph.explore", json!({"command": ".hide 1"}))
        .await
        .unwrap();
    // And a human may change the agent's.
    pair.you("graph.explore", json!({"graph": "g2", "command": ".show"}))
        .await
        .unwrap();
}

#[tokio::test]
async fn focus_is_each_clients_own() {
    let mut pair = Pair::new().await;
    pair.you("graph.open", json!({"text": "club", "new": true}))
        .await
        .unwrap();
    pair.claude("graph.open", json!({"text": "club", "new": true}))
        .await
        .unwrap();
    // Each client's graph ops act on its own focused tab.
    let mine = pair
        .you("graph.explore", json!({"command": ".hide 1"}))
        .await
        .unwrap();
    assert_eq!(mine["graph"], "g1");
    let theirs = pair
        .claude("graph.explore", json!({"command": ".hide 2"}))
        .await
        .unwrap();
    assert_eq!(theirs["graph"], "g2");
    pair.you("graph.focus", json!({"graph": "g2"}))
        .await
        .unwrap();
    let presence = pair.named("presence").await;
    let you = &presence.last().unwrap()["clients"][0];
    assert_eq!(you["graph"], "g2");
}

#[tokio::test]
async fn nine_tabs_close_the_least_recently_used() {
    let mut pair = Pair::new().await;
    for _ in 0..GRAPH_LIMIT {
        pair.claude("graph.open", json!({"text": "club", "new": true}))
            .await
            .unwrap();
    }
    // The human looks at g1, so it stays; the agent is on g8.
    pair.you("graph.focus", json!({"graph": "g1"}))
        .await
        .unwrap();
    pair.claude("graph.open", json!({"text": "club", "new": true}))
        .await
        .unwrap();
    let graphs = pair.you("graphs", json!({})).await.unwrap();
    let ids: Vec<_> = graphs["graphs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(ids.len(), GRAPH_LIMIT);
    assert!(ids.contains(&"g1".to_string()));
    assert!(!ids.contains(&"g2".to_string()), "{ids:?}");
    assert!(ids.contains(&"g9".to_string()));
}

#[tokio::test]
async fn selections_are_per_client_and_queryable() {
    let mut pair = Pair::new().await;
    pair.you("graph.open", json!({"text": "club", "new": true}))
        .await
        .unwrap();
    pair.you("selection.set", json!({"nodes": [0, 1]}))
        .await
        .unwrap();
    let event = pair.named("selection").await.remove(0);
    assert_eq!(
        (event["client"]["id"].as_str(), event["graph"].as_str()),
        (Some("c1"), Some("g1"))
    );
    assert_eq!(event["nodes"], json!([0, 1]));
    assert!(pair
        .you("selection.set", json!({"nodes": [99]}))
        .await
        .is_err());

    // The agent's .find goes to its own selection, not the human's.
    pair.claude("graph.find", json!({"graph": "g1", "command": ".find 4"}))
        .await
        .unwrap();
    let event = pair.named("selection").await.remove(0);
    assert_eq!(event["client"]["id"], "c2");
    let all = pair
        .you("selections", json!({"graph": "g1"}))
        .await
        .unwrap();
    assert_eq!(all["selections"].as_array().unwrap().len(), 2);
    // By key too, for a client that draws nothing.
    assert_eq!(all["selections"][1]["keys"], json!(["4"]), "{all}");

    let rows = pair
        .claude(
            "query",
            json!({"sql": "SELECT client, graph, count(*) AS n FROM explorer.selection GROUP BY client, graph ORDER BY client"}),
        )
        .await
        .unwrap();
    assert_eq!(rows["rows"], 2);
    let keys = pair
        .claude(
            "feed",
            json!({"line": "SELECT id FROM explorer.selection WHERE client = 'c2';"}),
        )
        .await
        .unwrap();
    assert!(keys["out"].as_str().unwrap().contains('4'), "{keys}");
}

#[tokio::test]
async fn notes_and_findings_are_in_the_record() {
    let mut pair = Pair::new().await;
    pair.you("graph.open", json!({"text": "club", "new": true}))
        .await
        .unwrap();
    pair.you(
        "note.post",
        json!({"text": "Who bridges these?", "anchor": {"selection": {"graph": "g1", "nodes": [0]}}}),
    )
    .await
    .unwrap();
    let step = pair
        .claude("query", json!({"sql": "SELECT * FROM betweenness(club)"}))
        .await
        .unwrap();
    assert!(step["result"].is_string());
    let entries = pair.you("history", json!({})).await.unwrap()["entries"].clone();
    let step_id = entries.as_array().unwrap().last().unwrap()["id"].clone();
    let posted = pair
        .claude(
            "finding.post",
            json!({"claim": "Node 3 carries every path", "steps": [step_id], "graph": "g1"}),
        )
        .await
        .unwrap();
    let entries = pair.you("history", json!({})).await.unwrap()["entries"].clone();
    let ops: Vec<_> = entries
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["op"].as_str().unwrap())
        .collect();
    assert!(ops.ends_with(&["note", "query", "finding"]), "{ops:?}");
    let note = &entries[entries.as_array().unwrap().len() - 3];
    let selection = &note["note"]["anchor"]["selection"];
    assert_eq!(selection["graph"], "g1");
    assert_eq!(selection["keys"].as_array().unwrap().len(), 1, "{note}");

    let id = posted["id"].as_str().unwrap();
    // An agent may not keep its own finding; a human may.
    forbidden(
        pair.claude("finding.set", json!({"id": id, "state": "kept"}))
            .await,
    );
    // A human may not rewrite the agent's claim.
    forbidden(
        pair.you("finding.set", json!({"id": id, "claim": "no"}))
            .await,
    );
    let kept = pair
        .you("finding.set", json!({"id": id, "state": "kept"}))
        .await
        .unwrap();
    assert_eq!(kept["finding"]["kept_by"]["id"], "c1");
    assert_eq!(kept["finding"]["by"]["id"], "c2");
    let event = pair.named("finding").await.remove(0);
    assert_eq!(event["finding"]["state"], "kept");
    // The entry changed in place.
    let entries = pair.you("history", json!({})).await.unwrap()["entries"].clone();
    let finding = entries
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["op"] == "finding")
        .unwrap();
    assert_eq!(finding["finding"]["state"], "kept");
}

#[tokio::test]
async fn a_drafting_finding_becomes_new_by_its_author() {
    let mut pair = Pair::new().await;
    let posted = pair
        .claude("finding.post", json!({"state": "drafting"}))
        .await
        .unwrap();
    let id = posted["id"].as_str().unwrap();
    assert!(pair
        .claude("finding.set", json!({"id": id, "state": "new"}))
        .await
        .is_err());
    let done = pair
        .claude(
            "finding.set",
            json!({"id": id, "state": "new", "claim": "Three accounts"}),
        )
        .await
        .unwrap();
    assert_eq!(done["finding"]["state"], "new");
}

#[tokio::test]
async fn a_proposal_waits_for_the_human() {
    let mut pair = Pair::new().await;
    pair.you("graph.open", json!({"text": "club", "new": true}))
        .await
        .unwrap();
    pair.you("graph.explore", json!({"command": ".hide 6"}))
        .await
        .unwrap();
    let before = pair.shown("g1").await;

    forbidden(
        pair.you(
            "proposal.post",
            json!({"summary": "x", "command": ".show 6", "graph": "g1"}),
        )
        .await,
    );
    assert!(pair
        .claude(
            "proposal.post",
            json!({"summary": "x", "command": "SELECT 1", "graph": "g1"})
        )
        .await
        .is_err());
    let posted = pair
        .claude(
            "proposal.post",
            json!({"summary": "Show the last node", "command": ".show 6", "graph": "g1"}),
        )
        .await
        .unwrap();
    assert_eq!(posted["state"], "pending");
    let id = posted["id"].as_str().unwrap().to_string();
    // While it waits, the agent's presence says so.
    let presence = pair.named("presence").await;
    assert_eq!(presence.last().unwrap()["clients"][1]["state"], "waiting");

    // Only a human previews and applies.
    forbidden(pair.claude("proposal.preview", json!({"id": id})).await);
    forbidden(pair.claude("proposal.apply", json!({"id": id})).await);

    // A preview changes nothing.
    pair.session.set_client(Some(pair.you.clone()));
    let preview = pair
        .session
        .handle("proposal.preview", json!({"id": id}), Vec::new())
        .await
        .unwrap();
    assert_eq!(preview.result["nodes"], 1);
    assert_eq!(preview.parts[0].name, "delta");
    assert!(!preview.parts[0].bytes.is_empty());
    assert_eq!(preview.result["proposal"]["state"], "previewing");
    assert_eq!(pair.shown("g1").await, before);
    let graphs = pair.you("graphs", json!({})).await.unwrap();
    assert_eq!(graphs["graphs"][0]["version"], 2);

    // Applying runs it as the human's, crediting both.
    let applied = pair.you("proposal.apply", json!({"id": id})).await.unwrap();
    assert_eq!(applied["proposal"]["state"], "applied");
    assert_eq!(applied["version"], 3);
    assert_ne!(pair.shown("g1").await, before);
    let entries = pair.you("history", json!({})).await.unwrap()["entries"].clone();
    let step = entries
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|e| e["op"] == "graph.explore")
        .unwrap();
    assert_eq!(step["client"]["id"], "c1");
    assert_eq!(step["proposed"]["client"]["id"], "c2");
    assert_eq!(step["graph"], "g1");
    let proposal = entries
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["op"] == "proposal")
        .unwrap();
    assert_eq!(proposal["proposal"]["state"], "applied");
    // It cannot be applied twice.
    assert!(pair.you("proposal.apply", json!({"id": id})).await.is_err());
}

#[tokio::test]
async fn a_proposal_goes_stale_when_its_tab_moves_on() {
    let mut pair = Pair::new().await;
    pair.you("graph.open", json!({"text": "club", "new": true}))
        .await
        .unwrap();
    let id = pair
        .claude(
            "proposal.post",
            json!({"summary": "Hide 1", "command": ".hide 1", "graph": "g1"}),
        )
        .await
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let _ = pair.events().await;
    pair.you("graph.explore", json!({"command": ".hide 2"}))
        .await
        .unwrap();
    let stale = pair.named("proposal").await.remove(0);
    assert_eq!(stale["proposal"]["state"], "stale");
    let refused = pair
        .you("proposal.apply", json!({"id": id}))
        .await
        .unwrap_err();
    assert!(
        refused.message.contains("out of date"),
        "{}",
        refused.message
    );
    // Declined, then restored: still stale, as the tab moved on.
    pair.you("proposal.decline", json!({"id": id, "note": "not now"}))
        .await
        .unwrap();
    let restored = pair
        .you("proposal.restore", json!({"id": id}))
        .await
        .unwrap();
    assert_eq!(restored["proposal"]["state"], "stale");

    // One made for a version that has gone is stale from the start.
    let old = pair
        .claude(
            "proposal.post",
            json!({"summary": "x", "command": ".hide 3", "graph": "g1", "version": 1}),
        )
        .await
        .unwrap();
    assert_eq!(old["state"], "stale");
    // Closing the tab makes the rest stale.
    let fresh = pair
        .claude(
            "proposal.post",
            json!({"summary": "y", "command": ".hide 3", "graph": "g1"}),
        )
        .await
        .unwrap();
    let _ = pair.events().await;
    pair.you("graph.close", json!({"graph": "g1"}))
        .await
        .unwrap();
    let events = pair.named("proposal").await;
    assert!(events
        .iter()
        .any(|e| e["proposal"]["id"] == fresh["id"] && e["proposal"]["state"] == "stale"));
}

#[tokio::test]
async fn a_graph_proposal_opens_a_tab_for_the_human() {
    let mut pair = Pair::new().await;
    pair.claude("graph.open", json!({"text": "club", "new": true}))
        .await
        .unwrap();
    let id = pair
        .claude(
            "proposal.post",
            json!({"summary": "Draw it", "command": ".graph club", "graph": "g1"}),
        )
        .await
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    pair.session.set_client(Some(pair.you.clone()));
    let preview = pair
        .session
        .handle("proposal.preview", json!({"id": id}), Vec::new())
        .await
        .unwrap();
    assert_eq!(preview.parts[0].name, "graph");
    let applied = pair.you("proposal.apply", json!({"id": id})).await.unwrap();
    assert_eq!(applied["graph"], "g2");
    assert_eq!(applied["owner"]["id"], "c1");
}

#[tokio::test]
async fn only_a_human_pauses_the_agents() {
    let mut pair = Pair::new().await;
    forbidden(pair.claude("agent.pause", json!({})).await);
    pair.you("agent.pause", json!({})).await.unwrap();
    assert!(pair.session.agents_paused());
    let presence = pair.named("presence").await;
    assert_eq!(presence.last().unwrap()["clients"][1]["state"], "paused");
    pair.you("agent.resume", json!({})).await.unwrap();
    assert!(!pair.session.agents_paused());
}

#[tokio::test]
async fn the_shell_keeps_one_graph_as_before() {
    // The shell's page names no client and no tab.
    let mut shell = Session::new(Options::default());
    shell
        .handle(
            "hello",
            json!({"protocol": 1, "session": "new"}),
            Vec::new(),
        )
        .await
        .unwrap();
    shell
        .handle("query", json!({"sql": EDGES}), Vec::new())
        .await
        .unwrap();
    for _ in 0..3 {
        shell
            .handle("graph.open", json!({"text": "club"}), Vec::new())
            .await
            .unwrap();
    }
    let expanded = shell
        .handle("graph.explore", json!({"command": ".hide 1"}), Vec::new())
        .await
        .unwrap();
    assert_eq!(expanded.result["graph"], "g1");
    let graphs = shell.handle("graphs", json!({}), Vec::new()).await.unwrap();
    assert_eq!(graphs.result["graphs"].as_array().unwrap().len(), 1);
    shell
        .handle("graph.close", json!({}), Vec::new())
        .await
        .unwrap();
    let closed = shell
        .handle("graph.explore", json!({"command": ".undo"}), Vec::new())
        .await
        .unwrap();
    assert!(
        closed.result["err"].as_str().unwrap().contains("graph"),
        "{}",
        closed.result
    );
    // No other client: no presence after the first.
    let events = shell.take_events().await;
    assert!(events.iter().filter(|e| e.name == "presence").count() <= 1);
}

#[tokio::test]
async fn an_agent_without_focus_does_not_borrow_a_humans_tab() {
    let mut pair = Pair::new().await;
    let opened = pair
        .you("graph.open", json!({"text": "club", "new": true}))
        .await
        .unwrap();
    // Its replies say how big the drawing is, and which entry they made.
    assert!(opened["nodes"].as_u64().unwrap() > 0, "{opened}");
    assert!(opened["entry"].is_u64(), "{opened}");
    let before = pair.shown("g1").await;
    // The agent focused nothing: a step without `graph` is not on g1.
    let step = pair
        .claude("graph.explore", json!({"command": ".hide 1"}))
        .await;
    assert!(
        step.is_err() || step.as_ref().unwrap()["graph"] != "g1",
        "{step:?}"
    );
    assert_eq!(pair.shown("g1").await, before);
}

/// `explorer.nodes` and `explorer.edges` (URSA-29): what each tab shows, as
/// tables, kept up with its steps and selections.
#[tokio::test]
async fn the_open_graphs_are_tables() {
    let mut pair = Pair::new().await;
    // Not there before any graph is open: the session defines nothing.
    pair.events().await;
    assert!(pair
        .you("query", json!({"sql": "SELECT * FROM explorer.nodes"}))
        .await
        .is_err());

    pair.you("graph.open", json!({"text": "club", "new": true}))
        .await
        .unwrap();
    pair.events().await;
    const NODES: &str = "SELECT * FROM explorer.nodes WHERE graph = 'g1'";
    const EDGES: &str = "SELECT * FROM explorer.edges WHERE graph = 'g1'";
    assert_eq!(pair.shown("g1").await, (6, 6));
    assert_eq!(pair.rows(NODES).await, 6);
    assert_eq!(pair.rows(EDGES).await, 6);

    // A hide shows in both, as the tab counts it; and so does its undo.
    pair.you(
        "graph.explore",
        json!({"graph": "g1", "command": ".hide 3"}),
    )
    .await
    .unwrap();
    pair.events().await;
    assert_eq!(pair.shown("g1").await, (5, 3));
    assert_eq!(pair.rows(NODES).await, 5);
    assert_eq!(pair.rows(EDGES).await, 3);
    assert_eq!(
        pair.rows("SELECT * FROM explorer.nodes WHERE id = '3'")
            .await,
        0
    );
    pair.you("graph.explore", json!({"graph": "g1", "command": ".undo"}))
        .await
        .unwrap();
    pair.events().await;
    assert_eq!(pair.rows(NODES).await, 6);

    // Selected nodes, and a join with the graph's own table by key.
    pair.you("selection.set", json!({"nodes": [0, 1]}))
        .await
        .unwrap();
    pair.events().await;
    assert_eq!(
        pair.rows("SELECT * FROM explorer.nodes WHERE selected AND id IN ('1', '2')")
            .await,
        2
    );
    assert_eq!(
        pair.rows("SELECT * FROM explorer.nodes WHERE selected")
            .await,
        2
    );
    assert_eq!(
        pair.rows("SELECT t.src FROM ties t JOIN explorer.selection s ON t.src = s.id")
            .await,
        2
    );

    // Edges name their ends by key.
    assert_eq!(
        pair.rows("SELECT * FROM explorer.edges WHERE src = '5' AND dst = '6'")
            .await,
        1
    );

    // A closed tab leaves them; with none open they go.
    pair.you("graph.open", json!({"text": "club", "new": true}))
        .await
        .unwrap();
    pair.you("graph.close", json!({"graph": "g1"}))
        .await
        .unwrap();
    pair.events().await;
    assert_eq!(pair.rows(NODES).await, 0);
    assert_eq!(pair.rows("SELECT * FROM explorer.nodes").await, 6);
    pair.you("graph.close", json!({"graph": "g2"}))
        .await
        .unwrap();
    pair.events().await;
    assert!(pair
        .you("query", json!({"sql": "SELECT * FROM explorer.edges"}))
        .await
        .is_err());
}

#[tokio::test]
async fn an_agent_that_listens_shows_it() {
    let mut pair = Pair::new().await;
    pair.you("graph.open", json!({"text": "club", "new": true}))
        .await
        .unwrap();
    let _ = pair.events().await;
    let claude = |presence: &[Value]| presence.last().unwrap()["clients"][1].clone();
    pair.session.listening("c2", true);
    let seen = claude(&pair.named("presence").await);
    assert_eq!(seen["state"], "listening");
    assert_eq!(seen["listening"], true);
    // Said twice, it is no news.
    pair.session.listening("c2", true);
    assert!(pair.named("presence").await.is_empty());
    // A proposal that waits says more, and it still listens.
    pair.claude(
        "proposal.post",
        json!({"summary": "x", "command": ".hide 1", "graph": "g1"}),
    )
    .await
    .unwrap();
    let seen = claude(&pair.named("presence").await);
    assert_eq!(seen["state"], "waiting");
    assert_eq!(seen["listening"], true);
    pair.you("agent.pause", json!({})).await.unwrap();
    assert_eq!(claude(&pair.named("presence").await)["state"], "paused");
    pair.you("agent.resume", json!({})).await.unwrap();
    pair.session.listening("c2", false);
    let seen = claude(&pair.named("presence").await);
    assert_eq!(seen["listening"], false);
    // A human has no such field.
    let clients = pair.you("clients", json!({})).await.unwrap();
    assert!(clients["clients"][0].get("listening").is_none());
}

#[tokio::test]
async fn an_agent_takes_back_its_own_proposal() {
    let mut pair = Pair::new().await;
    pair.you("graph.open", json!({"text": "club", "new": true}))
        .await
        .unwrap();
    let propose = json!({"summary": "x", "command": ".hide 1", "graph": "g1"});
    let first = pair.claude("proposal.post", propose.clone()).await.unwrap()["id"].clone();
    let second = pair.claude("proposal.post", propose).await.unwrap()["id"].clone();
    forbidden(pair.you("proposal.withdraw", json!({"id": first})).await);
    let _ = pair.events().await;
    pair.claude("proposal.withdraw", json!({"id": first}))
        .await
        .unwrap();
    let events = pair.events().await;
    let event = events.iter().find(|e| e["event"] == "proposal").unwrap();
    assert_eq!(event["proposal"]["state"], "withdrawn");
    let presence = events.iter().rfind(|e| e["event"] == "presence").unwrap();
    assert_eq!(presence["clients"][1]["waiting"], 1);
    // It is over: not applied, restored, or taken back again.
    for op in ["proposal.apply", "proposal.preview", "proposal.restore"] {
        assert!(pair.you(op, json!({"id": first})).await.is_err(), "{op}");
    }
    assert!(pair
        .claude("proposal.withdraw", json!({"id": first}))
        .await
        .is_err());
    // Nor is one the human has decided on.
    pair.you("proposal.apply", json!({"id": second}))
        .await
        .unwrap();
    let refused = pair
        .claude("proposal.withdraw", json!({"id": second}))
        .await
        .unwrap_err();
    assert!(refused.message.contains("applied"), "{}", refused.message);
}

#[tokio::test]
async fn a_finding_cites_steps_there_are_and_moves_to_another_tab() {
    let mut pair = Pair::new().await;
    let tab = pair
        .claude("graph.open", json!({"text": "club", "new": true}))
        .await
        .unwrap();
    let note = pair
        .claude("note.post", json!({"text": "Looking"}))
        .await
        .unwrap()["id"]
        .clone();
    for wrong in [json!(999), json!(0), note] {
        let refused = pair
            .claude("finding.post", json!({"claim": "x", "steps": [wrong]}))
            .await
            .unwrap_err();
        assert!(
            refused.message.contains(&wrong.to_string()),
            "{}",
            refused.message
        );
    }
    let id = pair
        .claude(
            "finding.post",
            json!({"claim": "x", "steps": [tab["entry"]]}),
        )
        .await
        .unwrap()["id"]
        .clone();
    let set = pair
        .claude("finding.set", json!({"id": id, "graph": tab["graph"]}))
        .await
        .unwrap();
    assert_eq!(set["finding"]["graph"], tab["graph"]);
    assert_eq!(set["finding"]["steps"], json!([tab["entry"]]));
    assert!(pair
        .claude("finding.set", json!({"id": id, "graph": "g9"}))
        .await
        .is_err());
    forbidden(
        pair.you("finding.set", json!({"id": id, "graph": tab["graph"]}))
            .await,
    );
}
