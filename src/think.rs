//! Local "thinking" without a model: deterministic, inspectable passes.
//!
//! The point is not to fake a reasoning model. It is to give a small model
//! (1.5B) the scaffolding a reasoning model gets for free: a scratchpad with
//! goals, constraints, sub-questions, a plan and a self-check, written into the
//! prompt (text) and into the response (`reasoning_content`). Every sentence
//! here is derived from the user's own text by regexes - no weights involved.

use regex::Regex;
use serde_json::Value;

#[derive(Clone, Debug, serde::Serialize)]
pub struct ThinkPlan {
    pub mode: String,
    pub intent: String,
    pub language: String,
    pub constraints: Vec<String>,
    pub questions: Vec<String>,
    pub steps: Vec<String>,
    pub draft: String,
    pub needs_search: bool,
    pub search_query: Option<String>,
}

fn re(p: &str) -> Regex {
    Regex::new(p).expect("static regex")
}

pub fn detect_language(text: &str) -> String {
    let id = re(r"\b(yang|dan|di|ke|dari|untuk|tidak|bisa|apa|bagaimana|kenapa|tolong|saya|kamu|ini|itu|dengan|adalah)\b");
    let en = re(r"\b(the|and|is|are|what|how|why|please|you|this|that|with|for|can|could|should)\b");
    let l = text.to_lowercase();
    let (ni, ne) = (id.find_iter(&l).count(), en.find_iter(&l).count());
    if ni >= ne && ni > 0 {
        "id".into()
    } else if ne > 0 {
        "en".into()
    } else {
        "?".into()
    }
}

pub fn classify_intent(text: &str) -> &'static str {
    let l = text.to_lowercase();
    let has = |ws: &[&str]| ws.iter().any(|w| l.contains(w));
    if has(&["?", "apa ", "apakah", "what ", "why", "how ", "kenapa", "bagaimana", "kapan", "where", "who", "siapa"])
        && !has(&["tolong buat", "write ", "buatkan", "tuliskan"])
    {
        return "question";
    }
    if has(&["tolong buat", "buatkan", "write ", "tuliskan", "create ", "implement", "bikin ", "generate", "code"]) {
        return "build";
    }
    if has(&["bandingkan", "compare", "vs", "versus", "mana yang lebih", "better than"]) {
        return "compare";
    }
    if has(&["hitung", "calculate", "berapa", "solve", "pecahkan"]) {
        return "calculate";
    }
    "chat"
}

pub fn extract_constraints(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let pats = [
        r"(?i)\b(?:must|harus|wajib|should|seharusnya|jangan|never|never use|only|hanya)\b[^.!?\n]{0,80}",
        r"(?i)\b(?:max|maks(?:imal)?|at most|min(?:imal)?|at least|paling)\s*[^.!?\n]{0,60}",
        r"(?i)\b(?:tanpa|without|no)\s+[^.!?\n]{0,40}",
    ];
    for p in pats {
        if let Ok(r) = Regex::new(p) {
            for m in r.find_iter(text) {
                let s = m.as_str().trim().to_string();
                if s.len() > 3 && !out.contains(&s) {
                    out.push(s);
                }
            }
        }
    }
    out.truncate(6);
    out
}

pub fn split_questions(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for part in text.split(|c| c == '?' || c == '?' || c == '\n') {
        let p = part.trim();
        if p.len() < 6 {
            continue;
        }
        let q = if p.contains(' ') && p.split_whitespace().count() >= 2 {
            p.to_string()
        } else {
            continue;
        };
        if out.len() < 5 {
            out.push(q.chars().take(120).collect());
        }
    }
    out
}

