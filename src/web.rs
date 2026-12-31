//! Web UI: one embedded HTML page, no build step, no CDN.
//!
//! Everything the page needs comes from the local API, so the same page works
//! in the Android WebView and at http://localhost:20128/ on a laptop.
//!
//! The look follows a calm, paper-warm chat style: the user's messages are
//! soft bubbles on the right, the model's answers are plain text on the
//! background, and the composer is one rounded card pinned to the bottom.
//! Settings (thinking mode, web search, API key) live behind a gear button
//! so the first screen stays clean.

pub const INDEX_HTML: &str = r##"<!doctype html>
<html lang="id">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">
<title>DroidAI</title>
<style>
  :root {
    color-scheme: light dark;
    --bg: #faf9f5;
    --surface: #ffffff;
    --surface-2: #f0eee6;
    --border: #e3e0d5;
    --text: #1f1e1d;
    --muted: #6b6963;
    --faint: #9c9a92;
    --accent: #d97757;
    --accent-hover: #c4633f;
    --user-bubble: #f0eee6;
    --ok: #3d8b5f;
    --warn: #b7791f;
    --code-bg: #f4f2ea;
    --shadow: 0 1px 2px rgba(60,50,30,.06), 0 8px 28px rgba(60,50,30,.08);
    --serif: "Iowan Old Style", "Palatino Linotype", Palatino, Georgia, serif;
    --sans: ui-sans-serif, system-ui, -apple-system, "Segoe UI", Roboto, sans-serif;
    --mono: ui-monospace, "SF Mono", Menlo, Consolas, monospace;
  }
  @media (prefers-color-scheme: dark) {
    :root {
      --bg: #262624;
      --surface: #30302e;
      --surface-2: #3a3a37;
      --border: #45443f;
      --text: #f0efe9;
      --muted: #b8b6ad;
      --faint: #8a887f;
      --user-bubble: #3a3a37;
      --code-bg: #1e1e1c;
      --shadow: 0 1px 2px rgba(0,0,0,.25), 0 8px 28px rgba(0,0,0,.35);
    }
  }
  * { box-sizing: border-box; -webkit-tap-highlight-color: transparent; }
  html, body { height: 100%; }
  body {
    margin: 0; background: var(--bg); color: var(--text);
    font: 16px/1.65 var(--sans);
    display: flex; flex-direction: column;
  }

  /* ── header ─────────────────────────────────────────────── */
  header {
    display: flex; align-items: center; gap: 10px;
    padding: 12px 16px; max-width: 820px; width: 100%; margin: 0 auto;
  }
  .logo { color: var(--accent); display: grid; place-items: center; }
  header .name { font-family: var(--serif); font-size: 19px; font-weight: 600; letter-spacing: .01em; }
  .status { display: flex; align-items: center; gap: 6px; color: var(--muted); font-size: 13px; min-width: 0; }
  .dot { width: 8px; height: 8px; border-radius: 50%; background: var(--faint); flex: none; }
  .dot.ok { background: var(--ok); }
  .dot.busy { background: var(--warn); animation: pulse 1.1s ease-in-out infinite; }
  @keyframes pulse { 50% { opacity: .35; } }
  #model { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .spacer { flex: 1; }
  .icon-btn {
    border: 1px solid transparent; background: transparent; color: var(--muted);
    width: 38px; height: 38px; border-radius: 12px; cursor: pointer;
    display: grid; place-items: center; font: inherit;
  }
  .icon-btn:hover { background: var(--surface-2); color: var(--text); }
  .icon-btn.active { background: var(--surface-2); color: var(--accent); border-color: var(--border); }

  /* ── settings panel ─────────────────────────────────────── */
  #settings {
    max-width: 820px; width: calc(100% - 32px); margin: 0 auto 4px;
    background: var(--surface); border: 1px solid var(--border);
    border-radius: 18px; padding: 14px 16px; box-shadow: var(--shadow);
    display: none; font-size: 14px;
  }
  #settings.open { display: block; }
  #settings .grid { display: flex; flex-wrap: wrap; gap: 10px 22px; align-items: center; }
  #settings label { display: flex; align-items: center; gap: 7px; color: var(--muted); }
  #settings input[type="number"] { width: 74px; }
  #settings input, #settings select {
    background: var(--bg); color: var(--text); border: 1px solid var(--border);
    border-radius: 9px; padding: 6px 9px; font: inherit; font-size: 14px;
  }
  #settings input:focus, #settings select:focus { outline: 2px solid var(--accent); outline-offset: 0; border-color: transparent; }
  #settings .hint { color: var(--faint); font-size: 12.5px; margin-top: 10px; }

  /* ── conversation ───────────────────────────────────────── */
  #scroll { flex: 1; overflow-y: auto; }
  #log {
    max-width: 760px; margin: 0 auto; padding: 12px 20px 28px;
    display: flex; flex-direction: column; gap: 26px;
  }
  #empty { text-align: center; padding: 12vh 8px 0; }
  #empty .mark { color: var(--accent); margin-bottom: 14px; }
  #empty h1 {
    font-family: var(--serif); font-weight: 500; font-size: clamp(28px, 6vw, 40px);
    line-height: 1.2; margin: 0 0 10px;
  }
  #empty p { color: var(--muted); margin: 0 0 26px; }
  .chips { display: flex; flex-wrap: wrap; gap: 9px; justify-content: center; }
  .chip {
    border: 1px solid var(--border); background: var(--surface); color: var(--text);
    border-radius: 999px; padding: 9px 16px; font: inherit; font-size: 14.5px; cursor: pointer;
  }
  .chip:hover { border-color: var(--accent); color: var(--accent-hover); }

  .msg.user { align-self: flex-end; max-width: 82%; }
  .msg.user .body {
    background: var(--user-bubble); border-radius: 20px; border-bottom-right-radius: 6px;
    padding: 10px 16px; white-space: pre-wrap; overflow-wrap: anywhere;
  }
  .msg.assistant { align-self: stretch; display: flex; gap: 12px; }
  .msg.assistant .avatar { color: var(--accent); flex: none; padding-top: 3px; }
  .msg.assistant .content { min-width: 0; flex: 1; }
  .msg.assistant .body { overflow-wrap: anywhere; }
  .msg.assistant .body > :first-child { margin-top: 0; }
  .msg.assistant .body > :last-child { margin-bottom: 0; }
  .body p { margin: 0 0 12px; }
  .body h1, .body h2, .body h3 { font-family: var(--serif); line-height: 1.3; margin: 20px 0 8px; }
  .body h1 { font-size: 24px; } .body h2 { font-size: 20px; } .body h3 { font-size: 17px; }
  .body ul, .body ol { margin: 0 0 12px; padding-left: 24px; }
  .body li { margin: 4px 0; }
  .body code {
    font-family: var(--mono); font-size: .88em; background: var(--code-bg);
    border: 1px solid var(--border); border-radius: 6px; padding: 1px 5px;
  }
  .body pre {
    background: var(--code-bg); border: 1px solid var(--border); border-radius: 14px;
    padding: 14px 16px; overflow-x: auto; margin: 0 0 12px;
  }
  .body pre code { background: none; border: 0; padding: 0; font-size: 13.5px; line-height: 1.55; }
  .body a { color: var(--accent-hover); }
  .body blockquote {
    margin: 0 0 12px; padding-left: 14px; border-left: 3px solid var(--border); color: var(--muted);
  }
  .think { margin-bottom: 10px; color: var(--muted); font-size: 14px; }
  .think summary { cursor: pointer; color: var(--faint); font-size: 13px; list-style: none; }
  .think summary::-webkit-details-marker { display: none; }
  .think summary::before { content: "› "; }
  .think[open ] summary::before { content: "⌄ "; }
  .think .think-body {
    white-space: pre-wrap; border-left: 2px solid var(--border);
    padding: 4px 0 4px 14px; margin-top: 6px;
  }
  .meta { display: flex; align-items: center; gap: 12px; margin-top: 8px; color: var(--faint); font-size: 12.5px; }
  .meta button {
    border: 0; background: none; color: var(--faint); cursor: pointer; font: inherit;
    font-size: 12.5px; padding: 2px 0; display: none;
  }
  .meta button:hover { color: var(--accent-hover); }
  .msg.assistant.done .meta button { display: inline; }
  .typing { display: inline-flex; gap: 5px; padding: 8px 0; }
  .typing span {
    width: 7px; height: 7px; border-radius: 50%; background: var(--faint);
    animation: blink 1.2s infinite;
  }
  .typing span:nth-child(2) { animation-delay: .18s; }
  .typing span:nth-child(3) { animation-delay: .36s; }
  @keyframes blink { 0%, 70%, 100% { opacity: .25; } 35% { opacity: 1; } }
  .error { color: #c0392b; }

  /* ── composer ───────────────────────────────────────────── */
  #composer-wrap { padding: 8px 16px calc(14px + env(safe-area-inset-bottom)); }
  #composer {
    max-width: 760px; margin: 0 auto; background: var(--surface);
    border: 1px solid var(--border); border-radius: 26px; box-shadow: var(--shadow);
    padding: 10px 10px 8px 18px; display: flex; align-items: flex-end; gap: 10px;
  }
  #composer:focus-within { border-color: var(--accent); }
  #q {
    flex: 1; border: 0; outline: 0; resize: none; background: transparent; color: var(--text);
    font: inherit; line-height: 1.5; max-height: 180px; padding: 7px 0;
  }
  #q::placeholder { color: var(--faint); }
  .send-btn {
    flex: none; width: 40px; height: 40px; border-radius: 50%; border: 0; cursor: pointer;
    background: var(--accent); color: #fff; display: grid; place-items: center;
  }
  .send-btn:hover { background: var(--accent-hover); }
  .send-btn:disabled { background: var(--surface-2); color: var(--faint); cursor: default; }
  #stop { background: var(--text); color: var(--bg); display: none; }
  .foot {
    max-width: 760px; margin: 9px auto 0; text-align: center;
    color: var(--faint); font-size: 12px;
  }
