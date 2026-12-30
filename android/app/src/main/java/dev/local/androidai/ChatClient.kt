package dev.local.androidai

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.channels.awaitClose
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.callbackFlow
import kotlinx.coroutines.flow.flowOn
import okhttp3.Call
import okhttp3.Callback
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import okhttp3.Response
import org.json.JSONArray
import org.json.JSONObject
import java.io.IOException
import java.util.concurrent.TimeUnit

/**
 * Streaming client for the local Rust gateway (OpenAI chat API, `stream:true`).
 *
 * OkHttp rather than `HttpURLConnection` because we need a hard cancel: when
 * the user taps Stop (or starts a new chat) the in-flight socket is closed and
 * the Rust side sees the request drop. With a blocking read the coroutine
 * could sit in `readLine()` and the UI would look stuck.
 */
object ChatClient {

    /** Bearer token forwarded on gateway calls when Local API Key is configured. */
    @Volatile
    var apiKey: String = ""

    private fun Request.Builder.withAuth(): Request.Builder = apply {
        val k = apiKey
        if (k.isNotBlank()) header("Authorization", "Bearer $k")
    }

    private val http: OkHttpClient = OkHttpClient.Builder()
        .connectTimeout(5, TimeUnit.SECONDS)
        .readTimeout(0, TimeUnit.MILLISECONDS) // generation is unbounded; we cancel
        .writeTimeout(15, TimeUnit.SECONDS)
        .retryOnConnectionFailure(false)
        .build()

    private val json = "application/json; charset=utf-8".toMediaType()

    /** One streamed chunk. `done` is set on the final event (finish_reason or [DONE]). */
    data class Delta(
        val content: String = "",
        val reasoning: String = "",
        val done: Boolean = false,
        val error: String? = null,
        val tokens: Int = 0,
        val genMs: Long = 0,
    )

