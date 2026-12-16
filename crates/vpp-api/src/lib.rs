// SPDX-License-Identifier: MIT OR Apache-2.0
//! The local JSON API (ADR-006).
//!
//! [`handle`] is a pure function from request to response, so every route is
//! tested without a socket. [`run_server`] is a thin `tiny_http` loop around it.
//! Every route except `GET /v1/health` requires `Authorization: Bearer <token>`.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use serde_json::{json, Value};
use tracing::error;
use uuid::Uuid;
use vpp_core::policy::Policy;
use vpp_orchestrator::{replay_audit, Orchestrator, OrchestratorError};
use vpp_store::{ChainedEntry, Store, StoreError};

pub mod setup;

/// Largest request body accepted, in bytes.
pub const MAX_BODY_BYTES: usize = 64 * 1024;

/// Largest page of audit entries a single request may ask for.
pub const MAX_AUDIT_LIMIT: u32 = 500;

impl<S: Store> std::fmt::Debug for ApiState<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ApiState")
            .field("token", &"***")
            .finish_non_exhaustive()
    }
}

pub struct ApiState<S: Store> {
    orchestrator: Arc<Mutex<Orchestrator<S>>>,
    token: String,
    ui_dir: Option<PathBuf>,
}

impl<S: Store> ApiState<S> {
    /// Fails if the token is empty: there is no anonymous mode.
    pub fn new(
        orchestrator: Arc<Mutex<Orchestrator<S>>>,
        token: impl Into<String>,
    ) -> Result<Self, String> {
        let token = token.into();
        if token.is_empty() {
            return Err("the API token must not be empty".to_owned());
        }
        Ok(Self {
            orchestrator,
            token,
            ui_dir: None,
        })
    }

    /// Serves the static UI from `dir` at paths outside `/v1/`.
    pub fn with_ui_dir(mut self, dir: PathBuf) -> Self {
        self.ui_dir = Some(dir);
        self
    }
}

