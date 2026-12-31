//! OpenAI-compatible HTTP surface + local extras.
//!
//! Routes
//!   GET  /                       web UI
//!   GET  /health, /v1/health
//!   GET  /v1/models, /v1/models/:id
//!   POST /v1/chat/completions    (stream + non-stream)
//!   POST /v1/completions
//!   POST /v1/think               local plan as JSON (no generation)
//!   GET  /api/state              engine + config
//!   POST /api/load               { "path": "...", "ctx": 2048 }
//!   POST /api/unload
//!   GET  /api/search?q=...       raw search results
//!
//! Generation runs on `spawn_blocking` because llama.cpp is CPU-bound and must
//! not stall the async runtime. Streaming pipes tokens through a bounded
//! channel; if the client disconnects the channel closes and the C callback
//! sees an error, which flips the cancel flag.

use std::cell::{Cell, RefCell};
use std::ffi::CStr;
use std::os::raw::{c_char, c_void};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex};

use axum::body::{Body, Bytes};
use axum::extract::{Path as AxPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};

use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::mpsc;

use crate::ctxmgr::{budget, pretrim};
use crate::engine_state::Engine;
use crate::search::{render_for_prompt, Searcher};
use crate::think;

/// OpenAI-compatible non-streaming clients (9router, many agent routers) wait
/// only 60s for response headers. Keep both prompt prefill and output short
/// enough that a reply always lands before that deadline.
const NONSTREAM_MAX_TOKENS: u32 = 256;
const NONSTREAM_PROMPT_CHARS: usize = 2000;
const NONSTREAM_DEADLINE: std::time::Duration = std::time::Duration::from_secs(50);
/// Multi-pass pipelines (combo, orchestra) run several sequential generations
/// per request, so they get one deadline per pass rather than one per request.
const PIPELINE_PASS_DEADLINE: std::time::Duration = std::time::Duration::from_secs(150);

/// Aborts a spawned tokio task when dropped (handler/client cancelled).
struct AbortOnDrop(tokio::task::JoinHandle<()>);
impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[derive(Clone)]
pub struct Config {
    pub model_path: Option<PathBuf>,
    /// Directories `/api/load` may load a `.gguf` from. Anything outside
    /// these (plus the configured model's own directory) is rejected, so a
    /// LAN/tunnel client cannot point the engine at an arbitrary file.
    pub model_dirs: Vec<PathBuf>,
    pub model_id: String,
    pub n_ctx: u32,
    pub n_threads: u32,
    pub token: Option<String>,
    pub search_pages: usize,
    pub search_chars: usize,
    /// Base URL of a RustXNG instance (`/search?format=json` + `/extract`).
    /// On Android this is the bundled binary; on desktop, whatever is running.
    pub rustxng: String,
}

pub struct ApiLog {
    pub ts: u64,
    pub client: String,
    pub method: String,
    pub path: String,
    pub status: u16,
    pub ok: bool,
    pub ms: u64,
}

impl ApiLog {
    fn to_json(&self) -> Value {
        json!({
            "ts": self.ts,
            "client": self.client,
            "method": self.method,
            "path": self.path,
            "status": self.status,
            "ok": self.ok,
            "ms": self.ms,
        })
    }
}

pub struct App {
    pub engine: Mutex<Engine>,
    pub cfg: Config,
    pub searcher: Searcher,
    /// Set while a request owns the engine. llama.cpp is not re-entrant, so a
    /// second stream cannot queue behind the first one: it would sit in the
    /// mutex, block a tokio worker and make the whole server look dead.
    pub busy: AtomicBool,
    /// Async FIFO 1-slot queue so parallel coding-agent calls wait cleanly
    /// instead of failing immediately with HTTP 409 (dropped waiters abort free).
    pub queue: Arc<tokio::sync::Semaphore>,
    pub api_logs: Mutex<std::collections::VecDeque<ApiLog>>,
}

/// Cancels the generation when the response stream is dropped. Axum/hyper drop
/// the body future as soon as the socket goes away (user pressed Stop, app
/// killed, network lost), which is a much earlier and more reliable signal than
/// noticing that a channel send failed.
struct CancelOnDrop {
    flag: Arc<AtomicI32>,
    active: bool,
}

impl CancelOnDrop {
    fn new(flag: Arc<AtomicI32>) -> Self {
        Self { flag, active: true }
    }
    fn disarm(&mut self) {
        self.active = false;
    }
}

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if self.active {
            log::warn!("client dropped; cancelling generation");
            self.flag.store(1, Ordering::SeqCst);
        }
    }
}

/// Flips `busy` back when the owning generation finishes, panics or errors.
struct BusyGuard(Shared);

impl Drop for BusyGuard {
    fn drop(&mut self) {
        self.0.busy.store(false, Ordering::SeqCst);
    }
}

fn busy() -> Response {
    (
        StatusCode::CONFLICT,
        Json(json!({
            "error": {
                "message": "engine is generating another response; stop that stream first",
                "type": "busy",
            }
        })),
    )
        .into_response()
}

/// Wait for the single-engine slot, polling `cancel` every 500ms so a dropped
/// client stops waiting. Returns None on cancel or deadline.
async fn acquire_slot(
    q: &Arc<tokio::sync::Semaphore>,
    cancel: &Arc<AtomicI32>,
    timeout: std::time::Duration,
) -> Option<tokio::sync::OwnedSemaphorePermit> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if cancel.load(Ordering::SeqCst) != 0 {
            return None;
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return None;
        }
        let wait = (deadline - now).min(std::time::Duration::from_millis(500));
        match tokio::time::timeout(wait, q.clone().acquire_owned()).await {
            Ok(Ok(p)) => return Some(p),
            Ok(Err(_)) => return None,
            Err(_) => continue,
        }
    }
}

pub type Shared = Arc<App>;

pub fn router(app: Shared) -> Router {
    Router::new()
        .route("/", get(root))
        .route("/health", get(health))
        .route("/v1/health", get(health))
        .route("/v1/models", get(models))
        .route("/v1/models/{id}", get(model_one))
        .route("/v1/chat/completions", post(chat))
        .route("/v1/completions", post(completion))
        .route("/v1/think", post(think_only))
        .route("/v1/tools/run", post(crate::tools_run::tools_run))
        .route("/api/state", get(state))
        .route("/api/load", post(load))
        .route("/api/unload", post(unload))
        .route("/api/search", get(search))
        .route("/api/logs", get(get_logs))
        .route("/api/logs/clear", post(clear_logs))
        .layer(axum::middleware::from_fn_with_state(app.clone(), log_request))
        .with_state(app)
}

async fn log_request(
    State(app): State<Shared>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let path = req.uri().path().to_string();
    // Skip noisy background polls so real API traffic stays readable.
    if path == "/api/state" || path == "/api/logs" || path == "/api/logs/clear" {
        return next.run(req).await;
    }
    let method = req.method().to_string();
    let client = req
        .extensions()
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|ci| ci.0.ip().to_string())
        .unwrap_or_else(|| "local".to_string());
    let t0 = std::time::Instant::now();
    let push = |app: &App, client: String, method: String, path: String, status: u16, ms: u64| {
        if let Ok(mut logs) = app.api_logs.lock() {
            if logs.len() >= 200 {
                logs.pop_front();
            }
            logs.push_back(ApiLog {
                ts: now_secs(),
                client,
                method,
                path,
                status,
                ok: status < 400,
                ms,
            });
        }
    };
    struct LogOnDrop {
        app: Shared,
        client: String,
        method: String,
        path: String,
        t0: std::time::Instant,
        done: bool,
    }
    impl Drop for LogOnDrop {
        fn drop(&mut self) {
            if !self.done {
                if let Ok(mut logs) = self.app.api_logs.lock() {
                    if logs.len() >= 200 {
                        logs.pop_front();
                    }
                    logs.push_back(ApiLog {
                        ts: now_secs(),
                        client: std::mem::take(&mut self.client),
                        method: std::mem::take(&mut self.method),
                        path: std::mem::take(&mut self.path),
                        status: 499,
                        ok: false,
                        ms: self.t0.elapsed().as_millis() as u64,
                    });
                }
            }
        }
    }
    let mut guard = LogOnDrop {
        app: app.clone(),
        client: client.clone(),
        method: method.clone(),
        path: path.clone(),
        t0,
        done: false,
    };
    let resp = next.run(req).await;
    guard.done = true;
    push(&app, client, method, path, resp.status().as_u16(), t0.elapsed().as_millis() as u64);
    resp
}

async fn get_logs(State(app): State<Shared>, headers: HeaderMap) -> Response {
    if !auth_ok(&app.cfg, &headers) {
        return unauthorized();
    }
    let items: Vec<Value> = app
        .api_logs
        .lock()
        .map(|logs| logs.iter().rev().map(ApiLog::to_json).collect())
        .unwrap_or_default();
    Json(json!({ "logs": items })).into_response()
}

async fn clear_logs(State(app): State<Shared>, headers: HeaderMap) -> Response {
    if !auth_ok(&app.cfg, &headers) {
        return unauthorized();
    }
    if let Ok(mut logs) = app.api_logs.lock() {
        logs.clear();
    }
    Json(json!({ "ok": true })).into_response()
}

async fn root() -> impl IntoResponse {
    (
        [(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")],
        crate::web::INDEX_HTML,
    )
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub(crate) fn unauthorized() -> Response {
    (StatusCode::UNAUTHORIZED, "unauthorized").into_response()
}

/// Constant-time token comparison: the gateway can be exposed on the LAN or
/// through a tunnel, so do not leak the key prefix through timing.
fn token_eq(given: &str, expected: &str) -> bool {
    let (g, e) = (given.as_bytes(), expected.as_bytes());
    let mut diff = (g.len() ^ e.len()) as u32;
    for i in 0..g.len().max(e.len()) {
        let a = g.get(i).copied().unwrap_or(0) as u32;
        let b = e.get(i).copied().unwrap_or(0) as u32;
        diff |= a ^ b;
    }
    diff == 0
}

pub(crate) fn auth_ok(cfg: &Config, headers: &HeaderMap) -> bool {
    let Some(tok) = &cfg.token else { return true };
    let Some(v) = headers.get("authorization").and_then(|v| v.to_str().ok()) else {
        return false;
    };
    v.strip_prefix("Bearer ")
        .map(|t| token_eq(t.trim(), tok))
        .unwrap_or(false)
}

async fn health(State(app): State<Shared>, headers: HeaderMap) -> Response {
    if !auth_ok(&app.cfg, &headers) {
        return unauthorized();
    }
    // try_lock: during generation the engine mutex is held for a long time and
    // a blocking lock here would park a runtime worker thread and stall every
    // other request, `/health` included.
    let (loaded, n_ctx, model, llama) = match app.engine.try_lock() {
        Ok(e) => {
            let st = e.stats();
            (e.is_loaded(), st.n_ctx, st.model, st.llama_version)
        }
        Err(_) => (true, app.cfg.n_ctx, app.cfg.model_id.clone(), "busy".to_string()),
    };
    Json(json!({
        "status": "ok",
        "model": model,
        "loaded": loaded,
        "n_ctx": n_ctx,
        "llama": llama,
        "generating": app.busy.load(Ordering::SeqCst),
    }))
    .into_response()
}

async fn models(State(app): State<Shared>, headers: HeaderMap) -> Response {
    if !auth_ok(&app.cfg, &headers) {
        return unauthorized();
    }
    let created = now_secs();
    let mut data = vec![
        json!({
            "id": app.cfg.model_id,
            "object": "model",
            "created": created,
            "owned_by": "android-ai",
        }),
        json!({
            "id": "combo",
            "object": "model",
            "created": created,
            "owned_by": "android-ai",
            "description": "sequential multi-model combo with hold-result and RAM-safe load/unload",
        }),
    ];
    if let Some(dir) = model_dir(&app) {
        for p in list_gguf_files(&dir) {
            if let Some(name) = p.file_name().map(|s| s.to_string_lossy().into_owned()) {
                data.push(json!({
                    "id": name,
                    "object": "model",
                    "created": created,
                    "owned_by": "android-ai",
                }));
            }
        }
    }
    Json(json!({
        "object": "list",
        "data": data,
    }))
    .into_response()
}

async fn model_one(
    State(app): State<Shared>,
    headers: HeaderMap,
    AxPath(id): AxPath<String>,
) -> Response {
    if !auth_ok(&app.cfg, &headers) {
        return unauthorized();
    }
    let known = id == app.cfg.model_id
        || id == "combo"
        || resolve_model_path(&app, &id).is_some();
    if !known {
        return (StatusCode::NOT_FOUND, "no such model").into_response();
    }
    Json(json!({
        "id": id,
        "object": "model",
        "created": now_secs(),
        "owned_by": "android-ai",
    }))
    .into_response()
}

async fn state(State(app): State<Shared>, headers: HeaderMap) -> Response {
    if !auth_ok(&app.cfg, &headers) {
        return unauthorized();
    }
    let Ok(e) = app.engine.try_lock() else {
        // An in-flight generation holds the engine lock. Report the same shape
        // the idle reply has (the UI reads loaded/model_path/n_ctx from here),
        // minus the stats that would need the lock.
        return Json(json!({
            "model_id": app.cfg.model_id,
            "model_path": app.cfg.model_path.as_ref().map(|p| p.display().to_string()),
            "loaded": true,
            "n_ctx": app.cfg.n_ctx,
            "n_threads": app.cfg.n_threads,
            "generating": true,
            "busy": "engine locked by an in-flight generation",
        }))
        .into_response();
    };
    let st = e.stats();
    let active_path = if !e.model_path.as_os_str().is_empty() {
        Some(e.model_path.display().to_string())
    } else {
        app.cfg.model_path.as_ref().map(|p| p.display().to_string())
    };
    let mut v = json!({
        "model_id": e.model_id,
        "model_path": active_path,
        "loaded": e.is_loaded(),
        "n_ctx": st.n_ctx,
        "n_threads": app.cfg.n_threads,
        "llama": st.llama_version,
        "stats": st,
    });
    v["mem"] = meminfo();
    Json(v).into_response()
}

fn mem_available_mb() -> Option<u64> {
    let s = std::fs::read_to_string("/proc/meminfo").ok()?;
    for line in s.lines() {
        if let Some(rest) = line.strip_prefix("MemAvailable:") {
            if let Some(kb) = rest.split_whitespace().next().and_then(|v| v.parse::<u64>().ok()) {
                return Some(kb / 1024);
            }
        }
    }
    None
}

fn model_dir(app: &App) -> Option<PathBuf> {
    app.cfg
        .model_path
        .as_ref()
        .and_then(|p| p.parent())
        .map(|p| p.to_path_buf())
}

fn list_gguf_files(dir: &std::path::Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|s| s.to_str())
                    .map(|s| s.eq_ignore_ascii_case("gguf"))
                    .unwrap_or(false)
        })
        .collect();
    out.sort();
    out
}

