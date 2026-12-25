//! Paired mode (`design/console.md` §4.8): a session's clients and who is
//! doing what, its graph tabs, each client's selection, and the notes,
//! findings and proposals in its Record, under the session's title.
//!
//! A human and an agent are clients of one session as equals, with one rule
//! that keeps the human in control of what they look at (the design's
//! principle 3): the agent draws in graph tabs of its own, and changes one of
//! the human's only through a proposal the human applies.
//!
//! **Graph tabs.** The shell has one open graph ([`Shell::explorer`]); the
//! session keeps several, each in a [`Slot`], and swaps the one a request is
//! about into the shell's place before it runs ([`Session::activate`]). So
//! the explore commands, `.find` and inspect run as they always have, on
//! whichever tab the request names.

use std::collections::HashSet;
use std::sync::Arc;

use arrow::array::{BooleanArray, RecordBatch, StringArray};
use arrow::datatypes::{DataType, Field, Schema};
use datafusion::catalog::MemorySchemaProvider;
use datafusion::datasource::MemTable;
use serde_json::{json, Map, Value};
use ursa_engine::graph::view;

use super::{Args, Error, Event, Part, PartKind, Reply, Session};

/// The views of the open graph tabs ([`Session::refresh_views`]).
const VIEWS: [&str; 3] = ["explorer.nodes", "explorer.edges", "explorer.selection"];

/// How many graph tabs a session keeps open.
pub const GRAPH_LIMIT: usize = 8;

/// The longest title a session is given (`title.set`), in characters.
const TITLE_MAX: usize = 200;

/// The capabilities paired mode adds to `hello`'s.
pub(super) const CAPABILITIES: &[&str] = &[
    "clients",
    "graphs",
    "selection",
    "record",
    "proposals",
    "pause",
    "title",
    "read",
];

/// A client attached to the session, and what it is doing.
#[derive(Debug, Clone)]
struct Presence {
    /// `{id, name, kind}`.
    client: Value,
    /// What it runs now, and since when (ms since the epoch).
    doing: Option<(String, u64)>,
    /// The graph tab it shows.
    graph: Option<String>,
    /// An agent that is waiting to hear from the human
    /// ([`Session::listening`]).
    listening: bool,
    /// What an agent has said it read ([`Session::read`]): the notes, by
    /// entry, and the selections it last looked at.
    read_notes: HashSet<u64>,
    read_selections: Vec<Value>,
}

/// One graph tab.
#[derive(Debug)]
struct Slot {
    id: String,
    /// The client that opened it: `{id, name, kind}`, or `null`.
    owner: Value,
    title: String,
    /// The kept result it draws, if it draws one.
    result: Option<String>,
    version: u64,
    /// The version its drawing began at: later ones are steps on it.
    drawn: u64,
    /// Its explore session, while it is not the shell's open graph.
    explorer: Option<view::Session>,
    /// When it was last used, by [`Paired::tick`].
    used: u64,
    /// Its drawing in the history, and what that shows.
    drawing: u64,
    shown: Option<(u64, u64)>,
    /// Each client's selection in it: `(client id, node slots)`.
    selections: Vec<(String, Vec<u32>)>,
}

/// A finding, and its entry in the history.
#[derive(Debug)]
struct Finding {
    value: Value,
    entry: u64,
}

/// A proposal, and its entry in the history.
#[derive(Debug)]
struct Proposal {
    value: Value,
    entry: u64,
}

/// The session's paired-mode state.
#[derive(Debug, Default)]
pub(super) struct Paired {
    clients: Vec<Presence>,
    next_client: u64,
    /// The session's title (the question it is about), and who wrote it.
    title: String,
    titled_by: Value,
    paused: bool,
    graphs: Vec<Slot>,
    /// The tab that is the shell's open graph now.
    active: Option<String>,
    next_graph: u64,
    tick: u64,
    findings: Vec<Finding>,
    proposals: Vec<Proposal>,
    /// The graph tabs a step changed since their open proposals were last
    /// checked against them ([`Session::recheck`]).
    moved: Vec<String>,
    /// Events to send after the request: `graph`, `selection`, `finding`,
    /// `proposal`.
    events: Vec<Event>,
    presence_dirty: bool,
    /// A client joined or left.
    membership_dirty: bool,
    graphs_dirty: bool,
    selections_dirty: bool,
    /// What the `explorer` views were last built from
    /// ([`Session::refresh_views`]); `None` before they are built.
    views: Option<Vec<(String, u64, usize, usize)>>,
}

impl Paired {
    /// What is kept across `start` (the shell's new session): the clients
    /// and the Record's findings and proposals; its graphs are gone.
    pub(super) fn restarted(mut self) -> Paired {
        let had = !self.graphs.is_empty();
        self.graphs.clear();
        self.moved.clear();
        self.active = None;
        for c in &mut self.clients {
            c.graph = None;
        }
        for p in &mut self.proposals {
            if is_open(&p.value) {
                p.value["state"] = json!("stale");
            }
        }
        self.graphs_dirty |= had;
        self.selections_dirty |= had;
        // The new session's context has no views yet.
        self.views = None;
        self
    }

    fn presence(&self, c: &Presence) -> Value {
        let id = c.client["id"].as_str().unwrap_or("");
        let agent = c.client["kind"] == "agent";
        let waiting = self
            .proposals
            .iter()
            .filter(|p| p.value["by"]["id"] == id && p.value["state"] == "pending")
            .count();
        let state = match (&c.doing, agent) {
            (Some(_), _) if !(agent && self.paused) => "running",
            _ if agent && self.paused => "paused",
            _ if waiting > 0 => "waiting",
            _ if c.listening => "listening",
            _ => "idle",
        };
        let mut p = json!({
            "id": id,
            "name": c.client["name"],
            "kind": c.client["kind"],
            "state": state,
        });
        if let Some((doing, since)) = &c.doing {
            p["doing"] = json!(doing);
            p["since"] = json!(since);
        }
        if let Some(graph) = &c.graph {
            p["graph"] = json!(graph);
        }
        if agent {
            p["waiting"] = json!(waiting);
            p["listening"] = json!(c.listening);
        }
        p
    }

    fn presences(&self) -> Value {
        json!({"clients": self.clients.iter().map(|c| self.presence(c)).collect::<Vec<_>>()})
    }

    fn client_mut(&mut self, id: &str) -> Option<&mut Presence> {
        self.clients.iter_mut().find(|c| c.client["id"] == id)
    }

    fn slot(&self, id: &str) -> Result<&Slot, Error> {
        self.graphs
            .iter()
            .find(|s| s.id == id)
            .ok_or_else(|| Error::not_found(format!("no graph tab {id}: it was closed")))
    }

    fn slot_mut(&mut self, id: &str) -> Result<&mut Slot, Error> {
        self.graphs
            .iter_mut()
            .find(|s| s.id == id)
            .ok_or_else(|| Error::not_found(format!("no graph tab {id}: it was closed")))
    }

    fn slot_json(&self, s: &Slot, shown: (usize, usize)) -> Value {
        json!({
            "id": s.id,
            "owner": s.owner,
            "title": s.title,
            "result": s.result,
            "nodes": shown.0,
            "edges": shown.1,
            "version": s.version,
        })
    }

