// Thin C shim over llama.cpp (commit 9835ebd, "1.2.0-dev").
//
// Rust never touches llama.cpp structs: their layout changes between commits,
// and passing them by value across FFI would silently corrupt memory. Everything
// here is plain pointers, char*, and a callback.
//
// API note (2026-12): llama_batch_get_one / llama_decode / llama_batch_init are
// deprecated in favour of llama_batch_ext_init + llama_process. The shim uses
// the new API so it does not rot.
#include "llama.h"

#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct ai_engine {
    struct llama_model *model;
    struct llama_context *ctx;
    const struct llama_vocab *vocab;
    struct llama_sampler *smpl;
    int n_ctx;
    int n_batch;
    int n_threads;
    int n_past;
    int32_t n_vocab;
    int64_t load_ms;
    char err[512];
} ai_engine;

static void set_err(ai_engine *e, const char *msg) {
    if (!e) return;
    snprintf(e->err, sizeof(e->err), "%s", msg ? msg : "unknown error");
}

const char *ai_engine_error(ai_engine *e) { return e ? e->err : "null engine"; }
int ai_engine_ctx(ai_engine *e) { return e ? e->n_ctx : 0; }
int ai_engine_past(ai_engine *e) { return e ? e->n_past : 0; }
int ai_engine_vocab(ai_engine *e) { return e ? (int)e->n_vocab : 0; }
int64_t ai_engine_load_ms(ai_engine *e) { return e ? e->load_ms : -1; }

ai_engine *ai_engine_new(const char *path, int n_ctx, int n_batch, int n_threads) {
    ai_engine *e = (ai_engine *)calloc(1, sizeof(ai_engine));
    if (!e) return NULL;
    e->n_ctx = n_ctx > 0 ? n_ctx : 4096;
    e->n_batch = n_batch > 0 ? n_batch : 64;
    e->n_threads = n_threads > 0 ? n_threads : 4;

    int64_t t0 = llama_time_us();
    struct llama_model_params mp = llama_model_default_params();
    // mmap costs RAM on Android (page cache, no readahead control); TUNING.md
    // prefers explicit reads on device. AI_ENGINE_MMAP=0 disables it.
    const char *mmap_env = getenv("AI_ENGINE_MMAP");
    bool want_mmap = mmap_env ? (strcmp(mmap_env, "0") != 0) : true;
    mp.load_mode = want_mmap ? LLAMA_LOAD_MODE_MMAP : LLAMA_LOAD_MODE_NONE;
    mp.n_gpu_layers = 0;

    e->model = llama_model_load_from_file(path, mp);
    if (!e->model) {
        set_err(e, "llama_model_load_from_file failed (path/format/OOM?)");
        return e;
    }
    e->vocab = llama_model_get_vocab(e->model);
    e->n_vocab = llama_vocab_n_tokens(e->vocab);

    struct llama_context_params cp = llama_context_default_params();
    cp.n_ctx = (uint32_t)e->n_ctx;
    cp.n_batch = (uint32_t)e->n_batch;
    cp.n_ubatch = (uint32_t)(e->n_batch < 128 ? e->n_batch : 128);
    cp.n_threads = e->n_threads;
    cp.n_threads_batch = e->n_threads;
    cp.no_perf = true;

    e->ctx = llama_init_from_model(e->model, cp);
    if (!e->ctx) {
        set_err(e, "llama_init_from_model failed (context RAM?)");
        return e;
    }
    e->n_ctx = (int)llama_n_ctx(e->ctx);
    e->load_ms = (llama_time_us() - t0) / 1000;
    return e;
}

void ai_engine_free(ai_engine *e) {
    if (!e) return;
    if (e->smpl) llama_sampler_free(e->smpl);
    if (e->ctx) llama_free(e->ctx);
    if (e->model) llama_model_free(e->model);
    free(e);
}