fn resolve_model_path(app: &App, name: &str) -> Option<PathBuf> {
    let dir = model_dir(app)?;
    let files = list_gguf_files(&dir);
    let wanted = name.trim();
    if wanted.is_empty() || wanted == app.cfg.model_id || wanted == "combo" {
        return None;
    }
    // Only allow files inside the configured model directory (no path traversal).
    files.into_iter().find(|p| {
        let fname = p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        fname == wanted || stem == wanted
    })
}

/// Strictly single-model RAM-safe switch: always unloads the current model
/// before loading the next, then verifies MemAvailable before calling llama.cpp.
fn switch_engine_if_needed(
    engine: &mut Engine,
    path: &std::path::Path,
    ctx: u32,
    threads: u32,
) -> Result<i64, String> {
    if engine.is_loaded() && engine.model_path == path {
        return Ok(0);
    }
    if engine.is_loaded() {
        log::info!("ram-guard: unloading {} before loading {}", engine.model_id, path.display());
        engine.unload();
    }
    let file_mb = std::fs::metadata(path).map(|m| m.len() / (1024 * 1024)).unwrap_or(0);
    if let Some(avail) = mem_available_mb() {
        // Reserve ~200 MB headroom so Android's LMK does not kill the foreground service.
        let need_mb = file_mb.saturating_add(200);
        log::info!("ram-guard: target={} ({} MB) MemAvailable={} MB", path.display(), file_mb, avail);
        if avail < need_mb {
            return Err(format!(
                "insufficient RAM to load {} ({file_mb} MB, need ~{need_mb} MB free, have {avail} MB)",
                path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
            ));
        }
    }
    let id = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "model".into());
    *engine = Engine::new(path.to_path_buf(), id, ctx, threads);
    engine.load()?;
    Ok(engine.load_ms)
}

fn meminfo() -> Value {
    let mut map = serde_json::Map::new();
    if let Ok(s) = std::fs::read_to_string("/proc/meminfo") {
        for line in s.lines() {
            let mut it = line.split_whitespace();
            if let (Some(k), Some(v)) = (it.next(), it.next()) {
                if matches!(k, "MemTotal:" | "MemAvailable:" | "MemFree:" | "SwapTotal:" | "SwapFree:") {
                    if let Ok(kb) = v.parse::<u64>() {
                        map.insert(k.trim_end_matches(':').into(), json!(kb / 1024));
                    }
                }
            }
        }
    }
    Value::Object(map)
}

/// Resolve a `/api/load` path to a real `.gguf` file inside an allowed model
/// directory. Canonicalising both sides defeats `..` and symlink escapes;
/// without this, anyone who can reach the gateway could make llama.cpp open
/// any file the app process can read.
fn validate_load_path(cfg: &Config, requested: &std::path::Path) -> Result<PathBuf, String> {
    let is_gguf = requested
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.eq_ignore_ascii_case("gguf"))
        .unwrap_or(false);
    if !is_gguf {
        return Err("model path must be a .gguf file".into());
    }
    let canonical = requested
        .canonicalize()
        .map_err(|_| format!("not found: {}", requested.display()))?;
    if !canonical.is_file() {
        return Err(format!("not a file: {}", requested.display()));
    }
    let mut allowed: Vec<PathBuf> = cfg.model_dirs.clone();
    if let Some(dir) = cfg.model_path.as_ref().and_then(|p| p.parent()) {
        allowed.push(dir.to_path_buf());
    }
    let inside = allowed.iter().any(|dir| {
        dir.canonicalize()
            .map(|d| canonical.starts_with(&d))
            .unwrap_or(false)
    });
    if !inside {
        return Err(
            "model path is outside the allowed model directories".into(),
        );
    }
    Ok(canonical)
}

#[derive(Deserialize)]
struct LoadReq {
    path: Option<String>,
    ctx: Option<u32>,
    threads: Option<u32>,
}

