//! The agents attached over MCP. Each is a client of the shared session, as
//! a WebSocket connection is one ([`crate::wire`]), but over requests that
//! come and go: it is here (in the session's presence) while it has a
//! request or an event stream open, and a while after.
//!
//! An agent that went quiet leaves the presence and keeps its MCP session:
//! its next request joins it again, with the same client id, so its graph
//! tabs are still its own.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot, watch, Notify};
use ursa_shell::session::{Error, Reply};

use crate::security::new_token;
use crate::session::{crash, Job, SessionHandle, JOIN, LEAVE, LISTENING, READ};
use crate::wire::{notify_session, Outgoing};
use crate::Shared;

/// How long after its event stream closed an agent is still here: a client
/// opens another at once if the connection was lost.
const GONE_AFTER: Duration = Duration::from_secs(5);

/// The same, for a client that opened no stream: only its requests say it
/// is here.
const QUIET_AFTER: Duration = Duration::from_secs(15 * 60);

/// How often the agents are looked over ([`Agents::sweep`]).
pub(crate) const SWEEP: Duration = Duration::from_secs(1);

/// How many MCP sessions are kept; one more ends the one quiet the longest.
const AGENTS: usize = 64;

/// How long a request waits for the human to resume the agents, before the
/// agent is told that they are paused. Below any client's own time limit.
const PAUSE_WAIT: Duration = Duration::from_secs(10);

/// How long after a wait that heard nothing the agent is still listening:
/// it is thinking of calling again, and its presence should not blink.
const LISTENS_FOR: Duration = Duration::from_secs(30);

/// How many of the human's messages wait for the agent to read them.
const INBOX: usize = 200;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// The MCP sessions, by id; `None` once the server stops.
pub(crate) struct Agents(Mutex<Option<HashMap<String, Arc<Agent>>>>);

impl Agents {
    pub(crate) fn new() -> Agents {
        Agents(Mutex::new(Some(HashMap::new())))
    }

    pub(super) fn get(&self, session: &str) -> Option<Arc<Agent>> {
        lock(&self.0).as_ref()?.get(session).cloned()
    }

    /// A new agent, named as MCP's `clientInfo` says, in the shared session.
    pub(super) async fn start(
        &self,
        shared: &Arc<Shared>,
        info: &Value,
    ) -> Result<Arc<Agent>, Error> {
        let name = ["title", "name"]
            .iter()
            .filter_map(|k| info[k].as_str().map(str::trim))
            .find(|name| !name.is_empty())
            .unwrap_or("Claude");
        let id = shared.sessions.client_id();
        let agent = Arc::new(Agent {
            session: new_token().map_err(|e| internal(format!("no session id: {e}")))?,
            client: json!({"id": id, "name": name, "kind": "agent"}),
            link: tokio::sync::Mutex::new(None),
            here: Mutex::new(Here {
                calls: 0,
                streams: 0,
                streamed: false,
                seen: Instant::now(),
            }),
            running: Mutex::default(),
            listening: Mutex::new(Listening::No),
            inbox: Arc::new(Inbox::new(&id)),
        });
        agent.attach(shared).await?;
        let evicted = {
            let mut agents = lock(&self.0);
            let agents = agents
                .as_mut()
                .ok_or_else(|| internal("the server is stopping"))?;
            let evicted = (agents.len() >= AGENTS)
                .then(|| {
                    let quiet = agents.values().filter(|a| lock(&a.here).idle());
                    quiet
                        .min_by_key(|a| lock(&a.here).seen)
                        .map(|a| a.session.clone())
                })
                .flatten()
                .and_then(|session| agents.remove(&session));
            agents.insert(agent.session.clone(), Arc::clone(&agent));
            evicted
        };
        drop(evicted);
        Ok(agent)
    }

    /// End the MCP session: its agent leaves once its requests are done.
    pub(super) fn end(&self, session: &str) {
        let ended = lock(&self.0).as_mut().and_then(|a| a.remove(session));
        drop(ended);
    }

    /// End them all: the server is stopping, and the shared session ends
    /// once none holds it.
    pub(crate) fn close(&self) {
        let ended = lock(&self.0).take();
        drop(ended);
    }

