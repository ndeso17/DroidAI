//! Inference state: model file, context size, KV position, token budget.
//!
//! The engine holds ONE loaded model at a time (phones cannot keep two), one
//! KV cache, and a rolling position. `prompt_tokens` lets the API skip feeding
//! a prefix that is already in the KV cache (the common case in chat: the
//! history grows by one user message per turn).

use std::path::PathBuf;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Arc;

use crate::engine::RawEngine;

#[derive(Clone, Debug, serde::Serialize)]
pub struct EngineStats {
    pub model: String,
    pub n_ctx: u32,
    pub n_past: u32,
    pub n_vocab: u32,
    pub load_ms: i64,
    pub last_prompt_tokens: u32,
    pub last_reused_tokens: u32,
    pub last_gen_tokens: u32,
    pub last_gen_ms: u64,
    pub llama_version: String,
}

pub struct Engine {
    raw: Option<RawEngine>,
    pub model_path: PathBuf,
    pub model_id: String,
    pub n_ctx: u32,
    pub n_threads: u32,
    pub last_prompt_tokens: AtomicI32,
    pub last_reused_tokens: AtomicI32,
    pub last_gen_tokens: AtomicI32,
    pub last_gen_ms: AtomicI32,
    pub load_ms: i64,
}

impl Engine {
    pub fn new(model_path: PathBuf, model_id: String, n_ctx: u32, n_threads: u32) -> Self {
        Engine {
            raw: None,
            model_path,
            model_id,
            n_ctx,
            n_threads,
            last_prompt_tokens: AtomicI32::new(0),
            last_reused_tokens: AtomicI32::new(0),
            last_gen_tokens: AtomicI32::new(0),
            last_gen_ms: AtomicI32::new(0),
            load_ms: -1,
        }
    }

    pub fn is_loaded(&self) -> bool {
        self.raw.is_some()
    }

    pub fn load(&mut self) -> Result<(), String> {
        if self.raw.is_some() {
            return Ok(());
        }
        let batch = 256.min(self.n_ctx.max(32));
        let e = RawEngine::load(&self.model_path, self.n_ctx, batch, self.n_threads)?;
        self.load_ms = e.load_ms();
        self.raw = Some(e);
        Ok(())
    }

    pub fn unload(&mut self) {
        self.raw = None;
    }

    pub fn raw(&self) -> Result<&RawEngine, String> {
        self.raw.as_ref().ok_or_else(|| "model not loaded".to_string())
    }

    /// Clear the KV cache (start a fresh conversation).
    pub fn reset(&self) {
        if let Some(r) = &self.raw {
            r.reset();
        }
    }

    /// Feed a prompt into the KV cache. Returns tokens consumed.
    pub fn feed(&self, text: &str, add_special: bool) -> Result<i32, String> {
        self.raw()?.feed(text, add_special)
    }

    /// Feed the prompt, polling the cancel flag between batches (Stop during
    /// prefill lands here).
    pub fn feed_cancel(
        &self,
        text: &str,
        add_special: bool,
        cancel: *mut std::os::raw::c_int,
    ) -> Result<i32, String> {
        self.raw()?.feed_cancel(text, add_special, cancel)
    }

    /// Render the chat prompt using the model's own template.
    pub fn chat_prompt(&self, msgs: &[(String, String)], add_assistant: bool) -> Result<String, String> {
        self.raw()?.chat_prompt(msgs, add_assistant)
    }

    pub fn stats(&self) -> EngineStats {
        let (n_ctx, n_past, n_vocab) = match &self.raw {
            Some(r) => (r.n_ctx() as u32, r.n_past() as u32, r.n_vocab() as u32),
            None => (self.n_ctx, 0, 0),
        };
        EngineStats {
            model: self.model_id.clone(),
            n_ctx,
            n_past,
            n_vocab,
            load_ms: self.load_ms,
            last_prompt_tokens: self.last_prompt_tokens.load(Ordering::Relaxed).max(0) as u32,
            last_reused_tokens: self.last_reused_tokens.load(Ordering::Relaxed).max(0) as u32,
            last_gen_tokens: self.last_gen_tokens.load(Ordering::Relaxed).max(0) as u32,
            last_gen_ms: self.last_gen_ms.load(Ordering::Relaxed).max(0) as u64,
            llama_version: crate::engine::version(),
        }
    }
}

/// Cancellation flag shared with the C generator (it polls it every token).
#[derive(Clone, Default)]
pub struct Cancel(pub Arc<AtomicI32>);

impl Cancel {
    pub fn new() -> Self {
        Cancel(Arc::new(AtomicI32::new(0)))
    }
    pub fn cancel(&self) {
        self.0.store(1, Ordering::SeqCst);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst) != 0
    }
    pub fn ptr(&self) -> *mut i32 {
        self.0.as_ptr()
    }
}
