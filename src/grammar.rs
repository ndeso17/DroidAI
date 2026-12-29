//! GBNF grammars for constrained decoding.
//!
//! A 1.5B model cannot be trusted to produce valid JSON by prompting alone.
//! `llama_sampler_init_grammar` masks illegal tokens *before* sampling, so the
//! output is valid by construction - which is what turns `response_format` and
//! tool calls from "usually parses" into "always parses".
//!
//! Scope: the subset of JSON Schema that tool definitions actually use
//! (object/properties/required/enum/array/string/number/integer/boolean/null).
//! Unknown keywords are ignored, unknown types fall back to a generic JSON
//! value instead of failing the request.

use serde_json::{json, Value};

/// Primitives shared by every generated grammar.
const PRIMITIVES: &str = r#"ws ::= [ \t\n]*
string ::= "\"" char* "\""
char ::= [^"\\\x00-\x1f] | "\\" ( ["\\/bfnrt] | "u" hex hex hex hex )
hex ::= [0-9a-fA-F]
integer ::= "-"? ( "0" | [1-9] [0-9]* )
number ::= "-"? ( "0" | [1-9] [0-9]* ) ( "." [0-9]+ )? ( [eE] [+-]? [0-9]+ )?
json ::= ws ( json-object | json-array | string | number | "true" | "false" | "null" ) ws
json-object ::= "{" ws ( json-pair ( ws "," ws json-pair )* )? ws "}"
json-pair ::= string ws ":" ws json
json-array ::= "[" ws ( json ( ws "," ws json )* )? ws "]"
"#;

/// Any JSON object - what `response_format: {"type":"json_object"}` promises.
pub fn json_object() -> String {
    format!("root ::= json-object\n{PRIMITIVES}")
}

/// Any JSON value (arrays/scalars included).
pub fn json_any() -> String {
    format!("root ::= json\n{PRIMITIVES}")
}

/// Tool-call envelope: `{"tool": "<one of names>", "arguments": {...}}`.
/// Restricting the name to the offered tools is free validation - the model
/// physically cannot call a tool the client did not declare.
pub fn tool_call(names: &[String]) -> String {
    let alts = if names.is_empty() {
        "string".to_string()
    } else {
        names
            .iter()
            .map(|n| key_lit(n))
            .collect::<Vec<_>>()
            .join(" | ")
    };
    format!(
        r#"root ::= "{{" ws "\"tool\"" ws ":" ws ( {alts} ) ws "," ws "\"arguments\"" ws ":" ws json-object ws "}}"
{PRIMITIVES}"#
    )
}

/// Map an OpenAI `response_format` value onto a grammar. `Ok(None)` means
/// "no constraint" (plain text), `Err` means the client sent something we
/// cannot honour - better a 400 than silently unconstrained output.
pub fn for_response_format(rf: &Value) -> Result<Option<String>, String> {
    match rf.get("type").and_then(Value::as_str) {
        Some("text") | None => Ok(None),
        Some("json_object") => Ok(Some(json_object())),
        Some("json_schema") => {
            let schema = rf
                .get("json_schema")
                .and_then(|j| j.get("schema"))
                .ok_or_else(|| "json_schema.schema missing".to_string())?;
            from_schema(schema).map(Some)
        }
        Some("grammar") => rf
            .get("grammar")
            .and_then(Value::as_str)
            .filter(|g| !g.trim().is_empty())
            .map(|g| Some(g.to_string()))
            .ok_or_else(|| "grammar.response_format needs a non-empty grammar".to_string()),
        Some(other) => Err(format!("unsupported response_format type: {other}")),
    }
}

/// JSON Schema -> GBNF. Properties are emitted in declaration order (required
/// first, then optionals as a nested `( "," next )?` chain), which keeps the
/// grammar small: no permutation explosion for wide tool schemas.
pub fn from_schema(schema: &Value) -> Result<String, String> {
    let mut rules: Vec<String> = Vec::new();
    emit(schema, "root", &mut rules)?;
    let mut out = String::new();
    for r in &rules {
        out.push_str(r);
        out.push('\n');
    }
    out.push_str(PRIMITIVES);
    Ok(out)
}