    /// Take the agents that have gone quiet out of the session's presence.
    pub(crate) fn sweep(&self) {
        let agents: Vec<Arc<Agent>> = match &*lock(&self.0) {
            Some(agents) => agents.values().cloned().collect(),
            None => return,
        };
        for agent in agents {
            // Held: a request is joining it now, so it is here.
            let Ok(mut link) = agent.link.try_lock() else {
                continue;
            };
            let gone = lock(&agent.here).gone();
            let Some(link) = link.as_mut().filter(|link| link.present) else {
                continue;
            };
            let quiet = matches!(&*lock(&agent.listening),
                Listening::Until(end) if *end <= Instant::now());
            if quiet || gone {
                agent.stop_listening(&link.handle);
            }
            if gone {
                link.present = false;
                link.leave(&agent.client);
            }
        }
    }
}

/// One agent: an MCP session, and its client of the shared session.
pub(super) struct Agent {
    session: String,
    /// `{id, name, kind: "agent"}`.
    client: Value,
    link: tokio::sync::Mutex<Option<Link>>,
    here: Mutex<Here>,
    /// Its requests under way, by JSON-RPC id, with what cancels each.
    running: Mutex<HashMap<String, watch::Sender<bool>>>,
    /// What the session's presence says of it.
    listening: Mutex<Listening>,
    inbox: Arc<Inbox>,
}

/// Whether an agent waits to hear from the human, for its presence.
#[derive(Clone, Copy)]
enum Listening {
    No,
    /// In `wait_for_human` now.
    Now,
    /// It heard nothing and has not called again: still so until then.
    Until(Instant),
}

/// An agent's place in the shared session.
struct Link {
    handle: SessionHandle,
    /// Whether it is in the session's presence.
    present: bool,
    /// Kept while attached: the session holds it weakly, and sends its
    /// events to the inbox until it is dropped.
    _events: mpsc::UnboundedSender<Outgoing>,
}

impl Link {
    fn leave(&self, client: &Value) {
        notify_session(&self.handle, client, LEAVE, client["id"].clone());
    }
}

/// What says whether an agent is here.
struct Here {
    calls: usize,
    streams: usize,
    /// It has opened an event stream, whose end says it has gone.
    streamed: bool,
    seen: Instant,
}

impl Here {
    fn idle(&self) -> bool {
        self.calls == 0 && self.streams == 0
    }

    fn gone(&self) -> bool {
        let after = if self.streamed {
            GONE_AFTER
        } else {
            QUIET_AFTER
        };
        self.idle() && self.seen.elapsed() > after
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        if let Some(link) = self.link.get_mut().take().filter(|link| link.present) {
            link.leave(&self.client);
        }
    }
}

impl Agent {
    pub(super) fn session(&self) -> &str {
        &self.session
    }

    pub(super) fn client(&self) -> &Value {
        &self.client
    }

    /// Its shared session, joined if it is not in it: on `initialize`, after
    /// it went quiet, or in a new one, its engine having stopped.
    async fn attach(&self, shared: &Shared) -> Result<SessionHandle, Error> {
        let mut link = self.link.lock().await;
        if let Some(link) = link.as_mut().filter(|link| !link.handle.is_closed()) {
            if !link.present {
                link.present = true;
                notify_session(&link.handle, &self.client, JOIN, self.client.clone());
            }
            return Ok(link.handle.clone());
        }
        let handle = shared
            .sessions
            .shared()
            .map_err(|e| internal(format!("cannot start a session: {e}")))?;
        let (events, heard) = mpsc::unbounded_channel();
        handle.listen(&events);
        tokio::spawn(Arc::clone(&self.inbox).listen(heard));
        handle.greet(&self.client).await?;
        *link = Some(Link {
            handle: handle.clone(),
            present: true,
            _events: events,
        });
        Ok(handle)
    }

    /// The question the session is about, empty if no one has written one:
    /// for what the agent is told as it joins.
    pub(super) async fn title(&self, shared: &Shared) -> Result<String, Error> {
        let handle = self.attach(shared).await?;
        let (_cancel, cancelled) = watch::channel(false);
        let (reply, answer) = oneshot::channel();
        handle.send(Job {
            client: Some(self.client.clone()),
            op: "title".into(),
            args: json!({}),
            parts: Vec::new(),
            cancel: cancelled,
            reply,
        });
        let said = answer.await.unwrap_or_else(|_| Err(crash()))?.result;
        Ok(said["title"].as_str().unwrap_or("").to_string())
    }