    /// The open proposals on graph `graph`, which closed, are stale.
    fn stale(&mut self, graph: &str, history: &mut super::history::History) {
        self.moved.retain(|g| g != graph);
        for p in &mut self.proposals {
            if is_open(&p.value) && p.value["graph"] == graph {
                p.value["state"] = json!("stale");
                history.update(p.entry, "proposal", p.value.clone());
                self.events.push(Event {
                    name: "proposal",
                    fields: json!({"proposal": p.value}),
                });
                self.presence_dirty = true;
            }
        }
    }
}

/// Who is asking: the current client's id (empty for none) and kind.
struct Me {
    client: Value,
    id: String,
    agent: bool,
}

impl Session {
    fn me(&self) -> Me {
        let client = self.history.client().cloned().unwrap_or(Value::Null);
        Me {
            id: client["id"].as_str().unwrap_or("").to_string(),
            agent: client["kind"] == "agent",
            client,
        }
    }

    /// Fail with `forbidden` unless the current client is a human.
    fn human(&self, what: &str) -> Result<Me, Error> {
        let me = self.me();
        if me.agent {
            return Err(Error::forbidden(format!("only a human may {what}")));
        }
        Ok(me)
    }

    /// A client joins the session: `{id, name, kind}`, as its host named it
    /// (`ursa serve` gives each connection an id). One without an id is
    /// given one. Gives the client as the session names it.
    pub fn join(&mut self, client: &Value) -> Value {
        let Some(mut client) = super::history::clean_client(client) else {
            return Value::Null;
        };
        if client.get("id").is_none() {
            self.paired.next_client += 1;
            client["id"] = json!(format!("c{}", self.paired.next_client));
        }
        let id = client["id"].as_str().unwrap_or("").to_string();
        match self.paired.client_mut(&id) {
            Some(c) => c.client = client.clone(),
            None => self.paired.clients.push(Presence {
                client: client.clone(),
                doing: None,
                graph: None,
                listening: false,
                read_notes: HashSet::new(),
                read_selections: Vec::new(),
            }),
        }
        self.paired.membership_dirty = true;
        client
    }

    /// The client `id` has gone (its connection closed): its presence and
    /// its selections go with it.
    pub fn leave(&mut self, id: &str) {
        let before = self.paired.clients.len();
        self.paired.clients.retain(|c| c.client["id"] != id);
        self.paired.membership_dirty |= self.paired.clients.len() != before;
        for slot in &mut self.paired.graphs {
            let n = slot.selections.len();
            slot.selections.retain(|(c, _)| c != id);
            if slot.selections.len() != n {
                self.paired.selections_dirty = true;
            }
        }
    }

    /// The agent `id` waits to hear from the human, or no longer does: its
    /// host says so (`ursa serve`'s `wait_for_human`), as waiting is no
    /// request of the session's.
    pub fn listening(&mut self, id: &str, on: bool) {
        if let Some(c) = self.paired.client_mut(id) {
            if c.listening != on {
                c.listening = on;
                self.paired.presence_dirty = true;
            }
        }
    }

    /// Whether the agents' requests are held (`agent.pause`): a host holds
    /// an agent client's requests while it is.
    pub fn agents_paused(&self) -> bool {
        self.paired.paused
    }

    /// The current client started running `summary`, at `at`.
    pub(super) fn started(&mut self, summary: &str, at: u64) {
        let me = self.me();
        if let Some(c) = self.paired.client_mut(&me.id) {
            c.doing = Some((summary.chars().take(200).collect(), at));
            self.paired.presence_dirty = true;
        }
    }

    /// The current client's request ended.
    pub(super) fn ended(&mut self) {
        let me = self.me();
        if let Some(c) = self.paired.client_mut(&me.id) {
            if c.doing.take().is_some() {
                self.paired.presence_dirty = true;
            }
        }
    }

    /// The `presence` event to send now, if presence changed: always when a
    /// client joined or left, and otherwise only if another client is there
    /// to see it (a lone client has no use for its own).
    pub(super) fn take_presence(&mut self) -> Option<Event> {
        let joined = std::mem::take(&mut self.paired.membership_dirty);
        let changed = std::mem::take(&mut self.paired.presence_dirty);
        (joined || changed && self.paired.clients.len() > 1).then(|| Event {
            name: "presence",
            fields: self.paired.presences(),
        })
    }

    /// The paired-mode events the request caused: `graphs`, `graph`,
    /// `selection`, `finding`, `proposal`, then `presence`.
    pub(super) async fn take_paired_events(&mut self) -> Vec<Event> {
        self.recheck().await;
        let mut events = Vec::new();
        if std::mem::take(&mut self.paired.graphs_dirty) {
            events.push(Event {
                name: "graphs",
                fields: self.graphs_json(),
            });
        }
        events.append(&mut self.paired.events);
        self.refresh_views();
        events.extend(self.take_presence());
        events
    }

    /// Paired mode's operations, by name; `None` for any other.
    pub(super) async fn run_paired(
        &mut self,
        op: &str,
        args: &Value,
    ) -> Option<Result<Reply, Error>> {
        let a = Args(args);
        if op.starts_with("proposal.") {
            self.recheck().await;
        }
        let outcome = match op {
            "clients" => Ok(Reply::json(self.paired.presences())),
            "agent.pause" | "agent.resume" => self.human("pause or resume the agents").map(|_| {
                self.paired.paused = op == "agent.pause";
                self.paired.presence_dirty = true;
                Reply::json(json!({"paused": self.paired.paused}))
            }),
            "graphs" => Ok(Reply::json(self.graphs_json())),
            "graph.open" => self.graph_open(args).await,
            "graph.focus" => self.graph_focus(a.str_opt("graph")),
            "graph.close" => self.graph_close(args),
            "selection.set" => self.selection_set(args),
            "selections" => self.selections(args),
            "title" => Ok(Reply::json(self.title_json())),
            "title.set" => self.title_set(args),
            "read" => self.read_op(args),
            "note.post" => self.note_post(args),
            "finding.post" => self.finding_post(args),
            "finding.set" => self.finding_set(args),
            "proposal.post" => self.proposal_post(args).await,
            "proposal.preview" => self.proposal_preview(args).await,
            "proposal.apply" => self.proposal_apply(args).await,
            "proposal.decline" => self.proposal_decide(args, "declined").await,
            "proposal.restore" => self.proposal_decide(args, "restore").await,
            "proposal.withdraw" => self.proposal_withdraw(args),
            _ => return None,
        };
        Some(outcome)
    }

    // --- Graph tabs -----------------------------------------------------

    fn graphs_json(&self) -> Value {
        let graphs: Vec<Value> = self
            .paired
            .graphs
            .iter()
            .map(|s| self.paired.slot_json(s, self.shown_of(s)))
            .collect();
        json!({"graphs": graphs, "limit": GRAPH_LIMIT})
    }

    /// What graph tab `s` shows: nodes and edges.
    fn shown_of(&self, s: &Slot) -> (usize, usize) {
        self.explorer_of(&s.id).map_or((0, 0), |e| e.shown())
    }

    /// Graph tab `id`'s explore session, wherever it is now.
    fn explorer_of(&self, id: &str) -> Option<&view::Session> {
        if self.paired.active.as_deref() == Some(id) {
            return self.shell.explorer();
        }
        self.paired
            .graphs
            .iter()
            .find(|s| s.id == id)?
            .explorer
            .as_ref()
    }

