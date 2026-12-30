# android-ai

Local LLM inference on an Android phone, no cloud: a Rust engine (`libandroid_ai.so`)
that loads a GGUF model with llama.cpp and exposes an OpenAI-compatible HTTP
gateway on `127.0.0.1:20128`, plus a native Kotlin/Compose chat UI.

Split architecture:

```
  Kotlin app (Compose)                Rust engine (cdylib)
  ┌──────────────────────┐            ┌────────────────────────────┐
  │ MainActivity.kt      │  HTTP/SSE  │ api.rs  (axum)             │
  │ ChatStore.kt         │───────────▶│ think.rs   local plan      │
  │ ChatClient.kt (okhttp)│  20128    │ ctxmgr.rs  context budget  │
  │ LlmEngineService.kt  │            │ search.rs  RustXNG + DDG   │
  └──────────┬───────────┘            │ engine.rs  llama.cpp FFI   │
             │ JNI (RustBridge)       └────────────────────────────┘
             └───────────────────────────────────────────────────────┘
```

The engine lives inside an official Android **foreground service** so the app
freezer does not suspend inference while the screen is off. No `settings put
global cached_apps_freezer disabled` hack, no `NativeActivity`, no WebView.

## Layout

| Path | What |
|---|---|
| `src/jni_api.rs` | `Java_dev_local_androidai_RustBridge_{startEngine,stopEngine,status}`. Spawns the server on its own thread and returns immediately. |
| `src/api.rs` | axum router: `/health`, `/v1/models`, `/v1/chat/completions` (stream + non-stream), `/v1/completions`, `/v1/think`, `/v1/tools/run`, `/api/state`, `/api/load`, `/api/unload`, `/api/search`; combo + `run_orchestra`. |
| `src/think.rs` | Local thinking: a deterministic plan derived from the user's text (intent, language, constraints, steps, search query). No model involved. |
| `src/orchestra.rs` | Role pipeline over the combo: `plan_stages`, stage prompts (`plan_pairs`, `verify_pairs`, `synth_pairs`), complexity heuristics. |
| `src/ctxmgr.rs` | Context budget + trimming before the prompt is rendered. |
| `src/search.rs` | Web search without an API key: RustXNG (`/search?format=json` + `/extract`) with DuckDuckGo HTML as fallback. |
| `src/engine.rs`, `src/engine_state.rs` | llama.cpp FFI, load/feed/generate, stats, bench. |
| `csrc/ai_engine.c` | C shim over llama.cpp (also compiled into the `.so` on Android). |
| `android/app/src/main/java/dev/local/androidai/` | Kotlin UI: `MainActivity.kt` (Compose), `ChatStore.kt` (state + JSON persistence), `ChatClient.kt` (okhttp SSE), `Markdown.kt`, `ChatBubble.kt`, `Theme.kt`, `LlmEngineService.kt`, `EngineFiles.kt`, `RustBridge.kt`. |
| `build-android.sh` | cargo → `jniLibs/arm64-v8a` → `gradlew assembleDebug` → `adb install`. |

## Build

Prerequisites on this machine (already installed):

- NDK r28 (`ANDROID_HOME=/home/mrksvt/android-sdk`, `ndk/28.2.13676358`)
- JDK 21, Gradle wrapper 8.14
- llama.cpp cross-built for `aarch64-linux-android` in `/tmp/llama-android-arm64/bin`
- RustXNG cross-built in `/tmp/RustXNG/target/aarch64-linux-android/release/rustxng`
- a phone connected over `adb` (arm64, Android 8+)

```bash
cd android-ai
./build-android.sh          # build + install on the connected phone
./build-android.sh build    # stop after the APK is built
```

Environment overrides:

| Variable | Default | Meaning |
|---|---|---|
| `ANDROID_SDK` | `/home/mrksvt/android-sdk` | SDK root |
| `ANDROID_NDK_ROOT` | `$ANDROID_SDK/ndk/28.2.13676358` | NDK |
| `LLAMA_SRC` | `/tmp/llama.cpp` | llama.cpp checkout (headers for the shim) |
| `LLAMA_LIB_DIR` | `/tmp/llama-android-arm64/bin` | cross-built `libllama.so` + `libggml*.so` |
| `RUSTXNG_BIN` | `/tmp/RustXNG/target/aarch64-linux-android/release/rustxng` | search binary |

The APK ships `libandroid_ai.so`, `libllama.so`, `libggml*.so` and `librustxng.so`
(the RustXNG binary renamed to `lib*.so` so Android extracts and chmods it —
same trick Termux uses).

Desktop build (the gateway without the phone):

```bash
env -u CC_aarch64_linux_android -u CXX_aarch64_linux_android \
    -u AR_aarch64_linux_android -u CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER \
    cargo build --release --features desktop
./target/release/android-ai --model /path/to/model.gguf
```

Tests: `cargo test --lib` (41 unit tests: think-block splitting, multi-byte
UTF-8 handling in the stream splitter, context budget, search parsing, API-key
auth, `/api/load` path validation, grammar emission, tool-call parsing and
argument validation, combo planning, orchestra role planning).

## Put a model on the phone

Scoped storage: the app can only read its own external files dir.

```bash
adb push model.gguf /sdcard/Android/data/dev.local.androidai/files/
```

`EngineFiles.findModel()` picks the largest `.gguf` in that directory; if none
is found the server still starts, `/health` reports `loaded:false` and a model
can be loaded with `POST /api/load {"path": "..."}`.

## Using it

Open the app: the service starts, the engine binds `127.0.0.1:20128`, the top
bar shows a green dot + model name. Type in the pill, the circle button sends
(red square = Stop). Chat history persists in `filesDir/chats.json`.

