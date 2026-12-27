//! Sessions (`design/console.md` §3): each is an actor, a thread of its own
//! that owns a [`Session`] and runs its requests one at a time, in the order
//! they came, from every connection attached to it.
//!
//! `Shell` is built on single-threaded state (`Rc`, `RefCell`), so a session
//! never moves between threads. Its thread drives it on the engine's
//! multi-threaded runtime (`Handle::block_on`), inside a `LocalSet`: what the
//! engine spawns (DataFusion's partitions) runs on that runtime's workers, in
//! parallel, and only the session's own bookkeeping stays on its thread. The
//! engine's runtime is not the one the server's sockets run on, so a query
//! that keeps every core busy does not keep the server from reading a
//! `cancel`.
//!
//! **Cancelling** a request (§4.3's `cancel`) drops its future, which is
//! DataFusion's cancellation: the streams it was polling stop, and the tasks
//! they spawned are aborted. The shell is built for that (its Ctrl+C does the
//! same): a statement is taken from what was typed before it runs, so a
//! cancelled one leaves nothing behind. A graph kernel that runs without
//! yielding finishes first; its result is then dropped.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{json, Value};
use tokio::runtime::Handle;
use tokio::sync::{mpsc, oneshot, watch, Notify};
use ursa_shell::session::{Error, Options, Reply, Root, Session};

use crate::wire::Outgoing;
use crate::Config;

/// What the server's sessions are: rooted in the served directory (relative
/// paths in their queries, `.read` and `ATTACH` resolve under it), with
/// its database file, if it has one, and read-only if it is.
///
/// What `COPY … TO 'name'` writes depends on the session ([`Sessions`]):
/// the shell's page asks for a session of its own (`hello {session:
/// "new"}`), which keeps its copies in memory, at `memory://uploads/`, as
/// the browser demo does, so the page behaves alike on both (`.files` lists
/// them, and the e2e suite runs both); the shared session, the console's
/// and agents', writes them to disk under the root.
pub(crate) fn options(config: &Config) -> Options {
    Options {
        version: config.version.clone(),
        transport: "native",
        capabilities: vec!["cancel", "uploads", "detach"],
        // The files a page adds (`addFile`), and the shell's copies.
        uploads: true,
        root: Some(Root::Dir(config.root.clone())),
        copy_to_disk: false,
        database: config.database.clone(),
        read_only: config.read_only,
    }
}

/// A request for a session, and where its reply goes.
pub(crate) struct Job {
    /// Who sent it: its connection's `hello` `client`, which the session's
    /// history and `activity` events name.
    pub(crate) client: Option<Value>,
    pub(crate) op: String,
    pub(crate) args: Value,
    pub(crate) parts: Vec<Vec<u8>>,
    /// Becomes `true` (or its sender is dropped, when the connection closes)
    /// to cancel the request.
    pub(crate) cancel: watch::Receiver<bool>,
    pub(crate) reply: oneshot::Sender<Result<Reply, Error>>,
}

/// A session's address: where its requests go.
#[derive(Clone)]
pub(crate) struct SessionHandle {
    /// The session's id, which `hello` reports: `s1`, `s2`, …
    pub(crate) id: String,
    /// Whether it is the server's shared session.
    pub(crate) shared: bool,
    /// What the session said to its first `hello`: the shared session's
    /// later ones are answered with it, without waiting for its turn
    /// (`hello` bypasses the queue, §4.5).
    pub(crate) hello: Arc<OnceLock<Value>>,
    /// The session's root, which relative paths resolve against.
    pub(crate) root: Arc<str>,
    jobs: mpsc::UnboundedSender<Job>,
    /// Where the session's events go: every connection attached to it.
    listeners: Listeners,
    /// The request running now: its client, and what cancels it (a human's
    /// `cancel {client}`, §4.8).
    current: Current,
}

/// The request a session runs now, as [`SessionHandle::cancel_client`]
/// finds it: its client (`{id, name, kind}`) and its cancel.
type Current = Arc<Mutex<Option<(Value, watch::Sender<bool>)>>>;