    /// It does something else than listen for the human, or nothing.
    fn stop_listening(&self, handle: &SessionHandle) {
        let was = std::mem::replace(&mut *lock(&self.listening), Listening::No);
        if !matches!(was, Listening::No) {
            notify_session(handle, &self.client, LISTENING, json!(false));
        }
    }

    /// An event stream it opened: it is here while the guard is kept.
    pub(super) fn stream(self: &Arc<Self>) -> StreamGuard {
        let mut here = lock(&self.here);
        here.streams += 1;
        here.streamed = true;
        StreamGuard(Arc::downgrade(self))
    }

    /// A tool call under way: request `id`.
    pub(super) fn turn(self: &Arc<Self>, shared: &Arc<Shared>, id: &Value) -> Turn {
        lock(&self.here).calls += 1;
        let (cancel, cancelled) = watch::channel(false);
        let id = id.to_string();
        lock(&self.running).insert(id.clone(), cancel);
        Turn {
            agent: Arc::clone(self),
            shared: Arc::clone(shared),
            id,
            cancelled,
        }
    }

    /// `notifications/cancelled`: stop what request `id` runs.
    pub(super) fn cancel(&self, id: &Value) {
        if let Some(cancel) = lock(&self.running).get(&id.to_string()) {
            cancel.send_replace(true);
        }
    }
}

/// An agent's open event stream.
pub(super) struct StreamGuard(Weak<Agent>);

impl Drop for StreamGuard {
    fn drop(&mut self) {
        if let Some(agent) = self.0.upgrade() {
            let mut here = lock(&agent.here);
            here.streams -= 1;
            here.seen = Instant::now();
        }
    }
}

/// A tool call: the operations it runs are the agent's, one after another.
/// Dropped before one replies (the client closed its connection), it
/// cancels it.
pub(super) struct Turn {
    agent: Arc<Agent>,
    shared: Arc<Shared>,
    id: String,
    cancelled: watch::Receiver<bool>,
}

impl Drop for Turn {
    fn drop(&mut self) {
        lock(&self.agent.running).remove(&self.id);
        let mut here = lock(&self.agent.here);
        here.calls -= 1;
        here.seen = Instant::now();
    }
}

impl Turn {
    /// The agent's client id.
    pub(super) fn me(&self) -> &str {
        self.agent.client["id"].as_str().unwrap_or("")
    }

    /// Run `op` on the shared session. While the human has the agents
    /// paused the session holds it: resumed soon, it runs; else it is given
    /// up, never having run, and the agent is told.
    pub(super) async fn op(&self, op: &str, args: Value) -> Result<Reply, Error> {
        let handle = self.agent.attach(&self.shared).await?;
        self.agent.stop_listening(&handle);
        let (give_up, given_up) = watch::channel(false);
        let (reply, mut answer) = oneshot::channel();
        handle.send(Job {
            client: Some(self.agent.client.clone()),
            op: op.to_string(),
            args,
            parts: Vec::new(),
            // Dropping `give_up` cancels it too.
            cancel: given_up,
            reply,
        });
        drop(handle);
        let mut cancelled = self.cancelled.clone();
        let mut stopping = self.shared.stopping.clone();
        let paused = self.agent.inbox.paused_for(PAUSE_WAIT);
        tokio::pin!(paused);
        loop {
            tokio::select! {
                biased;
                answer = &mut answer => return answer.unwrap_or_else(|_| Err(crash())),
                // Its reply says `cancelled`.
                Ok(_) = cancelled.wait_for(|c| *c), if !*give_up.borrow() => {
                    give_up.send_replace(true);
                    // Held, it would reply only once the agents resume.
                    if self.agent.inbox.paused() {
                        return Err(crate::session::cancelled());
                    }
                }
                _ = stopping.wait_for(|s| *s) => return Err(internal("the server stopped")),
                () = &mut paused => {
                    lock(&self.agent.inbox.state).refused = true;
                    return Err(Error {
                        kind: "paused",
                        message: "the human has paused the agents, and this did not run. Do not \
                                  retry it in a loop: call wait_for_human, which says when they \
                                  resume"
                            .into(),
                        span: None,
                    });
                }
            }
        }
    }

