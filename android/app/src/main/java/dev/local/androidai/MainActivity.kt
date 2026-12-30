package dev.local.androidai

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.TextField
import androidx.compose.material3.TextFieldDefaults
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.ArrowUpward
import androidx.compose.material.icons.filled.Bolt
import androidx.compose.material.icons.filled.Chat
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.Menu
import androidx.compose.material.icons.filled.ReceiptLong
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material.icons.filled.Widgets
import androidx.compose.material.icons.filled.Stop
import androidx.compose.material3.DrawerValue
import androidx.compose.material3.Icon
import androidx.compose.material3.ModalDrawerSheet
import androidx.compose.material3.ModalNavigationDrawer
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.rememberDrawerState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.ContextCompat
import kotlinx.coroutines.launch
import org.json.JSONObject

class MainActivity : ComponentActivity() {

    private val permissions = registerForActivityResult(
        ActivityResultContracts.RequestMultiplePermissions()
    ) { /* notifications are optional; the service runs either way */ }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        val svc = Intent(this, LlmEngineService::class.java)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) startForegroundService(svc) else startService(svc)

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            ContextCompat.checkSelfPermission(this, Manifest.permission.POST_NOTIFICATIONS) !=
            PackageManager.PERMISSION_GRANTED
        ) {
            permissions.launch(arrayOf(Manifest.permission.POST_NOTIFICATIONS))
        }

        setContent { App(applicationContext) }
    }
}

private enum class Tab { Chat, Models, ApiLogs, Settings }

@Composable
private fun App(ctx: android.content.Context) {
    val settings = remember { AppSettings(ctx) }
    val store = remember { ChatStore(ctx, settings) }
    val engine = remember { EngineController(ctx, settings) }
    val models = remember { ModelManager(ctx) }
    // Keep the manager's shared-dir opt-in in step with the setting (it is a
    // plain field, read on the IO thread that finishes a download).
    LaunchedEffect(settings.modelsSharedDir) { models.writeShared = settings.modelsSharedDir }
    val scope = rememberCoroutineScope()
    val drawer = rememberDrawerState(DrawerValue.Closed)
    var tab by remember { mutableStateOf(Tab.Chat) }
    // Full-screen overlays opened from Settings: endpoints list and logs.
    var overlay by remember { mutableStateOf<Overlay?>(null) }

    // The service starts the engine on its own thread; poll status() until the
    // port answers, then keep the model name and stats current.
    LaunchedEffect(Unit) {
        repeat(60) { i ->
            val info = runCatching { JSONObject(RustBridge.status()) }.getOrNull()
            if (info != null && info.optBoolean("running")) {
                engine.running = true
                engine.port = info.optInt("port", 0)
                store.port = engine.port
                engine.usableMb = info.optLong("usable_mb", 0)
                engine.cores = info.optInt("cores", 0)
                val model = info.optString("model")
                store.modelName = model
                store.statusLine = "127.0.0.1:${store.port}"
                store.engineReady = model.isNotEmpty() || settings.selectedModel.isNotBlank() || settings.comboEnabled
                engine.refresh(scope)
                engine.autoLoadIfNeeded(scope)
                if (store.engineReady) return@LaunchedEffect
            }
            store.statusLine = "waiting for engine… (${i + 1}s)"
            kotlinx.coroutines.delay(1000)
        }
    }

    // Keep the header and the Settings cards in sync while the app is visible.
    LaunchedEffect(Unit) {
        while (true) {
            kotlinx.coroutines.delay(3000)
            engine.refresh(scope)
            store.engineReady = engine.loaded ||
                (engine.running && (settings.selectedModel.isNotBlank() || settings.comboEnabled))
            if (engine.port > 0) store.port = engine.port
            if (engine.modelFile.isNotBlank()) store.modelName = engine.modelFile
        }
    }

    CompositionLocalProvider(LocalPalette provides palette(settings.darkMode)) {
        val p = LocalPalette.current
        if (overlay != null) {
            Box(
                Modifier
                    .fillMaxSize()
                    .background(p.bg)
                    .statusBarsPadding()
                    .navigationBarsPadding(),
            ) {
                when (overlay) {
                    Overlay.Endpoints -> ApiEndpointsScreen(engine, onBack = { overlay = null })
                    Overlay.Logs -> LogsScreen(onBack = { overlay = null })
                    null -> Unit
                }
            }
            return@CompositionLocalProvider
        }

        ModalNavigationDrawer(
            drawerState = drawer,
            drawerContent = {
                ModalDrawerSheet(drawerContainerColor = p.bg) {
                    DrawerContent(store, onSelect = {
                        store.switchChat(it)
                        scope.launch { drawer.close() }
                    })
                }
            },
        ) {
            Column(
                Modifier
                    .fillMaxSize()
                    .background(p.bg)
                    .statusBarsPadding()
                    .navigationBarsPadding()
                    .imePadding()
            ) {
                // weight(): the tab body must yield space to the bottom nav.
                when (tab) {
                    Tab.Chat -> ChatTab(
                        store,
                        scope,
                        onMenu = { scope.launch { drawer.open() } },
                        modifier = Modifier.weight(1f),
                    )
                    Tab.Models -> ModelsTab(
                        models = models,
                        engine = engine,
                        settings = settings,
                        scope = scope,
                        onOpenSettings = { tab = Tab.Settings },
                        modifier = Modifier.weight(1f),
                    )
                    Tab.ApiLogs -> ApiLogsTab(
                        engine = engine,
                        modifier = Modifier.weight(1f),
                    )
                    Tab.Settings -> SettingsTab(
                        store = store,
                        settings = settings,
                        engine = engine,
                        models = models,
                        onOpenEndpoints = { overlay = Overlay.Endpoints },
                        onOpenLogs = { overlay = Overlay.Logs },
                        modifier = Modifier.weight(1f),
                    )
                }
                BottomNav(tab) { tab = it }
            }
        }
    }
}

