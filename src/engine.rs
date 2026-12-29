//! C shim over llama.cpp (see csrc/ai_engine.c).

#![allow(dead_code)]

use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int, c_uint, c_void};
use std::path::Path;

pub enum Engine {}

pub type PieceCb = unsafe extern "C" fn(piece: *const c_char, ud: *mut c_void);

#[cfg(not(target_os = "android"))]
#[link(name = "ai_engine", kind = "static")]
extern "C" {
    pub fn ai_engine_new(path: *const c_char, n_ctx: c_int, n_batch: c_int, n_threads: c_int) -> *mut Engine;
    pub fn ai_engine_free(e: *mut Engine);
    pub fn ai_engine_reset(e: *mut Engine);
    pub fn ai_engine_feed(e: *mut Engine, text: *const c_char, add_special: c_int) -> c_int;
    pub fn ai_engine_feed_cancel(
        e: *mut Engine,
        text: *const c_char,
        add_special: c_int,
        cancel: *mut c_int,
    ) -> c_int;
    pub fn ai_engine_generate(
        e: *mut Engine,
        max_tokens: c_int,
        temp: f32,
        top_k: c_int,
        top_p: f32,
        seed: c_uint,
        cancel: *mut c_int,
        cb: Option<PieceCb>,
        ud: *mut c_void,
        grammar: *const c_char,
    ) -> c_int;
    pub fn ai_engine_chat_prompt(
        e: *mut Engine,
        roles: *const *const c_char,
        contents: *const *const c_char,
        n_msg: c_int,
        add_ass: c_int,
    ) -> *mut c_char;
    pub fn ai_engine_free_string(s: *mut c_char);
    pub fn ai_engine_error(e: *mut Engine) -> *const c_char;
    pub fn ai_engine_ctx(e: *mut Engine) -> c_int;
    pub fn ai_engine_past(e: *mut Engine) -> c_int;
    pub fn ai_engine_vocab(e: *mut Engine) -> c_int;
    pub fn ai_engine_load_ms(e: *mut Engine) -> i64;
    pub fn ai_engine_version() -> *const c_char;
    pub fn ai_engine_debug_step(e: *mut Engine, text: *const c_char, steps: c_int) -> c_int;
    pub fn ai_engine_bench_decode(e: *mut Engine, n_tokens: c_int) -> c_int;
}

#[cfg(target_os = "android")]
mod android_link {
    use super::*;
    // On Android the shim is statically linked into libandroid_ai.so by the
    // build script (csrc/ai_engine.c is compiled with the NDK clang for the
    // same target). Nothing extra is needed here.
    extern "C" {
        pub fn ai_engine_new(path: *const c_char, n_ctx: c_int, n_batch: c_int, n_threads: c_int) -> *mut Engine;
        pub fn ai_engine_free(e: *mut Engine);
        pub fn ai_engine_reset(e: *mut Engine);
        pub fn ai_engine_feed(e: *mut Engine, text: *const c_char, add_special: c_int) -> c_int;
        pub fn ai_engine_feed_cancel(
            e: *mut Engine,
            text: *const c_char,
            add_special: c_int,
            cancel: *mut c_int,
        ) -> c_int;
        pub fn ai_engine_generate(
            e: *mut Engine,
            max_tokens: c_int,
            temp: f32,
            top_k: c_int,
            top_p: f32,
            seed: c_uint,
            cancel: *mut c_int,
            cb: Option<PieceCb>,
            ud: *mut c_void,
            grammar: *const c_char,
        ) -> c_int;
        pub fn ai_engine_chat_prompt(
            e: *mut Engine,
            roles: *const *const c_char,
            contents: *const *const c_char,
            n_msg: c_int,
            add_ass: c_int,
        ) -> *mut c_char;
        pub fn ai_engine_free_string(s: *mut c_char);
        pub fn ai_engine_error(e: *mut Engine) -> *const c_char;
        pub fn ai_engine_ctx(e: *mut Engine) -> c_int;
        pub fn ai_engine_past(e: *mut Engine) -> c_int;
        pub fn ai_engine_vocab(e: *mut Engine) -> c_int;
        pub fn ai_engine_load_ms(e: *mut Engine) -> i64;
        pub fn ai_engine_version() -> *const c_char;
    }
}
#[cfg(target_os = "android")]
use android_link::*;

pub fn version() -> String {
    unsafe { CStr::from_ptr(ai_engine_version()) }
        .to_string_lossy()
        .into_owned()
}

/// Owned engine handle. Dropping it frees the model + context.
pub struct RawEngine(pub *mut Engine);

unsafe impl Send for RawEngine {}