fn plan_for(intent: &str, lang: &str) -> Vec<String> {
    let id = lang == "id";
    let steps: &[&str] = match (intent, id) {
        ("question", true) => &[
            "Pahami apa yang ditanya (bukan yang diasumsikan).",
            "Sebut fakta yang pasti, tandai yang tidak pasti.",
            "Jawab langsung di kalimat pertama, detail setelahnya.",
        ],
        ("question", false) => &[
            "Restate what is being asked (not what is assumed).",
            "List certain facts; flag anything uncertain.",
            "Answer in the first sentence, details after.",
        ],
        ("build", true) => &[
            "Tetapkan bentuk keluaran (kode, file, langkah).",
            "Tentukan batasan yang diwajibkan user.",
            "Tulis solusi utuh dulu, baru jelaskan.",
            "Cek: apakah hasil bisa dijalankan apa adanya?",
        ],
        ("build", false) => &[
            "Fix the output shape (code, file, steps).",
            "List the constraints the user demanded.",
            "Write the full solution first, explain after.",
            "Check: does it run as-is?",
        ],
        ("compare", true) => &[
            "Sebut kriteria pembanding.",
            "Bandingkan tiap opsi per kriteria.",
            "Pilih satu, beri alasan.",
        ],
        ("compare", false) => &[
            "Name the comparison criteria.",
            "Compare each option per criterion.",
            "Pick one and justify it.",
        ],
        ("calculate", true) => &[
            "Tulis besaran yang diketahui.",
            "Pilih rumus/langkah.",
            "Hitung, lalu cek ulang dengan cara berbeda.",
        ],
        ("calculate", false) => &[
            "Write down the knowns.",
            "Pick the formula/steps.",
            "Compute, then re-check a different way.",
        ],
        (_, true) => &[
            "Jawab singkat dan jujur.",
            "Tanya balik hanya kalau benar-benar ambigu.",
        ],
        (_, false) => &[
            "Answer briefly and honestly.",
            "Ask back only if truly ambiguous.",
        ],
    };
    steps.iter().map(|s| s.to_string()).collect()
}

fn wants_search(text: &str) -> bool {
    let l = text.to_lowercase();
    let time_words = re(r"\b(today|now|current|latest|terbaru|sekarang|hari ini|tahun ini|bulan ini|harga|kurs|berita|news|2024|2025|2026|2027)\b");
    let web_words = re(r"\b(search|google|cari|searching|internet|online|website|situs|url|link)\b");
    let know_words = re(r"\b(what is|apa itu|who is|siapa|define|jelaskan|explain|kenapa|why)\b");
    time_words.is_match(&l) || web_words.is_match(&l) || (know_words.is_match(&l) && l.contains('?'))
}

fn search_query(text: &str) -> String {
    let words: Vec<&str> = text
        .split_whitespace()
        .filter(|w| w.len() > 2 && !["what", "is", "the", "how", "to", "apa", "itu", "yang", "dan", "di"].contains(&w.to_lowercase().as_str()))
        .take(8)
        .collect();
    words.join(" ")
}

/// Build the plan for a user message. `last_user` is the newest user text.
pub fn plan(last_user: &str, conversation_has_context: bool) -> ThinkPlan {
    let intent = classify_intent(last_user);
    let lang = detect_language(last_user);
    let constraints = extract_constraints(last_user);
    let questions = split_questions(last_user);
    let steps = plan_for(intent, &lang);
    let needs_search = wants_search(last_user);
    let search_query = if needs_search { Some(search_query(last_user)) } else { None };
    let draft = format!(
        "[intent={intent}] {}",
        if conversation_has_context {
            "context: has history"
        } else {
            "context: fresh"
        }
    );
    ThinkPlan {
        mode: "local".into(),
        intent: intent.into(),
        language: lang,
        constraints,
        questions,
        steps,
        draft,
        needs_search,
        search_query,
    }
}