    /// The graph tab a request is about: its `graph`, or the client's
    /// focused tab, or the one open now. `None` when there is none, and the
    /// shell's operations then say there is no open graph.
    pub(super) fn graph_of(&self, args: &Value) -> Result<Option<String>, Error> {
        if let Some(g) = args.get("graph").and_then(Value::as_str) {
            self.paired.slot(g)?;
            return Ok(Some(g.to_string()));
        }
        let me = self.me();
        let focused = self
            .paired
            .clients
            .iter()
            .find(|c| c.client["id"] == me.id.as_str())
            .and_then(|c| c.graph.clone())
            .filter(|g| self.paired.slot(g).is_ok());
        // The open tab, failing that: a human's to explore, but an agent's
        // only if it opened it (another agent's tab is not its focus).
        let active = self.paired.active.clone().filter(|g| {
            !me.agent
                || self
                    .paired
                    .slot(g)
                    .is_ok_and(|s| s.owner["id"] == me.id.as_str())
        });
        Ok(focused.or(active))
    }

    /// Put the shell's open graph back in its tab: no tab is open in the
    /// shell after it.
    fn park(&mut self) {
        let Some(active) = self.paired.active.take() else {
            return;
        };
        let explorer = self.shell.swap_explorer(None);
        let (drawing, shown) = self.history.drawing();
        if let Ok(slot) = self.paired.slot_mut(&active) {
            slot.explorer = explorer;
            slot.drawing = drawing;
            slot.shown = shown;
        }
        self.history.set_drawing(0, None);
    }

    /// Make graph tab `id` the shell's open graph.
    pub(super) fn activate(&mut self, id: &str) -> Result<(), Error> {
        self.paired.tick += 1;
        let tick = self.paired.tick;
        if self.paired.active.as_deref() == Some(id) {
            self.paired.slot_mut(id)?.used = tick;
            return Ok(());
        }
        self.paired.slot(id)?;
        self.park();
        let slot = self.paired.slot_mut(id)?;
        slot.used = tick;
        let (explorer, drawing, shown) = (slot.explorer.take(), slot.drawing, slot.shown);
        self.shell.swap_explorer(explorer);
        self.history.set_drawing(drawing, shown);
        self.paired.active = Some(id.to_string());
        Ok(())
    }

    /// Fail unless the current client may change graph tab `id`: a human
    /// any, an agent its own.
    fn may_change(&self, id: &str) -> Result<(), Error> {
        let me = self.me();
        let slot = self.paired.slot(id)?;
        if me.agent && slot.owner["id"] != me.id.as_str() {
            return Err(Error::forbidden(format!(
                "graph tab {id} was opened by {}: an agent changes only its own graph tabs; \
                 to change this one, post a proposal (proposal.post) and its owner decides",
                slot.owner["name"].as_str().unwrap_or("another client")
            )));
        }
        Ok(())
    }

    /// Graph tab `id` changed: a new version, its proposals to check again
    /// ([`Self::recheck`]), and the `graph` event.
    fn changed(&mut self, id: &str) -> Result<u64, Error> {
        let me = self.me();
        let shown = self.explorer_of(id).map_or((0, 0), |e| e.shown());
        let slot = self.paired.slot_mut(id)?;
        slot.version += 1;
        let version = slot.version;
        if !self.paired.moved.iter().any(|g| g == id) {
            self.paired.moved.push(id.to_string());
        }
        self.paired.events.push(Event {
            name: "graph",
            fields: json!({
                "graph": id, "by": me.client, "version": version,
                "nodes": shown.0, "edges": shown.1,
            }),
        });
        self.paired.graphs_dirty = true;
        Ok(version)
    }

    /// The tab a new one replaces when [`GRAPH_LIMIT`] are open: the least
    /// recently used one no client shows. `Err` if every one is shown.
    fn evictable(&self) -> Result<Option<String>, Error> {
        if self.paired.graphs.len() < GRAPH_LIMIT {
            return Ok(None);
        }
        let shown: Vec<&str> = self
            .paired
            .clients
            .iter()
            .filter_map(|c| c.graph.as_deref())
            .collect();
        self.paired
            .graphs
            .iter()
            .filter(|s| !shown.contains(&s.id.as_str()))
            .min_by_key(|s| s.used)
            .map(|s| Some(s.id.clone()))
            .ok_or_else(|| {
                Error::protocol(format!(
                    "{GRAPH_LIMIT} graph tabs are open and each is shown: close one first"
                ))
            })
    }

    fn focus(&mut self, me: &Me, graph: Option<String>) {
        if let Some(c) = self.paired.client_mut(&me.id) {
            if c.graph != graph {
                c.graph = graph;
                self.paired.presence_dirty = true;
            }
        }
    }

    /// `graph.open`: draw in a new tab, in the client's focused tab, or send
    /// a tab as it is (§4.8).
    async fn graph_open(&mut self, args: &Value) -> Result<Reply, Error> {
        let a = Args(args);
        let me = self.me();
        let text = a.str_opt("text").unwrap_or("");
        let result = a.id_opt("result")?.map(String::from);
        let named = a.str_opt("graph").map(String::from);
        let new = args.get("new").and_then(Value::as_bool).unwrap_or(false);
        // A tab as it is now: no change.
        if let Some(g) = &named {
            if text.trim().is_empty() && result.is_none() && !new {
                self.activate(g)?;
                let data = self.graph_data((0, None));
                return Ok(self.opened_reply(g, data));
            }
        }
        let target = if new {
            None
        } else {
            match &named {
                Some(g) => Some(g.clone()),
                None => self.graph_of(&json!({}))?,
            }
        };
        if let Some(g) = &target {
            self.may_change(g)?;
        }
        let evict = if target.is_none() {
            self.evictable()?
        } else {
            None
        };
        if let Some(g) = &target {
            self.activate(g)?;
        } else {
            self.park();
        }
        let opened = match &result {
            Some(id) => self.open_graph_of(text, id).await,
            None => self.open_graph(text).await.map_err(Error::from),
        };
        let data = match opened {
            Ok(data) => data,
            Err(e) => {
                // The tab keeps what it drew: the shell still has it.
                return Err(e);
            }
        };
        let title = args
            .get("title")
            .and_then(Value::as_str)
            .map(String::from)
            .unwrap_or_else(|| match (text.trim(), &result) {
                ("", Some(r)) => format!("result {r}"),
                (t, _) => t.chars().take(80).collect(),
            });
        let id = match target {
            Some(g) => {
                let slot = self.paired.slot_mut(&g)?;
                slot.title = title;
                slot.result = result;
                slot.explorer = None;
                slot.drawn = slot.version + 1;
                self.changed(&g)?;
                g
            }
            None => {
                if let Some(old) = evict {
                    self.close_slot(&old);
                }
                self.paired.next_graph += 1;
                let id = format!("g{}", self.paired.next_graph);
                self.paired.tick += 1;
                self.paired.graphs.push(Slot {
                    id: id.clone(),
                    owner: me.client.clone(),
                    title,
                    result,
                    version: 1,
                    drawn: 1,
                    explorer: None,
                    used: self.paired.tick,
                    drawing: 0,
                    shown: None,
                    selections: Vec::new(),
                });
                self.paired.active = Some(id.clone());
                self.paired.graphs_dirty = true;
                id
            }
        };
        self.focus(&me, Some(id.clone()));
        self.history.tag("graph", json!(id));
        Ok(self.opened_reply(&id, data))
    }

    fn opened_reply(&self, id: &str, data: super::GraphData) -> Reply {
        let slot = self.paired.slot(id).expect("the tab just opened");
        let mut parts = vec![Part {
            name: "ugr",
            kind: PartKind::Ugr,
            bytes: data.ugr,
        }];
        if let Some(positions) = &data.positions {
            parts.push(Part::f32s("positions", positions));
        }
        Reply {
            result: json!({
                "skipped": data.skipped,
                "graph": id,
                "owner": slot.owner,
                "title": slot.title,
                "version": slot.version,
                "nodes": self.shown_of(slot).0,
                "edges": self.shown_of(slot).1,
            }),
            parts,
        }
    }