impl RawEngine {
    pub fn load(path: &Path, n_ctx: u32, n_batch: u32, n_threads: u32) -> Result<Self, String> {
        let c = CString::new(path.to_string_lossy().as_bytes()).map_err(|_| "path has NUL".to_string())?;
        let e = unsafe { ai_engine_new(c.as_ptr(), n_ctx as c_int, n_batch as c_int, n_threads as c_int) };
        if e.is_null() {
            return Err("ai_engine_new returned null".into());
        }
        let err = unsafe { CStr::from_ptr(ai_engine_error(e)) }.to_string_lossy().into_owned();
        if !err.is_empty() {
            unsafe { ai_engine_free(e) };
            return Err(err);
        }
        Ok(RawEngine(e))
    }

    pub fn ptr(&self) -> *mut Engine {
        self.0
    }

    pub fn error(&self) -> String {
        unsafe { CStr::from_ptr(ai_engine_error(self.0)) }
            .to_string_lossy()
            .into_owned()
    }
    pub fn n_ctx(&self) -> i32 {
        unsafe { ai_engine_ctx(self.0) }
    }
    pub fn n_past(&self) -> i32 {
        unsafe { ai_engine_past(self.0) }
    }
    pub fn n_vocab(&self) -> i32 {
        unsafe { ai_engine_vocab(self.0) }
    }
    pub fn load_ms(&self) -> i64 {
        unsafe { ai_engine_load_ms(self.0) }
    }
    pub fn reset(&self) {
        unsafe { ai_engine_reset(self.0) }
    }
    pub fn feed(&self, text: &str, add_special: bool) -> Result<i32, String> {
        let c = CString::new(text).map_err(|_| "prompt has NUL".to_string())?;
        let n = unsafe { ai_engine_feed(self.0, c.as_ptr(), add_special as c_int) };
        if n < 0 {
            return Err(self.error());
        }
        Ok(n)
    }

    /// Feed the prompt, polling `cancel` between batches.
    pub fn feed_cancel(&self, text: &str, add_special: bool, cancel: *mut c_int) -> Result<i32, String> {
        let c = CString::new(text).map_err(|_| "prompt has NUL".to_string())?;
        let n = unsafe { ai_engine_feed_cancel(self.0, c.as_ptr(), add_special as c_int, cancel) };
        if n < 0 {
            return Err(self.error());
        }
        Ok(n)
    }

    /// Render a chat prompt with the model's own template.
    pub fn chat_prompt(&self, msgs: &[(String, String)], add_assistant: bool) -> Result<String, String> {
        let roles: Vec<CString> = msgs
            .iter()
            .map(|(r, _)| CString::new(r.as_str()).unwrap_or_else(|_| CString::new("user").unwrap()))
            .collect();
        let contents: Vec<CString> = msgs
            .iter()
            .map(|(_, c)| CString::new(c.as_str()).unwrap_or_else(|_| CString::new("").unwrap()))
            .collect();
        let rp: Vec<*const c_char> = roles.iter().map(|s| s.as_ptr()).collect();
        let cp: Vec<*const c_char> = contents.iter().map(|s| s.as_ptr()).collect();
        let p = unsafe {
            ai_engine_chat_prompt(self.0, rp.as_ptr(), cp.as_ptr(), msgs.len() as c_int, add_assistant as c_int)
        };
        if p.is_null() {
            return Err(self.error());
        }
        let s = unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
        unsafe { ai_engine_free_string(p) };
        Ok(s)
    }
}

/// Run the C generator with a callback. `cancel` points at an i32 the C side
/// polls before every token (1 = stop). `sink` is passed through as `ud`.
#[allow(clippy::too_many_arguments)]
pub fn generate(
    raw: &RawEngine,
    max_tokens: i32,
    temp: f32,
    top_k: i32,
    top_p: f32,
    seed: u32,
    cancel: *mut i32,
    cb: Option<PieceCb>,
    sink: *mut c_void,
    grammar: Option<&str>,
) -> Result<i32, String> {
    // NUL inside a grammar would truncate the C string silently; reject it.
    let grammar = match grammar {
        Some(g) if !g.trim().is_empty() => Some(
            std::ffi::CString::new(g).map_err(|_| "grammar contains NUL".to_string())?,
        ),
        _ => None,
    };
    let n = unsafe {
        ai_engine_generate(
            raw.0,
            max_tokens as c_int,
            temp,
            top_k as c_int,
            top_p,
            seed as c_uint,
            cancel,
            cb,
            sink,
            grammar.as_ref().map(|s| s.as_ptr()).unwrap_or(std::ptr::null()),
        )
    };
    if n < 0 {
        return Err(raw.error());
    }
    Ok(n)
}

impl Drop for RawEngine {
    fn drop(&mut self) {
        unsafe { ai_engine_free(self.0) }
    }
}
