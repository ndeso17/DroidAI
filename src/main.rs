//! Desktop entry: same server as the Android app, on a laptop.
//!
//!   android-ai --model path.gguf --port 20128
//!   android-ai --model path.gguf --port 20128 --ctx 4096 --threads 4

use std::net::SocketAddr;
use std::path::PathBuf;

use android_ai::api::Config;

fn env_u32(k: &str) -> Option<u32> {
    std::env::var(k).ok().and_then(|v| v.parse().ok())
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut model: Option<PathBuf> = None;
    let mut port: u16 = env_u32("AI_PORT").unwrap_or(20128) as u16;
    let mut ctx: Option<u32> = env_u32("AI_CTX");
    let mut threads: Option<u32> = env_u32("AI_THREADS");
    let mut token: Option<String> = std::env::var("AI_TOKEN").ok();
    let mut model_id = std::env::var("AI_MODEL_ID").unwrap_or_else(|_| "local".into());
    let mut debug_step: Option<u32> = None;
    let mut bench: Option<u32> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--model" | "-m" => {
                i += 1;
                model = args.get(i).map(PathBuf::from);
            }
            "--port" | "-p" => {
                i += 1;
                port = args.get(i).and_then(|s| s.parse().ok()).unwrap_or(port);
            }
            "--ctx" => {
                i += 1;
                ctx = args.get(i).and_then(|s| s.parse().ok());
            }
            "--threads" | "-t" => {
                i += 1;
                threads = args.get(i).and_then(|s| s.parse().ok());
            }
            "--token" => {
                i += 1;
                token = args.get(i).cloned();
            }
            "--bench" => {
                i += 1;
                bench = args.get(i).and_then(|s| s.parse().ok());
            }
            "--debug-step" => {
                i += 1;
                debug_step = args.get(i).and_then(|s| s.parse().ok());
            }
            "--model-id" => {
                i += 1;
                if let Some(s) = args.get(i) {
                    model_id = s.clone();
                }
            }
            "--help" | "-h" => {
                println!(
                    "android-ai — local LLM inference + OpenAI-compatible gateway\n\n\
                     --model/-m PATH   GGUF file (or AI_MODEL env)\n\
                     --port/-p N       listen port (default 20128)\n\
                     --ctx N           context size (default from RAM budget)\n\
                     --threads/-t N    threads (default cores-1)\n\
                     --token T         require Bearer T (default: open on loopback)\n\
                     --model-id NAME   id shown in /v1/models (default \"local\")\n"
                );
                return;
            }
            other => {
                eprintln!("unknown arg: {other}");
                std::process::exit(2);
            }
        }
        i += 1;
    }

    if model.is_none() {
        model = std::env::var("AI_MODEL").ok().map(PathBuf::from);
    }
    let usable = android_ai::usable_mb();
    let n_ctx = ctx.unwrap_or_else(|| android_ai::default_ctx(usable));
    let n_threads = threads.unwrap_or_else(android_ai::default_threads);
    if let Some(n) = bench {
        let m = model.expect("--model required with --bench");
        match android_ai::engine::RawEngine::load(&m, n_ctx, 256.min(n_ctx), n_threads) {
            Ok(eng) => {
                let ms = unsafe { android_ai::engine::ai_engine_bench_decode(eng.ptr(), n as i32) };
                eprintln!("bench_decode {n} tokens = {ms} ms -> {:.2} t/s", n as f64 * 1000.0 / ms as f64);
            }
            Err(err) => eprintln!("load failed: {err}"),
        }
        return;
    }

    if let Some(steps) = debug_step {
        let m = model.expect("--model required with --debug-step");
        match android_ai::engine::RawEngine::load(&m, n_ctx, 256.min(n_ctx), n_threads) {
            Ok(eng) => {
                let txt = std::ffi::CString::new("User: hello\nAssistant:").unwrap();
                let rc = unsafe {
                    android_ai::engine::ai_engine_debug_step(eng.ptr(), txt.as_ptr(), steps as i32)
                };
                eprintln!("debug_step rc={rc}");
            }
            Err(err) => eprintln!("load failed: {err}"),
        }
        return;
    }

    if let Some(m) = &model {
        log::info!("model: {}", m.display());
    } else {
        log::warn!("no --model; /v1/chat/completions will 500 until /api/load");
    }
    log::info!("usable {usable} MB -> ctx {n_ctx}, threads {n_threads}");

    // `/api/load` may only open .gguf files under the configured model's
    // directory (or AI_MODEL_DIR when no --model was given).
    let model_dirs: Vec<PathBuf> = std::env::var("AI_MODEL_DIR")
        .ok()
        .map(|d| vec![PathBuf::from(d)])
        .unwrap_or_else(|| {
            model
                .as_ref()
                .and_then(|m| m.parent().map(|p| p.to_path_buf()))
                .into_iter()
                .collect()
        });
    let cfg = Config {
        model_path: model,
        model_dirs,
        model_id,
        n_ctx,
        n_threads,
        token,
        search_pages: env_u32("AI_SEARCH_PAGES").unwrap_or(2) as usize,
        search_chars: env_u32("AI_SEARCH_CHARS").unwrap_or(2000) as usize,
        rustxng: std::env::var("AI_RUSTXNG").unwrap_or_else(|_| "http://127.0.0.1:29483".into()),
    };
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("tokio runtime");
    if let Err(e) = rt.block_on(android_ai::serve(cfg, addr)) {
        eprintln!("server: {e}");
        std::process::exit(1);
    }
}