    fn graph_focus(&mut self, graph: Option<&str>) -> Result<Reply, Error> {
        let me = self.me();
        if let Some(g) = graph {
            self.paired.slot(g)?;
            self.paired.tick += 1;
            let tick = self.paired.tick;
            self.paired.slot_mut(g)?.used = tick;
        }
        self.focus(&me, graph.map(String::from));
        Ok(Reply::json(json!({"graph": graph})))
    }

    fn close_slot(&mut self, id: &str) {
        if self.paired.active.as_deref() == Some(id) {
            self.shell.close_graph();
            self.history.closed_drawing();
            self.paired.active = None;
        }
        self.paired.graphs.retain(|s| s.id != id);
        for c in &mut self.paired.clients {
            if c.graph.as_deref() == Some(id) {
                c.graph = None;
                self.paired.presence_dirty = true;
            }
        }
        self.paired.stale(id, &mut self.history);
        self.paired.graphs_dirty = true;
        self.paired.selections_dirty = true;
    }

    fn graph_close(&mut self, args: &Value) -> Result<Reply, Error> {
        match self.graph_of(args)? {
            Some(g) => {
                self.may_change(&g)?;
                self.close_slot(&g);
            }
            None => {
                self.close_graph();
                self.history.closed_drawing();
            }
        }
        Ok(Reply::json(json!({})))
    }

    /// After `graph.explore` ran on tab `graph`: its version, if the drawing
    /// changed.
    pub(super) fn explored(&mut self, graph: &str, changed: bool) -> Result<u64, Error> {
        self.history.tag("graph", json!(graph));
        if changed {
            return self.changed(graph);
        }
        Ok(self.paired.slot(graph)?.version)
    }

    /// Before a graph step: the tab it is on, made the open graph, and
    /// whether the current client may change it (`change`).
    pub(super) fn graph_step(
        &mut self,
        args: &Value,
        change: bool,
    ) -> Result<Option<String>, Error> {
        let Some(g) = self.graph_of(args)? else {
            // No tab of this client's: the shell's open graph (another's
            // tab) goes back in its tab, and the shell says none is open.
            self.park();
            return Ok(None);
        };
        if change {
            self.may_change(&g)?;
        }
        self.activate(&g)?;
        Ok(Some(g))
    }

    // --- Selections -----------------------------------------------------

    fn set_selection(&mut self, graph: &str, me: &Me, nodes: Vec<u32>) -> Result<(), Error> {
        let n = self.explorer_of(graph).map_or(0, |e| e.result().n_nodes());
        if let Some(&bad) = nodes.iter().find(|&&i| i as usize >= n) {
            return Err(Error::protocol(format!(
                "node {bad} is not in graph tab {graph}, which has {n} nodes"
            )));
        }
        let slot = self.paired.slot_mut(graph)?;
        slot.selections.retain(|(c, _)| *c != me.id);
        if !nodes.is_empty() {
            slot.selections.push((me.id.clone(), nodes.clone()));
        }
        self.paired.events.push(Event {
            name: "selection",
            fields: json!({"client": me.client, "graph": graph, "nodes": nodes}),
        });
        self.paired.selections_dirty = true;
        Ok(())
    }

    /// An agent's `.find` selects what it found, in its own selection.
    pub(super) fn found(&mut self, graph: &str, selected: &[u32]) -> Result<(), Error> {
        let me = self.me();
        self.history.tag("graph", json!(graph));
        if me.agent {
            self.set_selection(graph, &me, selected.to_vec())?;
        }
        Ok(())
    }

    fn selection_set(&mut self, args: &Value) -> Result<Reply, Error> {
        let me = self.me();
        let graph = self
            .graph_of(args)?
            .ok_or_else(|| Error::protocol("selection.set needs a graph tab: none is open"))?;
        let nodes = node_list(args.get("nodes"))?;
        self.set_selection(&graph, &me, nodes)?;
        Ok(Reply::json(json!({"graph": graph})))
    }

    fn selections(&self, args: &Value) -> Result<Reply, Error> {
        let graph = self
            .graph_of(args)?
            .ok_or_else(|| Error::protocol("selections needs a graph tab: none is open"))?;
        let slot = self.paired.slot(&graph)?;
        let list: Vec<Value> = slot
            .selections
            .iter()
            .map(|(c, nodes)| {
                json!({
                    "client": self.client_named(c),
                    "nodes": nodes,
                    "keys": self.keys_of(&graph, nodes),
                })
            })
            .collect();
        Ok(Reply::json(json!({"graph": graph, "selections": list})))
    }

    /// The keys of graph tab `graph`'s node slots `nodes`, as text: what a
    /// client that draws nothing (an agent) knows a node by.
    fn keys_of(&self, graph: &str, nodes: &[u32]) -> Vec<String> {
        let Some(result) = self.explorer_of(graph).map(|e| e.result()) else {
            return Vec::new();
        };
        let keys = result.node_keys();
        nodes
            .iter()
            .filter(|&&n| (n as usize) < result.n_nodes())
            .map(|&n| keys.get(n as usize).to_string())
            .collect()
    }

    fn client_named(&self, id: &str) -> Value {
        self.paired
            .clients
            .iter()
            .find(|c| c.client["id"] == id)
            .map_or_else(|| json!({"id": id}), |c| c.client.clone())
    }

    /// What the `explorer` views are built from: each graph tab's id and
    /// version, and its explore session's applied and kept steps.
    fn views_key(&self) -> Vec<(String, u64, usize, usize)> {
        self.paired
            .graphs
            .iter()
            .map(|s| {
                let (applied, steps) = self
                    .explorer_of(&s.id)
                    .map_or((0, 0), |e| (e.applied(), e.steps().len()));
                (s.id.clone(), s.version, applied, steps)
            })
            .collect()
    }

    /// Build the `explorer` views again if a drawing or a selection changed
    /// since they were last built (URSA-29). They are there only while a
    /// graph tab is open, so a session that draws nothing has no tables of
    /// its own (an `ATTACH` comes first). A failure to register them is no
    /// client's: the views stay as they were.
    fn refresh_views(&mut self) {
        let key = self.views_key();
        let selections = std::mem::take(&mut self.paired.selections_dirty);
        if !selections && self.paired.views.as_ref() == Some(&key) {
            return;
        }
        let built = if key.is_empty() {
            self.drop_views()
        } else {
            self.register_views()
        };
        if built.is_ok() {
            self.paired.views = Some(key);
        }
    }

    /// Take the `explorer` views away: no graph tab is open.
    fn drop_views(&self) -> datafusion::error::Result<()> {
        let ctx = self.shell.context();
        for table in VIEWS {
            ctx.deregister_table(table)?;
        }
        Ok(())
    }

