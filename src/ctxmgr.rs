//! Context management: budget, trimming, rolling summary.
//!
//! Design: we do not trust a token *estimate* before touching the model. The KV
//! cache is the source of truth (`ai_engine_feed` fails with an exact message),
//! so the flow is: assemble -> try feed -> on overflow drop the oldest turn and
//! retry. Trimming by characters first keeps the retry count near zero.
//!
//! Numbers follow localAI/TUNING.md: reserve output tokens, keep a safety
//! margin, and keep the system prompt + latest user turn no matter what.

use serde_json::Value;

pub const SYSTEM_KEEP: usize = 1;

#[derive(Clone, Debug, serde::Serialize)]
pub struct Budget {
    pub n_ctx: u32,
    /// tokens we allow the prompt to occupy
    pub prompt_tokens: u32,
    /// tokens left for the answer (and for thinking passes)
    pub output_tokens: u32,
    /// rough chars-per-token for this family (info only)
    pub chars_per_token: f32,
}

/// Output reserve: 1/4 of the window, clamped, and never above the request.
pub fn budget(n_ctx: u32, requested_max: Option<u32>) -> Budget {
    let reserve = ((n_ctx as f32) * 0.25) as u32;
    let reserve = reserve.clamp(128, 1024).min(n_ctx / 2);
    let output_tokens = requested_max.unwrap_or(reserve).min(n_ctx.saturating_sub(256)).max(32);
    let prompt_tokens = n_ctx.saturating_sub(output_tokens).saturating_sub(32);
    Budget {
        n_ctx,
        prompt_tokens,
        output_tokens,
        chars_per_token: 3.4,
    }
}

/// Cheap pre-trim: keep system + newest turns until the character budget fits.
/// Returns (kept messages, dropped count).
pub fn pretrim(msgs: &[Value], char_budget: usize) -> (Vec<Value>, usize) {
    let mut total = 0usize;
    let mut keep = Vec::new();
    // `overflow` marks the point where the newest contiguous suffix stops
    // fitting; older turns past that point are dropped, but system messages are
    // always kept (they carry the rules and the scratchpad).
    let mut overflow = false;
    for (i, m) in msgs.iter().enumerate().rev() {
        let len = content_len(m);
        let is_system = m.get("role").and_then(|r| r.as_str()) == Some("system");
        if is_system {
            keep.push(m.clone());
            total += len;
            continue;
        }
        // always keep the newest user message even if it alone is over budget
        if i == msgs.len() - 1 || (!overflow && total + len <= char_budget) {
            keep.push(m.clone());
            total += len;
        } else {
            overflow = true;
        }
    }
    keep.reverse();
    let dropped = msgs.len() - keep.len();
    (keep, dropped)
}

pub fn content_len(m: &Value) -> usize {
    match m.get("content") {
        Some(Value::String(s)) => s.len(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
            .map(|t| t.len())
            .sum(),
        _ => 0,
    }
}

pub fn role_of(m: &Value) -> &str {
    m.get("role").and_then(|r| r.as_str()).unwrap_or("user")
}

pub fn text_of(m: &Value) -> String {
    match m.get("content") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// Summarize turns that no longer fit. One short model call, greedy sampling.
pub fn summarize_prompt(dropped: &[Value]) -> Vec<(String, String)> {
    let mut log = String::new();
    for m in dropped {
        let role = role_of(m);
        if role == "system" {
            continue;
        }
        let text = text_of(m);
        let clipped: String = text.chars().take(600).collect();
        log.push_str(&format!("{role}: {clipped}\n"));
    }
    vec![
        (
            "system".to_string(),
            "You compress chat logs. Keep facts, decisions, names, numbers, open tasks. Drop small talk. Answer with at most 8 bullet lines, no preamble.".to_string(),
        ),
        ("user".to_string(), log),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn budget_reserves_output() {
        let b = budget(4096, None);
        assert_eq!(b.n_ctx, 4096);
        assert!(b.output_tokens >= 128 && b.output_tokens <= 1024);
        assert!(b.prompt_tokens + b.output_tokens < 4096);
    }

    #[test]
    fn pretrim_keeps_system_and_last() {
        let msgs = vec![
            json!({"role":"system","content":"S"}),
            json!({"role":"user","content":"a".repeat(500)}),
            json!({"role":"assistant","content":"b".repeat(500)}),
            json!({"role":"user","content":"latest"}),
        ];
        let (kept, dropped) = pretrim(&msgs, 600);
        assert!(dropped >= 1);
        assert_eq!(role_of(&kept[0]), "system");
        assert_eq!(text_of(kept.last().unwrap()), "latest");
    }
}