/// Render the plan as scratchpad text that goes into the prompt.
pub fn render(plan: &ThinkPlan, search_note: Option<&str>) -> String {
    let id = plan.language == "id";
    let mut s = String::new();
    s.push_str(if id {
        "### Catatan berpikir (dibuat lokal, bukan dari model)\n"
    } else {
        "### Scratchpad (built locally, not by the model)\n"
    });
    s.push_str(&format!("- intent: {}\n- language: {}\n", plan.intent, plan.language));
    if !plan.constraints.is_empty() {
        s.push_str(if id { "- batasan dari user:\n" } else { "- constraints from the user:\n" });
        for c in &plan.constraints {
            s.push_str(&format!("  - {c}\n"));
        }
    }
    if !plan.questions.is_empty() {
        s.push_str(if id { "- hal yang harus dijawab:\n" } else { "- things to answer:\n" });
        for q in &plan.questions {
            s.push_str(&format!("  - {q}\n"));
        }
    }
    s.push_str(if id { "- rencana:\n" } else { "- plan:\n" });
    for (i, st) in plan.steps.iter().enumerate() {
        s.push_str(&format!("  {}. {}\n", i + 1, st));
    }
    if let Some(n) = search_note {
        s.push_str(&format!("- search: {n}\n"));
    }
    s
}

/// Same content for `reasoning_content` (no prompt-ish headers).
pub fn render_public(plan: &ThinkPlan) -> String {
    let mut s = String::new();
    s.push_str(&format!("intent={} language={} mode=local\n", plan.intent, plan.language));
    for c in &plan.constraints {
        s.push_str(&format!("constraint: {c}\n"));
    }
    for q in &plan.questions {
        s.push_str(&format!("question: {q}\n"));
    }
    for (i, st) in plan.steps.iter().enumerate() {
        s.push_str(&format!("step {}. {}\n", i + 1, st));
    }
    s
}

/// Structured view for /v1/think.
pub fn as_json(plan: &ThinkPlan) -> Value {
    serde_json::json!({
        "mode": plan.mode,
        "intent": plan.intent,
        "language": plan.language,
        "constraints": plan.constraints,
        "questions": plan.questions,
        "steps": plan.steps,
        "needs_search": plan.needs_search,
        "search_query": plan.search_query,
        "reasoning": render_public(plan),
    })
}

/// Split a model answer that contains a `<think>...</think>` block (reasoning
/// models like DeepSeek-R1 emit one). Returns (reasoning, answer).
pub fn split_think_block(text: &str) -> (Option<String>, String) {
    // The tags are ASCII, so every index below is a char boundary.
    const OPEN: &str = "<think>";
    const CLOSE: &str = "</think>";
    if let Some(start) = text.find(OPEN) {
        let body = start + OPEN.len();
        if let Some(end) = text[body..].find(CLOSE) {
            let inner = text[body..body + end].trim().to_string();
            let rest = text[body + end + CLOSE.len()..].trim_start().to_string();
            return (Some(inner), rest);
        }
        // unterminated: model is still thinking / ran out of tokens
        return (Some(text[body..].to_string()), String::new());
    }
    (None, text.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_is_derived_from_text() {
        let p = plan("Tolong buat fungsi Rust yang membaca file, maksimal 50 baris", false);
        assert_eq!(p.intent, "build");
        assert_eq!(p.language, "id");
        assert!(p.constraints.iter().any(|c| c.contains("maksimal")));
        assert!(!p.steps.is_empty());
        assert!(render(&p, None).contains("rencana"));
    }

    #[test]
    fn search_intent_detected() {
        let p = plan("what is the latest version of llama.cpp?", false);
        assert!(p.needs_search);
        assert!(p.search_query.unwrap().contains("latest"));
    }

    #[test]
    fn think_block_split() {
        let (r, a) = split_think_block("<think>hmm 1+1</think>\n2");
        assert_eq!(r.unwrap(), "hmm 1+1");
        assert_eq!(a, "2");
        let (r2, a2) = split_think_block("plain");
        assert!(r2.is_none());
        assert_eq!(a2, "plain");
    }
}
