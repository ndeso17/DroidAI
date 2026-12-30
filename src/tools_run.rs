//! Phase 4: tool-calling loop, end-to-end.
//!
//! The engine is a `Mutex<Engine>` held for the whole generation inside
//! `/v1/chat/completions`. A loop that ran *inside* that handler would try to
//! call the same endpoint again and deadlock on the mutex. So the loop is a
//! separate handler that does every iteration as a normal HTTP round-trip to
//! the loopback listener: iteration N finishes, the lock is released, then
//! iteration N+1 acquires it again.
//!
//! The client (OpenCode, or the app UI) calls `/v1/tools/run` once, sends the
//! tool definitions plus optional executor URLs, and receives the final answer
//! along with the full transcript of what was called and what came back.

use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::{auth_ok, parse_tool_call_loose, parse_tools, validate_args, Shared};

#[derive(Deserialize)]
pub struct ToolsRunReq {
    #[serde(flatten)]
    pub chat: ChatReqLite,
    /// Registered executors: `{ "name": {"url": "http://...", "timeout_ms": 5000} }`.
    #[serde(default)]
    pub executors: std::collections::HashMap<String, Value>,
}

/// The subset of `/v1/chat/completions` fields the loop forwards. Kept local so
/// this module does not depend on `ChatReq`'s private field list.
#[derive(Deserialize, Clone)]
pub struct ChatReqLite {
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub messages: Vec<MsgLite>,
    #[serde(default)]
    pub max_tokens: Option<u32>,
    #[serde(default)]
    pub temperature: Option<f32>,
    #[serde(default)]
    pub top_p: Option<f32>,
    #[serde(default)]
    pub think: Option<Value>,
    #[serde(default)]
    pub tools: Option<Vec<Value>>,
    #[serde(default)]
    pub tool_choice: Option<Value>,
}

#[derive(Deserialize, Clone)]
pub struct MsgLite {
    pub role: String,
    #[serde(default)]
    pub content: Value,
    #[serde(default)]
    pub tool_calls: Option<Value>,
    #[serde(default)]
    pub tool_call_id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
}

const MAX_ITERATIONS: usize = 4;