/// The ops a host sends its session for a connection, not for a client:
/// joining and leaving (§4.8's presence), an agent's starting (`true`) or
/// ending to listen for the human, and what it read of the human's
/// ([`Session::read`]).
pub(crate) const JOIN: &str = "~join";
pub(crate) const LEAVE: &str = "~leave";
pub(crate) const LISTENING: &str = "~listening";
pub(crate) const READ: &str = "~read";

/// The connections attached to a session, as their writers' queues: weak,
/// so that a closed connection's writer still ends.
type Listeners = Arc<Mutex<Vec<mpsc::WeakUnboundedSender<Outgoing>>>>;

impl SessionHandle {
    /// Queue `job`. If the session has stopped (its engine panicked), the
    /// job is dropped, and its reply's receiver hears so.
    pub(crate) fn send(&self, job: Job) {
        let _ = self.jobs.send(job);
    }

    /// Send the session's events to `out` too, until it closes.
    pub(crate) fn listen(&self, out: &mpsc::UnboundedSender<Outgoing>) {
        let mut listeners = self.listeners.lock().unwrap_or_else(|e| e.into_inner());
        listeners.retain(|l| l.strong_count() > 0);
        listeners.push(out.downgrade());
    }

    /// Stop the request the agent client `id` runs now, if it runs one: a
    /// human's `cancel {client}`. Gives whether one was running.
    pub(crate) fn cancel_client(&self, id: &str) -> bool {
        let current = self.current.lock().unwrap_or_else(|e| e.into_inner());
        match &*current {
            Some((client, cancel)) if client["id"] == id && client["kind"] == "agent" => {
                cancel.send_replace(true);
                true
            }
            _ => false,
        }
    }

    /// Say `hello` as `client`, `{id, name, kind}`: the session's first is
    /// waited for, and a later one only joins it, as [`crate::wire`] does.
    pub(crate) async fn greet(&self, client: &Value) -> Result<(), Error> {
        if self.hello.get().is_some() {
            crate::wire::notify_session(self, client, JOIN, client.clone());
            return Ok(());
        }
        let (_cancel, cancelled) = watch::channel(false);
        let (reply, answer) = oneshot::channel();
        self.send(Job {
            client: Some(client.clone()),
            op: "hello".into(),
            args: json!({"protocol": 1, "session": "shared", "client": client}),
            parts: Vec::new(),
            cancel: cancelled,
            reply,
        });
        let hello = answer.await.unwrap_or_else(|_| Err(crash()))?;
        self.hello.get_or_init(|| hello.result);
        Ok(())
    }

    /// The session has stopped.
    pub(crate) fn is_closed(&self) -> bool {
        self.jobs.is_closed()
    }
}

/// The server's sessions: it makes new ones, and keeps the shared one.
pub(crate) struct Sessions {
    options: Options,
    engine: EngineRuntime,
    shared: Mutex<Option<SessionHandle>>,
    next: AtomicU64,
    /// The next client's number: connections are `c1`, `c2`, … (§4.8).
    clients: AtomicU64,
    live: Arc<Live>,
}

impl Sessions {
    pub(crate) fn new(options: Options, live: Arc<Live>) -> std::io::Result<Sessions> {
        let engine = tokio::runtime::Builder::new_multi_thread()
            .thread_name("ursa-engine")
            .enable_all()
            .build()?;
        Ok(Sessions {
            options,
            engine: EngineRuntime(Some(engine)),
            shared: Mutex::new(None),
            next: AtomicU64::new(1),
            clients: AtomicU64::new(1),
            live,
        })
    }

    /// A new connection's client id.
    pub(crate) fn client_id(&self) -> String {
        format!("c{}", self.clients.fetch_add(1, Ordering::Relaxed))
    }

    /// A new session, for one connection: it ends when that connection's
    /// handle is dropped. Without `database` it does not open the server's
    /// database file, so what it defines is in memory, and the file stays
    /// free for the session that has it.
    pub(crate) fn new_session(&self, database: bool) -> std::io::Result<SessionHandle> {
        self.spawn(false, database)
    }

    /// The shared session, started on first use, and again if its engine
    /// stopped.
    pub(crate) fn shared(&self) -> std::io::Result<SessionHandle> {
        let mut shared = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        match &*shared {
            Some(handle) if !handle.is_closed() => Ok(handle.clone()),
            _ => {
                let handle = self.spawn(true, true)?;
                *shared = Some(handle.clone());
                Ok(handle)
            }
        }
    }