</style>
</head>
<body>
<header>
  <span class="logo" aria-hidden="true">
    <svg width="26" height="26" viewBox="0 0 24 24" fill="currentColor"><path d="M12 0l1.8 7.1L21 4l-4.9 5.6L24 12l-7.9 2.4L21 20l-7.2-3.1L12 24l-1.8-7.1L3 20l4.9-5.6L0 12l7.9-2.4L3 4l7.2 3.1z"/></svg>
  </span>
  <span class="name">DroidAI</span>
  <span class="status"><span class="dot" id="dot"></span><span id="model">memuat…</span></span>
  <span class="spacer"></span>
  <button class="icon-btn" id="gear" title="Pengaturan" aria-label="Pengaturan">
    <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><circle cx="12" cy="12" r="3.2"/><path d="M19.4 15a1.7 1.7 0 0 0 .34 1.87l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06A1.7 1.7 0 0 0 15 19.4a1.7 1.7 0 0 0-1 1.55V21a2 2 0 1 1-4 0v-.09A1.7 1.7 0 0 0 9 19.4a1.7 1.7 0 0 0-1.87.34l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06A1.7 1.7 0 0 0 4.6 15a1.7 1.7 0 0 0-1.55-1H3a2 2 0 1 1 0-4h.09A1.7 1.7 0 0 0 4.6 9a1.7 1.7 0 0 0-.34-1.87l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06A1.7 1.7 0 0 0 9 4.6a1.7 1.7 0 0 0 1-1.55V3a2 2 0 1 1 4 0v.09a1.7 1.7 0 0 0 1 1.51 1.7 1.7 0 0 0 1.87-.34l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06A1.7 1.7 0 0 0 19.4 9c.23.6.86 1 1.51 1H21a2 2 0 1 1 0 4h-.09a1.7 1.7 0 0 0-1.51 1z"/></svg>
  </button>
