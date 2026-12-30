//! Phase 5: the orchestrator that sits on top of the multi-model combo.
//!
//! Running one big model is the obvious thing to do, and on a phone with
//! ~1.8 GB free it is also the thing that gets you OOM-killed or 3 tok/s. The
//! alternative already in the repo is the sequential `combo`: unload the
//! previous model, load the next, hold every intermediate draft, synthesise
//! once. Peak RAM is one model no matter how many take part.
//!
//! This module turns that pipeline into an *orchestra* with explicit roles:
//!
//! ```text
//!   plan    -> short numbered plan + approach            (small model)
//!   draft   -> one answer per model (the usual combo)    (small models)
//!   verify  -> check the draft against the plan          (small model)
//!   synth   -> final answer from plan + drafts + verify  (combiner)
//! ```
//!
//! The roles are pure functions from `(pairs, artifacts)` to prompt pairs, so
//! they are unit-testable without a model, and a role with no available model
//! is simply skipped (a 2-model setup gets plan+synthesise, a 1-model setup
//! gets a single pass). The pipeline never has two models loaded: the caller
//! (`run_orchestra` in `api.rs`) does the switching and calls `run_generation`,
//! exactly like `run_combo`.

use serde_json::{json, Value};

/// One step of the pipeline: who does it and with what prompt.
#[derive(Clone, Debug)]
pub struct Stage {
    /// `plan`, `draft`, `verify` or `synth` - also the label in the SSE meta so
    /// the UI can show which phase is running.
    pub role: &'static str,
    pub pairs: Vec<(String, String)>,
    /// Role output is a small artifact, not prose for the user: cap the tokens.
    pub max_tokens: u32,
    /// `true` for the final answer: only this stage may reach the user.
    pub final_answer: bool,
}

/// Which roles the available models can fill, in execution order.
///
/// `drafts` are the combo models (each one drafts), `combiner` synthesises.
/// `plan` and `verify` are only added when there is a draft model to do them
/// and when they actually help: a single-model setup skips the extra passes
/// because every extra pass is a full prefill on the phone.
pub fn plan_stages(
    n_drafts: usize,
    has_combiner: bool,
    user_request: &str,
    lite: bool,
) -> Vec<&'static str> {
    let mut roles: Vec<&'static str> = Vec::new();
    let needs_plan = !lite && n_drafts >= 1 && looks_complex(user_request);
    if needs_plan {
        roles.push("plan");
    }
    roles.extend(std::iter::repeat_n("draft", n_drafts));
    // Verification only makes sense with something to cross-check: two
    // drafts, or a combiner that wants to know what was weak.
    let needs_verify = !lite && n_drafts >= 2 && has_combiner;
    if needs_verify {
        roles.push("verify");
    }
    if has_combiner {
        roles.push("synth");
    }
    if roles.is_empty() {
        roles.push("draft");
    }
    roles
}

/// A request is "complex" when it is long, has several sub-tasks, or asks for
/// code across files. Short chat turns do not deserve an extra model pass.
pub fn looks_complex(text: &str) -> bool {
    let t = text.to_lowercase();
    let len = text.chars().count();
    if len > 600 {
        return true;
    }
    let many_items = t.matches('\n').count() >= 3 || t.matches(", ").count() >= 6;
    let build_words = [
        "refactor",
        "implement",
        "debug",
        "trace",
        "test",
        "write",
        "buat",
        "perbaiki",
        "implementasikan",
        "debugging",
        "jelaskan kode",
        "explain the code",
    ];
    let has_build = build_words.iter().any(|w| t.contains(w));
    let multiple_files = t.matches(".rs").count() >= 2
        || t.matches(".kt").count() >= 2
        || t.matches(".py").count() >= 2
        || (t.contains("file") && t.contains(" and "));
    many_items || (has_build && (multiple_files || len > 200))
}

/// Stage prompt for a plan: a short numbered plan the drafts can follow.
pub fn plan_pairs(user_request: &str) -> Vec<(String, String)> {
    vec![
        (
            "system".to_string(),
            "You outline solutions. Given the request below, write a short numbered plan \
             (3-6 lines, no preamble, no code unless the request names a file). End with \
             one line: APPROACH: <one sentence>."
                .to_string(),
        ),
        (
            "user".to_string(),
            format!("Request:\n{user_request}\n\nPlan:"),
        ),
    ]
}