    /// The `explorer` views of what the graph tabs show. They are built from
    /// the session's state, in memory, and never stored in a database:
    ///
    /// * `explorer.nodes`: each shown node, by tab: its key (`id`), its
    ///   vertex table (`label`), whether any client selected it
    ///   (`selected`) and whether it is pinned (`pinned`). Where a node is
    ///   drawn is the page's.
    /// * `explorer.edges`: each shown edge, by tab: its ends' keys and its
    ///   edge table (`edge`).
    /// * `explorer.selection`: every selection in the session, by node key.
    fn register_views(&self) -> datafusion::error::Result<()> {
        let mut nodes = NodeRows::default();
        let mut edges = EdgeRows::default();
        let (mut client, mut name, mut graph, mut id) = (vec![], vec![], vec![], vec![]);
        for slot in &self.paired.graphs {
            let Some(explorer) = self.explorer_of(&slot.id) else {
                continue;
            };
            let r = explorer.result();
            let keys = r.node_keys();
            let mut selected = vec![false; r.n_nodes()];
            for (c, picked) in &slot.selections {
                let named = self.client_named(c);
                for &n in picked {
                    if let Some(s) = selected.get_mut(n as usize) {
                        *s = true;
                    }
                    client.push(c.clone());
                    name.push(named["name"].as_str().unwrap_or("").to_string());
                    graph.push(slot.id.clone());
                    id.push(keys.get(n as usize).to_string());
                }
            }
            let labels = r.node_labels();
            let pins = explorer.pins();
            for (i, &picked) in selected.iter().enumerate() {
                if r.node_flags()[i] != 0 {
                    continue;
                }
                nodes.graph.push(slot.id.clone());
                nodes.id.push(keys.get(i).to_string());
                let label = labels
                    .get(r.node_label()[i] as usize)
                    .map(|l| l.name.clone())
                    .filter(|l| !l.is_empty());
                nodes.label.push(label);
                nodes.selected.push(picked);
                nodes.pinned.push(pins.is_some_and(|(x, _)| !x[i].is_nan()));
            }
            let (src, dst) = (r.src(), r.dst());
            for e in 0..r.n_edges() {
                if !r.edge_is_shown(e) {
                    continue;
                }
                edges.graph.push(slot.id.clone());
                edges.src.push(keys.get(src[e] as usize).to_string());
                edges.dst.push(keys.get(dst[e] as usize).to_string());
                let label = r
                    .edge_labels()
                    .get(r.edge_label().get(e) as usize)
                    .filter(|l| !l.is_empty());
                edges.edge.push(label.cloned());
            }
        }
        let schema = Arc::new(Schema::new(vec![
            Field::new("client", DataType::Utf8, false),
            Field::new("client_name", DataType::Utf8, false),
            Field::new("graph", DataType::Utf8, false),
            Field::new("id", DataType::Utf8, false),
        ]));
        let selection = RecordBatch::try_new(
            schema,
            vec![
                Arc::new(StringArray::from(client)),
                Arc::new(StringArray::from(name)),
                Arc::new(StringArray::from(graph)),
                Arc::new(StringArray::from(id)),
            ],
        )?;
        let ctx = self.shell.context();
        let catalog_name = ctx
            .state()
            .config()
            .options()
            .catalog
            .default_catalog
            .clone();
        if let Some(catalog) = ctx.catalog(&catalog_name) {
            if catalog.schema("explorer").is_none() {
                catalog.register_schema("explorer", Arc::new(MemorySchemaProvider::new()))?;
            }
        }
        for (table, batch) in VIEWS
            .into_iter()
            .zip([nodes.batch()?, edges.batch()?, selection])
        {
            let provider = MemTable::try_new(batch.schema(), vec![vec![batch]])?;
            ctx.deregister_table(table)?;
            ctx.register_table(table, Arc::new(provider))?;
        }
        Ok(())
    }

    // --- The title, and what an agent read -------------------------------

    fn title_json(&self) -> Value {
        json!({"title": self.paired.title, "by": self.paired.titled_by})
    }

    /// `title.set`: any client writes the title, the human's as the agent's:
    /// it moves nothing on the page, and `by` says whose it is. One line, cut
    /// to [`TITLE_MAX`] characters; empty takes it away.
    fn title_set(&mut self, args: &Value) -> Result<Reply, Error> {
        let me = self.me();
        let title = Args(args).str("title")?;
        let line = title.split_whitespace().collect::<Vec<_>>().join(" ");
        let title: String = line.chars().take(TITLE_MAX).collect();
        if title != self.paired.title {
            self.paired.titled_by = if title.is_empty() {
                Value::Null
            } else {
                me.client
            };
            self.paired.title = title;
            self.paired.events.push(Event {
                name: "title",
                fields: self.title_json(),
            });
        }
        Ok(Reply::json(self.title_json()))
    }

    /// `read`: an agent says what of the human's it read.
    fn read_op(&mut self, args: &Value) -> Result<Reply, Error> {
        if !self.me().agent {
            return Err(Error::forbidden(
                "only an agent says what it read: a human's reading is their own",
            ));
        }
        Ok(Reply::json(json!({"entry": self.read(args)})))
    }

    /// The current client, an agent, read `what`: `{notes?: [entry ids],
    /// selections?: [{graph, nodes}]}`, humans' notes and what humans have
    /// selected. It is a light entry in the Record, `op: "read"`, for what is
    /// new to it: a note it read before, or the same selection again, makes
    /// none. A note about a selection carries the selection. Gives the
    /// entry's id. Its host says so for an agent whose reading is no request
    /// of the session's (`ursa serve`'s `wait_for_human`).
    pub fn read(&mut self, what: &Value) -> Option<u64> {
        let me = self.me();
        let list = |key: &str| what[key].as_array().cloned().unwrap_or_default();
        let c = self.paired.client_mut(&me.id)?;
        let mut notes = Vec::new();
        let mut selected = None;
        for id in list("notes").iter().filter_map(Value::as_u64) {
            let Some(anchor) = self.history.note_by_human(id) else {
                continue;
            };
            if c.read_notes.insert(id) {
                notes.push(id);
                if let Some(nodes) = anchor["selection"]["nodes"].as_array() {
                    selected = Some(selected.unwrap_or(0) + nodes.len());
                }
            }
        }
        let selections = list("selections");
        let looked = selections
            .iter()
            .filter_map(|s| s["nodes"].as_array())
            .map(Vec::len)
            .sum::<usize>();
        if looked > 0 && c.read_selections != selections {
            c.read_selections = selections;
            selected = Some(looked);
        }
        let mut read = json!({});
        let mut words = Vec::new();
        if !notes.is_empty() {
            words.push(if notes.len() == 1 { "note" } else { "notes" });
            read["notes"] = json!(notes);
        }
        if let Some(n) = selected {
            words.push("selection");
            read["selection"] = json!(n);
        }
        if words.is_empty() {
            return None;
        }
        let summary = format!("read {}", words.join(" and "));
        let fields = Map::from_iter([("read".into(), read)]);
        Some(self.history.record_item("read", summary, fields))
    }

    // --- Notes and findings ---------------------------------------------

    fn note_post(&mut self, args: &Value) -> Result<Reply, Error> {
        let text = Args(args).str("text")?.trim().to_string();
        if text.is_empty() {
            return Err(Error::protocol("a note needs text"));
        }
        let mut note = json!({"text": text});
        if let Some(anchor) = args.get("anchor").filter(|a| !a.is_null()) {
            note["anchor"] = anchor.clone();
            // A selection's nodes by key too, as they are now: slots mean
            // nothing to a client that does not draw the tab.
            let selection = &anchor["selection"];
            if let (Some(graph), Ok(nodes)) = (
                selection["graph"].as_str(),
                node_list(selection.get("nodes")),
            ) {
                note["anchor"]["selection"]["keys"] = json!(self.keys_of(graph, &nodes));
            }
        }
        let id = self
            .history
            .record_item("note", text, Map::from_iter([("note".into(), note)]));
        Ok(Reply::json(json!({"id": id})))
    }