void ai_engine_reset(ai_engine *e) {
    if (!e) return;
    e->n_past = 0;
    if (e->ctx) llama_memory_clear(llama_get_memory(e->ctx), true);
}

static int decode_tokens_cancellable(ai_engine *e, llama_token *toks, int n, int *cancel);

static int decode_tokens(ai_engine *e, llama_token *toks, int n) {
    return decode_tokens_cancellable(e, toks, n, NULL);
}

// `cancel` may be NULL; when it points at a non-zero int the prefill stops
// between batches, so a Stop pressed while a long prompt is still being
// processed takes effect immediately instead of after the whole prompt.
static int decode_tokens_cancellable(ai_engine *e, llama_token *toks, int n, int *cancel) {
    int off = 0;
    while (off < n) {
        if (cancel && atomic_load((_Atomic int *)cancel)) return -2;
        int chunk = n - off;
        if (chunk > e->n_batch) chunk = e->n_batch;
        struct llama_batch_ext *b = llama_batch_ext_init(e->ctx);
        if (!b) {
            set_err(e, "llama_batch_ext_init failed");
            return -1;
        }
        for (int i = 0; i < chunk; i++) {
            if (llama_batch_ext_add_token(b, 0, toks[off + i]) < 0) {
                llama_batch_ext_free(b);
                set_err(e, "llama_batch_ext_add_token failed");
                return -1;
            }
            // batch_ext does NOT track positions automatically (the old
            // llama_batch_get_one did). Omitting this fails with
            // "tokens ... have inconsistent sequence positions".
            llama_pos p = (llama_pos)(e->n_past + i);
            if (!llama_batch_ext_set_pos(b, i, &p)) {
                llama_batch_ext_free(b);
                set_err(e, "llama_batch_ext_set_pos failed");
                return -1;
            }
        }
        // Only the last token needs logits; without this every token computes
        // them and sampling sees no output buffer at all.
        if (llama_batch_ext_set_output_logits(b, chunk - 1, true) == false) {
            llama_batch_ext_free(b);
            set_err(e, "llama_batch_ext_set_output_logits failed");
            return -1;
        }
        int rc = llama_process(e->ctx, LLAMA_PROCESS_TYPE_DECODE, b);
        llama_batch_ext_free(b);
        if (rc != 0) {
            snprintf(e->err, sizeof(e->err), "llama_process rc=%d at %d/%d", rc, off, n);
            return -1;
        }
        off += chunk;
        e->n_past += chunk;
    }
    return 0;
}

int ai_engine_feed_cancel(ai_engine *e, const char *text, int add_special, int *cancel);

// Tokenize `text` and push it into the KV cache. Returns tokens consumed, <0 on error.
int ai_engine_feed(ai_engine *e, const char *text, int add_special) {
    return ai_engine_feed_cancel(e, text, add_special, NULL);
}

// Same, but stops between batches when `cancel` becomes non-zero (-2).
int ai_engine_feed_cancel(ai_engine *e, const char *text, int add_special, int *cancel) {
    if (!e || !e->ctx) return -1;
    int n = -llama_tokenize(e->vocab, text, (int32_t)strlen(text), NULL, 0, add_special != 0, true);
    if (n <= 0) {
        set_err(e, "tokenize failed");
        return -1;
    }
    llama_token *toks = (llama_token *)malloc(sizeof(llama_token) * (size_t)n);
    if (!toks) return -1;
    int got = llama_tokenize(e->vocab, text, (int32_t)strlen(text), toks, n, add_special != 0, true);
    if (got < 0) {
        free(toks);
        set_err(e, "tokenize failed (buffer)");
        return -1;
    }
    // Exact token-level guard: clients like OpenCode send 12k+ token prompts.
    // If the tokenized prompt would not leave room to generate, keep a quarter
    // of the head (system rules) and the newest tail (latest context).
    int max_in = e->n_ctx - e->n_past - 128;
    if (max_in < 64) max_in = e->n_ctx / 2;
    if (got > max_in) {
        int keep_head = max_in / 4;
        int keep_tail = max_in - keep_head;
        memmove(toks + keep_head, toks + got - keep_tail, sizeof(llama_token) * (size_t)keep_tail);
        got = max_in;
    }
    int rc = decode_tokens_cancellable(e, toks, got, cancel);
    free(toks);
    if (rc == -2) {
        set_err(e, "generation cancelled");
        return -1;
    }
    return rc == 0 ? got : -1;
}