    /// Let go of the shared session: it ends once no connection holds it.
    pub(crate) fn close(&self) {
        self.shared.lock().unwrap_or_else(|e| e.into_inner()).take();
    }

    fn spawn(&self, shared: bool, database: bool) -> std::io::Result<SessionHandle> {
        let id = format!("s{}", self.next.fetch_add(1, Ordering::Relaxed));
        let (jobs, queue) = mpsc::unbounded_channel();
        let engine = self.engine.handle();
        let listeners = Listeners::default();
        let current = Current::default();
        // The shared session writes its copies to disk; one of a page's
        // own keeps them in memory ([`options`]).
        let options = Options {
            copy_to_disk: shared,
            database: self.options.database.clone().filter(|_| database),
            ..self.options.clone()
        };
        let actor = Actor {
            runtime: engine,
            options,
            queue,
            listeners: Arc::clone(&listeners),
            current: Arc::clone(&current),
            live: self.live.enter(),
        };
        actor.spawn(&id)?;
        let root = match &self.options.root {
            Some(Root::Dir(dir)) => dir.display().to_string(),
            Some(Root::Url(url)) => url.to_string(),
            None => String::new(),
        };
        Ok(SessionHandle {
            id,
            shared,
            hello: Arc::default(),
            root: root.into(),
            jobs,
            listeners,
            current,
        })
    }
}

/// A session's thread, before it starts.
struct Actor {
    runtime: Handle,
    options: Options,
    queue: mpsc::UnboundedReceiver<Job>,
    listeners: Listeners,
    current: Current,
    live: LiveGuard,
}

impl Actor {
    /// Run the session on a thread of its own until every handle to it is
    /// dropped. A panic in the engine ends it too: the requests waiting
    /// then get no reply, which their connections report as a `crash`.
    ///
    /// After each request, the events it caused (`catalog`, `activity`) go to every
    /// connection attached to the session, and then its reply: a
    /// connection's writer takes them in that order (§4.5).
    fn spawn(self, id: &str) -> std::io::Result<()> {
        let Actor {
            runtime,
            options,
            mut queue,
            listeners,
            current,
            live,
        } = self;
        std::thread::Builder::new()
            .name(format!("ursa-session-{id}"))
            .spawn(move || {
                let _live = live;
                let local = tokio::task::LocalSet::new();
                runtime.block_on(local.run_until(async move {
                    let mut session = Session::new(options);
                    // What starts with a request (its running `activity`,
                    // `presence`) goes out at once.
                    let early = Arc::clone(&listeners);
                    session.set_notify(Box::new(move |event| {
                        broadcast(&early, &event.to_json());
                    }));
                    // An agent's requests, held while the agents are paused.
                    let mut held: VecDeque<Job> = VecDeque::new();
                    loop {
                        let job = match held.pop_front() {
                            Some(job) if !session.agents_paused() => job,
                            other => {
                                if let Some(job) = other {
                                    held.push_front(job);
                                }
                                match queue.recv().await {
                                    Some(job) => job,
                                    None => break,
                                }
                            }
                        };
                        // Joining, leaving, listening, reading and saying
                        // hello are never held, nor is asking for the
                        // session's title, which an agent does as it joins.
                        let holdable = !matches!(
                            job.op.as_str(),
                            LEAVE | JOIN | LISTENING | READ | "hello" | "title"
                        );
                        if session.agents_paused() && is_agent(&job) && holdable {
                            held.push_back(job);
                            continue;
                        }
                        // The shared session's connections take turns: each
                        // request is its own client's.
                        session.set_client(job.client.clone());
                        let outcome = match job.op.as_str() {
                            JOIN => {
                                session.join(&job.args);
                                Ok(Reply::default())
                            }
                            LEAVE => {
                                session.leave(job.args.as_str().unwrap_or(""));
                                Ok(Reply::default())
                            }
                            LISTENING => {
                                let id = job.client.as_ref().and_then(|c| c["id"].as_str());
                                session.listening(id.unwrap_or(""), job.args == true);
                                Ok(Reply::default())
                            }
                            READ => {
                                session.read(&job.args);
                                Ok(Reply::default())
                            }
                            _ => {
                                let (cancel, cancelled) = watch::channel(false);
                                *current.lock().unwrap_or_else(|e| e.into_inner()) =
                                    job.client.clone().map(|c| (c, cancel));
                                let outcome = run(
                                    &mut session,
                                    job.op,
                                    job.args,
                                    job.parts,
                                    job.cancel,
                                    cancelled,
                                )
                                .await;
                                current.lock().unwrap_or_else(|e| e.into_inner()).take();
                                // Dropped halfway: the session hears that it ended.
                                if matches!(&outcome, Err(e) if e.kind == "cancelled") {
                                    session.dropped();
                                }
                                outcome
                            }
                        };
                        for event in session.take_events().await {
                            broadcast(&listeners, &event.to_json());
                        }
                        // The connection may have closed meanwhile.
                        let _ = job.reply.send(outcome);
                    }
                }));
            })?;
        Ok(())
    }
}