</header>

<section id="settings">
  <div class="grid">
    <label><input type="checkbox" id="think" checked> Berpikir dulu</label>
    <label>Mode
      <select id="mode">
        <option value="local">lokal (gratis)</option>
        <option value="model">model</option>
        <option value="none">mati</option>
      </select>
    </label>
    <label><input type="checkbox" id="search"> Cari di web</label>
    <label>Maks token <input type="number" id="maxout" value="1024" step="64" min="64"></label>
    <label>API key <input type="password" id="apikey" placeholder="sk-local-…" autocomplete="off" style="width:170px"></label>
  </div>
  <div class="hint">API key ada di aplikasi DroidAI, menu Settings → Local API Server. Key hanya disimpan selama tab ini terbuka.</div>
</section>

<div id="scroll">
  <main id="log">
    <div id="empty">
      <div class="mark">
        <svg width="44" height="44" viewBox="0 0 24 24" fill="currentColor"><path d="M12 0l1.8 7.1L21 4l-4.9 5.6L24 12l-7.9 2.4L21 20l-7.2-3.1L12 24l-1.8-7.1L3 20l4.9-5.6L0 12l7.9-2.4L3 4l7.2 3.1z"/></svg>
      </div>
      <h1>Mau tanya apa hari ini?</h1>
      <p>Model berjalan sepenuhnya di HP ini. Tidak ada yang dikirim ke cloud.</p>
      <div class="chips">
        <button class="chip" type="button">Jelaskan fotosintesis dengan sederhana</button>
        <button class="chip" type="button">Buatkan pantun tentang kopi</button>
        <button class="chip" type="button">Apa beda RAM dan ROM?</button>
        <button class="chip" type="button">Tulis fungsi Python untuk Fibonacci</button>
      </div>
    </div>
  </main>