    /// What the human said since the agent last read it, waiting up to
    /// `wait` for something. Meanwhile its presence says that it listens.
    pub(super) async fn listen(&self, wait: Duration) -> Result<Heard, Error> {
        // Paused or not, it is in the session.
        let handle = self.agent.attach(&self.shared).await?;
        let mut ears = Ears {
            agent: &self.agent,
            handle,
            nothing: false,
        };
        if !wait.is_zero() {
            *lock(&self.agent.listening) = Listening::Now;
            notify_session(&ears.handle, &self.agent.client, LISTENING, json!(true));
        }
        let mut cancelled = self.cancelled.clone();
        let mut stopping = self.shared.stopping.clone();
        tokio::select! {
            biased;
            () = self.agent.inbox.filled() => {}
            _ = cancelled.wait_for(|c| *c) => return Err(crate::session::cancelled()),
            _ = stopping.wait_for(|s| *s) => return Err(internal("the server stopped")),
            () = tokio::time::sleep(wait) => {}
        }
        let heard = self.agent.inbox.take();
        ears.nothing = heard.items.is_empty();
        let notes = heard.items.iter().filter(|i| i.get("note").is_some());
        let notes: Vec<&Value> = notes.map(|note| &note["entry"]).collect();
        if !notes.is_empty() {
            notify_session(
                &ears.handle,
                &self.agent.client,
                READ,
                json!({"notes": notes}),
            );
        }
        Ok(heard)
    }

    /// The agent was given `what` of the human's to read (the session's
    /// [`read`](ursa_shell::session::Session::read)): the Record says so.
    pub(super) async fn read(&self, what: Value) -> Result<(), Error> {
        let handle = self.agent.attach(&self.shared).await?;
        notify_session(&handle, &self.agent.client, READ, what);
        Ok(())
    }

    /// How much the human said that the agent has not read.
    pub(super) fn unread(&self) -> usize {
        lock(&self.agent.inbox.state).items.len()
    }
}

/// An agent listening for the human, until it is dropped: with something
/// heard, the call cancelled or its connection closed, it no longer does.
struct Ears<'a> {
    agent: &'a Agent,
    handle: SessionHandle,
    nothing: bool,
}

impl Drop for Ears<'_> {
    fn drop(&mut self) {
        if !self.nothing {
            return self.agent.stop_listening(&self.handle);
        }
        let mut listening = lock(&self.agent.listening);
        if matches!(*listening, Listening::Now) {
            *listening = Listening::Until(Instant::now() + LISTENS_FOR);
        }
    }
}

/// What [`Turn::listen`] heard.
pub(super) struct Heard {
    pub(super) items: Vec<Value>,
    pub(super) missed: usize,
    pub(super) paused: bool,
}

/// What the human said to an agent, until it reads it: the notes they post,
/// and what they decide on its proposals and findings.
struct Inbox {
    /// The agent's client id.
    me: String,
    state: Mutex<InboxState>,
    changed: Notify,
}

#[derive(Default)]
struct InboxState {
    items: VecDeque<Value>,
    /// How many were dropped, unread, to make room.
    missed: usize,
    /// The human has the agents paused, and nothing of this one's runs.
    paused: bool,
    /// The agent was told so: tell it when they resume.
    refused: bool,
}

impl Inbox {
    fn new(me: &str) -> Inbox {
        Inbox {
            me: me.to_string(),
            state: Mutex::default(),
            changed: Notify::new(),
        }
    }

    /// Hear the session's events until the agent detaches.
    async fn listen(self: Arc<Self>, mut events: mpsc::UnboundedReceiver<Outgoing>) {
        while let Some(message) = events.recv().await {
            if let Outgoing::Event(event) = message {
                self.hear(&event);
            }
        }
    }

    fn hear(&self, event: &Value) {
        let mut state = lock(&self.state);
        let item = match event["event"].as_str() {
            Some("presence") => {
                let clients = event["clients"].as_array();
                let me = clients.and_then(|c| c.iter().find(|c| c["id"] == self.me.as_str()));
                let Some(me) = me else { return };
                // A request that was running goes on.
                let paused = me["state"] == "paused" && me.get("doing").is_none();
                let resumed = state.paused && !paused;
                state.paused = paused;
                (resumed && std::mem::take(&mut state.refused)).then(|| json!({"resumed": true}))
            }
            Some("activity") => note(event),
            Some("proposal") => self.decided(&event["proposal"], "proposal"),
            Some("finding") => self.decided(&event["finding"], "finding"),
            _ => return,
        };
        if let Some(item) = item {
            if state.items.len() == INBOX {
                state.items.pop_front();
                state.missed += 1;
            }
            state.items.push_back(item);
        }
        drop(state);
        self.changed.notify_waiters();
    }