pub async fn tools_run(
    axum::extract::State(app): axum::extract::State<Shared>,
    headers: HeaderMap,
    Json(req): Json<ToolsRunReq>,
) -> Response {
    if !auth_ok(&app.cfg, &headers) {
        return crate::api::unauthorized();
    }
    let tools = req
        .chat
        .tools
        .as_deref()
        .map(parse_tools)
        .unwrap_or_default();
    if tools.is_empty() {
        return (StatusCode::BAD_REQUEST, "tools/run requires tools").into_response();
    }
    // The loopback listener is in this same process; the port is not part of
    // Config (desktop main / Android JNI bind it separately), so take it from
    // the Host header the client already sent.
    let host = headers
        .get("host")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("127.0.0.1:20128")
        .to_string();
    let base = format!("http://{host}/v1/chat/completions");
    let auth = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();

    let tool_map: std::collections::HashMap<String, Value> = tools
        .iter()
        .map(|(n, _, p)| (n.clone(), p.clone()))
        .collect();
    let names: Vec<String> = tools.iter().map(|(n, _, _)| n.clone()).collect();

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(600))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());
    let created = now_secs();
    let mut messages: Vec<Value> = req
        .chat
        .messages
        .iter()
        .map(|m| {
            let mut v = json!({"role": m.role, "content": m.content});
            if let Some(tc) = &m.tool_calls {
                v["tool_calls"] = tc.clone();
            }
            if let Some(id) = &m.tool_call_id {
                v["tool_call_id"] = json!(id);
            }
            if let Some(n) = &m.name {
                v["name"] = json!(n);
            }
            v
        })
        .collect();

    // The loop guarantees the contract "reply with the JSON envelope, then
    // answer after [tool_result]" in its own system message. The tiny model
    // rarely obeys that from the tool list alone; a real system prompt makes
    // the second turn a summary instead of another reasoning dump.
    messages.insert(
        0,
        json!({
            "role": "system",
            "content": "You are a tool-using assistant. To call a tool, reply with ONLY one JSON object: \
                        {\"tool\":\"<name>\",\"arguments\":{...}}. Never explain before a tool call. \
                        After a message starting with [tool_result], answer the user briefly in plain text."
        }),
    );

    let mut transcript: Vec<Value> = Vec::new();
    let mut answered = false;
    let mut final_finish = "stop".to_string();
    let mut rounds = 0usize;
    let mut reply_text = String::new();

    for iteration in 0..MAX_ITERATIONS {
        // Ask the chat endpoint for a plain completion (tools are still sent
        // so the prompt includes the specs, but tool_choice is not forced: the
        // model may answer directly or emit the {"tool":...} envelope).
        // A call is a tiny JSON envelope, so force the tool-call grammar on
        // every turn that still lists tools. Once a [tool_result] is in the
        // history the model must answer, so the last round drops the tools.
        let saw_result = messages.iter().any(|m| m["role"] == "tool");
        let tools_off = saw_result;
        let force_call = !saw_result;
        let mut body = json!({
            "model": req.chat.model,
            "messages": messages,
            "stream": false,
            // Tool-call rounds are short (a JSON envelope or a one-line
            // summary); letting a 1.5B model ramble to 512 tokens wastes a
            // minute of phone CPU per round.
            "max_tokens": req.chat.max_tokens.map(|m| m.min(160)).or(Some(160)),
            "temperature": req.chat.temperature,
            "top_p": req.chat.top_p,
            "tool_choice": "auto",
            "tools": req.chat.tools,
            "think": req.chat.think,
        });
        if force_call {
            body["tool_choice"] = json!("required");
        } else {
            // A reasoning model keeps thinking ("Alright, let me break this
            // down...") unless told to answer now: the follow-up turn is a
            // plain summarise-the-result, not a problem-solving step.
            body["tools"] = json!([]);
            body["think"] = json!("none");
            let note = "A tool result is above inside [tool_result]. Answer the user's question \
                        directly using it in one or two short sentences. Do not mention the tool.";
            if let Some(arr) = body["messages"].as_array_mut() {
                arr.push(json!({"role": "system", "content": note}));
            }
        }
        let sent = client
            .post(&base)
            .header("authorization", &auth)
            .json(&body)
            .send()
            .await;
        let Ok(resp) = sent else {
            return (
                StatusCode::BAD_GATEWAY,
                "loop iteration could not reach chat endpoint",
            )
                .into_response();
        };
        let status = resp.status();
        let payload: Value = resp.json().await.unwrap_or_else(|_| json!({}));
        if !status.is_success() {
            return (
                StatusCode::BAD_GATEWAY,
                format!("loop iteration failed: {status} {payload}"),
            )
                .into_response();
        }
        rounds += 1;
        let msg = &payload["choices"][0]["message"];
        let content = msg["content"].as_str().unwrap_or("").to_string();
        let raw_calls: Vec<(String, Value)> = if let Some(arr) = msg["tool_calls"].as_array() {
            arr.iter()
                .filter_map(|c| {
                    let f = c.get("function")?;
                    let n = f.get("name")?.as_str()?.to_string();
                    let a = serde_json::from_str::<Value>(
                        f.get("arguments").and_then(|x| x.as_str()).unwrap_or("{}"),
                    )
                    .unwrap_or_else(|_| json!({}));
                    Some((n, a))
                })
                .collect()
        } else if let Some(pair) = parse_tool_call_loose(&content) {
            vec![pair]
        } else {
            Vec::new()
        };

        if raw_calls.is_empty() {
            reply_text = if tools_off && looks_like_tool_call(&content) {
                // The 1.5B model repeats a (malformed) envelope instead of
                // summarising the result. It did the work; the tool result is
                // the answer, so return that instead of a broken JSON echo.
                last_tool_summary(&messages)
                    .unwrap_or_else(|| content.clone())
            } else {
                content
            };
            final_finish = payload["choices"][0]["finish_reason"]
                .as_str()
                .unwrap_or("stop")
                .to_string();
            answered = true;
            break;
        }

        let mut called = Vec::new();
        for (name, args) in raw_calls {
            let cid = tool_call_id(created, iteration);
            messages.push(json!({
                "role": "assistant",
                "content": Value::Null,
                "tool_calls": [{
                    "id": cid,
                    "type": "function",
                    "function": {
                        "name": name,
                        "arguments": serde_json::to_string(&args).unwrap_or_else(|_| "{}".into()),
                    },
                }],
            }));
            let mut result = if !names.iter().any(|n| n == &name) {
                json!({"ok": false, "error": format!("undeclared tool `{name}`")})
            } else {
                match tool_map.get(&name) {
                    Some(schema) => match validate_args(schema, &args) {
                        Err(e) => json!({"ok": false, "error": e}),
                        Ok(()) => match req.executors.get(&name) {
                            Some(exec) => execute_tool(exec, &name, &args).await,
                            None => json!({"ok": false, "error": "no executor registered"}),
                        },
                    },
                    None => json!({"ok": false, "error": "no schema"}),
                }
            };
            result["tool"] = json!(name);
            let result_text = serde_json::to_string(&result).unwrap_or_else(|_| "{}".into());
            messages.push(json!({
                "role": "tool",
                "tool_call_id": cid,
                "name": name,
                "content": result_text,
            }));
            called.push(json!({
                "id": cid,
                "name": name,
                "arguments": args,
                "result": result,
            }));
        }
        transcript.push(json!({"round": iteration, "calls": called}));
        if iteration + 1 >= MAX_ITERATIONS {
            final_finish = "length".to_string();
        }
    }

    let content = if answered {
        reply_text
    } else {
        "tool loop hit max_iterations without a final answer".to_string()
    };
    Json(json!({
        "id": format!("toolsrun-{created}"),
        "object": "chat.completion",
        "created": created,
        "model": req.chat.model.clone().unwrap_or_else(|| "local".into()),
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": content},
            "finish_reason": final_finish,
        }],
        "transcript": transcript,
        "rounds": rounds,
        "_meta": {"mode": "tools_run", "ram_guard": {"peak_models_loaded": 1}},
    }))
    .into_response()
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn tool_call_id(created: u64, iteration: usize) -> String {
    format!("call_{created}_{iteration}")
}