</div>

<div id="composer-wrap">
  <form id="composer">
    <textarea id="q" rows="1" placeholder="Tanya apa saja…" autocomplete="off"></textarea>
    <button class="send-btn" id="stop" type="button" title="Berhenti" aria-label="Berhenti">
      <svg width="15" height="15" viewBox="0 0 24 24" fill="currentColor"><rect x="5" y="5" width="14" height="14" rx="3"/></svg>
    </button>
    <button class="send-btn" id="send" type="submit" title="Kirim" aria-label="Kirim">
      <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><path d="M12 19V5M5 12l7-7 7 7"/></svg>
    </button>
  </form>
  <div class="foot">DroidAI bisa saja keliru. Periksa hal penting sebelum dipakai.</div>
</div>

<script>
const $ = s => document.querySelector(s);
const log = $('#log');
const scrollBox = $('#scroll');
let history = [];
let busy = false;
let abortCtl = null;

/* The gateway requires the API key on every API route when one is set
   (the Android app always generates one). Keep it for this tab only. */
const keyInput = $('#apikey');
keyInput.value = sessionStorage.getItem('android_ai_key') || '';
keyInput.addEventListener('change', () => {
  sessionStorage.setItem('android_ai_key', keyInput.value.trim());
  boot();
});
function authHeaders(extra) {
  const h = Object.assign({}, extra || {});
  const k = keyInput.value.trim();
  if (k) h['Authorization'] = 'Bearer ' + k;
  return h;
}

$('#gear').addEventListener('click', () => {
  const open = $('#settings').classList.toggle('open');
  $('#gear').classList.toggle('active', open);
});

function setStatus(text, cls) {
  $('#model').textContent = text;
  $('#dot').className = 'dot' + (cls ? ' ' + cls : '');
}

async function boot() {
  try {
    const r = await fetch('/api/state', {headers: authHeaders()});
    if (r.status === 401) { setStatus('isi API key di pengaturan', 'busy'); return; }
    const s = await r.json();
    const name = (s.model_id && s.model_id !== 'local') ? s.model_id
      : (s.model_path ? String(s.model_path).split('/').pop() : 'belum ada model');
    setStatus(s.loaded ? name : name + ' · belum dimuat', s.loaded ? 'ok' : '');
  } catch (e) {
    setStatus('engine tidak terjangkau', '');
  }
}