    fn finding_post(&mut self, args: &Value) -> Result<Reply, Error> {
        let a = Args(args);
        let me = self.me();
        let state = a.str_opt("state").unwrap_or("new");
        if !matches!(state, "new" | "drafting") {
            return Err(Error::protocol("a finding is posted as new or drafting"));
        }
        let claim = a.str_opt("claim").unwrap_or("").trim().to_string();
        if claim.is_empty() && state == "new" {
            return Err(Error::protocol("a finding needs a claim"));
        }
        let graph = match a.str_opt("graph") {
            Some(g) => {
                self.paired.slot(g)?;
                Some(g)
            }
            None => None,
        };
        let id = format!("f{}", self.paired.findings.len() + 1);
        let mut value = json!({
            "id": id,
            "claim": claim,
            "body": a.str_opt("body"),
            "steps": self.evidence(args.get("steps"))?,
            "graph": graph,
            "state": state,
            "by": me.client,
        });
        if let Some(figure) = figure(args.get("figure"))? {
            value["figure"] = figure;
        }
        let entry = self.history.record_item(
            "finding",
            claim,
            Map::from_iter([("finding".into(), value.clone())]),
        );
        self.paired.findings.push(Finding { value, entry });
        Ok(Reply::json(json!({"id": id, "entry": entry})))
    }

    fn finding_set(&mut self, args: &Value) -> Result<Reply, Error> {
        let a = Args(args);
        let me = self.me();
        let id = a.str("id")?;
        let i = self
            .paired
            .findings
            .iter()
            .position(|f| f.value["id"] == id)
            .ok_or_else(|| Error::not_found(format!("no finding {id}")))?;
        let author = self.paired.findings[i].value["by"]["id"] == me.id.as_str();
        let edits = ["claim", "body", "steps", "graph", "figure"]
            .iter()
            .any(|k| args.get(*k).is_some());
        if edits && !author {
            return Err(Error::forbidden(
                "only a finding's author may change what it says",
            ));
        }
        let mut value = self.paired.findings[i].value.clone();
        if let Some(claim) = a.str_opt("claim") {
            value["claim"] = json!(claim.trim());
        }
        if let Some(body) = args.get("body") {
            value["body"] = body.clone();
        }
        if args.get("steps").is_some() {
            value["steps"] = self.evidence(args.get("steps"))?;
        }
        if let Some(graph) = args.get("graph") {
            if let Some(g) = graph.as_str() {
                self.paired.slot(g)?;
            }
            value["graph"] = json!(graph.as_str());
        }
        if let Some(given) = args.get("figure") {
            match (figure(Some(given))?, value.as_object_mut()) {
                (Some(figure), _) => value["figure"] = figure,
                (None, Some(finding)) => drop(finding.remove("figure")),
                (None, None) => {}
            }
        }
        if let Some(state) = a.str_opt("state") {
            let from = value["state"].as_str().unwrap_or("");
            let allowed = match state {
                "new" if from == "drafting" => author,
                "opened" | "kept" | "dismissed" | "new" => !me.agent,
                _ => false,
            };
            if !allowed {
                return Err(Error::forbidden(format!(
                    "a finding cannot go from {from} to {state} by this client: its author \
                     posts it, and a human opens, keeps or dismisses it"
                )));
            }
            value["state"] = json!(state);
            if state == "kept" {
                value["kept_by"] = me.client.clone();
            }
            if let Some(note) = a.str_opt("note") {
                value["note"] = json!(note);
            }
        }
        if value["state"] == "new" && value["claim"].as_str().unwrap_or("").is_empty() {
            return Err(Error::protocol("a finding needs a claim"));
        }
        let entry = self.paired.findings[i].entry;
        self.paired.findings[i].value = value.clone();
        self.history.update(entry, "finding", value.clone());
        if let Some(claim) = value["claim"].as_str() {
            self.history.update(entry, "summary", json!(claim));
        }
        self.paired.events.push(Event {
            name: "finding",
            fields: json!({"finding": value}),
        });
        Ok(Reply::json(json!({"finding": value})))
    }

    /// A finding's `steps`: the ids of entries that ran something. An id
    /// older than the entries the history keeps is let through.
    fn evidence(&self, given: Option<&Value>) -> Result<Value, Error> {
        let steps = steps(given)?;
        for id in steps.as_array().into_iter().flatten() {
            let id = id.as_u64().unwrap_or(0);
            match self.history.op_of(id) {
                Some("note" | "finding" | "proposal" | "read") => {
                    return Err(Error::protocol(format!(
                        "entry {id} is no step: a finding's steps are queries and graph steps"
                    )))
                }
                None if !self.history.forgot(id) => {
                    return Err(Error::protocol(format!(
                        "no entry {id} in the Record: steps are the entry ids of the queries and \
                         graph steps that show the claim"
                    )))
                }
                _ => {}
            }
        }
        Ok(steps)
    }

    // --- Proposals ------------------------------------------------------

    fn proposal(&self, id: &str) -> Result<usize, Error> {
        self.paired
            .proposals
            .iter()
            .position(|p| p.value["id"] == id)
            .ok_or_else(|| Error::not_found(format!("no proposal {id}")))
    }

    fn set_proposal(&mut self, i: usize, value: Value) {
        let entry = self.paired.proposals[i].entry;
        self.paired.proposals[i].value = value.clone();
        self.history.update(entry, "proposal", value.clone());
        self.paired.events.push(Event {
            name: "proposal",
            fields: json!({"proposal": value}),
        });
        self.paired.presence_dirty = true;
    }

    /// Whether proposal `value` still applies to its tab as the tab is now: its
    /// step, run on a copy, does something there. A key that is no longer
    /// drawn, a node that is hidden, a step already taken: it does not. Nor
    /// does one made for another drawing, where the same key may be another
    /// node, nor an `.undo` or `.redo`, which would now be of another step. A
    /// `.graph` draws a tab of its own, whatever this one shows.
    async fn applies(&self, value: &Value) -> bool {
        let command = value["command"].as_str().unwrap_or("");
        let graph = value["graph"].as_str().unwrap_or("");
        let (Ok(slot), Some(explorer)) = (self.paired.slot(graph), self.explorer_of(graph)) else {
            return false;
        };
        if is_graph_command(command) {
            return true;
        }
        if value["version"].as_u64().unwrap_or(0) < slot.drawn {
            return false;
        }
        if let Ok(Some(parsed)) = view::Command::parse(command) {
            if matches!(parsed.command, view::Command::Undo | view::Command::Redo) {
                return false;
            }
        }
        let ctx = self.shell.context().clone();
        let outcome = explorer.clone().run(&ctx, &ursa_sql::Sql, command).await;
        outcome.is_ok_and(|o| o.delta.is_some())
    }

    /// Check the open proposals of the tabs that changed against what they
    /// draw now. One that still applies is pending on the tab's new version
    /// (a preview of it was of the old one, and is over); one that does not
    /// is stale. Either way a `proposal` event says so.
    ///
    /// It runs after the request that changed the tab, with its events, and
    /// before any request on a proposal, rather than in the step itself: a
    /// step cancelled as it ends has still changed the tab.
    async fn recheck(&mut self) {
        while let Some(graph) = self.paired.moved.first().cloned() {
            for i in 0..self.paired.proposals.len() {
                let mut value = self.paired.proposals[i].value.clone();
                if !is_open(&value) || value["graph"] != graph.as_str() {
                    continue;
                }
                let Ok(version) = self.paired.slot(&graph).map(|s| s.version) else {
                    continue;
                };
                if value["version"] == version {
                    continue;
                }
                if self.applies(&value).await {
                    value["version"] = json!(version);
                    value["state"] = json!("pending");
                } else {
                    value["state"] = json!("stale");
                }
                self.set_proposal(i, value);
            }
            self.paired.moved.retain(|g| *g != graph);
        }
    }