/// Call an external executor: POST `{ "tool": name, "arguments": {...} }` to
/// its URL and normalise the reply to `{ok, status, result}`.
async fn execute_tool(exec: &Value, name: &str, args: &Value) -> Value {
    let Some(url) = exec.get("url").and_then(|u| u.as_str()) else {
        return json!({"ok": false, "error": "executor missing url"});
    };
    let timeout_ms = exec
        .get("timeout_ms")
        .and_then(|t| t.as_u64())
        .unwrap_or(8000)
        .clamp(500, 60_000);
    let client = match reqwest::Client::builder()
        .timeout(std::time::Duration::from_millis(timeout_ms))
        .build()
    {
        Ok(c) => c,
        Err(e) => return json!({"ok": false, "error": format!("client: {e}")}),
    };
    match client
        .post(url)
        .json(&json!({"tool": name, "arguments": args}))
        .send()
        .await
    {
        Err(e) => json!({"ok": false, "error": format!("executor unreachable: {e}")}),
        Ok(resp) => {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            let parsed: Value = serde_json::from_str(&body)
                .unwrap_or_else(|_| json!({"ok": status.is_success(), "raw": body}));
            let ok = parsed
                .get("ok")
                .and_then(|o| o.as_bool())
                .unwrap_or(status.is_success());
            json!({
                "ok": ok,
                "status": status.as_u16(),
                "result": parsed.get("result").cloned().unwrap_or(parsed),
            })
        }
    }
}

/// The model is supposed to answer in prose after a tool result; a 1.5B one
/// sometimes echoes a malformed envelope instead. Detect that so the loop can
/// fall back to the tool output rather than returning broken JSON.
fn looks_like_tool_call(text: &str) -> bool {
    let t = text.trim();
    t.starts_with('{') && (t.contains("\"tool\"") || t.contains("\"arguments\""))
}

/// Last `role: tool` message body, trimmed, for the fallback above.
fn last_tool_summary(messages: &[Value]) -> Option<String> {
    messages
        .iter()
        .rev()
        .find(|m| m["role"] == "tool")
        .map(|m| {
            m["content"]
                .as_str()
                .unwrap_or("")
                .chars()
                .take(400)
                .collect()
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_envelope_echo_and_finds_last_tool_result() {
        assert!(looks_like_tool_call(r#"{"tool":"read_file","arguments:{path"/x"}}"#));
        assert!(looks_like_tool_call(r#"  {"arguments":{}}"#));
        assert!(!looks_like_tool_call("The file contains hello."));
        let msgs = vec![
            json!({"role":"user","content":"hi"}),
            json!({"role":"tool","content":"first"}),
            json!({"role":"assistant","content":"x"}),
            json!({"role":"tool","content":"{\"ok\":true}"}),
        ];
        assert_eq!(last_tool_summary(&msgs).as_deref(), Some("{\"ok\":true}"));
        assert!(last_tool_summary(&[json!({"role":"user","content":"hi"})]).is_none());
    }
}