/* ── tiny safe markdown ─────────────────────────────────── */
function esc(s) {
  return s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
}
function inline(s) {
  return esc(s)
    .replace(/`([^`]+)`/g, '<code>$1</code>')
    .replace(/\*\*([^*]+)\*\*/g, '<strong>$1</strong>')
    .replace(/(^|[^*])\*([^*\n]+)\*/g, '$1<em>$2</em>')
    .replace(/\[([^\]]+)\]\((https?:[^)\s]+)\)/g, '<a href="$2" target="_blank" rel="noopener">$1</a>');
}
function renderMarkdown(src) {
  const parts = src.split('```');
  let html = '';
  for (let i = 0; i < parts.length; i++) {
    if (i % 2 === 1) {
      // Odd segments are code; drop the optional language tag on line one.
      const code = parts[i].replace(/^\w*\n/, '');
      html += '<pre><code>' + esc(code.replace(/\n$/, '')) + '</code></pre>';
      continue;
    }
    const lines = parts[i].split('\n');
    let list = null, para = [];
    const flushPara = () => { if (para.length) { html += '<p>' + inline(para.join('\n')).replace(/\n/g, '<br>') + '</p>'; para = []; } };
    const flushList = () => { if (list) { html += '</' + list + '>'; list = null; } };
    for (const line of lines) {
      const h = line.match(/^(#{1,3})\s+(.*)/);
      const ul = line.match(/^\s*[-*]\s+(.*)/);
      const ol = line.match(/^\s*\d+[.)]\s+(.*)/);
      const bq = line.match(/^>\s?(.*)/);
      if (h) { flushPara(); flushList(); html += '<h' + h[1].length + '>' + inline(h[2]) + '</h' + h[1].length + '>'; }
      else if (ul || ol) {
        flushPara();
        const kind = ul ? 'ul' : 'ol';
        if (list !== kind) { flushList(); html += '<' + kind + '>'; list = kind; }
        html += '<li>' + inline((ul || ol)[1]) + '</li>';
      }
      else if (bq) { flushPara(); flushList(); html += '<blockquote>' + inline(bq[1]) + '</blockquote>'; }
      else if (line.trim() === '') { flushPara(); flushList(); }
      else { flushList(); para.push(line); }
    }
    flushPara(); flushList();
  }
  return html;
}

/* ── message DOM ────────────────────────────────────────── */
const STAR = '<svg width="20" height="20" viewBox="0 0 24 24" fill="currentColor"><path d="M12 0l1.8 7.1L21 4l-4.9 5.6L24 12l-7.9 2.4L21 20l-7.2-3.1L12 24l-1.8-7.1L3 20l4.9-5.6L0 12l7.9-2.4L3 4l7.2 3.1z"/></svg>';
function scrollDown() { scrollBox.scrollTop = scrollBox.scrollHeight; }
function hideEmpty() { const e = $('#empty'); if (e) e.remove(); }

function addUser(text) {
  hideEmpty();
  const wrap = document.createElement('div');
  wrap.className = 'msg user';
  const body = document.createElement('div');
  body.className = 'body';
  body.textContent = text;
  wrap.appendChild(body);
  log.appendChild(wrap);
  scrollDown();
}

function addAssistant() {
  hideEmpty();
  const wrap = document.createElement('div');
  wrap.className = 'msg assistant';
  wrap.innerHTML = '<div class="avatar">' + STAR + '</div>' +
    '<div class="content">' +
      '<details class="think" style="display:none"><summary>Berpikir</summary><div class="think-body"></div></details>' +
      '<div class="body"><span class="typing"><span></span><span></span><span></span></span></div>' +
      '<div class="meta"><span class="meta-text"></span><button type="button" class="copy">Salin</button></div>' +
    '</div>';
  log.appendChild(wrap);
  scrollDown();
  const body = wrap.querySelector('.body');
  const think = wrap.querySelector('.think');
  const thinkBody = wrap.querySelector('.think-body');
  const metaText = wrap.querySelector('.meta-text');
  let answer = '', reasoning = '';
  wrap.querySelector('.copy').addEventListener('click', ev => {
    navigator.clipboard && navigator.clipboard.writeText(answer);
    ev.target.textContent = 'Tersalin';
    setTimeout(() => ev.target.textContent = 'Salin', 1400);
  });
  return {
    pushReasoning(t) {
      reasoning += t;
      think.style.display = '';
      think.open = true;
      thinkBody.textContent = reasoning;
      scrollDown();
    },
    pushContent(t) {
      answer += t;
      body.innerHTML = renderMarkdown(answer);
      scrollDown();
    },
    finish(meta) {
      think.open = false;
      if (!answer) body.innerHTML = '<p class="error">Model tidak menghasilkan jawaban. Coba lagi, atau naikkan maks token di pengaturan.</p>';
      else body.innerHTML = renderMarkdown(answer);
      metaText.textContent = meta || '';
      wrap.classList.add('done');
      scrollDown();
      return answer;
    },
    fail(message) {
      body.innerHTML = '<p class="error"></p>';
      body.firstChild.textContent = message;
      wrap.classList.add('done');
      scrollDown();
    },
  };
}

