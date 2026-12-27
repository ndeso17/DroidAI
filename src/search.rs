//! Web search: DuckDuckGo HTML endpoints, no API key, results only.
//!
//! Deliberately dumb: search + (optionally) fetch the top pages and strip tags.
//! No JS, no ranking, no cache. The caller decides how many tokens to spend.
//! If the network is down we return an error string - never fabricated results.

use regex::Regex;
use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
pub struct Hit {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct SearchResponse {
    pub query: String,
    pub source: String,
    pub hits: Vec<Hit>,
    pub fetched: Vec<Fetched>,
    pub took_ms: u64,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Fetched {
    pub url: String,
    pub title: String,
    pub text: String,
    pub truncated: bool,
}

pub fn html_to_text(html: &str) -> String {
    // The regex crate has no backreferences, so drop each container tag with
    // its own pattern instead of `<\1>`.
    let mut s = std::borrow::Cow::Borrowed(html);
    for tag in ["script", "style", "noscript", "svg", "head"] {
        let re = Regex::new(&format!("(?is)<{tag}[^>]*>.*?</{tag}>")).unwrap();
        s = std::borrow::Cow::Owned(re.replace_all(&s, " ").into_owned());
    }
    let tags = Regex::new(r"(?s)<[^>]+>").unwrap();
    let s = tags.replace_all(&s, " ");
    let ents = [
        ("&amp;", "&"),
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&#39;", "'"),
        ("&apos;", "'"),
        ("&nbsp;", " "),
        ("&mdash;", "-"),
        ("&ndash;", "-"),
        ("&hellip;", "..."),
    ];
    let mut out = s.into_owned();
    for (a, b) in ents {
        out = out.replace(a, b);
    }
    let nument = Regex::new(r"&#x?[0-9a-fA-F]+;").unwrap();
    let out = nument.replace_all(&out, " ");
    let ws = Regex::new(r"[ \t\r\f\v]+").unwrap();
    let out = ws.replace_all(&out, " ");
    let nl = Regex::new(r"\n{3,}").unwrap();
    nl.replace_all(&out, "\n\n").trim().to_string()
}

fn decode_ddg_redirect(href: &str) -> String {
    // //duckduckgo.com/l/?uddg=<encoded>&rut=...
    if let Some(pos) = href.find("uddg=") {
        let rest = &href[pos + 5..];
        let enc = rest.split('&').next().unwrap_or(rest);
        return percent_encoding::percent_decode_str(enc).decode_utf8_lossy().into_owned();
    }
    if href.starts_with("//") {
        return format!("https:{href}");
    }
    href.to_string()
}

/// Parse the HTML result pages of DDG (html.duckduckgo.com / lite).
pub fn parse_results(html: &str, limit: usize) -> Vec<Hit> {
    let mut hits: Vec<Hit> = Vec::new();
    let link = Regex::new(r#"(?is)<a[^>]+class="[^"]*result__a[^"]*"[^>]+href="([^"]+)"[^>]*>(.*?)</a>"#).unwrap();
    let snippet = Regex::new(r#"(?is)<a[^>]+class="[^"]*result__snippet[^"]*"[^>]*>(.*?)</a>"#).unwrap();
    let snippets: Vec<String> = snippet
        .captures_iter(html)
        .map(|c| html_to_text(&c[1]))
        .collect();

    for (i, c) in link.captures_iter(html).enumerate() {
        if hits.len() >= limit {
            break;
        }
        let url = decode_ddg_redirect(&c[1]);
        let title = html_to_text(&c[2]);
        if url.is_empty() || title.is_empty() {
            continue;
        }
        hits.push(Hit {
            title,
            url,
            snippet: snippets.get(i).cloned().unwrap_or_default(),
        });
    }

    // lite.duckduckgo.com uses a table layout without result__a classes
    if hits.is_empty() {
        let lite = Regex::new(r#"(?is)<a[^>]+href="(https?://[^"]+)"[^>]*class="result-link"[^>]*>(.*?)</a>"#).unwrap();
        let alt = Regex::new(r#"(?is)<a[^>]+class="result-link"[^>]+href="([^"]+)"[^>]*>(.*?)</a>"#).unwrap();
        for cap in lite.captures_iter(html).chain(alt.captures_iter(html)) {
            if hits.len() >= limit {
                break;
            }
            let url = decode_ddg_redirect(&cap[1]);
            let title = html_to_text(&cap[2]);
            if url.is_empty() || title.is_empty() {
                continue;
            }
            hits.push(Hit { title, url, snippet: String::new() });
        }
    }
    hits
}

pub struct Searcher {
    client: reqwest::Client,
    fetch_pages: usize,
    page_chars: usize,
    /// Base URL of a RustXNG instance (metasearch + extraction, JSON API).
    /// Empty = skip it and go straight to the HTML fallback.
    rustxng: String,
}

impl Searcher {
    pub fn new(fetch_pages: usize, page_chars: usize, rustxng: String) -> Self {
        let client = reqwest::Client::builder()
            .user_agent("Mozilla/5.0 (Linux; Android 14) android-ai/0.1")
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .unwrap_or_default();
        Searcher { client, fetch_pages, page_chars, rustxng }
    }

    /// RustXNG: `GET /search?q=&format=json` and `GET /extract?url=`.
    /// Returns None when the instance is not reachable, so the caller can fall
    /// back without the user seeing an error.
    async fn via_rustxng(&self, query: &str, limit: usize, resp: &mut SearchResponse) -> bool {
        let base = self.rustxng.trim_end_matches('/');
        if base.is_empty() {
            return false;
        }
        let url = format!("{base}/search");
        let r = self
            .client
            .get(&url)
            .query(&[("q", query), ("format", "json"), ("max_results", &limit.to_string())])
            .header("Accept", "application/json")
            .send()
            .await;
        let Ok(r) = r else { return false };
        if !r.status().is_success() {
            return false;
        }
        let Ok(v) = r.json::<serde_json::Value>().await else { return false };
        let Some(items) = v.get("results").and_then(|x| x.as_array()) else { return false };
        for it in items.iter().take(limit) {
            let Some(u) = it.get("url").and_then(|x| x.as_str()) else { continue };
            let title = it.get("title").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let snippet = it
                .get("content")
                .or_else(|| it.get("snippet"))
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            if u.is_empty() {
                continue;
            }
            resp.hits.push(Hit { title, url: u.to_string(), snippet });
        }
        if resp.hits.is_empty() {
            return false;
        }
        resp.source = "rustxng".into();

        // Extraction: one request per page, plain text records -> prompt text.
        let mut in_flight = Vec::new();
        for h in resp.hits.iter().take(self.fetch_pages) {
            let client = self.client.clone();
            let url = format!("{base}/extract");
            let target = h.url.clone();
            let title = h.title.clone();
            in_flight.push(async move {
                let r = client
                    .get(&url)
                    .query(&[("url", target.as_str())])
                    .send()
                    .await
                    .ok()?;
                if !r.status().is_success() {
                    return None;
                }
                let v: serde_json::Value = r.json().await.ok()?;
                let mut text = String::new();
                if let Some(recs) = v.get("records").and_then(|x| x.as_array()) {
                    for rec in recs {
                        if let Some(t) = rec.get("fields").and_then(|f| f.get("text")).and_then(|t| t.as_str()) {
                            if !t.trim().is_empty() {
                                text.push_str(t.trim());
                                text.push('\n');
                            }
                        }
                    }
                }
                Some(Fetched { url: target, title, text, truncated: false })
            });
        }
        let results = futures_util::future::join_all(in_flight).await;
        for f in results.into_iter().flatten() {
            let truncated = f.text.chars().count() > self.page_chars;
            let text: String = f.text.chars().take(self.page_chars).collect();
            if text.len() > 200 {
                resp.fetched.push(Fetched { url: f.url, title: f.title, text, truncated });
            }
        }
        true
    }

    pub async fn search(&self, query: &str, limit: usize) -> SearchResponse {
        let t0 = std::time::Instant::now();
        let mut resp = SearchResponse {
            query: query.to_string(),
            source: "duckduckgo".into(),
            hits: Vec::new(),
            fetched: Vec::new(),
            took_ms: 0,
            error: None,
        };
        if self.via_rustxng(query, limit, &mut resp).await {
            resp.took_ms = t0.elapsed().as_millis() as u64;
            return resp;
        }
        let enc = percent_encoding::utf8_percent_encode(query, percent_encoding::NON_ALPHANUMERIC).to_string();
        let urls = [
            format!("https://html.duckduckgo.com/html/?q={enc}"),
            format!("https://lite.duckduckgo.com/lite/?q={enc}"),
        ];
        let mut last_err = String::new();
        for u in urls {
            match self.client.get(&u).header("Accept-Language", "en,id;q=0.8").send().await {
                Ok(r) if r.status().is_success() => match r.text().await {
                    Ok(body) => {
                        let hits = parse_results(&body, limit);
                        if !hits.is_empty() {
                            resp.hits = hits;
                            break;
                        }
                        last_err = "no results parsed (html changed or blocked)".into();
                    }
                    Err(e) => last_err = format!("read body: {e}"),
                },
                Ok(r) => last_err = format!("http {}", r.status()),
                Err(e) => last_err = format!("request: {e}"),
            }
        }
        if resp.hits.is_empty() {
            resp.error = Some(if last_err.is_empty() { "search returned nothing".into() } else { last_err });
        }

        for h in resp.hits.iter().take(self.fetch_pages) {
            match self.client.get(&h.url).send().await {
                Ok(r) if r.status().is_success() => {
                    if let Ok(body) = r.text().await {
                        let text = html_to_text(&body);
                        let truncated = text.chars().count() > self.page_chars;
                        let text: String = text.chars().take(self.page_chars).collect();
                        if text.len() > 200 {
                            resp.fetched.push(Fetched {
                                url: h.url.clone(),
                                title: h.title.clone(),
                                text,
                                truncated,
                            });
                        }
                    }
                }
                _ => {}
            }
        }
        resp.took_ms = t0.elapsed().as_millis() as u64;
        resp
    }
}

/// Compact text block injected into the prompt.
pub fn render_for_prompt(r: &SearchResponse, budget_chars: usize) -> String {
    let mut s = String::new();
    s.push_str(&format!("### Web search results for: {}\n", r.query));
    if let Some(e) = &r.error {
        s.push_str(&format!("(search failed: {e})\n"));
        return s;
    }
    for (i, h) in r.hits.iter().enumerate() {
        s.push_str(&format!("{}. {} <{}>\n", i + 1, h.title, h.url));
        if !h.snippet.is_empty() {
            s.push_str(&format!("   {}\n", h.snippet));
        }
    }
    for f in &r.fetched {
        let room = budget_chars.saturating_sub(s.chars().count());
        if room < 200 {
            break;
        }
        let body: String = f.text.chars().take(room).collect();
        s.push_str(&format!("\n--- page: {} ({})\n{}\n", f.title, f.url, body));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ddg_parse() {
        let html = r#"<a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com%2Fa&amp;rut=x">Example <b>Title</b></a>
        <a class="result__snippet">Some <b>snippet</b> text</a>"#;
        let hits = parse_results(html, 3);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].url, "https://example.com/a");
        assert_eq!(hits[0].title, "Example Title");
        assert!(hits[0].snippet.contains("snippet"));
    }

    #[test]
    fn text_strip() {
        let t = html_to_text("<html><head><style>x</style></head><body><p>hi &amp; bye</p><script>no()</script></body></html>");
        assert_eq!(t, "hi & bye");
    }
}