private enum class Overlay { Endpoints, Logs }

/* ───────────────────────── top bar ───────────────────────── */

/** "…-abliterated.IQ4_XS.gguf" -> "…-abliterated.IQ4_XS": the extension is noise. */
private fun displayModel(name: String): String =
    if (name.isBlank()) "No model" else name.removeSuffix(".gguf")

@Composable
private fun TopBar(store: ChatStore, onMenu: () -> Unit, onNew: () -> Unit) {
    Row(
        Modifier
            .fillMaxWidth()
            .height(52.dp)
            .background(P.bg)
            .padding(horizontal = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(
            Icons.Filled.Menu,
            contentDescription = "Chat history",
            tint = P.textM,
            modifier = Modifier
                .size(44.dp)
                .padding(11.dp)
                .clickable(onClick = onMenu),
        )
        Row(
            Modifier.weight(1f),
            horizontalArrangement = Arrangement.Center,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(
                Modifier
                    .size(7.dp)
                    .background(
                        when {
                            store.engineReady -> AppColors.green
                            store.port > 0 -> AppColors.orange
                            else -> AppColors.red
                        },
                        CircleShape,
                    )
            )
            Spacer(Modifier.width(6.dp))
            Text(
                text = displayModel(store.modelName),
                color = if (store.engineReady) P.text else P.textD,
                fontSize = 14.sp,
                fontWeight = if (store.engineReady) FontWeight.SemiBold else FontWeight.Medium,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        Icon(
            Icons.Filled.Edit,
            contentDescription = "New chat",
            tint = P.textM,
            modifier = Modifier
                .size(44.dp)
                .padding(11.dp)
                .clickable(onClick = onNew),
        )
    }
    Box(
        Modifier
            .fillMaxWidth()
            .height(0.5.dp)
            .background(P.border)
    )
}

/* ───────────────────────── chat ───────────────────────── */

@Composable
private fun ChatTab(
    store: ChatStore,
    scope: kotlinx.coroutines.CoroutineScope,
    onMenu: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val chat = store.activeChat
    val list = rememberLazyListState()

    Column(modifier.fillMaxWidth()) {
        TopBar(store, onMenu, onNew = { store.newChat() })

        Box(Modifier.weight(1f)) {
            if (chat == null || chat.messages.isEmpty()) {
                Welcome(store)
            } else {
                LazyColumn(
                    state = list,
                    modifier = Modifier.fillMaxSize(),
                    contentPadding = androidx.compose.foundation.layout.PaddingValues(vertical = 8.dp),
                ) {
                    items(chat.messages, key = { it.id }) { m ->
                        ChatBubble(
                            message = m,
                            showSpeed = m.isAssistant &&
                                chat.messages.lastOrNull()?.id == m.id,
                        )
                    }
                }
                LaunchedEffect(chat.messages.size, chat.messages.lastOrNull()?.content?.length) {
                    if (chat.messages.isNotEmpty()) {
                        list.animateScrollToItem(chat.messages.lastIndex)
                    }
                }
            }
        }

        InputArea(store, scope)
    }
}

@Composable
private fun Welcome(store: ChatStore) {
    Column(
        Modifier.fillMaxSize(),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.Center,
    ) {
        Box(
            Modifier
                .size(56.dp)
                .background(AppColors.accentGradient, RoundedCornerShape(16.dp)),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                Icons.Filled.Bolt,
                contentDescription = null,
                tint = Color.White,
                modifier = Modifier.size(32.dp),
            )
        }
        Spacer(Modifier.height(24.dp))
        Text(
            "How can I help you?",
            color = P.text,
            fontSize = 22.sp,
            fontWeight = FontWeight.SemiBold,
        )
        Spacer(Modifier.height(8.dp))
        Text(
            if (store.engineReady) "Type a message below to get started."
            else "Waiting for the engine: ${store.statusLine}",
            color = P.textM,
            fontSize = 14.sp,
            textAlign = TextAlign.Center,
            modifier = Modifier.padding(horizontal = 32.dp),
        )
    }
}

@Composable
private fun InputArea(store: ChatStore, scope: kotlinx.coroutines.CoroutineScope) {
    var text by remember { mutableStateOf("") }

    fun send() {
        val t = text.trim()
        if (t.isEmpty() || store.isGenerating) return
        text = ""
        store.send(scope, t)
    }

    Row(
        Modifier
            .fillMaxWidth()
            .padding(start = 16.dp, end = 16.dp, top = 8.dp, bottom = 16.dp),
        verticalAlignment = Alignment.Bottom,
    ) {
        // TextField (not BasicTextField): it owns focus, cursor and IME
        // connection, which is what tapping the composer has to do.
        TextField(
            value = text,
            onValueChange = { text = it },
            placeholder = { Text("Ask anything…", color = P.textD, fontSize = 15.sp) },
            textStyle = androidx.compose.ui.text.TextStyle(
                color = P.text,
                fontSize = 15.sp,
                lineHeight = 22.sp,
            ),
            colors = TextFieldDefaults.colors(
                focusedContainerColor = P.bgInput,
                unfocusedContainerColor = P.bgInput,
                focusedIndicatorColor = Color.Transparent,
                unfocusedIndicatorColor = Color.Transparent,
                cursorColor = AppColors.accent,
                focusedTextColor = P.text,
                unfocusedTextColor = P.text,
            ),
            shape = RoundedCornerShape(24.dp),
            maxLines = 5,
            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Default),
            modifier = Modifier
                .weight(1f)
                .border(1.dp, P.border, RoundedCornerShape(24.dp)),
        )
        Spacer(Modifier.width(8.dp))
        val generating = store.isGenerating
        Box(
            Modifier
                .size(36.dp)
                .background(if (generating) AppColors.red else AppColors.accent, CircleShape)
                .clickable { if (generating) store.stop() else send() },
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                imageVector = if (generating) Icons.Filled.Stop else Icons.Filled.ArrowUpward,
                contentDescription = if (generating) "Stop" else "Send",
                tint = Color.White,
                modifier = Modifier.size(20.dp),
            )
        }
    }
}

