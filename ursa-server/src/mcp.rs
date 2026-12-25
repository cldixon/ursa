//! The MCP endpoint (`design/console.md` §9): `/mcp`, where an agent such as
//! Claude Code joins the server's shared session. MCP to the agent, and the
//! session protocol to the session: each MCP connection is a client of kind
//! `agent` ([`agents`]), and each tool runs the operations a page would
//! ([`tools`]), so what an agent does is in the Record as any client's is.
//!
//! **The transport** is MCP's Streamable HTTP, revisions 2025-06-18 and
//! 2025-11-25: a JSON-RPC message in a `POST`, answered in JSON, in a session
//! `initialize` starts (`Mcp-Session-Id`). Revision 2026-07-28 has no
//! sessions, and so nothing that says a client has come or gone, which
//! presence needs; a client that opens with it is refused with a plain 400,
//! on which the revision says to go back to `initialize` (Claude Code does).
//!
//! A `GET` opens an event stream that never carries an event: it is how the
//! server hears that an agent has gone, as most do not say so (`DELETE`).
//!
//! **Who may reach it.** The guard every request passes (`Host`), then:
//! `Origin`, if there is one, must be the server's own, and the run's token
//! must come as `Authorization: Bearer`. A program that is not a browser
//! sends no `Origin`, so its absence is allowed here, unlike on `/session`:
//! what `Origin` guards there is the cookie, which a browser sends by itself,
//! and this endpoint takes neither the cookie nor `?token=`. A page of
//! another site cannot send the header without a CORS preflight, which
//! nothing here answers.

// A refusal is the response itself, made once per request and sent.
#![allow(clippy::result_large_err)]

mod agents;
mod tools;

use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::header::{HeaderMap, HeaderValue, CONTENT_TYPE, ORIGIN, WWW_AUTHENTICATE};
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::Router;
use serde_json::{json, Value};

use self::agents::{Agent, StreamGuard};
pub(crate) use self::agents::{Agents, SWEEP};
use crate::security::{bearer_ok, origin_ok};
use crate::Shared;

/// The endpoint's path.
pub(crate) const PATH: &str = "/mcp";

/// The revisions it speaks, the newest first.
const VERSIONS: [&str; 2] = ["2025-11-25", "2025-06-18"];

const SESSION: &str = "mcp-session-id";
const VERSION: &str = "mcp-protocol-version";

// JSON-RPC's error codes.
const PARSE_ERROR: i32 = -32700;
const INVALID_REQUEST: i32 = -32600;
const METHOD_NOT_FOUND: i32 = -32601;
const INVALID_PARAMS: i32 = -32602;

pub(crate) fn routes() -> Router<Arc<Shared>> {
    Router::new().route(PATH, post(message).get(listen).delete(end))
}

/// The configuration that connects an agent to this server: the `mcpServers`
/// JSON that Claude Code's `--mcp-config` and other clients read. It holds
/// the token.
pub(crate) fn config(url: &str, token: &str) -> String {
    let config = json!({"mcpServers": {"ursa": {
        "type": "http",
        "url": url,
        "headers": {"Authorization": format!("Bearer {token}")},
    }}});
    format!("{config:#}\n")
}

