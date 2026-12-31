//! android-ai: local LLM inference + an OpenAI-compatible gateway, in Rust.
//!
//! The heavy lifting is llama.cpp (linked through `csrc/ai_engine.c`). This
//! crate adds the parts a phone app and a coding tool actually need:
//!
//! * `/v1/*` OpenAI surface (chat, completions, SSE, `reasoning_content`)
//! * context management (character pre-trim -> exact tokenizer -> hard error)
//! * local "thinking" with no model (regex plan derived from the user's text)
//! * web search (DuckDuckGo HTML, no API key)
//! * one embedded web UI at `/`
//!
//! Android path: the Kotlin app (a real Activity + foreground service) loads
//! this .so through `src/jni_api.rs`, and the service keeps the server alive so
//! Android's app freezer does not suspend inference. The UI is native (Compose)
//! and talks to 127.0.0.1:20128 over the same OpenAI surface a laptop would.

pub mod api;
pub mod ctxmgr;
pub mod engine;
pub mod engine_state;
pub mod grammar;
pub mod orchestra;
pub mod search;
pub mod think;
pub mod tools_run;
pub mod web;

#[cfg(target_os = "android")]
pub mod jni_api;

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use api::{App, Config};

/// Start the HTTP server. Blocks until the listener dies.
pub async fn serve(cfg: Config, addr: SocketAddr) -> std::io::Result<()> {
    let model_path = cfg.model_path.clone().unwrap_or_default();
    let engine = engine_state::Engine::new(
        model_path,
        cfg.model_id.clone(),
        cfg.n_ctx,
        cfg.n_threads,
    );
    let searcher = search::Searcher::new(cfg.search_pages, cfg.search_chars, cfg.rustxng.clone());
    let app = Arc::new(App {
        engine: Mutex::new(engine),
        cfg,
        searcher,
        busy: std::sync::atomic::AtomicBool::new(false),
        queue: Arc::new(tokio::sync::Semaphore::new(1)),
        api_logs: Mutex::new(std::collections::VecDeque::new()),
    });
    let router = api::router(app);
    let listener = tokio::net::TcpListener::bind(addr).await?;
    log::info!("listening on http://{addr}");
    axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await
}

/// Prefer the model already in app storage; return the first `.gguf` we find.
pub fn find_model(dirs: &[std::path::PathBuf]) -> Option<std::path::PathBuf> {
    for d in dirs {
        let Ok(rd) = std::fs::read_dir(d) else { continue };
        let mut best: Option<(u64, std::path::PathBuf)> = None;
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().and_then(|s| s.to_str()) != Some("gguf") {
                continue;
            }
            let sz = e.metadata().map(|m| m.len()).unwrap_or(0);
            if best.as_ref().map(|(b, _)| sz > *b).unwrap_or(true) {
                best = Some((sz, p));
            }
        }
        if let Some((_, p)) = best {
            return Some(p);
        }
    }
    None
}

/// Memory budget from `/proc/meminfo`, following localAI/TUNING.md:
/// `usable = min(0.55*RAM, RAM-1.6GB)` on Android, `RAM-1.2GB` on desktop.
pub fn usable_mb() -> u64 {
    let mut total = 0u64;
    let mut avail = 0u64;
    if let Ok(s) = std::fs::read_to_string("/proc/meminfo") {
        for line in s.lines() {
            if line.starts_with("MemTotal:") {
                total = line.split_whitespace().nth(1).and_then(|v| v.parse().ok()).unwrap_or(0) / 1024;
            } else if line.starts_with("MemAvailable:") {
                avail = line.split_whitespace().nth(1).and_then(|v| v.parse().ok()).unwrap_or(0) / 1024;
            }
        }
    }
    let ram = if total > 0 { total } else { avail };
    if ram == 0 {
        return 1024;
    }
    if cfg!(target_os = "android") || cfg!(target_os = "ios") {
        let cap = (ram as f64 * 0.55) as u64;
        cap.min(ram.saturating_sub(1600))
    } else {
        ram.saturating_sub(1200)
    }
}

/// Threads that actually help on a phone: performance cores, not all cores.
pub fn default_threads() -> u32 {
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4) as u32;
    if cfg!(target_os = "android") {
        cores.min(4).max(2)
    } else {
        cores.saturating_sub(1).max(1)
    }
}

/// Context size that leaves room for KV cache in the usable budget.
pub fn default_ctx(usable: u64) -> u32 {
    match usable {
        0..=1800 => 1024,
        1801..=3000 => 2048,
        3001..=5000 => 4096,
        _ => 8192,
    }
}
