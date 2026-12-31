package dev.local.androidai

import android.content.Context
import androidx.compose.runtime.getValue
import androidx.compose.runtime.snapshots.SnapshotStateList
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.util.UUID

/** One chat message, matching Uncensored Local AI's `MessageModel`. */
data class Message(
    val id: String = UUID.randomUUID().toString(),
    val role: String, // "user" | "assistant"
    val content: String = "",
    val reasoning: String = "",
    val streaming: Boolean = false,
    val tokens: Int = 0,
    val genMs: Long = 0,
    val createdAt: Long = System.currentTimeMillis(),
) {
    val isAssistant: Boolean get() = role == "assistant"
}

/** One conversation (Uncensored Local AI's `ChatModel`). */
data class Chat(
    val id: String = UUID.randomUUID().toString(),
    var title: String = "New Chat",
    // SnapshotStateList, not MutableList: the UI only recomposes when the
    // list itself is observable. With a plain list a reply streamed in but the
    // chat stayed on the welcome screen.
    val messages: SnapshotStateList<Message> = mutableStateListOf(),
    var updatedAt: Long = System.currentTimeMillis(),
)

/**
 * The app's state: the same model Uncensored Local AI keeps in
 * `ChatController` + `ChatStorageService`, minus the GetX plumbing.
 *
 * `chats` is a Compose snapshot list, so the UI recomposes when a chat is
 * added, renamed or appended to. Chat history persists as one JSON file in
 * `filesDir/chats.json` (Hive is not available here without the Flutter
 * runtime; the data is the same shape).
 */
class ChatStore(private val ctx: Context, val settings: AppSettings) {

    val chats = mutableStateListOf<Chat>()
    var activeId by mutableStateOf<String?>(null)
    var isGenerating by mutableStateOf(false)
    var tokensPerSecond by mutableStateOf(0.0)
    var lastSpeed by mutableStateOf(0.0)
    var systemPrompt: String
        get() = settings.systemPrompt
        set(v) { settings.systemPrompt = v; settings.save() }
    var temperature: Double
        get() = settings.temperature
        set(v) { settings.temperature = v; settings.save() }

    /** Engine state, polled from RustBridge.status(). */
    var port by mutableStateOf(0)
    var statusLine by mutableStateOf("starting engine…")
    var modelName by mutableStateOf("")
    var engineReady by mutableStateOf(false)

    private var job: Job? = null
    private val file = File(ctx.filesDir, "chats.json")

    init {
        load()
        if (chats.isEmpty()) newChat()
        activeId = chats.first().id
    }

    val activeChat: Chat?
        get() = chats.firstOrNull { it.id == activeId } ?: chats.firstOrNull()

    fun newChat() {
        val c = Chat()
        chats.add(0, c)
        activeId = c.id
        persist()
    }

    fun switchChat(id: String) {
        activeId = id
    }

    fun deleteChat(id: String) {
        chats.removeAll { it.id == id }
        if (activeId == id) activeId = chats.firstOrNull()?.id
        if (chats.isEmpty()) newChat()
        persist()
    }

    /** Danger Zone: Delete All Chats. */
    fun deleteAll() {
        chats.clear()
        newChat()
        persist()
    }

    fun clearActive() {
        val c = activeChat ?: return
        c.messages.clear()
        c.title = "New Chat"
        persist()
    }

    fun renameActive(title: String) {
        val c = activeChat ?: return
        c.title = title.ifBlank { "New Chat" }
        persist()
    }