fn emit(schema: &Value, name: &str, rules: &mut Vec<String>) -> Result<(), String> {
    if let Some(Value::Array(opts)) = schema.get("enum") {
        if opts.is_empty() {
            return Err(format!("{name}: empty enum"));
        }
        let alts: Vec<String> = opts.iter().map(literal).collect();
        rules.push(format!("{name} ::= {}", alts.join(" | ")));
        return Ok(());
    }
    // `const` is just a one-element enum.
    if let Some(c) = schema.get("const") {
        rules.push(format!("{name} ::= {}", literal(c)));
        return Ok(());
    }
    let ty = schema.get("type").and_then(Value::as_str).unwrap_or("json");
    match ty {
        "object" => {
            emit_object(schema, name, rules)?;
        }
        "array" => {
            let items = schema.get("items").cloned().unwrap_or_else(|| json!({}));
            let child = format!("{name}-item");
            emit(&items, &child, rules)?;
            rules.push(format!("{name} ::= \"[\" ws ( {child} ( ws \",\" ws {child} )* )? ws \"]\""));
        }
        "string" => rules.push(format!("{name} ::= string")),
        "integer" => rules.push(format!("{name} ::= integer")),
        "number" => rules.push(format!("{name} ::= number")),
        "boolean" => rules.push(format!("{name} ::= \"true\" | \"false\"")),
        "null" => rules.push(format!("{name} ::= \"null\"")),
        // Union types and unknown keywords: fall back to any JSON value.
        _ => rules.push(format!("{name} ::= json")),
    }
    Ok(())
}

fn emit_object(schema: &Value, name: &str, rules: &mut Vec<String>) -> Result<(), String> {
    let empty = serde_json::Map::new();
    let props = schema
        .get("properties")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    if props.is_empty() {
        rules.push(format!("{name} ::= json-object"));
        return Ok(());
    }
    let required: Vec<String> = schema
        .get("required")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect())
        .unwrap_or_default();

    for (k, v) in props {
        emit(v, &child(name, k), rules)?;
    }

    let is_req = |k: &str| required.iter().any(|r| r == k);
    let mandatory: Vec<&String> = props.keys().filter(|k| is_req(k)).collect();
    let optional: Vec<&String> = props.keys().filter(|k| !is_req(k)).collect();

    // optional tail, built back to front so optN references optN+1
    let mut nxt: Option<String> = None;
    for (idx, k) in optional.iter().enumerate().rev() {
        let rule = format!("{name}-opt{idx}");
        let head = format!("{} ws \":\" ws {} ws", key_lit(k), child(name, k));
        let body = match &nxt {
            Some(next) => format!("{head} ( \",\" ws {next} )?"),
            None => head,
        };
        rules.push(format!("{rule} ::= {body}"));
        nxt = Some(rule);
    }

    let mut seq = String::from("\"{\" ws");
    for (i, k) in mandatory.iter().enumerate() {
        if i > 0 {
            seq.push_str(" \",\" ws");
        }
        seq.push_str(&format!(" {} ws \":\" ws {} ws", key_lit(k), child(name, k)));
    }
    if let Some(t) = &nxt {
        if mandatory.is_empty() {
            seq.push_str(&format!(" {t}?"));
        } else {
            seq.push_str(&format!(" ( \",\" ws {t} )?"));
        }
    }
    seq.push_str(" \"}\"");
    rules.push(format!("{name} ::= {seq}"));
    Ok(())
}

/// GBNF rule names are `[A-Za-z0-9-]` only - no underscores - so the property
/// key is flattened into that alphabet. Two keys that sanitise to the same name
/// collide; that is a visible grammar error, not wrong output.
/// GBNF literal for an object key, including the JSON quotes the model must
/// emit: `"\"key\""`.
fn key_lit(k: &str) -> String {
    format!("\"\\\"{}\\\"\"", escape(k))
}

fn child(parent: &str, key: &str) -> String {
    let mut s = String::with_capacity(parent.len() + key.len() + 2);
    s.push_str(parent);
    s.push('-');
    for c in key.chars() {
        if c.is_ascii_alphanumeric() {
            s.push(c);
        } else {
            s.push('-');
        }
    }
    s
}