/// Refuse a request that may not reach the endpoint.
fn allowed(shared: &Shared, headers: &HeaderMap) -> Result<(), Response> {
    if headers.contains_key(ORIGIN) && !origin_ok(headers, shared.port) {
        return Err((StatusCode::FORBIDDEN, "this page may not use /mcp\n").into_response());
    }
    if !bearer_ok(shared, headers) {
        let mut response = (
            StatusCode::UNAUTHORIZED,
            "/mcp needs Authorization: Bearer and the token this run of ursa serve printed\n",
        )
            .into_response();
        response
            .headers_mut()
            .insert(WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        return Err(response);
    }
    if *shared.stopping.borrow() {
        return Err((StatusCode::SERVICE_UNAVAILABLE, "the server is stopping\n").into_response());
    }
    // Without the header, the session's own revision.
    let version = headers.get(VERSION).map(|v| v.to_str().unwrap_or(""));
    if version.is_some_and(|v| !VERSIONS.contains(&v)) {
        return Err(refuse(
            StatusCode::BAD_REQUEST,
            &format!(
                "this server speaks MCP {}: start with initialize",
                VERSIONS.join(" and ")
            ),
        ));
    }
    Ok(())
}

/// The agent whose session the request names.
fn agent_of(shared: &Shared, headers: &HeaderMap) -> Result<Arc<Agent>, Response> {
    let Some(id) = headers.get(SESSION).and_then(|v| v.to_str().ok()) else {
        return Err(refuse(
            StatusCode::BAD_REQUEST,
            "no Mcp-Session-Id: start with initialize",
        ));
    };
    // 404 tells the client to start a new session.
    shared.agents.get(id).ok_or_else(|| {
        refuse(
            StatusCode::NOT_FOUND,
            "no such MCP session: initialize again",
        )
    })
}

/// `POST /mcp`: one JSON-RPC message.
async fn message(State(shared): State<Arc<Shared>>, headers: HeaderMap, body: Bytes) -> Response {
    if let Err(refused) = allowed(&shared, &headers) {
        return refused;
    }
    let message: Value = match serde_json::from_slice(&body) {
        Ok(message) => message,
        Err(e) => {
            let e = error(&Value::Null, PARSE_ERROR, &format!("not JSON: {e}"));
            return reply(StatusCode::BAD_REQUEST, &e);
        }
    };
    let id = message.get("id").filter(|id| !id.is_null());
    let method = message.get("method").and_then(Value::as_str);
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    if method == Some("initialize") && id.is_some() {
        return initialize(&shared, id.unwrap_or(&Value::Null), &params).await;
    }
    if !message.is_object() || method.is_none() && id.is_none() {
        return refuse(
            StatusCode::BAD_REQUEST,
            "the body is one JSON-RPC request, notification or response",
        );
    }
    let agent = match agent_of(&shared, &headers) {
        Ok(agent) => agent,
        Err(refused) => return refused,
    };
    let (Some(id), Some(method)) = (id, method) else {
        // A notification, or a response (to nothing: the server asks
        // nothing of its clients).
        if method == Some("notifications/cancelled") {
            agent.cancel(&params["requestId"]);
        }
        return StatusCode::ACCEPTED.into_response();
    };
    let answer = match method {
        "ping" => result(id, json!({})),
        "tools/list" => result(id, json!({"tools": tools::list(shared.config.read_only)})),
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or("");
            if !tools::exists(name) {
                error(id, INVALID_PARAMS, &format!("unknown tool: {name}"))
            } else {
                // Dropped with this future when the client closes the
                // connection, which cancels what the call runs.
                let turn = agent.turn(&shared, id);
                let args = params.get("arguments").cloned().unwrap_or(json!({}));
                result(id, tools::call(&turn, name, &args).await)
            }
        }
        _ => error(id, METHOD_NOT_FOUND, &format!("unknown method: {method}")),
    };
    reply(StatusCode::OK, &answer)
}

/// `initialize`: a new MCP session, whose agent joins the shared session.
async fn initialize(shared: &Arc<Shared>, id: &Value, params: &Value) -> Response {
    // The client's revision if the server speaks it, else the server's
    // newest, which the client takes or leaves.
    let asked = params["protocolVersion"].as_str().unwrap_or("");
    let version = VERSIONS
        .into_iter()
        .find(|v| *v == asked)
        .unwrap_or(VERSIONS[0]);
    let agent = match shared.agents.start(shared, &params["clientInfo"]).await {
        Ok(agent) => agent,
        Err(e) => {
            let e = error(id, -32603, &e.message);
            return reply(StatusCode::OK, &e);
        }
    };
    // Without it the agent still joins: `record` has the question too.
    let title = agent.title(shared).await.unwrap_or_default();
    let mut response = reply(
        StatusCode::OK,
        &result(
            id,
            json!({
                "protocolVersion": version,
                "capabilities": {"tools": {}},
                "serverInfo": {
                    "name": "ursa",
                    "title": "Ursa Console",
                    "version": shared.config.version,
                },
                "instructions": tools::instructions(shared, agent.client(), &title),
            }),
        ),
    );
    // Base64url, so a header's value.
    if let Ok(session) = HeaderValue::from_str(agent.session()) {
        response.headers_mut().insert(SESSION, session);
    }
    response
}

/// `GET /mcp`: an event stream with no events, only comments that keep it
/// open. While it is, the agent is here.
async fn listen(State(shared): State<Arc<Shared>>, headers: HeaderMap) -> Response {
    if let Err(refused) = allowed(&shared, &headers) {
        return refused;
    }
    let agent = match agent_of(&shared, &headers) {
        Ok(agent) => agent,
        Err(refused) => return refused,
    };
    let here: StreamGuard = agent.stream();
    drop(agent);
    let mut stopping = shared.stopping.clone();
    let quiet = futures::stream::once(async move {
        let _here = here;
        let _ = stopping.wait_for(|s| *s).await;
        Ok::<_, Infallible>(Event::default().comment("the server stopped"))
    });
    Sse::new(quiet)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
        .into_response()
}

/// `DELETE /mcp`: the agent leaves.
async fn end(State(shared): State<Arc<Shared>>, headers: HeaderMap) -> Response {
    if let Err(refused) = allowed(&shared, &headers) {
        return refused;
    }
    match agent_of(&shared, &headers) {
        Ok(agent) => {
            shared.agents.end(agent.session());
            StatusCode::NO_CONTENT.into_response()
        }
        Err(refused) => refused,
    }
}

fn result(id: &Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn error(id: &Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// A refusal by its HTTP status, with a JSON-RPC error that says why.
fn refuse(status: StatusCode, message: &str) -> Response {
    reply(status, &error(&Value::Null, INVALID_REQUEST, message))
}

fn reply(status: StatusCode, message: &Value) -> Response {
    (
        status,
        [(CONTENT_TYPE, HeaderValue::from_static("application/json"))],
        message.to_string(),
    )
        .into_response()
}