/// Whether `job` is an agent client's (§4.8: `agent.pause` holds them).
fn is_agent(job: &Job) -> bool {
    job.client.as_ref().is_some_and(|c| c["kind"] == "agent")
}

/// Send `event` to every connection still attached.
fn broadcast(listeners: &Listeners, event: &Value) {
    let mut listeners = listeners.lock().unwrap_or_else(|e| e.into_inner());
    listeners.retain(|l| match l.upgrade() {
        Some(out) => out.send(Outgoing::Event(event.clone())).is_ok(),
        None => false,
    });
}

/// Run one request, unless it is cancelled first.
async fn run(
    session: &mut Session,
    op: String,
    args: Value,
    parts: Vec<Vec<u8>>,
    mut cancel: watch::Receiver<bool>,
    mut stopped: watch::Receiver<bool>,
) -> Result<Reply, Error> {
    if *cancel.borrow() {
        return Err(cancelled());
    }
    tokio::select! {
        biased;
        // Cancelled, or the connection that sent it closed: no one wants
        // the reply.
        _ = cancel.wait_for(|c| *c) => Err(cancelled()),
        // A human stopped this agent's request.
        // (A request with no client has no one to stop it: its sender is
        // gone, which is not a stop.)
        _ = async {
            if stopped.wait_for(|c| *c).await.is_err() {
                std::future::pending::<()>().await;
            }
        } => Err(cancelled()),
        outcome = session.handle(&op, args, parts) => outcome,
    }
}

/// The reply to a cancelled request.
pub(crate) fn cancelled() -> Error {
    Error {
        kind: "cancelled",
        message: "cancelled".into(),
        span: None,
    }
}

/// The reply to a request whose session stopped.
pub(crate) fn crash() -> Error {
    Error {
        kind: "crash",
        message: "the engine stopped".into(),
        span: None,
    }
}

/// The runtime the sessions' engines run on. Dropped, it stops without
/// waiting for its tasks: it may be dropped inside the server's runtime.
struct EngineRuntime(Option<tokio::runtime::Runtime>);

impl EngineRuntime {
    fn handle(&self) -> Handle {
        self.0
            .as_ref()
            .expect("the engine's runtime")
            .handle()
            .clone()
    }
}

impl Drop for EngineRuntime {
    fn drop(&mut self) {
        if let Some(runtime) = self.0.take() {
            runtime.shutdown_background();
        }
    }
}

/// A count of what is still running (connections and sessions), for a
/// graceful shutdown to wait on.
#[derive(Default)]
pub(crate) struct Live {
    count: AtomicUsize,
    idle: Notify,
}

impl Live {
    /// Count one more until the guard is dropped.
    pub(crate) fn enter(self: &Arc<Self>) -> LiveGuard {
        self.count.fetch_add(1, Ordering::SeqCst);
        LiveGuard(Arc::clone(self))
    }

    /// Once nothing is running.
    pub(crate) async fn idle(&self) {
        loop {
            let notified = self.idle.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.count.load(Ordering::SeqCst) == 0 {
                return;
            }
            notified.await;
        }
    }
}

/// One running thing, counted by [`Live`].
pub(crate) struct LiveGuard(Arc<Live>);

impl Drop for LiveGuard {
    fn drop(&mut self) {
        if self.0.count.fetch_sub(1, Ordering::SeqCst) == 1 {
            self.0.idle.notify_waiters();
        }
    }
}