    async fn proposal_post(&mut self, args: &Value) -> Result<Reply, Error> {
        let a = Args(args);
        let me = self.me();
        if !me.agent {
            return Err(Error::forbidden(
                "only an agent posts proposals: a human runs the step itself",
            ));
        }
        let summary = a.str("summary")?.trim().to_string();
        let command = a.str("command")?.trim().to_string();
        let graph = a.str("graph")?.to_string();
        let current = self.paired.slot(&graph)?.version;
        if !is_graph_command(&command) {
            view::Command::parse(&command)?.ok_or_else(|| {
                Error::protocol(format!(
                    "'{command}' is not a graph step: a proposal is .expand, .path, .collapse, \
                     .hide, .show, .pin, .unpin or .graph"
                ))
            })?;
        }
        let version = args
            .get("version")
            .and_then(Value::as_u64)
            .unwrap_or(current);
        let id = format!("p{}", self.paired.proposals.len() + 1);
        let mut value = json!({
            "id": id,
            "summary": summary,
            "command": command,
            "graph": graph,
            "version": version,
            "state": "pending",
            "by": me.client,
        });
        // Made for a drawing that has changed since: it may still apply.
        if version != current {
            if self.applies(&value).await {
                value["version"] = json!(current);
            } else {
                value["state"] = json!("stale");
            }
        }
        let state = value["state"].clone();
        let entry = self.history.record_item(
            "proposal",
            summary,
            Map::from_iter([("proposal".into(), value.clone())]),
        );
        self.paired.proposals.push(Proposal { value, entry });
        self.paired.presence_dirty = true;
        Ok(Reply::json(
            json!({"id": id, "entry": entry, "state": state}),
        ))
    }

    /// Fail unless proposal `i` may still be previewed or applied.
    fn open_proposal(&self, i: usize) -> Result<Value, Error> {
        let value = self.paired.proposals[i].value.clone();
        match value["state"].as_str() {
            Some("pending" | "previewing") => Ok(value),
            Some("stale") => Err(Error::protocol(
                "this proposal is out of date: its graph changed, and the step no longer applies",
            )),
            Some(state) => Err(Error::protocol(format!("this proposal is {state}"))),
            None => Err(Error::protocol("this proposal has no state")),
        }
    }

    async fn proposal_preview(&mut self, args: &Value) -> Result<Reply, Error> {
        self.human("preview a proposal")?;
        let a = Args(args);
        let i = self.proposal(a.str("id")?)?;
        let on = args.get("on").and_then(Value::as_bool).unwrap_or(true);
        if !on {
            let mut value = self.paired.proposals[i].value.clone();
            if value["state"] == "previewing" {
                value["state"] = json!("pending");
                self.set_proposal(i, value);
            }
            return Ok(Reply::json(
                json!({"proposal": self.paired.proposals[i].value}),
            ));
        }
        let value = self.open_proposal(i)?;
        let command = value["command"].as_str().unwrap_or("").to_string();
        let graph = value["graph"].as_str().unwrap_or("").to_string();
        let ctx = self.shell.context().clone();
        let (counts, part) = if is_graph_command(&command) {
            let text = command.trim_start_matches(".graph").trim();
            let drawn = view::of_command(&ctx, &ursa_sql::Sql, text, None).await?;
            let r = &drawn.result;
            let counts = json!({"nodes": r.n_nodes(), "edges": r.n_edges()});
            (
                counts,
                Part {
                    name: "graph",
                    kind: PartKind::Ugr,
                    bytes: r.to_bytes(),
                },
            )
        } else {
            let mut copy = self
                .explorer_of(&graph)
                .cloned()
                .ok_or_else(|| Error::not_found(format!("graph tab {graph} draws nothing")))?;
            let before = copy.shown();
            let outcome = copy.run(&ctx, &ursa_sql::Sql, &command).await?;
            let after = copy.shown();
            let counts = json!({
                "nodes": after.0 as i64 - before.0 as i64,
                "edges": after.1 as i64 - before.1 as i64,
                "text": outcome.text,
            });
            let bytes = outcome.delta.map(|d| d.to_bytes()).unwrap_or_default();
            (
                counts,
                Part {
                    name: "delta",
                    kind: PartKind::Ugr,
                    bytes,
                },
            )
        };
        // One preview at a time.
        for j in 0..self.paired.proposals.len() {
            if j != i && self.paired.proposals[j].value["state"] == "previewing" {
                let mut other = self.paired.proposals[j].value.clone();
                other["state"] = json!("pending");
                self.set_proposal(j, other);
            }
        }
        let mut value = value;
        value["state"] = json!("previewing");
        self.set_proposal(i, value.clone());
        let mut result = counts;
        result["proposal"] = value;
        Ok(Reply {
            result,
            parts: vec![part],
        })
    }

    async fn proposal_apply(&mut self, args: &Value) -> Result<Reply, Error> {
        let me = self.human("apply a proposal")?;
        let i = self.proposal(Args(args).str("id")?)?;
        let value = self.open_proposal(i)?;
        let command = value["command"].as_str().unwrap_or("").to_string();
        let graph = value["graph"].as_str().unwrap_or("").to_string();
        let proposed = json!({"id": value["id"], "client": value["by"]});
        let reply = if is_graph_command(&command) {
            let text = command.trim_start_matches(".graph").trim().to_string();
            let running = self.history.begin_step("graph.open", command.clone(), None);
            self.notify_now(running);
            self.history.tag("proposed", proposed);
            let outcome = self.graph_open(&json!({"text": text, "new": true})).await;
            let drawn = outcome
                .is_ok()
                .then(|| self.shell.explorer().map(|e| e.shown()))
                .flatten();
            self.history.finish(&outcome, drawn);
            outcome?
        } else {
            self.activate(&graph)?;
            let running = self
                .history
                .begin_step("graph.explore", command.clone(), None);
            self.notify_now(running);
            self.history.tag("proposed", proposed);
            let e = self.explore(&command).await;
            let changed = !e.delta.is_empty();
            let mut reply = super::explored_reply(e);
            let outcome: Result<Reply, Error> = Ok(reply.clone());
            // Applied before the version moves, so that it is not stale.
            let mut applied = value.clone();
            applied["state"] = json!("applied");
            applied["decided_by"] = me.client.clone();
            self.set_proposal(i, applied);
            let version = self.explored(&graph, changed)?;
            self.history.finish(&outcome, None);
            reply.result["graph"] = json!(graph);
            reply.result["version"] = json!(version);
            reply
        };
        let mut applied = self.paired.proposals[i].value.clone();
        if applied["state"] != "applied" {
            applied["state"] = json!("applied");
            applied["decided_by"] = me.client.clone();
            self.set_proposal(i, applied.clone());
        }
        let mut reply = reply;
        reply.result["proposal"] = self.paired.proposals[i].value.clone();
        Ok(reply)
    }