/* ── composer ───────────────────────────────────────────── */
const q = $('#q');
function autoGrow() {
  q.style.height = 'auto';
  q.style.height = Math.min(q.scrollHeight, 180) + 'px';
}
q.addEventListener('input', autoGrow);
q.addEventListener('keydown', e => {
  if (e.key === 'Enter' && !e.shiftKey && !busy) { e.preventDefault(); $('#composer').requestSubmit(); }
});
document.querySelectorAll('.chip').forEach(chip => {
  chip.addEventListener('click', () => {
    q.value = chip.textContent.trim();
    autoGrow();
    $('#composer').requestSubmit();
  });
});
$('#stop').addEventListener('click', () => { if (abortCtl) abortCtl.abort(); });

function setBusy(b) {
  busy = b;
  $('#send').style.display = b ? 'none' : '';
  $('#stop').style.display = b ? 'grid' : 'none';
}

$('#composer').addEventListener('submit', async e => {
  e.preventDefault();
  const text = q.value.trim();
  if (!text || busy) return;
  q.value = '';
  autoGrow();
  addUser(text);
  history.push({role: 'user', content: text});
  const view = addAssistant();
  setBusy(true);
  abortCtl = new AbortController();
  const t0 = performance.now();
  let stats = null;
  try {
    const payload = {
      messages: history,
      stream: true,
      max_tokens: parseInt($('#maxout').value) || 1024,
      think: $('#think').checked ? $('#mode').value : 'none',
      web: $('#search').checked,
    };
    const res = await fetch('/v1/chat/completions', {
      method: 'POST',
      headers: authHeaders({'content-type': 'application/json'}),
      body: JSON.stringify(payload),
      signal: abortCtl.signal,
    });
    if (res.status === 401) throw new Error('API key salah atau belum diisi. Buka pengaturan (ikon gir) lalu isi API key dari aplikasi DroidAI.');
    if (!res.ok) throw new Error('HTTP ' + res.status + ': ' + (await res.text()).slice(0, 300));
    const reader = res.body.getReader();
    const dec = new TextDecoder();
    let buf = '';
    for (;;) {
      const {done, value} = await reader.read();
      if (done) break;
      buf += dec.decode(value, {stream: true});
      let idx;
      while ((idx = buf.indexOf('\n\n')) >= 0) {
        const chunk = buf.slice(0, idx);
        buf = buf.slice(idx + 2);
        for (const line of chunk.split('\n')) {
          if (!line.startsWith('data: ')) continue;
          const data = line.slice(6);
          if (data === '[DONE]') continue;
          let j;
          try { j = JSON.parse(data); } catch { continue; }
          if (j.error) throw new Error(j.error.message || JSON.stringify(j.error));
          const d = (j.choices && j.choices[0] && j.choices[0].delta) || {};
          if (d.reasoning_content) view.pushReasoning(d.reasoning_content);
          if (d.content) view.pushContent(d.content);
          if (j.android_ai) stats = j.android_ai;
        }
      }
    }
    const secs = ((performance.now() - t0) / 1000).toFixed(1);
    const meta = stats && stats.tokens
      ? stats.tokens + ' token · ' + secs + ' detik'
      : secs + ' detik';
    const answer = view.finish(meta);
    if (answer) history.push({role: 'assistant', content: answer});
  } catch (err) {
    if (err.name === 'AbortError') {
      const answer = view.finish('dihentikan');
      if (answer) history.push({role: 'assistant', content: answer});
    } else {
      view.fail(err.message || String(err));
      history.pop();
    }
  } finally {
    setBusy(false);
    abortCtl = null;
    q.focus();
  }
});

boot();
</script>
</body>
</html>
"##;