// Add tokens back to the KV cache without re-decoding (used for prompt reuse).
// Not implemented: llama.cpp no longer exposes a cheap KV truncate here, so
// callers just feed the full prompt. Kept out on purpose.

// `grammar` (GBNF, may be NULL/empty) is added first in the chain: once the
// logits are masked, every filter/sampler after it can only pick legal tokens,
// so a 1.5B model still emits schema-valid JSON.
static int rebuild_sampler(ai_engine *e, float temp, int top_k, float top_p, uint32_t seed,
                           const char *grammar) {
    if (e->smpl) llama_sampler_free(e->smpl);
    struct llama_sampler_chain_params sp = llama_sampler_chain_default_params();
    sp.no_perf = true;
    e->smpl = llama_sampler_chain_init(sp);
    // repetition control: cheap and it stops the 1.5B class from looping
    llama_sampler_chain_add(e->smpl, llama_sampler_init_penalties(e->n_vocab, 64, 1.1f, 0.0f, 0.0f));
    if (grammar && *grammar) {
        struct llama_sampler *gs = llama_sampler_init_grammar(e->vocab, grammar, "root");
        if (!gs) {
            set_err(e, "invalid GBNF grammar");
            return -1;
        }
        llama_sampler_chain_add(e->smpl, gs);
    }
    if (top_k > 0) llama_sampler_chain_add(e->smpl, llama_sampler_init_top_k(top_k));
    if (top_p > 0.0f && top_p < 1.0f) llama_sampler_chain_add(e->smpl, llama_sampler_init_top_p(top_p, 1));
    if (temp > 0.0f) llama_sampler_chain_add(e->smpl, llama_sampler_init_temp(temp));
    llama_sampler_chain_add(e->smpl, temp <= 0.0f ? llama_sampler_init_greedy() : llama_sampler_init_dist(seed));
    return 0;
}

// Generate up to max_tokens. Calls cb for each piece. `cancel` (may be NULL) is
// polled before every token so a client disconnect stops the work.
int ai_engine_generate(ai_engine *e, int max_tokens, float temp, int top_k, float top_p,
                       uint32_t seed, int *cancel,
                       void (*cb)(const char *piece, void *ud), void *ud,
                       const char *grammar) {
    if (!e || !e->ctx) return -1;
    if (rebuild_sampler(e, temp, top_k, top_p, seed, grammar) != 0) return -1;

    char piece[256];
    int produced = 0;
    for (int i = 0; i < max_tokens; i++) {
        if (cancel && atomic_load((_Atomic int *)cancel)) break;
        // NOTE: llama_sampler_sample() already calls llama_sampler_accept();
        // accepting a second time double-advances the grammar sampler and
        // aborts the process once a grammar has completed its root rule.
        llama_token tok = llama_sampler_sample(e->smpl, e->ctx, -1);
        if (llama_vocab_is_eog(e->vocab, tok)) break;
        int n = llama_token_to_piece(e->vocab, tok, piece, (int32_t)sizeof(piece), 0, true);
        if (n < 0) n = 0;
        if (n > 0 && cb) {
            piece[n] = '\0';
            cb(piece, ud);
        }
        produced++;
        if (e->n_past + 1 >= e->n_ctx) {
            set_err(e, "context full while generating");
            break;
        }
        if (decode_tokens(e, &tok, 1) != 0) {
            return -1;
        }
    }
    return produced;
}

