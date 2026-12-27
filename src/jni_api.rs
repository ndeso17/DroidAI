//! JNI surface for the Kotlin app (`dev.local.androidai.RustBridge`).
//!
//! The UI never touches llama.cpp: the foreground service calls `startEngine`
//! once, which spawns a plain Rust thread running the axum server on
//! 127.0.0.1:20128, and returns immediately so the main thread is never blocked.
//! Compose then talks HTTP/SSE to that port like any other OpenAI client.
//!
//! jni 0.22 style: the first argument is an `EnvUnowned`, and `with_env` gives a
//! real `Env` inside a closure that must not unwind into the JVM.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use jni::errors::ThrowRuntimeExAndDefault;
use jni::objects::{JClass, JString};
use jni::sys::{jboolean, jint, jstring};
use jni::EnvUnowned;

use crate::api::Config;

struct EngineProcess {
    stop: std::sync::Arc<AtomicBool>,
    port: u16,
    model: Option<PathBuf>,
    /// The server thread. `stopEngine` joins it so the listening socket is
    /// really closed before the next `startEngine` binds the same port.
    thread: Option<std::thread::JoinHandle<()>>,
}

static RUNNING: OnceLock<Mutex<Option<EngineProcess>>> = OnceLock::new();

fn slot() -> &'static Mutex<Option<EngineProcess>> {
    RUNNING.get_or_init(|| Mutex::new(None))
}

/// Directories searched when Kotlin passes an empty model path.
fn model_dirs() -> Vec<PathBuf> {
    vec![
        PathBuf::from("/sdcard/Android/data/dev.local.androidai/files"),
        PathBuf::from("/storage/emulated/0/Android/data/dev.local.androidai/files"),
        PathBuf::from("/sdcard/Download"),
        PathBuf::from("/sdcard/AI"),
        PathBuf::from("/storage/emulated/0/Download"),
        PathBuf::from("/storage/emulated/0/AI"),
    ]
}

fn init_logging() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        android_logger::init_once(
            android_logger::Config::default().with_max_level(log::LevelFilter::Info),
        );
    });
}

/// `RustBridge.startEngine(modelPath: String?, port: Int, bindAll: Boolean,
/// ctx: Int, threads: Int, apiKey: String?): Int`
///
/// Returns the port the server listens on, or 0 when the spawn failed. Called
/// from the foreground service; the HTTP server never runs on the caller thread.
///
/// `bindAll` = true binds 0.0.0.0 (the Settings "All interfaces" switch, needed
/// for a tailscale/cloudflare tunnel or another device on the LAN); false keeps
/// the default loopback-only 127.0.0.1. `ctx`/`threads` <= 0 mean auto-detect
/// from the device RAM (the Hardware Configuration sliders override them).
/// Non-empty `apiKey` enables Bearer auth on every API route (the web UI
/// shell at `/` stays public; it holds no data and asks for the key).
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_local_androidai_RustBridge_startEngine<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    model_path: JString<'local>,
    port: jint,
    bind_all: jboolean,
    ctx: jint,
    threads: jint,
    api_key: JString<'local>,
) -> jint {
    env.with_env(|env| -> jni::errors::Result<jint> {
        init_logging();
        let mut guard = match slot().lock() {
            Ok(g) => g,
            Err(_) => return Ok(0),
        };
        if let Some(p) = guard.as_ref() {
            log::info!("startEngine: already running on {}", p.port);
            return Ok(p.port as jint);
        }
        let requested = if port > 0 { port as u16 } else { 20128 };

        // JString::to_string needs the env and does the MUTF-8 decode for us.
        let explicit = model_path
            .try_to_string(env)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);

        let model = explicit
            .filter(|p| p.is_file())
            .or_else(|| crate::find_model(&model_dirs()));
        let usable = crate::usable_mb();
        let n_ctx = if ctx > 0 { ctx as u32 } else { crate::default_ctx(usable) };
        let n_threads = if threads > 0 { threads as u32 } else { crate::default_threads() };
        match &model {
            Some(p) => log::info!("model: {}", p.display()),
            None => log::warn!("no .gguf found in {:?}", model_dirs()),
        }
        log::info!("usable RAM {usable} MB -> ctx {n_ctx}, threads {n_threads}");

        let token = api_key
            .try_to_string(env)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let stop_thread = stop.clone();
        let cfg = Config {
            model_path: model.clone(),
            model_dirs: model_dirs(),
            model_id: "local".into(),
            n_ctx,
            n_threads,
            token,
            search_pages: 2,
            search_chars: 2000,
            rustxng: "http://127.0.0.1:29483".to_string(),
        };
        let host: [u8; 4] = if bind_all { [0, 0, 0, 0] } else { [127, 0, 0, 1] };
        let addr = SocketAddr::from((host, requested));

        let spawned = std::thread::Builder::new()
            .name("android-ai-server".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(e) => {
                        log::error!("runtime: {e}");
                        return;
                    }
                };
                rt.block_on(async move {
                    let server = crate::serve(cfg, addr);
                    tokio::select! {
                        r = server => {
                            if let Err(e) = r {
                                log::error!("server: {e}");
                            }
                        }
                        _ = async {
                            while !stop_thread.load(Ordering::Relaxed) {
                                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                            }
                        } => log::info!("server stop requested"),
                    }
                });
            });

        let thread = match spawned {
            Ok(t) => t,
            Err(_) => {
                log::error!("could not spawn server thread");
                return Ok(0);
            }
        };
        *guard = Some(EngineProcess { stop, port: requested, model, thread: Some(thread) });
        log::info!("engine started on {addr}");
        Ok(requested as jint)
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

/// `RustBridge.stopEngine(): Boolean`
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_local_androidai_RustBridge_stopEngine<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
) -> jboolean {
    // Kotlin only ever needs the boolean, so resolve to bool then widen.
    let stopped = env.with_env(|_env| -> jni::errors::Result<bool> {
        let mut guard = match slot().lock() {
            Ok(g) => g,
            Err(_) => return Ok(false),
        };
        match guard.take() {
            Some(mut p) => {
                p.stop.store(true, Ordering::Relaxed);
                log::info!("stopEngine requested");
                // Join the server thread: the listener is dropped when the
                // tokio select future is dropped, so when this returns the
                // port is free and a restart with a new bind address works.
                if let Some(t) = p.thread.take() {
                    let _ = t.join();
                }
                log::info!("stopEngine: server thread joined");
                Ok(true)
            }
            None => Ok(false),
        }
    })
    .resolve::<ThrowRuntimeExAndDefault>();
    stopped as jboolean
}

/// `RustBridge.status(): String` — one-line JSON for the UI header.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_local_androidai_RustBridge_status<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
) -> jstring {
    env.with_env(|env| -> jni::errors::Result<jstring> {
        let (running, port, model) = {
            let guard = slot().lock().unwrap_or_else(|e| e.into_inner());
            match guard.as_ref() {
                Some(p) => (
                    true,
                    p.port,
                    p.model
                        .as_ref()
                        .and_then(|m| m.file_name())
                        .map(|f| f.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                ),
                None => (false, 0, String::new()),
            }
        };
        let json = serde_json::json!({
            "running": running,
            "port": port,
            "model": model,
            "llama": crate::engine::version(),
            "usable_mb": crate::usable_mb(),
            "n_ctx": crate::default_ctx(crate::usable_mb()),
            "n_threads": crate::default_threads(),
            "cores": std::thread::available_parallelism().map(|n| n.get()).unwrap_or(0),
        })
        .to_string();
        Ok(env.new_string(json)?.into_raw())
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}