    /**
     * Send a prompt: append the user message, then stream the reply into a
     * placeholder assistant message. The placeholder keeps its id and is
     * replaced element-by-element, so the UI updates token by token.
     */
    fun send(scope: CoroutineScope, text: String) {
        if (text.isBlank() || isGenerating) return
        val c = activeChat ?: return
        // Only require the gateway port: the Rust server auto-loads the model
        // on demand when unloaded (and switches models in combo mode).
        if (port <= 0) return
        c.messages.add(Message(role = "user", content = text))
        if (c.title == "New Chat") {
            c.title = text.take(40).replace("\n", " ")
        }
        val reply = Message(role = "assistant", content = "", streaming = true)
        c.messages.add(reply)
        c.updatedAt = System.currentTimeMillis()
        isGenerating = true
        tokensPerSecond = 0.0

        val history = buildList {
            // Global System Prompt from Settings, applied to every new chat
            // (same behaviour as Uncensored Local AI: existing chats keep
            // their own history, the prompt is prepended at send time).
            val sys = settings.systemPrompt.trim()
            if (sys.isNotEmpty()) add("system" to sys)
            c.messages
                .filter { !it.streaming && it.content.isNotBlank() }
                .forEach { add(it.role to it.content) }
        }

        android.util.Log.i(
            "android-ai",
            "send: roles=" + history.joinToString(",") { it.first } +
                " systemPrompt=" + (history.firstOrNull { it.first == "system" }?.second?.length ?: 0) + " chars",
        )
        job = scope.launch {
            var cancelled = false
            var content = StringBuilder()
            var reasoning = StringBuilder()
            var tokens = 0
            var genMs = 0L
            ChatClient.stream(
                port = port,
                messages = history,
                // 512 tokens was not enough: this 1.5B abliterated model spends
                // its budget on the "thinking" block and the final answer gets
                // cut off empty. 1024 leaves room for both.
                maxTokens = 1024,
                think = "local",
                temperature = temperature,
                combo = settings.comboEnabled,
                comboModels = settings.comboModelList(),
                combiner = settings.comboCombiner,
                holdResult = settings.comboHoldResult,
                unloadAfter = settings.comboUnloadAfter,
                orchestra = settings.orchestraEnabled,
                orchestraLite = settings.orchestraLite,
            ).collect { d ->
                if (!isActive) {
                    // Stop was pressed: leave the history alone from here on.
                    cancelled = true
                    return@collect
                }
                if (d.error != null) {
                    content.append("\n[error] ").append(d.error)
                } else {
                    content.append(d.content)
                    reasoning.append(d.reasoning)
                    if (d.tokens > 0) tokens = d.tokens
                    if (d.genMs > 0) genMs = d.genMs
                    if (d.content.isNotEmpty() && d.genMs > 0) {
                        // live speed while streaming comes from the meta event only
                    }
                }
                replace(c, reply.id) {
                    it.copy(
                        content = content.toString(),
                        reasoning = reasoning.toString(),
                        streaming = !d.done && d.error == null,
                        tokens = tokens,
                        genMs = genMs,
                    )
                }
            }
            if (cancelled) {
                // Stop was pressed while this reply was streaming. stop() already
                // decided what to keep, but it ran before the last delta landed,
                // so make sure no empty assistant row survives here either.
                dropIfEmpty(c, reply.id)
                return@launch
            }
            // A reply that never produced text (model hit its token budget on
            // the thinking block, or the request died) must not leave an empty
            // assistant row in the history.
            if (content.isBlank()) {
                dropIfEmpty(c, reply.id)
            } else {
                replace(c, reply.id) {
                    it.copy(streaming = false, tokens = tokens, genMs = genMs)
                }
            }
            isGenerating = false
            if (tokens > 0 && genMs > 0) {
                lastSpeed = tokens * 1000.0 / genMs
                tokensPerSecond = lastSpeed
            }
            c.updatedAt = System.currentTimeMillis()
            persist()
        }
    }

    /** Stop the in-flight generation (cancels the OkHttp call). */
    fun stop() {
        android.util.Log.i("android-ai", "store.stop() job=${job != null}")
        job?.cancel()
        job = null
        isGenerating = false
        val c = activeChat ?: return
        val i = c.messages.indexOfLast { it.streaming }
        if (i >= 0) {
            val m = c.messages[i]
            // Nothing streamed yet: drop the empty bubble instead of leaving
            // an assistant row with no text in the history.
            if (m.content.isBlank()) {
                // Empty (or thinking-only) bubble after Stop: drop it. A
                // thinking-only row looked like a stuck assistant message.
                c.messages.removeAt(i)
            } else {
                c.messages[i] = m.copy(streaming = false)
            }
        }
        persist()
    }

    /** Remove the placeholder unless it actually produced answer text. */
    private fun dropIfEmpty(c: Chat, id: String) {
        val i = c.messages.indexOfFirst { it.id == id }
        if (i >= 0 && c.messages[i].content.isBlank()) c.messages.removeAt(i)
    }

    private fun replace(c: Chat, id: String, f: (Message) -> Message) {
        val i = c.messages.indexOfFirst { it.id == id }
        if (i >= 0) c.messages[i] = f(c.messages[i])
    }

    fun persist() {
        runCatching {
            val arr = JSONArray()
            chats.forEach { c ->
                val msgs = JSONArray()
                c.messages.forEach { m ->
                    msgs.put(
                        JSONObject()
                            .put("id", m.id)
                            .put("role", m.role)
                            .put("content", m.content)
                            .put("reasoning", m.reasoning)
                            .put("createdAt", m.createdAt)
                    )
                }
                arr.put(
                    JSONObject()
                        .put("id", c.id)
                        .put("title", c.title)
                        .put("updatedAt", c.updatedAt)
                        .put("messages", msgs)
                )
            }
            file.writeText(arr.toString())
        }
    }

    private fun load() {
        runCatching {
            if (!file.isFile) return
            val arr = JSONArray(file.readText())
            for (i in 0 until arr.length()) {
                val o = arr.getJSONObject(i)
                val c = Chat(
                    id = o.optString("id"),
                    title = o.optString("title", "New Chat"),
                    updatedAt = o.optLong("updatedAt", System.currentTimeMillis()),
                )
                val msgs = o.optJSONArray("messages") ?: JSONArray()
                for (j in 0 until msgs.length()) {
                    val m = msgs.getJSONObject(j)
                    c.messages.add(
                        Message(
                            id = m.optString("id"),
                            role = m.optString("role", "user"),
                            content = m.optString("content"),
                            reasoning = m.optString("reasoning"),
                            createdAt = m.optLong("createdAt", System.currentTimeMillis()),
                        )
                    )
                }
                chats.add(c)
            }
        }
    }
}