    /// Its author takes back a proposal the human has not decided on.
    fn proposal_withdraw(&mut self, args: &Value) -> Result<Reply, Error> {
        let me = self.me();
        let i = self.proposal(Args(args).str("id")?)?;
        let mut value = self.paired.proposals[i].value.clone();
        if value["by"]["id"] != me.id.as_str() {
            return Err(Error::forbidden("only a proposal's author may withdraw it"));
        }
        let state = value["state"].as_str().unwrap_or("");
        if !matches!(state, "pending" | "previewing" | "stale") {
            return Err(Error::protocol(format!("this proposal is {state}")));
        }
        value["state"] = json!("withdrawn");
        self.set_proposal(i, value.clone());
        Ok(Reply::json(json!({"proposal": value})))
    }

    async fn proposal_decide(&mut self, args: &Value, how: &str) -> Result<Reply, Error> {
        let me = self.human("decline or restore a proposal")?;
        let a = Args(args);
        let i = self.proposal(a.str("id")?)?;
        let mut value = self.paired.proposals[i].value.clone();
        let state = value["state"].as_str().unwrap_or("").to_string();
        if how == "declined" {
            if !matches!(state.as_str(), "pending" | "previewing" | "stale") {
                return Err(Error::protocol(format!("this proposal is {state}")));
            }
            value["state"] = json!("declined");
            value["decided_by"] = me.client;
            if let Some(note) = a.str_opt("note") {
                value["note"] = json!(note);
            }
        } else {
            if state != "declined" {
                return Err(Error::protocol(format!(
                    "only a declined proposal is restored; this one is {state}"
                )));
            }
            let graph = value["graph"].as_str().unwrap_or("");
            let current = self.paired.slot(graph).ok().map(|s| s.version);
            let fresh = current.is_some_and(|v| value["version"] == v);
            if fresh {
                value["state"] = json!("pending");
            } else if !self.applies(&value).await {
                value["state"] = json!("stale");
            } else {
                value["state"] = json!("pending");
                value["version"] = json!(current);
            }
            if let Some(o) = value.as_object_mut() {
                o.remove("decided_by");
                o.remove("note");
            }
        }
        self.set_proposal(i, value.clone());
        Ok(Reply::json(json!({"proposal": value})))
    }
}

/// Whether proposal `value` is still to be decided on.
fn is_open(value: &Value) -> bool {
    matches!(value["state"].as_str(), Some("pending" | "previewing"))
}

/// Whether `command` opens a drawing (`.graph …`) rather than changing one.
fn is_graph_command(command: &str) -> bool {
    let mut words = command.split_whitespace();
    words.next() == Some(".graph") && words.next().is_some_and(|w| w != "history")
}

/// `nodes`: an array of node slots.
fn node_list(nodes: Option<&Value>) -> Result<Vec<u32>, Error> {
    let Some(nodes) = nodes.and_then(Value::as_array) else {
        return Err(Error::protocol("nodes is an array of node slots"));
    };
    nodes
        .iter()
        .map(|n| {
            n.as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or_else(|| Error::protocol(format!("{n} is not a node slot")))
        })
        .collect()
}

/// A finding's `steps`: the ids of the history's entries.
fn steps(steps: Option<&Value>) -> Result<Value, Error> {
    match steps {
        None | Some(Value::Null) => Ok(json!([])),
        Some(Value::Array(ids)) if ids.iter().all(Value::is_u64) => Ok(json!(ids)),
        Some(other) => Err(Error::protocol(format!(
            "steps is an array of the history's entry ids, not {other}"
        ))),
    }
}

/// The longest `value` and `label` of a finding's figure, in characters, and
/// the most nodes it names.
const FIGURE: (usize, usize, usize) = (24, 120, 100);

/// A finding's `figure`: `{value, label, nodes?}`, its key number as it is
/// written, what it counts, and the keys of the nodes it is about, as text.
/// `None` for none.
fn figure(given: Option<&Value>) -> Result<Option<Value>, Error> {
    let Some(given) = given.filter(|g| !g.is_null()) else {
        return Ok(None);
    };
    let shape = || {
        Error::protocol(
            "figure is {value, label, nodes?}: the number as text (\"71%\"), what it is \
             (\"of the paths run through these 3\"), and the keys of the nodes it is about",
        )
    };
    let fields = given.as_object().ok_or_else(shape)?;
    if fields
        .keys()
        .any(|k| !matches!(k.as_str(), "value" | "label" | "nodes"))
    {
        return Err(shape());
    }
    let text = |name: &str, most: usize| -> Result<String, Error> {
        let text = given[name].as_str().map(str::trim).ok_or_else(shape)?;
        match text.chars().count() {
            0 => Err(shape()),
            n if n > most => Err(Error::protocol(format!(
                "a figure's {name} is at most {most} characters, and this is {n}: the rest \
                 belongs in the finding's body"
            ))),
            _ => Ok(text.to_string()),
        }
    };
    let mut figure = json!({"value": text("value", FIGURE.0)?, "label": text("label", FIGURE.1)?});
    if let Some(nodes) = given.get("nodes").filter(|n| !n.is_null()) {
        let keys: Option<Vec<String>> = nodes.as_array().and_then(|nodes| {
            let key = |n: &Value| match n {
                Value::String(s) => Some(s.clone()),
                Value::Number(n) => Some(n.to_string()),
                _ => None,
            };
            nodes.iter().map(key).collect()
        });
        let keys = keys.ok_or_else(shape)?;
        if keys.len() > FIGURE.2 {
            return Err(Error::protocol(format!(
                "a figure names at most {} nodes: leave nodes out for more",
                FIGURE.2
            )));
        }
        if !keys.is_empty() {
            figure["nodes"] = json!(keys);
        }
    }
    Ok(Some(figure))
}

/// `explorer.nodes`' columns, as they are gathered.
#[derive(Default)]
struct NodeRows {
    graph: Vec<String>,
    id: Vec<String>,
    label: Vec<Option<String>>,
    selected: Vec<bool>,
    pinned: Vec<bool>,
}

impl NodeRows {
    fn batch(self) -> datafusion::error::Result<RecordBatch> {
        let schema = Arc::new(Schema::new(vec![
            Field::new("graph", DataType::Utf8, false),
            Field::new("id", DataType::Utf8, false),
            Field::new("label", DataType::Utf8, true),
            Field::new("selected", DataType::Boolean, false),
            Field::new("pinned", DataType::Boolean, false),
        ]));
        Ok(RecordBatch::try_new(
            schema,
            vec![
                Arc::new(StringArray::from(self.graph)),
                Arc::new(StringArray::from(self.id)),
                Arc::new(StringArray::from(self.label)),
                Arc::new(BooleanArray::from(self.selected)),
                Arc::new(BooleanArray::from(self.pinned)),
            ],
        )?)
    }
}

/// `explorer.edges`' columns, as they are gathered.
#[derive(Default)]
struct EdgeRows {
    graph: Vec<String>,
    src: Vec<String>,
    dst: Vec<String>,
    edge: Vec<Option<String>>,
}

impl EdgeRows {
    fn batch(self) -> datafusion::error::Result<RecordBatch> {
        let schema = Arc::new(Schema::new(vec![
            Field::new("graph", DataType::Utf8, false),
            Field::new("src", DataType::Utf8, false),
            Field::new("dst", DataType::Utf8, false),
            Field::new("edge", DataType::Utf8, true),
        ]));
        Ok(RecordBatch::try_new(
            schema,
            vec![
                Arc::new(StringArray::from(self.graph)),
                Arc::new(StringArray::from(self.src)),
                Arc::new(StringArray::from(self.dst)),
                Arc::new(StringArray::from(self.edge)),
            ],
        )?)
    }
}