/* ───────────────────────── drawer ───────────────────────── */

@Composable
private fun DrawerContent(store: ChatStore, onSelect: (String) -> Unit) {
    Column(Modifier.fillMaxSize().background(P.bg)) {
        Row(
            Modifier
                .fillMaxWidth()
                .padding(start = 16.dp, end = 16.dp, top = 16.dp, bottom = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(
                Modifier
                    .size(32.dp)
                    .background(AppColors.accentGradient, RoundedCornerShape(8.dp)),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    Icons.Filled.Bolt,
                    contentDescription = null,
                    tint = Color.White,
                    modifier = Modifier.size(18.dp),
                )
            }
            Spacer(Modifier.width(10.dp))
            Text("Chat History", color = P.text, fontSize = 16.sp, fontWeight = FontWeight.SemiBold)
            Spacer(Modifier.weight(1f))
            Icon(
                Icons.Filled.Edit,
                contentDescription = "New chat",
                tint = P.textM,
                modifier = Modifier
                    .size(36.dp)
                    .padding(8.dp)
                    .clickable { store.newChat() },
            )
        }
        Box(Modifier.fillMaxWidth().height(0.5.dp).background(P.border))

        LazyColumn(Modifier.weight(1f).padding(top = 6.dp)) {
            items(store.chats, key = { it.id }) { c ->
                val active = c.id == store.activeId
                Row(
                    Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 8.dp, vertical = 2.dp)
                        .background(
                            if (active) P.bgHover else Color.Transparent,
                            RoundedCornerShape(8.dp),
                        )
                        .clickable { onSelect(c.id) }
                        .padding(start = 12.dp, end = 4.dp, top = 10.dp, bottom = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        c.title,
                        color = if (active) P.text else P.textM,
                        fontSize = 14.sp,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f),
                    )
                    Icon(
                        Icons.Filled.Delete,
                        contentDescription = "Delete",
                        tint = P.textD,
                        modifier = Modifier
                            .size(32.dp)
                            .padding(8.dp)
                            .clickable { store.deleteChat(c.id) },
                    )
                }
            }
        }
    }
}