From a PC, forward the port (host 20128 may be taken by another service):

```bash
adb forward tcp:30128 tcp:20128
curl http://127.0.0.1:30128/health
curl -N -X POST http://127.0.0.1:30128/v1/chat/completions \
  -H 'Content-Type: application/json' \
  -d '{"messages":[{"role":"user","content":"hi"}],"stream":true,"max_tokens":256}'
```

Request fields beyond OpenAI's: `think: "local" | "model" | "none"`, `web: true`.

When an API key is set (the Android app always generates one), **every** API
route requires `Authorization: Bearer <key>` — including `/api/load`,
`/api/unload`, `/api/state`, `/api/search` and `/api/logs`. Only the web UI
shell at `/` is public, and it asks for the key. `/api/load` additionally only
accepts a `.gguf` file inside a known model directory, and clamps `ctx` /
`threads` to sane ranges.

### Behaviour worth knowing

- **One generation at a time.** llama.cpp is not re-entrant, so a second
  `/v1/chat/completions` while one is streaming returns `409` with
  `{"error":{"type":"busy"}}` instead of queueing on the engine mutex (which
  used to freeze the whole server, `/health` included). `/health` and
  `/api/state` use `try_lock` and stay responsive during generation.
- **Stop is immediate.** Dropping the SSE response flips a cancel flag that the
  C generator polls before every token *and* between prefill batches, so the
  engine is free again in well under a second even mid-prompt.
- **Local thinking is free.** `think:"local"` builds a plan from the user's
  own words and streams it as `android_ai.think` in the first SSE event; no
  tokens are spent on it. The UI shows it as a collapsible "Thinking" row.
- **Context is managed.** `ctxmgr.rs` reserves room for the answer, trims old
  turns with the model's own tokenizer, and reports `prompt_tokens`,
  `reused_tokens`, `dropped` in the final SSE chunk.
- **A 1.5B reasoning model spends tokens on its scratchpad.** `max_tokens` is
  1024 in the UI so the visible answer is not cut off empty; if the model
  never produces answer text the empty bubble is dropped from history.

## Multi-model orchestration

A phone cannot hold one big model, but it can hold **one small model at a
time** and run several of them in sequence. That is the combo pipeline: unload
the previous model, load the next, hold every intermediate result, synthesise
once. Peak RAM is one model no matter how many take part.

`orchestra` turns that pipeline into roles:

```
   plan    -> short numbered plan + APPROACH line      (cheapest draft model)
   draft   -> one answer per model in the combo        (each draft model)
   verify  -> concrete defects in the drafts           (cheapest draft model)
   synth   -> final answer from plan + drafts + review (combiner)
```

```bash
# full pipeline, 2 models, combiner = last model
curl -sS -H "Authorization: Bearer $KEY" -H 'Content-Type: application/json' \
  http://127.0.0.1:20128/v1/chat/completions -d '{
    "model": "combo",
    "combo": ["model-a.gguf", "model-b.gguf"],
    "combiner": "model-b.gguf",
    "orchestra": true,
    "messages": [{"role":"user","content":"Refactor src/api.rs and src/web.rs so the parser is shared"}]
  }'

# draft + synth only (skip plan/verify), or plain combo
{"model":"combo","orchestra":"lite", ...}
{"model":"combo", ...}
```

`orchestra: true` implies combo (all `.gguf` in the model dir, capped at 3) and
holds every stage: only the `synth` answer is streamed as `content`, the rest
arrives as progress events in `android_ai.combo` (`phase`: `switching`,
`drafting`, `held`, `synth`, plus `index`/`total`). A simple chat turn still
runs a single draft pass - `orchestra::plan_stages` drops `plan`/`verify` when
the request is not complex, so nothing is spent on a greeting.

The final JSON chunk carries `android_ai.combo`:

```json
{
  "mode": "orchestra", "held": true, "lite": false,
  "roles": ["plan", "draft", "draft", "verify", "synth"],
  "plan_chars": 482, "verify_chars": 480,
  "drafts": [{"model": "model-a.gguf", "finish": "length", "answer_chars": 0, ...}],
  "ram_guard": {"mem_available_mb": 7906, "peak_models_loaded": 1, "unloaded_after": false}
}
```

When the model is a reasoning distill (DeepSeek-R1/Qwen), a stage that runs out
of tokens inside `<think>` still contributes: the reasoning text is used as
that stage's artifact, and if the final answer is empty the reasoning becomes
the answer instead of an empty message.

A non-streaming combo/orchestra request gets a deadline proportional to its
pass count (one 50 s budget per pass), because a 5-stage pipeline on a phone
CPU takes minutes while a single chat answer must land inside a proxy's 60 s
header timeout.

## Device notes (moto g57 power, Android 16)

- usable RAM 4137 MB → `n_ctx` 4096, 4 threads (chosen in `jni_api.rs` from
  `/proc/meminfo`).
- measured ~10 t/s decode on a 1.5B Q4_K_M-class model (DeepSeek-R1-Distill
  Qwen 1.5B abliterated IQ4_XS, 979 MB).
- generation continues with the app in the background and the screen off,
  because the engine runs in the foreground service.

## Limits

- arm64 only; the bundled llama.cpp and rustxng are built for `aarch64-linux-android`.
- no GPU offload; CPU only.
- the APK is ~40 MB debug (native libs dominate); release is smaller but needs
  a keystore to install over an existing debug build.
- web search needs network; without RustXNG running the DDG HTML fallback is
  used and may be blocked by the network.