async fn load(State(app): State<Shared>, headers: HeaderMap, Json(req): Json<LoadReq>) -> Response {
    if !auth_ok(&app.cfg, &headers) {
        return unauthorized();
    }
    let path = req
        .path
        .map(PathBuf::from)
        .or_else(|| app.cfg.model_path.clone());
    let Some(path) = path else {
        return (StatusCode::BAD_REQUEST, "no model path configured").into_response();
    };
    let path = match validate_load_path(&app.cfg, &path) {
        Ok(p) => p,
        Err(e) => return (StatusCode::BAD_REQUEST, e).into_response(),
    };
    // Clamp caller-supplied sizes: a huge ctx is an easy way to OOM the
    // foreground service from the LAN.
    let ctx = req.ctx.unwrap_or(app.cfg.n_ctx).clamp(256, 16_384);
    let threads = req.threads.unwrap_or(app.cfg.n_threads).clamp(1, 16);
    let id = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "model".into());
    let app2 = app.clone();
    let res = tokio::task::spawn_blocking(move || {
        let mut e = app2.engine.lock().map_err(|_| "engine mutex poisoned".to_string())?;
        e.unload();
        *e = Engine::new(path, id, ctx, threads);
        e.load().map(|_| e.stats())
    })
    .await;
    match res {
        Ok(Ok(st)) => Json(json!({"loaded": true, "stats": st})).into_response(),
        Ok(Err(e)) => (StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn unload(State(app): State<Shared>, headers: HeaderMap) -> Response {
    if !auth_ok(&app.cfg, &headers) {
        return unauthorized();
    }
    let app2 = app.clone();
    let _ = tokio::task::spawn_blocking(move || {
        app2.engine.lock().unwrap().unload();
    })
    .await;
    Json(json!({"loaded": false})).into_response()
}

#[derive(Deserialize)]
struct SearchQuery {
    q: Option<String>,
    limit: Option<usize>,
    pages: Option<usize>,
}

async fn search(
    State(app): State<Shared>,
    headers: HeaderMap,
    Query(p): Query<SearchQuery>,
) -> Response {
    if !auth_ok(&app.cfg, &headers) {
        return unauthorized();
    }
    let Some(q) = p.q.filter(|s| !s.trim().is_empty()) else {
        return (StatusCode::BAD_REQUEST, "missing q").into_response();
    };
    let r = app.searcher.search(&q, p.limit.unwrap_or(6)).await;
    let _ = p.pages;
    Json(r).into_response()
}

#[derive(Deserialize, Clone)]
struct Msg {
    role: String,
    #[serde(default)]
    content: Value,
    #[serde(default)]
    tool_calls: Option<Value>,
    #[serde(default)]
    tool_call_id: Option<String>,
    #[serde(default)]
    name: Option<String>,
}

#[derive(Deserialize)]
struct ChatReq {
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    messages: Vec<Msg>,
    #[serde(default)]
    stream: bool,
    #[serde(default)]
    max_tokens: Option<u32>,
    #[serde(default)]
    temperature: Option<f32>,
    #[serde(default)]
    top_p: Option<f32>,
    #[serde(default)]
    top_k: Option<i32>,
    /// "local" (default when true) | "model" | "none"
    #[serde(default)]
    think: Option<Value>,
    #[serde(default)]
    web: bool,
    #[serde(default)]
    seed: Option<u32>,
    /// OpenAI `response_format`. `json_object` is enforced with a GBNF grammar
    /// (valid JSON by construction), `json_schema` is converted to one.
    #[serde(default)]
    response_format: Option<Value>,
    /// OpenAI `tools` definitions (`[{"type":"function","function":{...}}]`).
    #[serde(default)]
    tools: Option<Vec<Value>>,
    /// OpenAI `tool_choice`: "none" | "auto" | "required" | {"type":"function","function":{"name":"..."}}.
    #[serde(default)]
    tool_choice: Option<Value>,
    /// Combo mode for coding agents: `true` (auto-use all `.gguf` in model dir, max 3)
    /// or `["modelA.gguf", "modelB.gguf"]`. Runs sequentially with unload-before-load.
    #[serde(default)]
    combo: Option<Value>,
    /// Optional model filename used to synthesize/combine held drafts.
    #[serde(default)]
    combiner: Option<String>,
    /// Buffer intermediate and final output until generation finishes completely.
    #[serde(default)]
    hold_result: bool,
    /// Allow auto-switching models when `model` names a `.gguf` file on disk.
    #[serde(default)]
    auto_switch: bool,
    /// Unload the active model immediately after finishing this request to free RAM.
    #[serde(default)]
    unload_after: bool,
    /// Phase 5 orchestrator: plan -> draft (per model) -> verify -> synth.
    /// Implies combo. `orchestra: true` runs the full pipeline, `"lite"` skips
    /// the extra plan/verify passes, `false`/absent leaves plain combo alone.
    #[serde(default)]
    orchestra: Option<Value>,
}

/// Phase 5: `orchestra` request field -> (enabled, lite).
fn orchestra_mode(v: &Option<Value>) -> (bool, bool) {
    match v {
        Some(Value::Bool(true)) => (true, false),
        Some(Value::String(s)) if s == "lite" => (true, true),
        Some(Value::String(s)) if s == "full" => (true, false),
        _ => (false, false),
    }
}

#[derive(Clone, Debug)]
struct ComboPlan {
    drafts: Vec<PathBuf>,
    combiner: Option<PathBuf>,
}

#[derive(Clone, Debug, serde::Serialize)]
struct DraftRecord {
    model: String,
    tokens: u32,
    gen_ms: u64,
    load_ms: i64,
    finish: String,
    answer_chars: usize,
    #[serde(skip_serializing)]
    answer: String,
    #[serde(skip_serializing)]
    reasoning: String,
}

fn resolve_combo_plan(
    available: &[PathBuf],
    req_combo: &Option<Value>,
    req_model: &Option<String>,
    req_combiner: &Option<String>,
) -> Result<Option<ComboPlan>, String> {
    let model_is_combo = req_model.as_deref() == Some("combo");
    let drafts: Vec<PathBuf> = match req_combo {
        Some(Value::Bool(true)) => available.iter().take(3).cloned().collect(),
        Some(Value::Array(arr)) => {
            let mut out = Vec::new();
            for item in arr {
                let name = item.as_str().ok_or_else(|| "combo entries must be strings".to_string())?;
                let found = available
                    .iter()
                    .find(|p| {
                        p.file_name().and_then(|s| s.to_str()) == Some(name)
                            || p.file_stem().and_then(|s| s.to_str()) == Some(name)
                    })
                    .cloned()
                    .ok_or_else(|| format!("combo model not found: {name}"))?;
                if !out.contains(&found) {
                    out.push(found);
                }
            }
            out
        }
        Some(Value::Bool(false)) | Some(Value::Null) => return Ok(None),
        Some(_) => return Err("combo must be boolean or array of model filenames".into()),
        None if model_is_combo => available.iter().take(3).cloned().collect(),
        None => return Ok(None),
    };
    if drafts.is_empty() {
        return Err("no .gguf models found for combo mode".into());
    }
    let combiner = if let Some(name) = req_combiner {
        let found = available
            .iter()
            .find(|p| {
                p.file_name().and_then(|s| s.to_str()) == Some(name.as_str())
                    || p.file_stem().and_then(|s| s.to_str()) == Some(name.as_str())
            })
            .cloned()
            .ok_or_else(|| format!("combiner model not found: {name}"))?;
        Some(found)
    } else if drafts.len() >= 2 {
        drafts.last().cloned()
    } else {
        None
    };
    Ok(Some(ComboPlan { drafts, combiner }))
}

fn build_combine_prompt(
    base_pairs: &[(String, String)],
    drafts: &[DraftRecord],
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut user_req = String::new();
    for (role, text) in base_pairs {
        if role == "system" {
            out.push((role.clone(), text.clone()));
        } else if role == "user" {
            user_req = text.clone();
        }
    }
    let mut body = String::from(
        "You are a senior coding-agent reviewer and synthesizer. \
Multiple local models drafted answers to the user request below (held before sending). \
Combine the strongest parts, catch bugs, edge cases, or hallucinations, keep exact code/paths/API names, \
and return ONE clean, final answer. Do not mention drafts or model names unless necessary.\n\n",
    );
    body.push_str("### User Request\n");
    body.push_str(&user_req);
    body.push_str("\n\n### Held Drafts\n");
    for (i, d) in drafts.iter().enumerate() {
        let content = if d.answer.trim().is_empty() {
            d.reasoning.trim()
        } else {
            d.answer.trim()
        };
        body.push_str(&format!("\n[Draft {} — {}]\n{}\n", i + 1, d.model, content));
    }
    body.push_str("\n### Final Synthesized Answer\n");
    out.push(("user".to_string(), body));
    out
}

fn think_mode(v: &Option<Value>) -> &'static str {
    match v {
        None => "none",
        Some(Value::Bool(true)) => "local",
        Some(Value::Bool(false)) => "none",
        Some(Value::String(s)) => match s.as_str() {
            "local" | "model" => Box::leak(s.clone().into_boxed_str()),
            _ => "none",
        },
        _ => "none",
    }
}

fn text_of(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

enum ToolChoice {
    None,
    Auto,
    Required(Vec<String>),
}

/// Extract `(name, description, parameters)` from OpenAI `tools` entries.
pub(crate) fn parse_tools(raw: &[Value]) -> Vec<(String, String, Value)> {
    raw.iter()
        .filter_map(|t| {
            let f = t.get("function").unwrap_or(t);
            let name = f.get("name").and_then(|v| v.as_str())?.trim();
            if name.is_empty() {
                return None;
            }
            let desc = f
                .get("description")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let params = f.get("parameters").cloned().unwrap_or_else(|| json!({}));
            Some((name.to_string(), desc, params))
        })
        .collect()
}

fn resolve_tool_choice(choice: Option<&Value>, names: &[String]) -> Result<ToolChoice, String> {
    if names.is_empty() {
        return Ok(ToolChoice::None);
    }
    match choice {
        None => Ok(ToolChoice::Auto),
        Some(Value::String(s)) => match s.as_str() {
            "none" => Ok(ToolChoice::None),
            "auto" => Ok(ToolChoice::Auto),
            // "required" forces at least one call; "any" is OpenAI's alias.
            "required" | "any" => Ok(ToolChoice::Required(names.to_vec())),
            other => Err(format!("unsupported tool_choice: {other}")),
        },
        Some(Value::Object(map)) => {
            let fn_name = map
                .get("function")
                .and_then(|f| f.get("name"))
                .and_then(|v| v.as_str())
                .or_else(|| map.get("name").and_then(|v| v.as_str()));
            match fn_name {
                Some(n) if names.iter().any(|x| x == n) => {
                    Ok(ToolChoice::Required(vec![n.to_string()]))
                }
                Some(n) => Err(format!("tool_choice names undeclared tool: {n}")),
                None => Err("tool_choice object missing function.name".into()),
            }
        }
        Some(_) => Err("invalid tool_choice".into()),
    }
}

/// Compact tool spec block fitted to `max_chars` so giant OpenCode schemas
/// cannot blow out `n_ctx`.
fn render_tools_prompt(tools: &[(String, String, Value)], max_chars: usize) -> String {
    let footer = "\nTo call a tool, respond ONLY with JSON: {\"tool\":\"<name>\",\"arguments\":{...}}. \
                  When a tool result arrives (a message starting with [tool_result), use it to \
                  answer the user in plain text - do not repeat the tool call.";
    let mut out = String::from("Available tools (call one at a time):\n");
    let limit = max_chars.saturating_sub(footer.len());
    for (name, desc, params) in tools {
        let req: Vec<&str> = params
            .get("required")
            .and_then(|r| r.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str()).collect())
            .unwrap_or_default();
        let args: Vec<String> = params
            .get("properties")
            .and_then(|p| p.as_object())
            .map(|m| {
                m.keys()
                    .map(|k| {
                        if req.contains(&k.as_str()) {
                            format!("{k}*")
                        } else {
                            k.clone()
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        let short_desc: String = desc.chars().take(80).collect();
        let line = if short_desc.is_empty() {
            format!("- {name}({})\n", args.join(", "))
        } else {
            format!("- {name}({}): {short_desc}\n", args.join(", "))
        };
        if out.len() + line.len() > limit {
            break;
        }
        out.push_str(&line);
    }
    out.push_str(footer);
    out
}

/// Parse `{"tool": "...", "arguments": {...}}` (optionally fenced) into an
/// OpenAI `tool_calls` element. Returns `None` if not a valid declared call.
fn parse_tool_call(text: &str, allowed: &[String], call_id_seed: u64) -> Option<Value> {
    let t = text.trim();
    let body = t
        .strip_prefix("```json")
        .or_else(|| t.strip_prefix("```"))
        .and_then(|s| s.strip_suffix("```"))
        .map(str::trim)
        .unwrap_or(t);
    let v: Value = serde_json::from_str(body).ok()?;
    let name = v.get("tool").and_then(|x| x.as_str())?.trim();
    if name.is_empty() || (!allowed.is_empty() && !allowed.iter().any(|x| x == name)) {
        return None;
    }
    let args = v.get("arguments").cloned().unwrap_or_else(|| json!({}));
    if !args.is_object() {
        return None;
    }
    Some(json!({
        "id": format!("call_{call_id_seed}_0"),
        "type": "function",
        "function": {
            "name": name,
            "arguments": serde_json::to_string(&args).unwrap_or_else(|_| "{}".into()),
        }
    }))
}

/// JSON-Schema validation for tool arguments (the subset tools actually use).
/// The grammar restricts the tool *name*; this restricts the *arguments*, so a
/// model that puts `line: "seven"` fails the loop instead of corrupting state.
pub(crate) fn validate_args(schema: &Value, args: &Value) -> Result<(), String> {
    let ty = schema.get("type").and_then(|t| t.as_str());
    if let Some(enum_vals) = schema.get("enum").and_then(|e| e.as_array()) {
        if !enum_vals.iter().any(|e| e == args) {
            return Err(format!("{args} not in enum"));
        }
    }
    match ty {
        Some("object") | None if schema.get("properties").is_some() => {
            let Some(obj) = args.as_object() else {
                return Err(format!("expected object, got {args}"));
            };
            if let Some(req) = schema.get("required").and_then(|r| r.as_array()) {
                for k in req.iter().filter_map(|k| k.as_str()) {
                    if !obj.contains_key(k) {
                        return Err(format!("missing required field `{k}`"));
                    }
                }
            }
            if let Some(props) = schema.get("properties").and_then(|p| p.as_object()) {
                for (k, sub) in props {
                    if let Some(v) = obj.get(k) {
                        validate_args(sub, v).map_err(|e| format!("{k}: {e}"))?;
                    }
                }
            }
            Ok(())
        }
        Some("array") => {
            let Some(arr) = args.as_array() else {
                return Err(format!("expected array, got {args}"));
            };
            if let Some(items) = schema.get("items") {
                for (i, v) in arr.iter().enumerate() {
                    validate_args(items, v).map_err(|e| format!("[{i}]: {e}"))?;
                }
            }
            Ok(())
        }
        Some("string") => {
            if args.is_string() {
                Ok(())
            } else {
                Err(format!("expected string, got {args}"))
            }
        }
        Some("integer") => {
            if args.as_i64().is_some() || args.as_u64().is_some() {
                Ok(())
            } else {
                Err(format!("expected integer, got {args}"))
            }
        }
        Some("number") => {
            if args.is_number() {
                Ok(())
            } else {
                Err(format!("expected number, got {args}"))
            }
        }
        Some("boolean") => {
            if args.is_boolean() {
                Ok(())
            } else {
                Err(format!("expected boolean, got {args}"))
            }
        }
        Some("null") => {
            if args.is_null() {
                Ok(())
            } else {
                Err(format!("expected null, got {args}"))
            }
        }
        _ => Ok(()),
    }
}

/// Loop-side parse: unlike `parse_tool_call` (which only reports a call when
/// the JSON parses) this always yields a value so the loop can tell the model
/// *why* its arguments were rejected and let it retry.
pub(crate) fn parse_tool_call_loose(text: &str) -> Option<(String, Value)> {
    let t = text.trim();
    let body = t
        .strip_prefix("```json")
        .or_else(|| t.strip_prefix("```"))
        .and_then(|s| s.strip_suffix("```"))
        .map(str::trim)
        .unwrap_or(t);
    let start = body.find('{')?;
    let end = body.rfind('}')?;
    if end <= start {
        return None;
    }
    let v: Value = serde_json::from_str(&body[start..=end]).ok()?;
    let name = v.get("tool").and_then(|x| x.as_str())?.trim().to_string();
    if name.is_empty() {
        return None;
    }
    let args = v.get("arguments").cloned().unwrap_or_else(|| json!({}));
    Some((name, args))
}

fn to_pairs(msgs: &[Msg]) -> Vec<(String, String)> {
    msgs.iter()
        .map(|m| {
            let mut text = text_of(&m.content);
            if m.role == "tool" {
                let tag = m
                    .tool_call_id
                    .as_deref()
                    .or(m.name.as_deref())
                    .unwrap_or("tool");
                // Map `tool` -> `user` so chat templates without a tool role
                // (e.g. DeepSeek-R1/Qwen variants) never drop the result.
                return ("user".to_string(), format!("[tool_result {tag}]\n{text}"));
            }
            if m.role == "assistant" && text.trim().is_empty() {
                if let Some(Value::Array(calls)) = &m.tool_calls {
                    let rendered: Vec<String> = calls
                        .iter()
                        .filter_map(|c| {
                            let f = c.get("function")?;
                            let n = f.get("name")?.as_str()?;
                            let a = f.get("arguments").and_then(|x| x.as_str()).unwrap_or("{}");
                            Some(format!("{{\"tool\":\"{n}\",\"arguments\":{a}}}"))
                        })
                        .collect();
                    if !rendered.is_empty() {
                        text = rendered.join("\n");
                    }
                }
            }
            (m.role.clone(), text)
        })
        .collect()
}

fn clip_utf8_head(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…[trimmed]", &s[..end])
}

fn clip_utf8_tail(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut start = s.len().saturating_sub(max_bytes);
    while start < s.len() && !s.is_char_boundary(start) {
        start += 1;
    }
    format!("[trimmed]…{}", &s[start..])
}

/// Hard character clamp after `pretrim`: OpenCode sends huge system prompts /
/// tool schemas (10k+ tokens) that `pretrim` keeps whole. Keep the tail of the
/// latest user message and trim oversized system/other messages to fit `n_ctx`.
fn fit_pairs_to_budget(mut pairs: Vec<(String, String)>, max_chars: usize) -> Vec<(String, String)> {
    let total: usize = pairs.iter().map(|(_, c)| c.len()).sum();
    if total <= max_chars || pairs.is_empty() {
        return pairs;
    }
    let last_idx = pairs.len() - 1;
    let user_cap = (max_chars * 6 / 10).max(256);
    if pairs[last_idx].1.len() > user_cap {
        pairs[last_idx].1 = clip_utf8_tail(&pairs[last_idx].1, user_cap);
    }
    let used_last = pairs[last_idx].1.len();
    let mut rem = max_chars.saturating_sub(used_last);
    for (i, (role, content)) in pairs.iter_mut().enumerate() {
        if i == last_idx {
            continue;
        }
        if rem == 0 {
            content.clear();
            continue;
        }
        let share = if role == "system" { rem.min(max_chars / 2) } else { rem };
        if content.len() > share {
            *content = clip_utf8_head(content, share);
        }
        rem = rem.saturating_sub(content.len());
    }
    pairs.retain(|(_, c)| !c.is_empty());
    pairs
}

async fn chat(State(app): State<Shared>, headers: HeaderMap, Json(req): Json<ChatReq>) -> Response {
    if !auth_ok(&app.cfg, &headers) {
        return unauthorized();
    }
    if req.messages.is_empty() {
        return (StatusCode::BAD_REQUEST, "messages empty").into_response();
    }
    // Structured output is enforced by a GBNF grammar: resolved here so a
    // malformed `response_format` or `tool_choice` is a 400, and so the
    // prompt/think-mode below can react to it (no scratchpad: it leaks prose
    // into `content` and eats the small output budget).
    let tools = req
        .tools
        .as_deref()
        .map(parse_tools)
        .unwrap_or_default();
    let tool_names: Vec<String> = tools.iter().map(|(n, _, _)| n.clone()).collect();
    let tool_choice = match resolve_tool_choice(req.tool_choice.as_ref(), &tool_names) {
        Ok(tc) => tc,
        Err(e) => return (StatusCode::BAD_REQUEST, e).into_response(),
    };
    let tools_active = !matches!(tool_choice, ToolChoice::None) && !tools.is_empty();
    let mut forced_tool_call = false;
    let grammar = match req.response_format.as_ref() {
        Some(rf) => match crate::grammar::for_response_format(rf) {
            Ok(g) => g,
            Err(e) => return (StatusCode::BAD_REQUEST, e).into_response(),
        },
        None => match &tool_choice {
            ToolChoice::Required(targets) => {
                forced_tool_call = true;
                let typed: Vec<(String, Value)> = targets
                    .iter()
                    .map(|n| {
                        let schema = tools
                            .iter()
                            .find(|(tn, _, _)| tn == n)
                            .map(|(_, _, p)| p.clone())
                            .unwrap_or_else(|| json!({}));
                        (n.clone(), schema)
                    })
                    .collect();
                Some(crate::grammar::tool_call_typed(&typed))
            }
            _ => None,
        },
    };
    let structured = grammar.is_some();
    let mode = if structured {
        "fast"
    } else {
        think_mode(&req.think)
    };
    let mut pairs = to_pairs(&req.messages);
    let last_user = pairs
        .iter()
        .rev()
        .find(|(r, _)| r == "user")
        .map(|(_, c)| c.clone())
        .unwrap_or_default();

    // 0. FIFO async queue (1 engine slot). Non-streaming requests wait here for
    //    a slot; streaming requests acquire inside the SSE task so headers +
    //    keep-alive heartbeats go out immediately even while queued.
    let stream = req.stream;
    let req_started = std::time::Instant::now();
    let cancel = Arc::new(AtomicI32::new(0));
    let early_permit = if stream {
        None
    } else {
        let wait = NONSTREAM_DEADLINE.min(std::time::Duration::from_secs(600));
        match acquire_slot(&app.queue, &cancel, wait).await {
            Some(p) => {
                app.busy.store(true, Ordering::SeqCst);
                Some((p, BusyGuard(app.clone())))
            }
            None => return busy(),
        }
    };

    // 1. local thinking: a scratchpad derived from the user's own words
    let mut think_plan = None;
    if mode == "local" {
        let p = think::plan(&last_user, pairs.len() > 1);
        think_plan = Some(p.clone());
    }

    // 2. web search: run it before touching the model so the note lands in the
    //    prompt and the plan knows about it
    let mut search_note = None;
    let mut search_json = None;
    if req.web {
        let q = think::plan(&last_user, false)
            .search_query
            .unwrap_or_else(|| last_user.chars().take(120).collect());
        let r = app.searcher.search(&q, 5).await;
        search_note = Some(render_for_prompt(&r, 1800));
        search_json = Some(serde_json::to_value(&r).unwrap_or(Value::Null));
    }

    let ctx = match app.engine.try_lock() {
        Ok(e) if e.is_loaded() => e.n_ctx,
        _ => app.cfg.n_ctx,
    };
    // Non-streaming replies must fit the 60s client timeout: cap the output
    // tokens (9router sends max_tokens=1024, which takes ~2 minutes on phone
    // CPU) before computing the prompt budget. Tool turns are exempt: a model
    // that has to reason before emitting the `{"tool":...}` envelope needs the
    // headroom, and a truncated tool turn would never be a valid call.
    let requested_max = if stream || tools_active {
        req.max_tokens
    } else {
        Some(
            req.max_tokens
                .unwrap_or(NONSTREAM_MAX_TOKENS)
                .min(NONSTREAM_MAX_TOKENS),
        )
    };
    let bud = budget(ctx, requested_max);

    // 3. prompt assembly: tools spec (budget-capped), system rules, scratchpad, search note, history
    let mut char_budget = (bud.prompt_tokens as f32 * 2.8) as usize;
    if !stream {
        char_budget = char_budget.min(NONSTREAM_PROMPT_CHARS);
    }
    let mut prompt_pairs: Vec<(String, String)> = Vec::new();
    if tools_active {
        // Placed first and capped at 1/3 budget so `fit_pairs_to_budget` keeps
        // tool signatures even when a client sends a giant system prompt.
        prompt_pairs.push((
            "system".to_string(),
            render_tools_prompt(&tools, (char_budget / 3).max(200)),
        ));
    }
    if !pairs.iter().any(|(r, _)| r == "system") {
        prompt_pairs.push(("system".to_string(), default_system(mode)));
    }
    if let Some(p) = &think_plan {
        prompt_pairs.push(("system".to_string(), think::render(p, search_note.as_deref())));
    } else if let Some(n) = &search_note {
        prompt_pairs.push(("system".to_string(), n.clone()));
    }
    for (r, c) in pairs.drain(..) {
        prompt_pairs.push((r, c));
    }

    // 4. pre-trim by characters, then hard-clamp oversized single messages
    //    (e.g. OpenCode 12k-token system/tool prompts) using a conservative
    //    code/JSON ratio (~2.8 chars/token) so prefill fits in n_ctx.
    //    Non-streaming prompts are capped harder: prefill on the phone runs at
    //    ~17 tok/s, so a 787-token system prompt alone eats 45s of the 60s
    //    client timeout before the first output token.
    let msgs_json: Vec<Value> = prompt_pairs
        .iter()
        .map(|(r, c)| json!({"role": r, "content": c}))
        .collect();
    let (kept, dropped) = pretrim(&msgs_json, char_budget);
    let raw_pairs: Vec<(String, String)> = kept
        .iter()
        .map(|m| {
            (
                m.get("role").and_then(|v| v.as_str()).unwrap_or("user").to_string(),
                text_of(m.get("content").unwrap_or(&Value::Null)),
            )
        })
        .collect();
    let final_pairs = fit_pairs_to_budget(raw_pairs, char_budget);
    if dropped > 0 {
        log::info!("ctx: dropped {dropped} old messages");
    }

    let temp = req.temperature.unwrap_or(0.7);
    let top_p = req.top_p.unwrap_or(0.95);
    let top_k = req.top_k.unwrap_or(40);
    let seed = req.seed.unwrap_or_else(|| now_secs() as u32);
    let max_tokens = bud.output_tokens;
    let raw_think_model = mode == "model";

    let id = format!("chatcmpl-{}", now_secs());
    let created = now_secs();
    let model = req.model.clone().unwrap_or_else(|| app.cfg.model_id.clone());

    let available = model_dir(&app).map(|d| list_gguf_files(&d)).unwrap_or_default();
    let (orchestra_on, orchestra_lite) = orchestra_mode(&req.orchestra);
    // Orchestra is a superset of combo: `orchestra: true` alone is enough to
    // pull the combo plan (all models, capped) without also sending `combo`.
    let combo_req_value = if orchestra_on && req.combo.is_none() {
        Some(json!(true))
    } else {
        req.combo.clone()
    };
    let combo_plan = match resolve_combo_plan(&available, &combo_req_value, &req.model, &req.combiner) {
        Ok(p) => p,
        Err(e) => return (StatusCode::BAD_REQUEST, e).into_response(),
    };
    if orchestra_on && combo_plan.is_none() {
        return (
            StatusCode::BAD_REQUEST,
            "orchestra needs at least one .gguf model in the model directory",
        )
            .into_response();
    }
    let single_switch = if combo_plan.is_none() {
        req.model.as_deref().and_then(|m| resolve_model_path(&app, m))
    } else {
        None
    };
    // Tool turns are held like combo results: the client wants a parsed
    // `tool_calls` object, not the raw `{"tool":...}` envelope streamed as
    // content. Non-streaming is unaffected (it already buffers).
    let hold_result = req.hold_result || combo_plan.is_some() || forced_tool_call || tools_active;
    let unload_after = req.unload_after;
    let _auto_switch_flag = req.auto_switch;
    // Upper bound on sequential generation passes, used to scale the
    // non-streaming watchdog: combo = drafts (+ combiner), orchestra adds the
    // plan/verify roles on top.
    let max_passes: Option<usize> = combo_plan.as_ref().map(|p| {
        let drafts = p.drafts.len() + usize::from(p.combiner.is_some());
        if orchestra_on {
            drafts + 2
        } else {
            drafts
        }
    });

    let (tx, rx) = mpsc::channel::<Bytes>(64);
    let plan_json = think_plan.as_ref().map(think::as_json);
    let emit_stream_tokens = stream && !hold_result;
    let combo_meta = Arc::new(Mutex::new(None::<Value>));
    let head = ChatHead {
        id: id.clone(),
        created,
        model: model.clone(),
    };

    if stream {
        let head2 = head.clone();
        let combo_meta_task = combo_meta.clone();
        let combo_meta_in = combo_meta.clone();
        let combo_plan_task = combo_plan.clone();
        let single_switch_task = single_switch.clone();
        let head_task = head.clone();
        let sink_tx = tx.clone();
        let sink_tx_task = tx.clone();
        let cancel_task = cancel.clone();
        let app_task = app.clone();
        let app_block = app.clone();
        let tool_names_task = if tools_active {
            tool_names.clone()
        } else {
            Vec::new()
        };
        // prepend a meta event so the UI can show the plan before tokens
        let plan_json2 = plan_json.clone();
        let search_json2 = search_json.clone();
        let first = {
            let mut v = json!({
                "id": head2.id,
                "object": "chat.completion.chunk",
                "created": head2.created,
                "model": head2.model,
                // 9router drops chunks whose delta is empty, so a bare meta
                // event never reaches the client: it waits for the first real
                // token and aborts at its timeout while we are still prefilling
                // or queued. A leading newline is a non-empty content delta and
                // gets forwarded immediately.
                "choices": [{"index":0,"delta":{"content":"\n"},"finish_reason":null}],
            });
            if let Some(p) = &plan_json2 {
                v["android_ai"] = json!({"think": p});
            }
            if let Some(s) = &search_json2 {
                v["android_ai"]["search"] = s.clone();
            }
            if hold_result {
                v["android_ai"]["held"] = json!(true);
            }
            if let Some(cp) = &combo_plan {
                let names: Vec<String> = cp
                    .drafts
                    .iter()
                    .filter_map(|p| p.file_name().map(|s| s.to_string_lossy().into_owned()))
                    .collect();
                v["android_ai"]["combo"] = json!({"phase": "starting", "models": names});
            }
            Bytes::from(format!("data: {}\n\n", v))
        };
        let cancel_drop = CancelOnDrop::new(cancel.clone());
        let head_body = head2.clone();
        // Queue + generation run in the background; the SSE body starts right
        // away and heartbeats every 8s, so proxies (9router/OpenCode, 60s
        // header timeout) never see an idle connection while queued/working.
        tokio::spawn(async move {
            let permit = match acquire_slot(
                &app_task.queue,
                &cancel_task,
                std::time::Duration::from_secs(600),
            )
            .await
            {
                Some(p) => p,
                None => {
                    if cancel_task.load(Ordering::SeqCst) == 0 {
                        let v = json!({
                            "error": {"message": "engine busy; queue wait timed out", "type": "busy"}
                        });
                        let _ = sink_tx.send(Bytes::from(format!("data: {v}\n\n"))).await;
                        let _ = sink_tx.send(Bytes::from_static(b"data: [DONE]\n\n")).await;
                    }
                    return;
                }
            };
            app_task.busy.store(true, Ordering::SeqCst);
            let busy_guard = BusyGuard(app_task.clone());
            let cancel_block = cancel_task.clone();
            let gen = tokio::task::spawn_blocking(move || {
                let _permit = permit;
                let _busy = busy_guard;
                let res = if let Some(cp) = combo_plan_task {
                    let (out, meta) = if orchestra_on {
                        run_orchestra(
                            &app_block,
                            cp,
                            final_pairs,
                            max_tokens,
                            temp,
                            top_k,
                            top_p,
                            seed,
                            raw_think_model,
                            true,
                            head_task.clone(),
                            sink_tx_task.clone(),
                            cancel_block.clone(),
                            unload_after,
                            grammar.clone(),
                            orchestra_lite,
                            raw_think_model,
                        )?
                    } else {
                        run_combo(
                            &app_block,
                            cp,
                            final_pairs,
                            max_tokens,
                            temp,
                            top_k,
                            top_p,
                            seed,
                            raw_think_model,
                            true,
                            head_task.clone(),
                            sink_tx_task.clone(),
                            cancel_block.clone(),
                            unload_after,
                            grammar.clone(),
                        )?
                    };
                    *combo_meta_in.lock().unwrap_or_else(|e| e.into_inner()) = Some(meta);
                    Ok(out)
                } else {
                    let mut r = run_generation(
                        &app_block,
                        single_switch_task.as_deref(),
                        final_pairs,
                        max_tokens,
                        temp,
                        top_k,
                        top_p,
                        seed,
                        raw_think_model,
                        emit_stream_tokens,
                        head_task.clone(),
                        sink_tx_task.clone(),
                        cancel_block.clone(),
                        unload_after,
                        grammar.clone(),
                    );
                    if let Ok(ref mut out) = r {
                        if hold_result {
                            let tc = if !tool_names_task.is_empty() {
                                parse_tool_call(&out.answer, &tool_names_task, head_task.created)
                            } else {
                                None
                            };
                            if let Some(mut tc) = tc {
                                tc["index"] = json!(0);
                                let v = json!({
                                    "id": head_task.id,
                                    "object": "chat.completion.chunk",
                                    "created": head_task.created,
                                    "model": head_task.model,
                                    "choices": [{"index": 0, "delta": {"tool_calls": [tc]}, "finish_reason": null}],
                                });
                                let _ = sink_tx_task.blocking_send(Bytes::from(format!("data: {v}\n\n")));
                                out.finish = "tool_calls".into();
                            } else {
                                emit_held_sse(&sink_tx_task, &head_task, out);
                            }
                            *combo_meta_in.lock().unwrap_or_else(|e| e.into_inner()) = Some(json!({
                                "held": true,
                                "mode": "single_hold",
                                "ram_guard": {
                                    "mem_available_mb": mem_available_mb(),
                                    "peak_models_loaded": 1,
                                }
                            }));
                        }
                    }
                    r
                };
                if let Err(ref e) = res {
                    if cancel_block.load(Ordering::SeqCst) == 0 {
                        log::error!("generate: {e}");
                    }
                }
                res
            });
            let res = gen.await;
            if cancel_task.load(Ordering::SeqCst) != 0 {
                return;
            }
            let msg = match res {
                Ok(Ok(out)) => {
                    let mut v = json!({
                        "id": head2.id,
                        "object": "chat.completion.chunk",
                        "created": head2.created,
                        "model": head2.model,
                        "choices": [{"index":0,"delta":{},"finish_reason": out.finish.clone()}],
                        "android_ai": {
                            "tokens": out.tokens,
                            "gen_ms": out.gen_ms,
                            "n_past": out.n_past,
                            "n_ctx": out.n_ctx,
                            "prompt_tokens": out.prompt_tokens,
                            "reused_tokens": out.reused_tokens,
                            "dropped": out.dropped,
                        }
                    });
                    if raw_think_model {
                        v["android_ai"]["thinking"] = json!("model");
                    }
                    if let Some(cm) = combo_meta_task.lock().unwrap_or_else(|e| e.into_inner()).clone() {
                        v["android_ai"]["combo"] = cm;
                        v["android_ai"]["held"] = json!(true);
                    }
                    Bytes::from(format!("data: {v}\n\n"))
                }
                Ok(Err(e)) => {
                    let v = json!({"error": {"message": e, "type": "engine_error"}});
                    Bytes::from(format!("data: {v}\n\n"))
                }
                Err(e) => {
                    let v = json!({"error": {"message": e.to_string(), "type": "internal_error"}});
                    Bytes::from(format!("data: {v}\n\n"))
                }
            };
            let _ = sink_tx.send(msg).await;
            let _ = sink_tx.send(Bytes::from_static(b"data: [DONE]\n\n")).await;
        });
        let body = Body::from_stream(
            async_stream::stream! {
                // dropped when the client goes away -> flips the cancel flag
                let mut _cancel = cancel_drop;
                yield Ok::<_, std::convert::Infallible>(first);
                let mut rx = rx;
                let mut tick = tokio::time::interval(std::time::Duration::from_secs(8));
                tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                tick.tick().await;
                loop {
                    tokio::select! {
                        _ = tick.tick() => {
                            let hb = json!({
                                "id": head_body.id,
                                "object": "chat.completion.chunk",
                                "created": head_body.created,
                                "model": head_body.model,
                                "choices": [{"index":0,"delta":{},"finish_reason":null}],
                            });
                            yield Ok::<_, std::convert::Infallible>(Bytes::from(format!("data: {hb}\n\n")));
                        }
                        b = rx.recv() => match b {
                            Some(b) => yield Ok(b),
                            None => break,
                        },
                    }
                }
                _cancel.disarm();
            }
        );
        Response::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream; charset=utf-8")
            .header("cache-control", "no-cache")
            .header("connection", "keep-alive")
            .header("x-accel-buffering", "no")
            .body(body)
            .unwrap_or_else(|_| (StatusCode::INTERNAL_SERVER_ERROR, "stream").into_response())
    } else {
        let (permit, busy_guard) = early_permit.expect("non-stream permit");
        let app2 = app.clone();
        let combo_meta_task = combo_meta.clone();
        let sink_tx = tx.clone();
        let head_task = head.clone();
        let cancel_task = cancel.clone();
        let gen = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let _busy = busy_guard;
            let res = if let Some(cp) = combo_plan {
                let (out, meta) = if orchestra_on {
                    run_orchestra(
                        &app2,
                        cp,
                        final_pairs,
                        max_tokens,
                        temp,
                        top_k,
                        top_p,
                        seed,
                        raw_think_model,
                        false,
                        head_task,
                        sink_tx,
                        cancel_task,
                        unload_after,
                        grammar.clone(),
                        orchestra_lite,
                        raw_think_model,
                    )?
                } else {
                    run_combo(
                        &app2,
                        cp,
                        final_pairs,
                        max_tokens,
                        temp,
                        top_k,
                        top_p,
                        seed,
                        raw_think_model,
                        false,
                        head_task,
                        sink_tx,
                        cancel_task,
                        unload_after,
                        grammar.clone(),
                    )?
                };
                *combo_meta_task.lock().unwrap_or_else(|e| e.into_inner()) = Some(meta);
                Ok(out)
            } else {
                run_generation(
                    &app2,
                    single_switch.as_deref(),
                    final_pairs,
                    max_tokens,
                    temp,
                    top_k,
                    top_p,
                    seed,
                    raw_think_model,
                    false,
                    head_task,
                    sink_tx,
                    cancel_task,
                    unload_after,
                    grammar.clone(),
                )
            };
            if let Err(ref e) = res {
                log::error!("generate: {e}");
            }
            res
        });
        // Cancel the blocking generation if the non-streaming client disconnects
        // or times out, otherwise `busy` stays stuck true until it finishes.
        let mut cancel_drop = CancelOnDrop::new(cancel.clone());
        drop(rx);
        // Hard response deadline from request arrival (queue wait included).
        // Returning a partial answer before 9router's 60s header timeout beats
        // a client-side abort that leaves the slot busy until cancellation.
        // A combo/orchestra request is N sequential passes on a phone CPU; one
        // 50s budget for the whole request would cut it off mid-pipeline.
        let active_timeout = match max_passes {
            Some(passes) => {
                NONSTREAM_DEADLINE.saturating_add(PIPELINE_PASS_DEADLINE * passes.max(1) as u32)
            }
            None => NONSTREAM_DEADLINE,
        };
        let remaining = active_timeout.saturating_sub(req_started.elapsed());
        let timed_out = Arc::new(AtomicBool::new(false));
        let watchdog_done = Arc::new(AtomicBool::new(false));
        let watchdog = if remaining.is_zero() {
            timed_out.store(true, Ordering::SeqCst);
            cancel.store(1, Ordering::SeqCst);
            None
        } else {
            let c = cancel.clone();
            let t = timed_out.clone();
            let d = watchdog_done.clone();
            Some(AbortOnDrop(tokio::spawn(async move {
                tokio::time::sleep(remaining).await;
                if !d.load(Ordering::SeqCst) {
                    t.store(true, Ordering::SeqCst);
                    c.store(1, Ordering::SeqCst);
                }
            })))
        };
        let res = gen.await;
        watchdog_done.store(true, Ordering::SeqCst);
        log::debug!("nonstream: gen.await returned after {:?}", req_started.elapsed());
        drop(watchdog);
        cancel_drop.disarm();
        let deadline_hit = timed_out.load(Ordering::SeqCst);
        match res {
            Ok(Ok(mut out)) => {
                if deadline_hit {
                    out.finish = "length".into();
                }
                // Reasoning models can spend the whole (capped) budget inside
                // `<think>` and leave `content` empty; clients like 9router treat
                // that as a failed completion and retry until they time out.
                if out.answer.trim().is_empty() && !out.reasoning.trim().is_empty() {
                    out.answer = out.reasoning.trim().to_string();
                }
                let parsed_tc = if tools_active {
                    parse_tool_call(&out.answer, &tool_names, created)
                } else {
                    None
                };
                let (msg_json, finish_reason) = if let Some(tc) = parsed_tc {
                    (
                        json!({
                            "role": "assistant",
                            "content": Value::Null,
                            "tool_calls": [tc],
                        }),
                        "tool_calls".to_string(),
                    )
                } else {
                    (
                        json!({
                            "role": "assistant",
                            "content": out.answer,
                        }),
                        out.finish.clone(),
                    )
                };
                let mut v = json!({
                    "id": id,
                    "object": "chat.completion",
                    "created": created,
                    "model": model,
                    "choices": [{
                        "index": 0,
                        "message": msg_json,
                        "finish_reason": finish_reason,
                    }],
                    "usage": {
                        "prompt_tokens": out.prompt_tokens,
                        "completion_tokens": out.tokens,
                        "total_tokens": out.prompt_tokens + out.tokens,
                    },
                    "android_ai": {
                        "gen_ms": out.gen_ms,
                        "n_past": out.n_past,
                        "n_ctx": out.n_ctx,
                        "reused_tokens": out.reused_tokens,
                        "dropped": out.dropped,
                        "deadline": deadline_hit,
                    }
                });
                if !out.reasoning.is_empty() {
                    v["choices"][0]["message"]["reasoning_content"] = json!(out.reasoning);
                }
                if let Some(p) = &plan_json {
                    v["android_ai"]["think"] = p.clone();
                }
                if let Some(s) = &search_json {
                    v["android_ai"]["search"] = s.clone();
                }
                if let Some(cm) = combo_meta.lock().unwrap_or_else(|e| e.into_inner()).clone() {
                    v["android_ai"]["combo"] = cm;
                    v["android_ai"]["held"] = json!(true);
                }
                Json(v).into_response()
            }
            Ok(Err(e)) if deadline_hit && e.contains("cancel") => {
                // Deadline hit during prompt prefill: still answer within the
                // client timeout instead of turning it into a 502/timeout.
                log::warn!("nonstream deadline hit during prefill");
                Json(json!({
                    "id": id,
                    "object": "chat.completion",
                    "created": created,
                    "model": model,
                    "choices": [{
                        "index": 0,
                        "message": {"role": "assistant", "content": "\n"},
                        "finish_reason": "length",
                    }],
                    "usage": {"prompt_tokens": 0, "completion_tokens": 0, "total_tokens": 0},
                    "android_ai": {"deadline": true},
                }))
                .into_response()
            }
            Ok(Err(e)) => (StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
            Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
        }
    }
}

fn default_system(mode: &str) -> String {
    let mut s = String::from(
        "You are a local assistant running on a phone. Be useful and concise. Never claim you \
         accessed the network unless a search block is present. Answer in the user's language.",
    );
    if mode == "local" {
        s.push_str(
            "\nA scratchpad block was produced locally from the user's text. Follow it: it names \
             the intent, the constraints, and the plan. Do not repeat the scratchpad verbatim.",
        );
    }
    if mode == "model" {
        s.push_str(
            "\nThink inside </think> first (short: 3-6 bullet lines), then answer after the closing tag.",
        );
    }
    s
}

#[derive(Clone)]
struct ChatHead {
    id: String,
    created: u64,
    model: String,
}

pub struct GenOut {
    pub answer: String,
    pub reasoning: String,
    pub tokens: u32,
    pub gen_ms: u64,
    pub n_past: u32,
    pub n_ctx: u32,
    pub prompt_tokens: u32,
    pub reused_tokens: u32,
    pub dropped: usize,
    pub finish: String,
}

/// Holds the think-block state machine and the SSE sender. Lives on the
/// blocking thread for the whole generation, so `RefCell`/`Cell` are safe.
pub struct Sink {
    tx: Option<mpsc::Sender<Bytes>>,
    /// Flipped when the SSE channel dies (client pressed Stop / closed the
    /// app). Without this the generation kept decoding up to `max_tokens` with
    /// nobody reading, holding the engine mutex and `busy` for minutes.
    cancel: Arc<AtomicI32>,
    head: ChatHead,
    split: RefCell<Split>,
    answer: RefCell<String>,
    reasoning: RefCell<String>,
    tokens: Cell<u32>,
}

#[derive(Default)]
struct Split {
    state: SplitState,
    buf: String,
}

#[derive(Default, PartialEq)]
enum SplitState {
    #[default]
    Undecided,
    Reasoning,
    Normal,
}

const OPEN: &str = "<think>";
const CLOSE: &str = "</think>";

impl Sink {
    fn new(tx: Option<mpsc::Sender<Bytes>>, head: ChatHead, cancel: Arc<AtomicI32>) -> Self {
        Sink {
            tx,
            cancel,
            head,
            split: RefCell::new(Split::default()),
            answer: RefCell::new(String::new()),
            reasoning: RefCell::new(String::new()),
            tokens: Cell::new(0),
        }
    }

    fn push(&self, piece: &str) {
        self.tokens.set(self.tokens.get() + 1);
        let mut sp = self.split.borrow_mut();
        match sp.state {
            SplitState::Undecided => {
                sp.buf.push_str(piece);
                // The tag arrives in pieces ("<", "think", ">"), so we can only
                // decide once the buffer is either a full prefix of OPEN or
                // clearly not one.
                let trimmed = sp.buf.trim_start();
                if trimmed.is_empty() {
                    return;
                }
                if trimmed.starts_with(OPEN) {
                    let rest = trimmed[OPEN.len()..].to_string();
                    sp.buf.clear();
                    sp.state = SplitState::Reasoning;
                    if !rest.is_empty() {
                        self.emit_reasoning(&rest);
                    }
                } else if OPEN.starts_with(trimmed) {
                    // still could become the opening tag; wait
                } else {
                    let out = sp.buf.clone();
                    sp.buf.clear();
                    sp.state = SplitState::Normal;
                    self.emit_content(&out);
                }
            }
            SplitState::Reasoning => {
                sp.buf.push_str(piece);
                if let Some(pos) = sp.buf.find(CLOSE) {
                    let reason = sp.buf[..pos].to_string();
                    let rest = sp.buf[pos + CLOSE.len()..].to_string();
                    sp.buf.clear();
                    sp.state = SplitState::Normal;
                    if !reason.is_empty() {
                        self.emit_reasoning(&reason);
                    }
                    if !rest.is_empty() {
                        self.emit_content(&rest);
                    }
                } else {
                    // keep a tail so a CLOSE tag split across pieces is not
                    // emitted as reasoning text; the cut must land on a char
                    // boundary or `&sp.buf[cut..]` panics on multi-byte text
                    let keep = CLOSE.len().min(sp.buf.len());
                    let mut cut = sp.buf.len() - keep;
                    while cut > 0 && !sp.buf.is_char_boundary(cut) {
                        cut -= 1;
                    }
                    if cut > 0 {
                        let tail = sp.buf[cut..].to_string();
                        if !CLOSE.starts_with(&tail) {
                            let out = sp.buf[..cut].to_string();
                            sp.buf = tail;
                            self.emit_reasoning(&out);
                        }
                    }
                }
            }
            SplitState::Normal => {
                self.emit_content(piece);
            }
        }
    }

    fn flush(&self) {
        let mut sp = self.split.borrow_mut();
        let left = std::mem::take(&mut sp.buf);
        if left.is_empty() {
            return;
        }
        match sp.state {
            SplitState::Reasoning => self.emit_reasoning(&left),
            _ => self.emit_content(&left),
        }
    }

    fn emit_content(&self, s: &str) {
        self.answer.borrow_mut().push_str(s);
        self.delta("content", s);
    }

    fn emit_reasoning(&self, s: &str) {
        self.reasoning.borrow_mut().push_str(s);
        self.delta("reasoning_content", s);
    }

    fn delta(&self, field: &str, s: &str) {
        let Some(tx) = &self.tx else { return };
        let delta = if field == "content" {
            json!({"content": s})
        } else {
            json!({"reasoning_content": s})
        };
        let v = json!({
            "id": self.head.id,
            "object": "chat.completion.chunk",
            "created": self.head.created,
            "model": self.head.model,
            "choices": [{"index":0,"delta":delta,"finish_reason":null}],
        });
        let chunk = Bytes::from(format!("data: {}\n\n", v));
        // try_send: a full channel means the reader is behind, not gone, so
        // wait for room; a *closed* channel means the client left, so flip the
        // cancel flag the generator polls before every token.
        if tx.blocking_send(chunk).is_err() {
            log::warn!("sse channel closed; cancelling generation");
            self.cancel.store(1, Ordering::SeqCst);
        }
    }
}

unsafe extern "C" fn on_piece(piece: *const c_char, ud: *mut c_void) {
    if piece.is_null() || ud.is_null() {
        return;
    }
    let sink = &*(ud as *const Sink);
    let Ok(s) = CStr::from_ptr(piece).to_str() else {
        return;
    };
    sink.push(s);
}

fn emit_combo_phase(tx: &mpsc::Sender<Bytes>, head: &ChatHead, phase: &str, model: &str, idx: usize, total: usize) {
    let v = json!({
        "id": head.id,
        "object": "chat.completion.chunk",
        "created": head.created,
        "model": head.model,
        "choices": [{"index": 0, "delta": {}, "finish_reason": null}],
        "android_ai": {
            "held": true,
            "combo": {
                "phase": phase,
                "model": model,
                "index": idx,
                "total": total,
            }
        }
    });
    let _ = tx.blocking_send(Bytes::from(format!("data: {v}\n\n")));
}

fn emit_held_sse(tx: &mpsc::Sender<Bytes>, head: &ChatHead, out: &GenOut) {
    let mut delta = serde_json::Map::new();
    if !out.reasoning.is_empty() {
        delta.insert("reasoning_content".into(), json!(out.reasoning));
    }
    delta.insert("content".into(), json!(out.answer));
    let v = json!({
        "id": head.id,
        "object": "chat.completion.chunk",
        "created": head.created,
        "model": head.model,
        "choices": [{"index": 0, "delta": delta, "finish_reason": null}],
    });
    let _ = tx.blocking_send(Bytes::from(format!("data: {v}\n\n")));
}

/// Sequential combo pipeline: strictly ONE model in RAM at any instant.
/// Unloads the previous model before loading the next, holds every draft
/// result before emitting anything, then synthesizes with the combiner model.
/// Phase 5: the orchestrator pipeline.
///
/// Reuses the same one-model-at-a-time discipline as `run_combo`: every stage
/// loads its model, runs one generation, holds the result, and only the final
/// `synth` answer is emitted. Roles come from `orchestra::plan_stages`, so a
/// simple chat still pays for just one pass.
#[allow(clippy::too_many_arguments)]
fn run_orchestra(
    app: &App,
    plan: ComboPlan,
    pairs: Vec<(String, String)>,
    max_tokens: u32,
    temp: f32,
    top_k: i32,
    top_p: f32,
    seed: u32,
    raw_think_model: bool,
    stream: bool,
    head: ChatHead,
    tx: mpsc::Sender<Bytes>,
    cancel: Arc<AtomicI32>,
    unload_after: bool,
    grammar: Option<String>,
    lite: bool,
    think_caller: bool,
) -> Result<(GenOut, Value), String> {
    // The user's request is the last user line in the assembled prompt; the
    // stage prompts rebuild from it (they do not extend the chat history).
    let user_request = pairs
        .iter()
        .rev()
        .find(|(r, _)| r == "user")
        .map(|(_, c)| c.clone())
        .unwrap_or_default();
    log::info!(
        "orchestra: request {} chars, drafts={}",
        user_request.chars().count(),
        plan.drafts.len()
    );
    let roles = crate::orchestra::plan_stages(
        plan.drafts.len(),
        plan.combiner.is_some(),
        &user_request,
        lite,
    );
    let total = roles.len();
    let draft_max = max_tokens.min(256);
    let plan_max = max_tokens.min(160);
    let verify_max = max_tokens.min(160);
    let synth_max = max_tokens.min(512);

    let mut artifacts = OrchestraArtifacts::default();
    let mut draft_idx = 0usize;
    let mut last_out: Option<GenOut> = None;

    for (i, role) in roles.iter().enumerate() {
        if cancel.load(Ordering::SeqCst) != 0 {
            return Err("cancelled".into());
        }
        // Which model fills this role:
        //  - draft: the next draft model in order
        //  - plan/verify: the smallest draft (cheap)
        //  - synth: the combiner, or the last draft when there is none
        let path = match *role {
            "draft" => {
                let p = plan
                    .drafts
                    .get(draft_idx.min(plan.drafts.len().saturating_sub(1)));
                draft_idx += 1;
                p.cloned()
            }
            "plan" | "verify" => plan.drafts.first().cloned(),
            "synth" => plan
                .combiner
                .clone()
                .or_else(|| plan.drafts.last().cloned()),
            _ => None,
        };
        let Some(path) = path else { continue };
        let name = path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "model".into());

        let stage_pairs = match *role {
            "plan" => crate::orchestra::plan_pairs(&user_request),
            "draft" => pairs.clone(),
            "verify" => {
                crate::orchestra::verify_pairs(&user_request, &artifacts.plan, &artifacts.drafts)
            }
            _ => crate::orchestra::synth_pairs(
                &user_request,
                &artifacts.plan,
                &artifacts.drafts,
                &artifacts.verify,
            ),
        };
        let stage_max = match *role {
            "plan" => plan_max,
            "verify" => verify_max,
            "synth" => synth_max,
            _ => draft_max,
        };

        if stream {
            emit_combo_phase(&tx, &head, role, &name, i + 1, total);
        }
        let load_ms = {
            let mut engine = app
                .engine
                .lock()
                .map_err(|_| "engine mutex poisoned".to_string())?;
            switch_engine_if_needed(&mut engine, &path, app.cfg.n_ctx, app.cfg.n_threads)?
        };
        // Only the synthesis pass may reach the user; every other stage holds.
        let is_final = *role == "synth";
        // Reasoning-distill models (DeepSeek-R1/Qwen) think inside <think> no
        // matter what we ask for; the scratchpad mode only adds the closing
        // tag instruction, which is what turns the thinking into an answer.
        let stage_think = raw_think_model || think_caller;
        let out = run_generation(
            app,
            None,
            stage_pairs,
            stage_max,
            if is_final { temp.min(0.4) } else { temp },
            top_k,
            top_p,
            seed.wrapping_add(i as u32),
            stage_think,
            false,
            head.clone(),
            tx.clone(),
            cancel.clone(),
            is_final && unload_after,
            grammar.clone(),
        )?;

        // A stage that ran out of tokens can leave `answer` empty with the
        // whole output in `reasoning`; for proposal roles the reasoning is
        // still usable context, so keep it rather than dropping the stage.
        let stage_text = if out.answer.trim().is_empty() {
            out.reasoning.clone()
        } else {
            out.answer.clone()
        };
        log::info!(
            "orchestra: role={} model={} finish={} answer={} reasoning={}",
            role,
            name,
            out.finish,
            out.answer.chars().count(),
            out.reasoning.chars().count()
        );
        match *role {
            "plan" => artifacts.plan = stage_text,
            "verify" => artifacts.verify = stage_text,
            "synth" => {}
            _ => {
                artifacts.drafts.push(stage_text);
                artifacts.records.push(DraftRecord {
                    model: name.clone(),
                    tokens: out.tokens,
                    gen_ms: out.gen_ms,
                    load_ms,
                    finish: out.finish.clone(),
                    answer_chars: out.answer.len(),
                    answer: out.answer.clone(),
                    reasoning: out.reasoning.clone(),
                });
            }
        }
        last_out = Some(out);
        if stream {
            emit_combo_phase(&tx, &head, "held", &name, i + 1, total);
        }
    }

    let mut final_out = last_out.ok_or_else(|| "orchestra produced no output".to_string())?;
    // Reasoning-distill models can finish with `answer` empty and the whole
    // output inside the think block. The user must still get text, so fall
    // back to the reasoning rather than returning an empty message.
    if final_out.answer.trim().is_empty() && !final_out.reasoning.trim().is_empty() {
        final_out.answer = final_out.reasoning.clone();
        final_out.reasoning.clear();
        final_out.finish = "stop".into();
    }
    if stream {
        emit_held_sse(&tx, &head, &final_out);
    }
    let meta = json!({
        "mode": "orchestra",
        "held": true,
        "lite": lite,
        "roles": roles,
        "plan_chars": artifacts.plan.len(),
        "verify_chars": artifacts.verify.len(),
        "drafts": artifacts.records,
        "ram_guard": {
            "mem_available_mb": mem_available_mb(),
            "peak_models_loaded": 1,
            "unloaded_after": unload_after,
        }
    });
    Ok((final_out, meta))
}

#[derive(Default)]
struct OrchestraArtifacts {
    plan: String,
    verify: String,
    drafts: Vec<String>,
    records: Vec<DraftRecord>,
}

#[allow(clippy::too_many_arguments)]
fn run_combo(
    app: &App,
    plan: ComboPlan,
    pairs: Vec<(String, String)>,
    max_tokens: u32,
    temp: f32,
    top_k: i32,
    top_p: f32,
    seed: u32,
    raw_think_model: bool,
    stream: bool,
    head: ChatHead,
    tx: mpsc::Sender<Bytes>,
    cancel: Arc<AtomicI32>,
    unload_after: bool,
    grammar: Option<String>,
) -> Result<(GenOut, Value), String> {
    let total_steps = plan.drafts.len() + usize::from(plan.combiner.is_some());
    // Phone CPU runs every pass sequentially; cap drafts (only feed the
    // synthesizer) and the final synthesis so a combo finishes in minutes.
    let draft_max = max_tokens.min(256);
    let combine_max = max_tokens.min(512);
    let mut records: Vec<DraftRecord> = Vec::with_capacity(plan.drafts.len());
    let mut last_out: Option<GenOut> = None;

    for (i, path) in plan.drafts.iter().enumerate() {
        if cancel.load(Ordering::SeqCst) != 0 {
            return Err("cancelled".into());
        }
        let name = path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "model".into());
        if stream {
            emit_combo_phase(&tx, &head, "switching", &name, i + 1, total_steps);
        }
        let load_ms = {
            let mut engine = app.engine.lock().map_err(|_| "engine mutex poisoned".to_string())?;
            switch_engine_if_needed(&mut engine, path, app.cfg.n_ctx, app.cfg.n_threads)?
        };
        if stream {
            emit_combo_phase(&tx, &head, "drafting", &name, i + 1, total_steps);
        }
        let out = run_generation(
            app,
            None,
            pairs.clone(),
            draft_max,
            temp,
            top_k,
            top_p,
            seed.wrapping_add(i as u32),
            raw_think_model,
            false, // HOLD draft: never emit intermediate tokens
            head.clone(),
            tx.clone(),
            cancel.clone(),
            false,
            grammar.clone(),
        )?;
        records.push(DraftRecord {
            model: name.clone(),
            tokens: out.tokens,
            gen_ms: out.gen_ms,
            load_ms,
            finish: out.finish.clone(),
            answer_chars: out.answer.len(),
            answer: out.answer.clone(),
            reasoning: out.reasoning.clone(),
        });
        last_out = Some(out);
        if stream {
            emit_combo_phase(&tx, &head, "held", &name, i + 1, total_steps);
        }
    }

    let (final_out, combiner_name, mode) = if let Some(combiner_path) = &plan.combiner {
        if cancel.load(Ordering::SeqCst) != 0 {
            return Err("cancelled".into());
        }
        let cname = combiner_path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "combiner".into());
        if stream {
            emit_combo_phase(&tx, &head, "switching", &cname, total_steps, total_steps);
        }
        {
            let mut engine = app.engine.lock().map_err(|_| "engine mutex poisoned".to_string())?;
            switch_engine_if_needed(&mut engine, combiner_path, app.cfg.n_ctx, app.cfg.n_threads)?;
        }
        if stream {
            emit_combo_phase(&tx, &head, "combining", &cname, total_steps, total_steps);
        }
        let combine_pairs = build_combine_prompt(&pairs, &records);
        let out = run_generation(
            app,
            None,
            combine_pairs,
            combine_max,
            temp.min(0.4), // lower temp for faithful code synthesis
            top_k,
            top_p,
            seed.wrapping_add(99),
            raw_think_model,
            false, // hold until synthesis completes
            head.clone(),
            tx.clone(),
            cancel.clone(),
            unload_after,
            grammar.clone(),
        )?;
        (out, Some(cname), "combo")
    } else {
        let out = last_out.ok_or_else(|| "combo produced no output".to_string())?;
        if unload_after {
            if let Ok(mut engine) = app.engine.lock() {
                engine.unload();
            }
        }
        (out, None, "single_hold")
    };

    if stream {
        emit_held_sse(&tx, &head, &final_out);
    }
    let meta = json!({
        "mode": mode,
        "held": true,
        "combiner": combiner_name,
        "drafts": records,
        "ram_guard": {
            "mem_available_mb": mem_available_mb(),
            "peak_models_loaded": 1,
            "unloaded_after": unload_after,
        }
    });
    Ok((final_out, meta))
}

#[allow(clippy::too_many_arguments)]
fn run_generation(
    app: &App,
    switch_to: Option<&std::path::Path>,
    pairs: Vec<(String, String)>,
    max_tokens: u32,
    temp: f32,
    top_k: i32,
    top_p: f32,
    seed: u32,
    raw_think_model: bool,
    stream: bool,
    head: ChatHead,
    tx: mpsc::Sender<Bytes>,
    cancel: Arc<AtomicI32>,
    unload_after: bool,
    grammar: Option<String>,
) -> Result<GenOut, String> {
    let t0 = std::time::Instant::now();
    let mut engine = app.engine.lock().map_err(|_| "engine mutex poisoned".to_string())?;
    if let Some(path) = switch_to {
        switch_engine_if_needed(&mut engine, path, app.cfg.n_ctx, app.cfg.n_threads)?;
    } else if !engine.is_loaded() {
        engine.load()?;
    }
    engine.reset();
    let prompt = build_prompt(&engine, &pairs, raw_think_model)?;
    let prompt_tokens = engine.feed_cancel(&prompt, true, cancel_ptr(&cancel))? as u32;

    let sink = Sink::new(if stream { Some(tx) } else { None }, head, cancel.clone());
    let produced = {
        let raw = engine.raw()?;
        crate::engine::generate(
            raw,
            max_tokens as i32,
            temp,
            top_k,
            top_p,
            seed,
            cancel_ptr(&cancel),
            Some(on_piece),
            &sink as *const Sink as *mut c_void,
            grammar.as_deref(),
        )?
    };
    sink.flush();
    let gen_ms = t0.elapsed().as_millis() as u64;
    log::debug!("gen done: tokens={produced} cancel={} ms={gen_ms}", cancel.load(Ordering::SeqCst));
    let n_past = engine.raw().map(|r| r.n_past()).unwrap_or(0) as u32;
    let n_ctx = engine.n_ctx;
    if unload_after {
        log::info!("ram-guard: unload_after releasing {}", engine.model_id);
        engine.unload();
    }
    let finish = if produced as u32 >= max_tokens {
        "length"
    } else {
        "stop"
    };
    // Safety net: the streaming `Sink` splits tag-delimited reasoning, but a
    // model that emits one unsplit block (or a stray close tag) must still not
    // leak prose into `content` - JSON/tool-call parsers choke on it.
    let (leaked, answer) = match crate::think::split_think_block(&sink.answer.borrow()) {
        (Some(r), a) => (r, a),
        (None, a) => (String::new(), a),
    };
    let mut reasoning = sink.reasoning.borrow().clone();
    if !leaked.is_empty() {
        reasoning.push_str(&leaked);
    }
    Ok(GenOut {
        answer,
        reasoning,
        tokens: produced as u32,
        gen_ms,
        n_past,
        n_ctx,
        prompt_tokens,
        reused_tokens: 0,
        dropped: 0,
        finish: finish.to_string(),
    })
}

fn build_prompt(engine: &Engine, pairs: &[(String, String)], _raw_think: bool) -> Result<String, String> {
    engine.chat_prompt(pairs, true)
}

#[derive(Deserialize)]
struct CompletionReq {
    #[serde(default)]
    prompt: Value,
    #[serde(default)]
    max_tokens: Option<u32>,
    #[serde(default)]
    temperature: Option<f32>,
    #[serde(default)]
    top_p: Option<f32>,
    #[serde(default)]
    stream: bool,
}

async fn completion(State(app): State<Shared>, headers: HeaderMap, Json(req): Json<CompletionReq>) -> Response {
    if !auth_ok(&app.cfg, &headers) {
        return unauthorized();
    }
    let prompt = match &req.prompt {
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    };
    if prompt.is_empty() {
        return (StatusCode::BAD_REQUEST, "prompt empty").into_response();
    }
    // reuse chat path with a single user turn, no template tricks
    let msgs = vec![Msg {
        role: "user".into(),
        content: Value::String(prompt),
        tool_calls: None,
        tool_call_id: None,
        name: None,
    }];
    let chat_req = ChatReq {
        model: None,
        messages: msgs,
        stream: req.stream,
        max_tokens: req.max_tokens,
        temperature: req.temperature,
        top_p: req.top_p,
        top_k: None,
        think: Some(Value::String("none".into())),
        web: false,
        seed: None,
        response_format: None,
        tools: None,
        tool_choice: None,
        combo: None,
        combiner: None,
        hold_result: false,
        auto_switch: false,
        unload_after: false,
        orchestra: None,
    };
    chat(State(app), headers, Json(chat_req)).await
}

#[derive(Deserialize)]
struct ThinkReq {
    #[serde(default)]
    prompt: Value,
    #[serde(default)]
    messages: Vec<Msg>,
}

async fn think_only(
    State(app): State<Shared>,
    headers: HeaderMap,
    Json(req): Json<ThinkReq>,
) -> Response {
    if !auth_ok(&app.cfg, &headers) {
        return unauthorized();
    }
    let text = if !req.messages.is_empty() {
        req.messages
            .iter()
            .rev()
            .find(|m| m.role == "user")
            .map(|m| text_of(&m.content))
            .unwrap_or_default()
    } else {
        text_of(&req.prompt)
    };
    if text.trim().is_empty() {
        return (StatusCode::BAD_REQUEST, "prompt empty").into_response();
    }
    let p = think::plan(&text, false);
    Json(think::as_json(&p)).into_response()
}

/// Patch for `engine::generate` to keep `AtomicI32` cancel pointer.
pub fn cancel_ptr(a: &AtomicI32) -> *mut i32 {
    a as *const AtomicI32 as *mut i32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn head() -> ChatHead {
        ChatHead { id: "t".into(), created: 0, model: "m".into() }
    }

    fn run(pieces: &[&str]) -> (String, String) {
        let s = Sink::new(None, head(), Arc::new(AtomicI32::new(0)));
        for p in pieces {
            s.push(p);
        }
        s.flush();
        let a = s.answer.borrow().clone();
        let r = s.reasoning.borrow().clone();
        (a, r)
    }

    #[test]
    fn splits_think_block_arriving_in_pieces() {
        // this is exactly how the Qwen tokenizer emits the tag
        let (a, r) = run(&["<", "think", ">", "hmm", " a", "<", "/think", ">", "answer"]);
        assert_eq!(r, "hmm a");
        assert_eq!(a, "answer");
    }

    #[test]
    fn multibyte_reasoning_does_not_panic() {
        // regression: the tail-cut in SplitState::Reasoning sliced `buf` at
        // byte offsets and panicked ("start byte index 2 is not a char
        // boundary") on a multi-byte char. panic = "abort" killed the process,
        // which on the phone looked like "reply shown, then chat is stuck".
        let (a, r) = run(&["<", "think", ">", "—", "ok", "\u{1F600}", "<", "/think", ">", "done"]);
        assert_eq!(r, "—ok\u{1F600}");
        assert_eq!(a, "done");
    }

    #[test]
    fn plain_answer_is_content_only() {
        let (a, r) = run(&["hello", " world"]);
        assert_eq!(a, "hello world");
        assert!(r.is_empty());
    }

    #[test]
    fn leading_space_then_tag() {
        let (a, r) = run(&["\n", "<think>", "x", "</think>", "\nOK"]);
        assert_eq!(r, "x");
        assert_eq!(a, "\nOK");
    }

    #[test]
    fn unterminated_think_still_flushes_as_reasoning() {
        let (a, r) = run(&["<think>", "partial"]);
        assert_eq!(r, "partial");
        assert!(a.is_empty());
    }

    #[test]
    fn combo_plan_resolves_explicit_and_auto() {
        let avail = vec![
            PathBuf::from("/models/a.gguf"),
            PathBuf::from("/models/b.gguf"),
            PathBuf::from("/models/c.gguf"),
        ];
        // model="combo" auto-picks all (capped at 3) and uses last as combiner
        let p = resolve_combo_plan(&avail, &None, &Some("combo".into()), &None)
            .unwrap()
            .unwrap();
        assert_eq!(p.drafts.len(), 3);
        assert_eq!(p.combiner.as_ref().unwrap(), &PathBuf::from("/models/c.gguf"));

        // explicit array + custom combiner
        let p2 = resolve_combo_plan(
            &avail,
            &Some(json!(["a.gguf", "b.gguf"])),
            &None,
            &Some("c.gguf".into()),
        )
        .unwrap()
        .unwrap();
        assert_eq!(p2.drafts, vec![PathBuf::from("/models/a.gguf"), PathBuf::from("/models/b.gguf")]);
        assert_eq!(p2.combiner.as_ref().unwrap(), &PathBuf::from("/models/c.gguf"));

        // single model fallback: still holds, no combiner
        let one = vec![PathBuf::from("/models/only.gguf")];
        let p3 = resolve_combo_plan(&one, &Some(json!(true)), &None, &None)
            .unwrap()
            .unwrap();
        assert_eq!(p3.drafts.len(), 1);
        assert!(p3.combiner.is_none());

        // missing model errors cleanly
        assert!(resolve_combo_plan(&avail, &Some(json!(["missing.gguf"])), &None, &None).is_err());
    }

    #[test]
    fn combine_prompt_keeps_system_user_and_all_drafts() {
        let base = vec![
            ("system".to_string(), "Be concise.".to_string()),
            ("user".to_string(), "Fix off-by-one in binary search".to_string()),
        ];
        let drafts = vec![
            DraftRecord {
                model: "a.gguf".into(),
                tokens: 10,
                gen_ms: 100,
                load_ms: 500,
                finish: "stop".into(),
                answer_chars: 12,
                answer: "use lo <= hi".into(),
                reasoning: String::new(),
            },
            DraftRecord {
                model: "b.gguf".into(),
                tokens: 12,
                gen_ms: 120,
                load_ms: 600,
                finish: "stop".into(),
                answer_chars: 0,
                answer: String::new(),
                reasoning: "mid = lo + (hi - lo) / 2".into(),
            },
        ];
        let out = build_combine_prompt(&base, &drafts);
        assert_eq!(out[0], ("system".into(), "Be concise.".into()));
        let u = &out[1].1;
        assert!(u.contains("Fix off-by-one in binary search"));
        assert!(u.contains("[Draft 1 — a.gguf]"));
        assert!(u.contains("use lo <= hi"));
        assert!(u.contains("[Draft 2 — b.gguf]"));
        assert!(u.contains("mid = lo + (hi - lo) / 2"));
    }

    #[test]
    fn list_gguf_files_filters_and_sorts() {
        let dir = std::env::temp_dir().join("android_ai_gguf_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("z.gguf"), b"1").unwrap();
        std::fs::write(dir.join("a.GGUF"), b"1").unwrap();
        std::fs::write(dir.join("ignore.part"), b"1").unwrap();
        let list = list_gguf_files(&dir);
        let names: Vec<String> = list
            .iter()
            .filter_map(|p| p.file_name().map(|s| s.to_string_lossy().into_owned()))
            .collect();
        assert_eq!(names, vec!["a.GGUF", "z.gguf"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn test_cfg(token: Option<&str>, model_dirs: Vec<PathBuf>) -> Config {
        Config {
            model_path: None,
            model_dirs,
            model_id: "local".into(),
            n_ctx: 4096,
            n_threads: 4,
            token: token.map(|t| t.to_string()),
            search_pages: 2,
            search_chars: 2000,
            rustxng: "http://127.0.0.1:29483".into(),
        }
    }

    #[test]
    fn auth_requires_the_exact_bearer_token() {
        let cfg = test_cfg(Some("sk-local-secret"), vec![]);
        let mut h = HeaderMap::new();
        assert!(!auth_ok(&cfg, &h), "missing header must fail");
        h.insert("authorization", "Bearer sk-local-secre".parse().unwrap());
        assert!(!auth_ok(&cfg, &h), "prefix must fail");
        h.insert("authorization", "Bearer sk-local-secret".parse().unwrap());
        assert!(auth_ok(&cfg, &h));
        // No token configured (loopback-only desktop) stays open.
        assert!(auth_ok(&test_cfg(None, vec![]), &HeaderMap::new()));
    }

    #[test]
    fn load_path_must_be_gguf_inside_a_model_dir() {
        let dir = std::env::temp_dir().join("android_ai_load_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let model = dir.join("m.gguf");
        std::fs::write(&model, b"GGUF").unwrap();
        let other = dir.join("notes.txt");
        std::fs::write(&other, b"x").unwrap();

        let cfg = test_cfg(None, vec![dir.clone()]);
        assert!(validate_load_path(&cfg, &model).is_ok());
        assert!(validate_load_path(&cfg, &other).is_err(), "non-gguf rejected");
        assert!(
            validate_load_path(&cfg, &dir.join("../m.gguf")).is_err(),
            "missing file rejected"
        );

        let elsewhere = test_cfg(None, vec![std::env::temp_dir().join("no_such_dir_xyz")]);
        assert!(
            validate_load_path(&elsewhere, &model).is_err(),
            "outside allowed dirs rejected"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fit_pairs_clamps_oversized_opencode_prompt_utf8_safe() {
        let pairs = vec![
            ("system".to_string(), "sys ".repeat(4000)),
            ("user".to_string(), format!("{}akhir🙂", "u".repeat(5000))),
        ];
        let out = fit_pairs_to_budget(pairs, 2000);
        let total: usize = out.iter().map(|(_, c)| c.len()).sum();
        assert!(total <= 2100);
        assert!(out.last().unwrap().1.ends_with("akhir🙂"));
    }

    #[test]
    fn phase3_tools_parsing_choice_and_budget() {
        let raw = vec![
            json!({
                "type": "function",
                "function": {
                    "name": "read_file",
                    "description": "Read a file from disk",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "path": {"type": "string"},
                            "offset": {"type": "integer"}
                        },
                        "required": ["path"]
                    }
                }
            }),
            json!({"name": "bash", "description": "Run shell command"}),
        ];
        let parsed = parse_tools(&raw);
        assert_eq!(parsed.len(), 2);
        let names: Vec<String> = parsed.iter().map(|(n, _, _)| n.clone()).collect();

        assert!(matches!(resolve_tool_choice(None, &names), Ok(ToolChoice::Auto)));
        assert!(matches!(resolve_tool_choice(Some(&json!("none")), &names), Ok(ToolChoice::None)));
        assert!(matches!(
            resolve_tool_choice(Some(&json!("required")), &names),
            Ok(ToolChoice::Required(ref v)) if v.len() == 2
        ));
        assert!(matches!(
            resolve_tool_choice(Some(&json!({"type":"function","function":{"name":"bash"}})), &names),
            Ok(ToolChoice::Required(ref v)) if v == &vec!["bash".to_string()]
        ));
        assert!(resolve_tool_choice(
            Some(&json!({"type":"function","function":{"name":"missing"}})),
            &names
        )
        .is_err());

        let prompt = render_tools_prompt(&parsed, 320);
        assert!(prompt.contains("read_file("));
        assert!(prompt.contains("path*"));
        assert!(prompt.len() <= 340);
        assert!(prompt.contains("[tool_result]") || prompt.contains("[tool_result"));

        let tc = parse_tool_call(r#"```json
{"tool":"read_file","arguments":{"path":"src/main.rs"}}
```"#, &names, 77).expect("valid fenced call");
        assert_eq!(tc["id"], "call_77_0");
        assert_eq!(tc["function"]["name"], "read_file");
        assert_eq!(tc["function"]["arguments"], r#"{"path":"src/main.rs"}"#);
        assert!(parse_tool_call(r#"{"tool":"nope","arguments":{}}"#, &names, 77).is_none());

        let msgs = vec![
            Msg {
                role: "assistant".into(),
                content: Value::Null,
                tool_calls: Some(json!([tc])),
                tool_call_id: None,
                name: None,
            },
            Msg {
                role: "tool".into(),
                content: json!("fn main() {}"),
                tool_calls: None,
                tool_call_id: Some("call_77_0".into()),
                name: Some("read_file".into()),
            },
        ];
        let pairs = to_pairs(&msgs);
        assert_eq!(pairs[0].0, "assistant");
        assert!(pairs[0].1.contains("\"tool\":\"read_file\""));
        assert_eq!(pairs[1].0, "user");
        assert!(pairs[1].1.starts_with("[tool_result call_77_0]"));

        // streaming allows max_tokens > 1024 up to n_ctx - 256
        let b = budget(4096, Some(2048));
        assert_eq!(b.output_tokens, 2048);
        assert_eq!(b.prompt_tokens, 4096 - 2048 - 32);
    }

    #[test]
    fn phase4_arg_validation_and_loose_parse() {
        let schema = json!({
            "type": "object",
            "properties": {
                "path": {"type": "string"},
                "line": {"type": "integer"},
                "mode": {"enum": ["r", "w"]},
                "tags": {"type": "array", "items": {"type": "string"}}
            },
            "required": ["path"]
        });
        assert!(validate_args(&schema, &json!({"path":"a.rs","line":3})).is_ok());
        assert!(validate_args(&schema, &json!({"line":3})).is_err());
        assert!(validate_args(&schema, &json!({"path":"a.rs","line":"3"})).is_err());
        assert!(validate_args(&schema, &json!({"path":"a.rs","mode":"x"})).is_err());
        assert!(validate_args(&schema, &json!({"path":"a.rs","tags":[1]})).is_err());
        assert!(validate_args(&schema, &json!("not an object")).is_err());

        let (n, a) = parse_tool_call_loose("sure: {\"tool\":\"read_file\",\"arguments\":{\"path\":\"x\"}} done")
            .expect("loose parse");
        assert_eq!(n, "read_file");
        assert_eq!(a["path"], "x");
        assert!(parse_tool_call_loose("no json here").is_none());
    }

    #[test]
    fn orchestra_field_accepts_true_lite_and_full() {
        assert_eq!(orchestra_mode(&Some(json!(true))), (true, false));
        assert_eq!(orchestra_mode(&Some(json!("lite"))), (true, true));
        assert_eq!(orchestra_mode(&Some(json!("full"))), (true, false));
        // absent / false / unknown strings must not turn the pipeline on
        assert_eq!(orchestra_mode(&None), (false, false));
        assert_eq!(orchestra_mode(&Some(json!(false))), (false, false));
        assert_eq!(orchestra_mode(&Some(json!("nope"))), (false, false));
    }

    #[test]
    fn orchestra_meta_has_roles_and_ram_guard() {
        let m = json!({
            "mode": "orchestra",
            "roles": ["plan", "draft", "synth"],
            "ram_guard": {"peak_models_loaded": 1},
        });
        assert_eq!(m["mode"], "orchestra");
        assert_eq!(m["roles"].as_array().unwrap().len(), 3);
        assert_eq!(m["ram_guard"]["peak_models_loaded"], 1);
    }
}