/* ───────────────────────── bottom nav ───────────────────────── */

@Composable
private fun BottomNav(current: Tab, onPick: (Tab) -> Unit) {
    Box(Modifier.fillMaxWidth().height(0.5.dp).background(P.border))
    Row(
        Modifier
            .fillMaxWidth()
            .background(P.bg)
            .height(64.dp),
        horizontalArrangement = Arrangement.SpaceEvenly,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        NavItem("Chat", Icons.Filled.Chat, current == Tab.Chat) { onPick(Tab.Chat) }
        NavItem("Models", Icons.Filled.Widgets, current == Tab.Models) { onPick(Tab.Models) }
        NavItem("Logs API", Icons.Filled.ReceiptLong, current == Tab.ApiLogs) { onPick(Tab.ApiLogs) }
        NavItem("Settings", Icons.Filled.Settings, current == Tab.Settings) { onPick(Tab.Settings) }
    }
}

@Composable
private fun NavItem(label: String, icon: androidx.compose.ui.graphics.vector.ImageVector, active: Boolean, onClick: () -> Unit) {
    Column(
        Modifier
            .clickable(onClick = onClick)
            .padding(horizontal = 12.dp, vertical = 6.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Icon(
            icon,
            contentDescription = label,
            tint = if (active) AppColors.accent else P.textM,
            modifier = Modifier.size(22.dp),
        )
        Spacer(Modifier.height(3.dp))
        Text(
            label,
            color = if (active) AppColors.accent else P.textM,
            fontSize = 11.sp,
            fontWeight = if (active) FontWeight.SemiBold else FontWeight.Normal,
        )
    }
}
