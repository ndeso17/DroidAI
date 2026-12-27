package dev.local.androidai

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.ripple
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Bolt
import androidx.compose.material.icons.filled.Person
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.ExpandMore
import androidx.compose.material.icons.filled.ExpandLess
import androidx.compose.material.icons.filled.Speed

/**
 * One message row, ported from `widgets/chat_bubble.dart`: 28 dp avatar
 * (person for user, bolt for assistant), full-width assistant panel tinted
 * with `bgMsgAi`, markdown body, then a copy + speed row.
 *
 * Added over the reference: a collapsible "thinking" block for the
 * `reasoning_content` the Rust gateway emits, so the local plan is visible
 * without eating the answer's space.
 */
@Composable
fun ChatBubble(message: Message, showSpeed: Boolean = false) {
    val isUser = !message.isAssistant
    var copied by remember { mutableStateOf(false) }
    var thinkOpen by remember { mutableStateOf(false) }
    val clip = LocalClipboardManager.current

    Row(
        Modifier
            .fillMaxWidth()
            .background(if (isUser) Color.Transparent else P.bgMsgAi)
            .padding(horizontal = 16.dp, vertical = 16.dp),
        horizontalArrangement = Arrangement.Start,
    ) {
        Box(
            Modifier
                .size(28.dp)
                .background(
                    if (isUser) P.textM else AppColors.accent,
                    RoundedCornerShape(8.dp),
                ),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                imageVector = if (isUser) Icons.Filled.Person else Icons.Filled.Bolt,
                contentDescription = null,
                tint = Color.White,
                modifier = Modifier.size(16.dp),
            )
        }
        Spacer(Modifier.width(14.dp))

        Column(Modifier.fillMaxWidth()) {
            if (isUser) {
                Spacer(Modifier.height(3.dp))
                Text(
                    message.content,
                    color = P.text,
                    fontSize = 15.sp,
                    lineHeight = 24.sp,
                )
            } else {
                if (message.reasoning.isNotBlank()) {
                    ThinkBlock(
                        text = message.reasoning,
                        open = thinkOpen,
                        onToggle = { thinkOpen = !thinkOpen },
                    )
                }
                if (message.content.isNotEmpty()) {
                    Spacer(Modifier.height(3.dp))
                    MarkdownContent(message.content)
                } else if (message.streaming) {
                    TypingIndicator()
                }

                if (message.content.isNotEmpty()) {
                    Spacer(Modifier.height(12.dp))
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Row(
                            Modifier
                                .clickable(interactionSource = null, indication = ripple()) {
                                    clip.setText(AnnotatedString(message.content))
                                    copied = true
                                }
                                .padding(vertical = 2.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Icon(
                                imageVector = if (copied) Icons.Filled.Check else Icons.Filled.ContentCopy,
                                contentDescription = "copy",
                                tint = P.textD,
                                modifier = Modifier.size(14.dp),
                            )
                            Spacer(Modifier.width(4.dp))
                            Text(
                                if (copied) "Copied" else "Copy",
                                color = P.textD,
                                fontSize = 12.sp,
                            )
                        }
                        if (showSpeed && message.genMs > 0 && message.tokens > 0) {
                            val tps = message.tokens * 1000.0 / message.genMs
                            Row(verticalAlignment = Alignment.CenterVertically) {
                                Icon(
                                    imageVector = Icons.Filled.Speed,
                                    contentDescription = null,
                                    tint = P.textD,
                                    modifier = Modifier.size(14.dp),
                                )
                                Spacer(Modifier.width(4.dp))
                                Text(
                                    "${"%.1f".format(tps)} t/s",
                                    color = P.textD,
                                    fontSize = 12.sp,
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun ThinkBlock(text: String, open: Boolean, onToggle: () -> Unit) {
    Column(Modifier.fillMaxWidth()) {
        Row(
            Modifier
                .clickable(onClick = onToggle)
                .padding(vertical = 2.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                "Thinking",
                color = P.textD,
                fontSize = 11.sp,
                fontWeight = FontWeight.Medium,
            )
            Icon(
                imageVector = if (open) Icons.Filled.ExpandLess else Icons.Filled.ExpandMore,
                contentDescription = null,
                tint = P.textD,
                modifier = Modifier.size(16.dp),
            )
        }
        if (open) {
            Text(
                text = text.trim(),
                color = P.textM,
                fontSize = 12.sp,
                fontFamily = androidx.compose.ui.text.font.FontFamily.Monospace,
                lineHeight = 18.sp,
                modifier = Modifier
                    .padding(bottom = 8.dp)
                    .background(P.bgInput, RoundedCornerShape(8.dp))
                    .padding(10.dp),
            )
        }
    }
}

/** Three animated dots while waiting for the first token. */
@Composable
fun TypingIndicator() {
    var dots by remember { mutableStateOf(1) }
    androidx.compose.runtime.LaunchedEffect(Unit) {
        while (true) {
            kotlinx.coroutines.delay(380)
            dots = dots % 3 + 1
        }
    }
    Text(
        ".".repeat(dots),
        color = P.textM,
        fontSize = 18.sp,
        fontWeight = FontWeight.Bold,
        modifier = Modifier.padding(top = 4.dp),
    )
}
