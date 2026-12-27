//! Web UI: one embedded HTML page, no build step, no CDN.
//!
//! Everything the page needs comes from the local API, so the same page works
//! in the Android WebView and at http://localhost:20128/ on a laptop.

pub const INDEX_HTML: &str = r##"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">
<title>android-ai</title>
<style>
  :root { color-scheme: dark; }
  * { box-sizing: border-box; -webkit-tap-highlight-color: transparent; }
  body { margin:0; font:15px/1.5 ui-sans-serif,system-ui,-apple-system,sans-serif;
         background:#14161a; color:#e6e8ec; }
  header { position:sticky; top:0; z-index:5; display:flex; gap:8px; align-items:center;
           padding:10px 12px; background:#1b1e24; border-bottom:1px solid #2a2f38; }
  header h1 { font-size:15px; margin:0; font-weight:600; letter-spacing:.02em; }
  .chip { font-size:11px; padding:2px 8px; border-radius:99px; background:#232833; color:#9aa4b2; }
  .chip.ok { background:#17351f; color:#6ee7a0; }
  .chip.busy { background:#3a2d12; color:#fbbf24; }
  #log { flex:1; overflow-y:auto; padding:12px; display:flex; flex-direction:column; gap:10px;
         height:calc(100dvh - 106px); }
  .msg { max-width:92%; padding:9px 12px; border-radius:12px; white-space:pre-wrap;
         overflow-wrap:anywhere; }
  .msg.user { align-self:flex-end; background:#2b3a55; }
  .msg.assistant { align-self:flex-start; background:#1f232b; }
  .msg .role { font-size:10px; text-transform:uppercase; letter-spacing:.08em;
               color:#7c8798; margin-bottom:3px; }
  .think { border-left:2px solid #3a4250; padding-left:8px; margin-bottom:8px;
           color:#8b96a6; font-size:13px; white-space:pre-wrap; }
  .think summary { cursor:pointer; font-size:11px; color:#6b7686; }
  .meta { font-size:10px; color:#6b7686; margin-top:4px; }
  form { display:flex; gap:8px; padding:10px 12px; border-top:1px solid #2a2f38;
         background:#1b1e24; }
  textarea { flex:1; resize:none; height:38px; max-height:140px; padding:9px 10px;
             border-radius:10px; border:1px solid #2f3540; background:#12141a; color:#e6e8ec;
             font:inherit; }
  button { border:0; border-radius:10px; padding:0 16px; font:inherit; font-weight:600;
           background:#3b82f6; color:#fff; }
  button:disabled { background:#2c3441; color:#6b7686; }
  .row { display:flex; gap:8px; padding:8px 12px; font-size:12px; color:#9aa4b2;
         align-items:center; flex-wrap:wrap; border-bottom:1px solid #2a2f38; }
  .row input, .row select { background:#12141a; color:#e6e8ec; border:1px solid #2f3540;
         border-radius:8px; padding:4px 6px; font:inherit; font-size:12px; }
  .row input[type=number] { width:58px; }
  a { color:#7aa2f7; }
</style>
</head>
<body>
<header>
  <h1>android-ai</h1>
  <span class="chip" id="model">…</span>
  <span class="chip" id="status">memuat</span>
</header>
<div class="row">
  <label><input type="checkbox" id="think" checked> think</label>
  <label><input type="checkbox" id="search"> web</label>
  <label>ctx <input type="number" id="maxout" value="512" step="64"></label>
  <select id="mode">
    <option value="local">thinking: local</option>
    <option value="model">thinking: model (&lt;think&gt;)</option>
    <option value="none">thinking: off</option>
  </select>
  <span id="tok"></span>
</div>
<div id="log"></div>
<form id="f">
  <textarea id="q" placeholder="tanya apa saja…"></textarea>
  <button id="send">Kirim</button>
</form>
<script>
const $ = s => document.querySelector(s);
const log = $('#log');
let history = [];
let busy = false;

function el(tag, cls, text) {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text) e.textContent = text;
  return e;
}

function addMsg(role, text) {
  const m = el('div', 'msg ' + role);
  m.appendChild(el('div', 'role', role));
  const body = el('div', 'body', text || '');
  m.appendChild(body);
  log.appendChild(m);
  log.scrollTop = log.scrollHeight;
  return body;
}

async function boot() {
  try {
    const r = await fetch('/api/state');
    const s = await r.json();
    $('#model').textContent = s.model_id || 'no model';
    $('#status').textContent = s.loaded ? 'siap' : 'belum dimuat';
    $('#status').className = 'chip ' + (s.loaded ? 'ok' : '');
    if (s.model_id) { history.push({role:'system', content:''}); history = []; }
  } catch (e) {
    $('#status').textContent = 'error';
  }
}

function setBusy(b) {
  busy = b;
  $('#send').disabled = b;
  $('#status').textContent = b ? 'berpikir…' : 'siap';
  $('#status').className = 'chip ' + (b ? 'busy' : 'ok');
}

$('#q').addEventListener('keydown', e => {
  if (e.key === 'Enter' && !e.shiftKey && !busy) { e.preventDefault(); $('#f').requestSubmit(); }
});
$('#f').addEventListener('submit', async e => {
  e.preventDefault();
  const text = $('#q').value.trim();
  if (!text || busy) return;
  $('#q').value = '';
  addMsg('user', text);
  history.push({role:'user', content:text});

  const body = addMsg('assistant', '');
  let thinkBox = null;
  let thinkText = '';
  const meta = el('div', 'meta', '');
  body.parentElement.appendChild(meta);

  setBusy(true);
  try {
    const mode = $('#mode').value;
    const payload = {
      messages: history,
      stream: true,
      max_tokens: parseInt($('#maxout').value) || 512,
      think: $('#think').checked ? mode : 'none',
      web: $('#search').checked,
    };
    const t0 = performance.now();
    const res = await fetch('/v1/chat/completions', {
      method: 'POST',
      headers: {'content-type':'application/json'},
      body: JSON.stringify(payload),
    });
    if (!res.ok) throw new Error('http ' + res.status + ': ' + await res.text());
    const reader = res.body.getReader();
    const dec = new TextDecoder();
    let buf = '';
    let answer = '';
    let stats = null;
    for (;;) {
      const {done, value} = await reader.read();
      if (done) break;
      buf += dec.decode(value, {stream:true});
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
          const d = j.choices?.[0]?.delta || {};
          if (d.reasoning_content) {
            if (!thinkBox) {
              const det = el('details', 'think');
              det.open = true;
              det.appendChild(el('summary', '', 'thinking (lokal)'));
              thinkBox = el('div', '', '');
              det.appendChild(thinkBox);
              body.parentElement.insertBefore(det, body);
            }
            thinkText += d.reasoning_content;
            thinkBox.textContent = thinkText;
          }
          if (d.content) {
            answer += d.content;
            body.textContent = answer;
            log.scrollTop = log.scrollHeight;
          }
          if (j.android_ai) stats = j.android_ai;
        }
      }
    }
    if (thinkBox) thinkBox.parentElement.open = false;
    history.push({role:'assistant', content: answer});
    if (stats) {
      meta.textContent = `${stats.tokens || '?'} tok · ${((performance.now()-t0)/1000).toFixed(1)}s · ctx ${stats.n_past || '?'}/${stats.n_ctx || '?'}`;
    }
    $('#tok').textContent = stats ? `${stats.tokens} tok` : '';
  } catch (err) {
    body.textContent = (body.textContent ? body.textContent + '\n' : '') + '⚠ ' + err.message;
  } finally {
    setBusy(false);
  }
});

boot();
</script>
</body>
</html>
"##;