/// Stage prompt for a verifier: point out concrete defects in the drafts.
pub fn verify_pairs(user_request: &str, plan: &str, drafts: &[String]) -> Vec<(String, String)> {
    let mut body = String::from("Request:\n");
    body.push_str(user_request);
    if !plan.trim().is_empty() {
        body.push_str("\n\nPlan:\n");
        body.push_str(plan.trim());
    }
    body.push_str("\n\nDrafts:\n");
    for (i, d) in drafts.iter().enumerate() {
        body.push_str(&format!("\n[Draft {}]\n{}\n", i + 1, d.trim()));
    }
    body.push_str("\nList only concrete problems: wrong facts, missing cases, broken code. One per line, or \"OK\" if nothing is wrong.");
    vec![
        (
            "system".to_string(),
            "You review answers for correctness. Be concise and specific; never rewrite the \
             answer, only list what is wrong or risky."
                .to_string(),
        ),
        ("user".to_string(), body),
    ]
}

/// Stage prompt for the final synthesis: merge drafts, follow the plan, fix
/// whatever the verifier flagged.
pub fn synth_pairs(
    user_request: &str,
    plan: &str,
    drafts: &[String],
    verify: &str,
) -> Vec<(String, String)> {
    let mut body = String::from("User request:\n");
    body.push_str(user_request);
    if !plan.trim().is_empty() {
        body.push_str("\n\nPlan:\n");
        body.push_str(plan.trim());
    }
    body.push_str("\n\nDrafts:\n");
    for (i, d) in drafts.iter().enumerate() {
        body.push_str(&format!("\n[Draft {}]\n{}\n", i + 1, d.trim()));
    }
    if !verify.trim().is_empty() {
        body.push_str("\n\nReview notes:\n");
        body.push_str(verify.trim());
    }
    body.push_str("\n\nWrite the final answer. Keep exact code, paths and API names. Fix every issue in the review notes. Do not mention drafts or models.");
    vec![
        (
            "system".to_string(),
            "You synthesize several local drafts into one clean answer for the user.".to_string(),
        ),
        ("user".to_string(), body),
    ]
}

/// Summarise an artifact for the SSE `meta` so the client can show progress.
pub fn stage_meta(role: &str, model: &str, idx: usize, total: usize, chars: usize) -> Value {
    json!({
        "phase": role,
        "model": model,
        "step": idx,
        "total": total,
        "chars": chars,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simple_chat_gets_only_the_draft_stage() {
        let roles = plan_stages(1, false, "halo, apa kabar?", false);
        assert_eq!(roles, vec!["draft"]);
    }

    #[test]
    fn two_drafts_plus_combiner_gets_verify_then_synth() {
        let roles = plan_stages(
            2,
            true,
            "Refactor src/api.rs and src/web.rs to share the parser",
            false,
        );
        assert_eq!(roles, vec!["plan", "draft", "draft", "verify", "synth"]);
    }

    #[test]
    fn lite_mode_skips_plan_and_verify() {
        let roles = plan_stages(2, true, "Refactor src/api.rs and src/web.rs", true);
        assert_eq!(roles, vec!["draft", "draft", "synth"]);
    }

    #[test]
    fn big_request_is_complex_but_greeting_is_not() {
        assert!(looks_complex(
            "tolong refactor src/api.rs dan src/web.rs supaya parser-nya dipakai bersama"
        ));
        assert!(looks_complex(&"x".repeat(700)));
        assert!(!looks_complex("hi, what time is it?"));
    }

    #[test]
    fn plan_prompt_asks_for_a_numbered_plan_and_approach() {
        let p = plan_pairs("fix the bug");
        assert_eq!(p.len(), 2);
        assert!(p[0].1.contains("numbered plan"));
        assert!(p[1].1.contains("fix the bug"));
    }

    #[test]
    fn verify_and_synth_carry_plan_drafts_and_review() {
        let v = verify_pairs("req", "1. do x", &["draft one".into(), "draft two".into()]);
        assert!(v[1].1.contains("[Draft 2]"));
        assert!(v[1].1.contains("1. do x"));

        let s = synth_pairs("req", "1. do x", &["draft one".into()], "OK");
        assert!(s[1].1.contains("Review notes:"));
        assert!(s[1].1.contains("OK"));
        assert!(s[1].1.contains("Do not mention drafts"));
    }

    #[test]
    fn single_model_without_combiner_still_has_one_stage() {
        let roles = plan_stages(1, false, &"y".repeat(700), true);
        assert_eq!(roles, vec!["draft"]);
    }

    #[test]
    fn stage_meta_is_serialisable_progress() {
        let m = stage_meta("verify", "b.gguf", 3, 5, 120);
        assert_eq!(m["phase"], "verify");
        assert_eq!(m["step"], 3);
        assert_eq!(m["total"], 5);
    }
}