/// Escape a string for use inside a GBNF double-quoted literal.
fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out
}

fn literal(v: &Value) -> String {
    match v {
        Value::String(s) => format!("\"{}\"", escape(s)),
        Value::Number(n) => format!("\"{}\"", n),
        Value::Bool(b) => format!("\"{}\"", b),
        Value::Null => "\"null\"".to_string(),
        _ => "json".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn has_rule(g: &str, rule: &str) -> bool {
        g.lines().any(|l| l.starts_with(&format!("{rule} ::=")))
    }

    #[test]
    fn json_object_defines_shared_primitives() {
        let g = json_object();
        assert!(g.starts_with("root ::= json-object"));
        for r in ["ws", "string", "number", "integer", "json", "json-array"] {
            assert!(has_rule(&g, r), "missing rule {r}");
        }
    }

    #[test]
    fn schema_emits_required_and_optional_in_order() {
        let schema = json!({
            "type": "object",
            "properties": {
                "path": {"type": "string"},
                "line": {"type": "integer"},
                "mode": {"enum": ["rw", "ro"]}
            },
            "required": ["path"]
        });
        let g = from_schema(&schema).unwrap();
        assert!(has_rule(&g, "root"));
        assert!(has_rule(&g, "root-path"));
        assert!(has_rule(&g, "root-line"));
        // mandatory member must sit before the optional tail
        let root = g.lines().find(|l| l.starts_with("root ::=")).unwrap();
        let path_at = root.find("root-path").unwrap();
        let tail_at = root.find("root-opt0").unwrap();
        assert!(path_at < tail_at);
        // enum rule is a literal alternation
        assert!(g.contains("\"rw\" | \"ro\""));
    }

    #[test]
    fn nested_object_and_array_rules_are_named() {
        let schema = json!({
            "type": "object",
            "properties": {
                "cmd": {"type": "string"},
                "args": {"type": "array", "items": {"type": "string"}}
            },
            "required": ["cmd", "args"]
        });
        let g = from_schema(&schema).unwrap();
        assert!(has_rule(&g, "root-args"));
        assert!(has_rule(&g, "root-args-item"));
        assert!(g.contains("\"[\" ws"));
    }

    #[test]
    fn object_without_properties_falls_back_to_generic() {
        let g = from_schema(&json!({"type": "object"})).unwrap();
        assert!(g.contains("root ::= json-object"));
    }

    #[test]
    fn enum_only_schema_becomes_alternation() {
        let g = from_schema(&json!({"enum": ["a", 1, true]})).unwrap();
        assert!(g.contains("root ::= \"a\" | \"1\" | \"true\""));
    }

    #[test]
    fn tool_grammar_restricts_names() {
        let g = tool_call(&["read_file".into(), "bash".into()]);
        assert!(g.contains(r#""\"read_file\"" | "\"bash\"""#));
        assert!(g.contains("json-object"));
    }

    #[test]
    fn response_format_mapping() {
        assert!(matches!(
            for_response_format(&json!({"type": "text"})),
            Ok(None)
        ));
        assert!(for_response_format(&json!({"type": "json_object"}))
            .unwrap()
            .is_some());
        assert!(for_response_format(&json!({"type": "json_schema"}))
            .is_err());
        let ok = for_response_format(&json!({
            "type": "json_schema",
            "json_schema": {"name": "x", "schema": {"type": "object", "properties": {"a": {"type": "string"}}}}
        }));
        assert!(ok.unwrap().is_some());
        assert!(for_response_format(&json!({"type": "nope"})).is_err());
    }

    #[test]
    fn keys_are_escaped_and_sanitised() {
        let g = from_schema(&json!({
            "type": "object",
            "properties": {"we\"ird-key": {"type": "string"}},
            "required": ["we\"ird-key"]
        }))
        .unwrap();
        assert!(g.contains("root-we-ird-key"));
        // the raw quote inside the key survives GBNF escaping
        assert!(g.contains("\\\"we")); // key emitted with JSON quotes: \"we...
    }
}