// Render a chat prompt with the model's own template. Returns malloc'd string
// (free with ai_engine_free_string) or NULL.
char *ai_engine_chat_prompt(ai_engine *e, const char **roles, const char **contents, int n_msg, int add_ass) {
    if (!e || !e->model) return NULL;
    struct llama_chat_message *chat = (struct llama_chat_message *)calloc((size_t)n_msg, sizeof(*chat));
    if (!chat) return NULL;
    int total = 0;
    for (int i = 0; i < n_msg; i++) {
        chat[i].role = roles[i];
        chat[i].content = contents[i];
        total += (int)strlen(contents[i]) + (int)strlen(roles[i]) + 16;
    }
    int cap = total * 2 + 64;
    char *buf = (char *)malloc((size_t)cap);
    if (!buf) {
        free(chat);
        return NULL;
    }
    const char *tmpl = llama_model_chat_template(e->model, NULL);
    if (!tmpl) {
        free(chat);
        free(buf);
        set_err(e, "model has no chat template");
        return NULL;
    }
    int n = llama_chat_apply_template(tmpl, chat, (size_t)n_msg, add_ass != 0, buf, cap);
    if (n < 0) {
        free(chat);
        free(buf);
        set_err(e, "chat template failed");
        return NULL;
    }
    if (n > cap) {
        char *bigger = (char *)realloc(buf, (size_t)n + 1);
        if (!bigger) {
            free(chat);
            free(buf);
            return NULL;
        }
        buf = bigger;
        cap = n;
        n = llama_chat_apply_template(tmpl, chat, (size_t)n_msg, add_ass != 0, buf, cap);
        if (n < 0) {
            free(chat);
            free(buf);
            set_err(e, "chat template failed (2nd pass)");
            return NULL;
        }
    }
    free(chat);
    buf[n] = '\0';
    return buf;
}

void ai_engine_free_string(char *s) { free(s); }
const char *ai_engine_version(void) { return llama_version(); }


// Debug entry: feed a prompt, then sample+decode `steps` tokens, printing to stderr.
int ai_engine_debug_step(ai_engine *e, const char *text, int steps) {
    if (!e || !e->ctx) return -1;
    int n = ai_engine_feed(e, text, 1);
    if (n < 0) return -1;
    fprintf(stderr, "[dbg] fed %d tokens, n_past=%d\n", n, e->n_past);
    fprintf(stderr, "[dbg] timings: load=%d ms, n_batch=%d, threads=%d\n", (int)e->load_ms, e->n_batch, e->n_threads);
    rebuild_sampler(e, 0.0f, 40, 0.95f, 1, NULL);
    for (int i = 0; i < steps; i++) {
        fprintf(stderr, "[dbg] sampling %d\n", i);
        llama_token tok = llama_sampler_sample(e->smpl, e->ctx, -1);
        fprintf(stderr, "[dbg] sampled %d\n", tok);
        if (decode_tokens(e, &tok, 1) != 0) return -1;
        fprintf(stderr, "[dbg] decoded %d, n_past=%d\n", tok, e->n_past);
    }
    return 0;
}

// Debug: report how long one decode takes, so we can size ctx/threads per device.
int ai_engine_bench_decode(ai_engine *e, int n_tokens) {
    if (!e || !e->ctx || n_tokens <= 0) return -1;
    llama_token tok = 0;
    int64_t t0 = llama_time_us();
    for (int i = 0; i < n_tokens; i++) {
        if (decode_tokens(e, &tok, 1) != 0) return -1;
    }
    int64_t us = llama_time_us() - t0;
    fprintf(stderr, "[bench] %d tokens in %lld ms (%.1f t/s) threads=%d\n",
            n_tokens, (long long)(us / 1000), 1e6 * n_tokens / (double)(us > 0 ? us : 1), e->n_threads);
    return (int)(us / 1000);
}