#[derive(Debug, Clone)]
pub struct Request {
    pub method: String,
    pub path: String,
    /// The raw `Authorization` header value, if sent.
    pub authorization: Option<String>,
    pub body: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Response {
    pub status: u16,
    pub body: Value,
}

#[derive(Debug)]
enum ApiError {
    BadRequest(String),
    Unauthorized,
    NotFound(String),
    Conflict(String),
    Internal(String),
}

impl ApiError {
    fn response(self) -> Response {
        let (status, message) = match self {
            Self::BadRequest(m) => (400, m),
            Self::Unauthorized => (401, "missing or invalid bearer token".to_owned()),
            Self::NotFound(m) => (404, m),
            Self::Conflict(m) => (409, m),
            Self::Internal(m) => (500, m),
        };
        Response {
            status,
            body: json!({ "error": message }),
        }
    }
}

impl From<StoreError> for ApiError {
    fn from(e: StoreError) -> Self {
        match e {
            StoreError::Invalid(v) => Self::BadRequest(v.to_string()),
            StoreError::Conflict(m) => Self::Conflict(m),
            StoreError::NotFound(m) => Self::NotFound(m),
            other => {
                error!(error = %other, "storage error");
                Self::Internal("internal storage error".to_owned())
            }
        }
    }
}

impl From<OrchestratorError> for ApiError {
    fn from(e: OrchestratorError) -> Self {
        match e {
            OrchestratorError::Store(s) => s.into(),
            OrchestratorError::UnknownEvent(id) => Self::NotFound(format!("no audit event {id}")),
            OrchestratorError::CorruptInputs(id, _) => {
                error!(%id, "stored replay inputs are corrupt");
                Self::Internal("stored replay inputs are corrupt".to_owned())
            }
            OrchestratorError::Duplicate(id) => {
                Self::Conflict(format!("device {id} is already registered"))
            }
        }
    }
}

type ApiResult = Result<Response, ApiError>;

fn ok(status: u16, body: Value) -> ApiResult {
    Ok(Response { status, body })
}

fn to_value<T: Serialize>(value: &T) -> Result<Value, ApiError> {
    serde_json::to_value(value).map_err(|e| ApiError::Internal(format!("encoding failed: {e}")))
}

fn with_orchestrator<S: Store, T>(
    state: &ApiState<S>,
    f: impl FnOnce(&Orchestrator<S>) -> Result<T, ApiError>,
) -> Result<T, ApiError> {
    let guard = state
        .orchestrator
        .lock()
        .map_err(|_| ApiError::Internal("orchestrator lock poisoned".to_owned()))?;
    f(&guard)
}

/// Routes one request. Never panics on bad input.
pub fn handle<S: Store>(state: &ApiState<S>, req: &Request) -> Response {
    let (path, query) = req.path.split_once('?').unwrap_or((req.path.as_str(), ""));
    let segments: Vec<&str> = path.trim_matches('/').split('/').collect();

    if req.method == "GET" && segments == ["v1", "health"] {
        return Response {
            status: 200,
            body: json!({ "status": "ok", "schema_version": vpp_core::SCHEMA_VERSION }),
        };
    }
    if !authorized(&state.token, req.authorization.as_deref()) {
        return ApiError::Unauthorized.response();
    }
    match route(state, req, &segments, query) {
        Ok(response) => response,
        Err(e) => e.response(),
    }
}

fn route<S: Store>(
    state: &ApiState<S>,
    req: &Request,
    segments: &[&str],
    query: &str,
) -> ApiResult {
    match (req.method.as_str(), segments) {
        ("GET", ["v1", "devices"]) => {
            let devices = with_orchestrator(state, |o| Ok(o.store().list_devices()?))?;
            ok(200, to_value(&devices)?)
        }
        ("GET", ["v1", "devices", id, "telemetry"]) => {
            let id = parse_id(id)?;
            let latest = with_orchestrator(state, |o| Ok(o.store().latest_telemetry(id)?))?;
            match latest {
                Some(latest) => ok(200, to_value(&latest)?),
                None => Err(ApiError::NotFound(format!("no telemetry for device {id}"))),
            }
        }
        ("GET", ["v1", "devices", id, "audit"]) => {
            let id = parse_id(id)?;
            let limit = query_limit(query)?;
            let entries =
                with_orchestrator(state, |o| Ok(o.store().audit_for_device(id, limit)?))?;
            ok(200, Value::Array(entries.iter().map(entry_json).collect()))
        }
        ("GET", ["v1", "audit", "verify"]) => {
            let report = with_orchestrator(state, |o| Ok(o.store().verify_audit_chain()?))?;
            ok(
                200,
                json!({
                    "entries": report.entries,
                    "intact": report.is_intact(),
                    "first_broken_seq": report.first_broken_seq,
                }),
            )
        }
        ("GET", ["v1", "audit", id, "explain"]) => {
            let id = parse_id(id)?;
            let entry = with_orchestrator(state, |o| Ok(o.store().audit_entry(id)?))?
                .ok_or_else(|| ApiError::NotFound(format!("no audit event {id}")))?;
            ok(200, json!({ "explanation": entry.event.explain() }))
        }
        ("POST", ["v1", "audit", id, "replay"]) => {
            let id = parse_id(id)?;
            let check = with_orchestrator(state, |o| Ok(replay_audit(o.store(), id)?))?;
            ok(
                200,
                json!({
                    "event_id": check.event_id,
                    "matches": check.matches,
                    "replayed": check.replayed,
                }),
            )
        }
        ("GET", ["v1", "policies"]) => {
            let policies = with_orchestrator(state, |o| Ok(o.store().list_policies()?))?;
            ok(200, to_value(&policies)?)
        }
        ("POST", ["v1", "policies"]) => {
            let policy: Policy = parse_body(req)?;
            with_orchestrator(state, |o| Ok(o.store().save_policy(&policy)?))?;
            ok(201, to_value(&policy)?)
        }
        ("GET", ["v1", "policies", id, "history"]) => {
            let history = with_orchestrator(state, |o| Ok(o.store().policy_history(id)?))?;
            ok(200, to_value(&history)?)
        }
        ("POST", ["v1", "policies", id, "rollback", version]) => {
            let version: u32 = version.parse().map_err(|_| {
                ApiError::BadRequest(format!("'{version}' is not a version number"))
            })?;
            let restored =
                with_orchestrator(state, |o| Ok(o.store().rollback_policy(id, version)?))?;
            ok(201, to_value(&restored)?)
        }
        ("GET", ["v1", "prices", icp]) => {
            let icp =
                vpp_core::units::Icp::new(*icp).map_err(|e| ApiError::BadRequest(e.to_string()))?;
            let since = query_since(query)?;
            let rates = with_orchestrator(state, |o| Ok(o.store().rate_history(&icp, since)?))?;
            ok(200, to_value(&rates)?)
        }
        ("GET", ["v1", "metrics"]) => {
            let m = with_orchestrator(state, |o| Ok(o.metrics()))?;
            ok(
                200,
                json!({
                    "cycles": m.cycles,
                    "dispatched": m.dispatched,
                    "held": m.held,
                    "poll_failures": m.poll_failures,
                    "dispatch_failures": m.dispatch_failures,
                    "audit_failures": m.audit_failures,
                }),
            )
        }
        ("GET", ["v1", "emergency-stop"]) => {
            let engaged = with_orchestrator(state, |o| Ok(o.emergency_stop_engaged()))?;
            ok(200, json!({ "engaged": engaged }))
        }
        ("POST", ["v1", "emergency-stop"]) => {
            with_orchestrator(state, |o| {
                o.engage_emergency_stop();
                Ok(())
            })?;
            ok(200, json!({ "engaged": true }))
        }
        ("DELETE", ["v1", "emergency-stop"]) => {
            with_orchestrator(state, |o| {
                o.release_emergency_stop();
                Ok(())
            })?;
            ok(200, json!({ "engaged": false }))
        }
        _ => Err(ApiError::NotFound(format!(
            "no route for {} {}",
            req.method, req.path
        ))),
    }
}

/// Reads `since=RFC 3339 timestamp` from the query. Defaults to 24 hours ago.
fn query_since(query: &str) -> Result<chrono::DateTime<chrono::Utc>, ApiError> {
    for pair in query.split('&') {
        if let Some(value) = pair.strip_prefix("since=") {
            return chrono::DateTime::parse_from_rfc3339(value)
                .map(|t| t.with_timezone(&chrono::Utc))
                .map_err(|_| {
                    ApiError::BadRequest(format!("since '{value}' is not an RFC 3339 time"))
                });
        }
    }
    Ok(chrono::Utc::now() - chrono::Duration::hours(24))
}

/// Serves a file from `dir`. Refuses any path that leaves `dir`.
pub fn static_file(dir: &Path, url_path: &str) -> Option<(Vec<u8>, &'static str)> {
    let relative = match url_path.trim_start_matches('/') {
        "" => "index.html",
        other => other,
    };
    if relative
        .split('/')
        .any(|seg| seg.is_empty() || seg == "." || seg == "..")
        || relative.contains('\\')
    {
        return None;
    }
    let root = dir.canonicalize().ok()?;
    let candidate = root.join(relative).canonicalize().ok()?;
    if !candidate.starts_with(&root) || !candidate.is_file() {
        return None;
    }
    let content_type = match candidate.extension().and_then(|e| e.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("wasm") => "application/wasm",
        Some("json") | Some("webmanifest") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        _ => "application/octet-stream",
    };
    std::fs::read(&candidate)
        .ok()
        .map(|bytes| (bytes, content_type))
}

fn entry_json(entry: &ChainedEntry) -> Value {
    json!({
        "seq": entry.seq,
        "prev_hash": entry.prev_hash,
        "hash": entry.hash,
        "has_replay_inputs": entry.inputs_json.is_some(),
        "event": entry.event,
    })
}

fn parse_id(text: &str) -> Result<Uuid, ApiError> {
    Uuid::parse_str(text).map_err(|_| ApiError::BadRequest(format!("'{text}' is not a valid id")))
}

fn parse_body<T: serde::de::DeserializeOwned>(req: &Request) -> Result<T, ApiError> {
    serde_json::from_slice(&req.body)
        .map_err(|e| ApiError::BadRequest(format!("invalid request body: {e}")))
}

/// Reads `limit=N` from the query string. Defaults to 50; capped at [`MAX_AUDIT_LIMIT`].
fn query_limit(query: &str) -> Result<u32, ApiError> {
    for pair in query.split('&') {
        if let Some(value) = pair.strip_prefix("limit=") {
            let n: u32 = value
                .parse()
                .map_err(|_| ApiError::BadRequest(format!("limit '{value}' is not a number")))?;
            if n == 0 || n > MAX_AUDIT_LIMIT {
                return Err(ApiError::BadRequest(format!(
                    "limit must be between 1 and {MAX_AUDIT_LIMIT}"
                )));
            }
            return Ok(n);
        }
    }
    Ok(50)
}

/// Compares the presented bearer token with the configured one without
/// short-circuiting on the first differing byte.
fn authorized(expected: &str, header: Option<&str>) -> bool {
    let Some(presented) = header.and_then(|h| h.strip_prefix("Bearer ")) else {
        return false;
    };
    let (a, b) = (presented.as_bytes(), expected.as_bytes());
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Serves requests until the listener closes. Blocks the calling thread.
pub fn run_server<S: Store>(state: &ApiState<S>, server: tiny_http::Server) {
    for mut request in server.incoming_requests() {
        let response = answer(state, &mut request);
        if let Err(e) = request.respond(response) {
            error!(error = %e, "failed to write response");
        }
    }
}

fn answer<S: Store>(
    state: &ApiState<S>,
    request: &mut tiny_http::Request,
) -> tiny_http::Response<std::io::Cursor<Vec<u8>>> {
    if request.method() == &tiny_http::Method::Get && !request.url().starts_with("/v1/") {
        if let Some(dir) = &state.ui_dir {
            let path = request.url().split('?').next().unwrap_or("/").to_owned();
            return match static_file(dir, &path) {
                Some((bytes, content_type)) => {
                    let mut out = tiny_http::Response::from_data(bytes);
                    if let Ok(header) =
                        tiny_http::Header::from_bytes(&b"Content-Type"[..], content_type.as_bytes())
                    {
                        out = out.with_header(header);
                    }
                    out
                }
                None => plain(404, "not found"),
            };
        }
    }
    let mut body = Vec::new();
    let read = request
        .as_reader()
        .take(MAX_BODY_BYTES as u64 + 1)
        .read_to_end(&mut body);
    if read.is_err() {
        return plain(400, "could not read request body");
    }
    if body.len() > MAX_BODY_BYTES {
        return plain(413, "request body too large");
    }
    let authorization = request
        .headers()
        .iter()
        .find(|h| h.field.equiv("Authorization"))
        .map(|h| h.value.as_str().to_owned());
    let req = Request {
        method: request.method().as_str().to_owned(),
        path: request.url().to_owned(),
        authorization,
        body,
    };
    let response = handle(state, &req);
    let json_header = tiny_http::Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..]);
    let mut out = tiny_http::Response::from_string(response.body.to_string())
        .with_status_code(response.status);
    if let Ok(header) = json_header {
        out = out.with_header(header);
    }
    out
}

fn plain(status: u16, message: &str) -> tiny_http::Response<std::io::Cursor<Vec<u8>>> {
    tiny_http::Response::from_string(json!({ "error": message }).to_string())
        .with_status_code(status)
}

#[cfg(test)]
mod tests;