    /// A decision on this agent's proposal or finding.
    fn decided(&self, value: &Value, what: &str) -> Option<Value> {
        let decided = matches!(
            value["state"].as_str(),
            Some("applied" | "declined" | "stale" | "kept" | "dismissed")
        );
        if !decided || value["by"]["id"] != self.me.as_str() {
            return None;
        }
        let mut item = json!({what: value["id"], "state": value["state"]});
        for key in ["summary", "command", "graph", "claim", "note"] {
            if let Some(v) = value.get(key).filter(|v| !v.is_null()) {
                item[key] = v.clone();
            }
        }
        Some(item)
    }

    fn paused(&self) -> bool {
        lock(&self.state).paused
    }

    fn take(&self) -> Heard {
        let mut state = lock(&self.state);
        Heard {
            items: std::mem::take(&mut state.items).into(),
            missed: std::mem::take(&mut state.missed),
            paused: state.paused,
        }
    }

    /// Once `ready` of the state.
    async fn until(&self, ready: impl Fn(&InboxState) -> bool) {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if ready(&lock(&self.state)) {
                return;
            }
            changed.await;
        }
    }

    /// Once there is something to read.
    async fn filled(&self) {
        self.until(|s| !s.items.is_empty()).await;
    }

    /// Once the agents have been paused for `wait` without a break.
    async fn paused_for(&self, wait: Duration) {
        loop {
            self.until(|s| s.paused).await;
            tokio::select! {
                () = self.until(|s| !s.paused) => {}
                () = tokio::time::sleep(wait) => return,
            }
        }
    }
}

/// A note a human posted, from its `activity` event.
fn note(entry: &Value) -> Option<Value> {
    if entry["op"] != "note" || entry["client"]["kind"] == "agent" {
        return None;
    }
    let mut item = json!({
        "note": entry["note"]["text"],
        "by": entry["client"]["name"],
        "entry": entry["id"],
    });
    if let Some(anchor) = entry["note"].get("anchor") {
        item["about"] = anchor.clone();
        // An agent knows nodes by their `keys`, not by the view's slots.
        let selection = item["about"].get_mut("selection");
        if let Some(selection) = selection.and_then(Value::as_object_mut) {
            if selection.contains_key("keys") {
                selection.remove("nodes");
            }
        }
    }
    Some(item)
}

fn internal(message: impl Into<String>) -> Error {
    Error {
        kind: "crash",
        message: message.into(),
        span: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_inbox_hears_the_human_and_not_agents() {
        let inbox = Inbox::new("c2");
        let note = |kind: &str| {
            json!({"event": "activity", "op": "note", "id": 7, "note": {"text": "why?"},
                   "client": {"id": "c1", "name": "You", "kind": kind}})
        };
        inbox.hear(&note("agent"));
        inbox.hear(&json!({"event": "activity", "op": "query", "client": {"kind": "human"}}));
        assert!(inbox.take().items.is_empty());
        inbox.hear(&note("human"));
        let decided = |by: &str, state: &str| {
            json!({"event": "proposal",
                   "proposal": {"id": "p1", "state": state, "by": {"id": by}, "note": "no"}})
        };
        inbox.hear(&decided("c3", "declined"));
        inbox.hear(&decided("c2", "previewing"));
        inbox.hear(&decided("c2", "declined"));
        assert_eq!(
            inbox.take().items,
            [
                json!({"note": "why?", "by": "You", "entry": 7}),
                json!({"proposal": "p1", "state": "declined", "note": "no"}),
            ]
        );
    }

    #[test]
    fn a_full_inbox_drops_the_oldest_and_says_so() {
        let inbox = Inbox::new("c2");
        for id in 0..INBOX + 3 {
            inbox.hear(&json!({"event": "activity", "op": "note", "id": id}));
        }
        let heard = inbox.take();
        assert_eq!((heard.items.len(), heard.missed), (INBOX, 3));
        assert_eq!(heard.items[0]["entry"], 3);
    }
}