    /**
     * POST /v1/chat/completions and emit deltas.
     *
     * Cancelling the collecting coroutine closes the HTTP call, which is what
     * "Stop" needs: the server task is killed and the next message can go.
     */
    fun stream(
        port: Int,
        messages: List<Pair<String, String>>,
        maxTokens: Int = 512,
        think: String = "local",
        temperature: Double? = null,
        combo: Boolean = false,
        comboModels: List<String> = emptyList(),
        combiner: String = "",
        holdResult: Boolean = false,
        unloadAfter: Boolean = false,
        orchestra: Boolean = false,
        orchestraLite: Boolean = false,
    ): Flow<Delta> = callbackFlow {
        val arr = JSONArray()
        messages.forEach { (role, text) ->
            arr.put(JSONObject().put("role", role).put("content", text))
        }
        val body = JSONObject().apply {
            put("messages", arr)
            put("max_tokens", maxTokens)
            put("stream", true)
            put("think", think)
            temperature?.let { put("temperature", it) }
            if (combo) {
                put("model", "combo")
                if (comboModels.isNotEmpty()) {
                    put("combo", JSONArray(comboModels))
                } else {
                    put("combo", true)
                }
                if (combiner.isNotBlank()) put("combiner", combiner)
            }
            if (orchestra) {
                put("orchestra", if (orchestraLite) "lite" else true)
            }
            if (holdResult) put("hold_result", true)
            if (unloadAfter) put("unload_after", true)
        }.toString()

        val request = Request.Builder()
            .url("http://127.0.0.1:$port/v1/chat/completions")
            .header("Accept", "text/event-stream")
            .withAuth()
            .post(body.toRequestBody(json))
            .build()

        val call = http.newCall(request)
        call.enqueue(object : Callback {
            override fun onFailure(call: Call, e: IOException) {
                // Cancellation is not an error worth showing.
                if (call.isCanceled()) {
                    close()
                } else {
                    trySend(Delta(done = true, error = e.message ?: e.toString()))
                    close()
                }
            }

            override fun onResponse(call: Call, response: Response) {
                response.use { r ->
                    if (!r.isSuccessful) {
                        val err = runCatching { r.body?.string() }.getOrNull().orEmpty()
                        trySend(Delta(done = true, error = "HTTP ${r.code}: ${err.take(300)}"))
                        close()
                        return
                    }
                    val source = r.body?.source() ?: run {
                        trySend(Delta(done = true, error = "empty body"))
                        close()
                        return
                    }
                    try {
                        while (true) {
                            val line = source.readUtf8Line() ?: break
                            if (!line.startsWith("data:")) continue
                            val payload = line.removePrefix("data:").trim()
                            if (payload.isEmpty()) continue
                            if (payload == "[DONE]") {
                                trySend(Delta(done = true))
                                break
                            }
                            val obj = runCatching { JSONObject(payload) }.getOrNull() ?: continue
                            val errObj = obj.optJSONObject("error")
                            if (errObj != null) {
                                trySend(
                                    Delta(
                                        done = true,
                                        error = errObj.optString("message").ifBlank { errObj.toString() },
                                    )
                                )
                                break
                            }
                            val choice = obj.optJSONArray("choices")?.optJSONObject(0) ?: continue
                            val delta = choice.optJSONObject("delta")
                            val content = delta?.optString("content").takeIf { it != "null" }.orEmpty()
                            val reasoning = delta?.optString("reasoning_content").takeIf { it != "null" }.orEmpty()
                            // optString turns a JSON null into the literal "null",
                            // which made the very first chunk look like the end
                            // of the stream: the UI showed nothing and the send
                            // button never came back.
                            val finish = choice.optString("finish_reason").takeIf { it != "null" }.orEmpty()
                            val meta = obj.optJSONObject("android_ai")
                            if (content.isNotEmpty() || reasoning.isNotEmpty() ||
                                finish.isNotEmpty() || meta != null
                            ) {
                                trySend(
                                    Delta(
                                        content = content,
                                        reasoning = reasoning,
                                        done = finish.isNotEmpty(),
                                        tokens = meta?.optInt("tokens", 0) ?: 0,
                                        genMs = meta?.optLong("gen_ms", 0) ?: 0,
                                    )
                                )
                            }
                        }
                        close()
                    } catch (e: IOException) {
                        if (!call.isCanceled()) {
                            trySend(Delta(done = true, error = e.message ?: e.toString()))
                        }
                        close()
                    }
                }
            }
        })
        awaitClose {
            android.util.Log.i("android-ai", "client: closing call (cancel)")
            call.cancel()
        }
    }.flowOn(Dispatchers.IO)

    /** Plain text GET (e.g. `/health`), for the endpoint tester. */
    fun getText(port: Int, path: String): String? = runCatching {
        val req = Request.Builder().url("http://127.0.0.1:$port$path").withAuth().build()
        http.newCall(req).execute().use { r -> r.body?.string() }
    }.onFailure {
        android.util.Log.w("android-ai", "GET $path failed: ${it.javaClass.simpleName}: ${it.message}")
    }.getOrNull()

    /** POST a JSON body and parse the JSON reply (`/api/load`, `/api/unload`). */
    fun postJson(port: Int, path: String, body: String): JSONObject? = runCatching {
        val req = Request.Builder()
            .url("http://127.0.0.1:$port$path")
            .withAuth()
            .post(body.toRequestBody(json))
            .build()
        http.newCall(req).execute().use { r ->
            val text = r.body?.string().orEmpty()
            if (text.isEmpty()) return@use null
            runCatching { JSONObject(text) }.getOrNull()
                ?: JSONObject().put("error", text.take(300))
        }
    }.getOrNull()

    /** Non-streaming helper used by the health/status row. */
    fun getJson(port: Int, path: String): JSONObject? = runCatching {
        val req = Request.Builder().url("http://127.0.0.1:$port$path").withAuth().build()
        http.newCall(req).execute().use { r ->
            if (!r.isSuccessful) return@use null
            JSONObject(r.body?.string().orEmpty())
        }
    }.getOrNull()
}
