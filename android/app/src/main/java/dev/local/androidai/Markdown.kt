package dev.local.androidai

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/**
 * Small markdown renderer for assistant replies: fenced code blocks,
 * `inline code`, **bold**, *italic*, headings, bullets, numbered lists and
 * blockquotes. Deliberately not a full CommonMark parser — the reference app
 * uses `flutter_markdown`, and this covers what a chat model actually emits
 * without pulling in a webview or a 1 MB dependency.
 */
@Composable
fun MarkdownContent(text: String, modifier: Modifier = Modifier) {
    val blocks = remember(text) { parseMarkdown(text) }
    Column(modifier) {
        blocks.forEach { block ->
            when (block) {
                is MdBlock.Code -> androidx.compose.material3.Text(
                    text = block.text,
                    color = AppColors.codeFg,
                    fontSize = 13.sp,
                    fontFamily = FontFamily.Monospace,
                    lineHeight = 20.sp,
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(vertical = 4.dp)
                        .background(AppColors.codeBlockBg, RoundedCornerShape(8.dp))
                        .padding(14.dp),
                )
                is MdBlock.Quote -> androidx.compose.foundation.layout.Row(
                    Modifier.fillMaxWidth().padding(vertical = 4.dp)
                ) {
                    androidx.compose.foundation.layout.Box(
                        Modifier
                            .background(AppColors.accent, RoundedCornerShape(2.dp))
                            .padding(start = 3.dp, top = 0.dp)
                    ) {}
                    Text(
                        text = inline(block.text),
                        color = P.textM,
                        fontSize = 14.sp,
                        lineHeight = 22.sp,
                        modifier = Modifier
                            .background(AppColors.accent.copy(alpha = 0.08f))
                            .padding(horizontal = 14.dp, vertical = 8.dp),
                    )
                }
                is MdBlock.Text -> Text(
                    text = inline(block.text),
                    color = P.text,
                    fontSize = block.size.sp,
                    fontWeight = block.weight,
                    lineHeight = (block.size * 1.7).sp,
                    fontFamily = if (block.mono) FontFamily.Monospace else FontFamily.Default,
                )
            }
        }
    }
}

sealed interface MdBlock {
    data class Text(
        val text: String,
        val size: Int = 15,
        val weight: FontWeight = FontWeight.Normal,
        val mono: Boolean = false,
    ) : MdBlock

    data class Code(val text: String) : MdBlock
    data class Quote(val text: String) : MdBlock
}

/** Split markdown into renderable blocks. Tolerant: unterminated fence = code. */
fun parseMarkdown(src: String): List<MdBlock> {
    val out = mutableListOf<MdBlock>()
    val paragraph = StringBuilder()
    val code = StringBuilder()
    var inCode = false

    fun flushParagraph() {
        if (paragraph.isNotBlank()) out.add(MdBlock.Text(paragraph.toString().trim()))
        paragraph.clear()
    }

    for (raw in src.lines()) {
        val line = raw.trimEnd()
        if (line.startsWith("```")) {
            if (inCode) {
                out.add(MdBlock.Code(code.toString().trimEnd()))
                code.clear()
                inCode = false
            } else {
                flushParagraph()
                inCode = true
            }
            continue
        }
        if (inCode) {
            code.appendLine(line)
            continue
        }
        when {
            line.isBlank() -> flushParagraph()
            line.startsWith("# ") -> {
                flushParagraph()
                out.add(MdBlock.Text(line.removePrefix("# ").trim(), 20, FontWeight.Bold))
            }
            line.startsWith("## ") -> {
                flushParagraph()
                out.add(MdBlock.Text(line.removePrefix("## ").trim(), 18, FontWeight.SemiBold))
            }
            line.startsWith("### ") -> {
                flushParagraph()
                out.add(MdBlock.Text(line.removePrefix("### ").trim(), 16, FontWeight.SemiBold))
            }
            line.startsWith("> ") -> {
                flushParagraph()
                out.add(MdBlock.Quote(line.removePrefix("> ").trim()))
            }
            line.startsWith("- ") || line.startsWith("* ") -> {
                flushParagraph()
                out.add(MdBlock.Text("•  " + line.substring(2).trim()))
            }
            Regex("^\\d+\\.\\s").containsMatchIn(line) -> {
                flushParagraph()
                out.add(MdBlock.Text(line.trim()))
            }
            else -> {
                if (paragraph.isNotEmpty()) paragraph.append('\n')
                paragraph.append(line)
            }
        }
    }
    if (inCode && code.isNotBlank()) out.add(MdBlock.Code(code.toString().trimEnd()))
    flushParagraph()
    return out
}

/** Inline spans: `code`, **bold**, *italic*. */
@Composable
fun inline(text: String): AnnotatedString = buildAnnotatedString {
    var i = 0
    while (i < text.length) {
        when {
            text.startsWith("`", i) -> {
                val end = text.indexOf('`', i + 1)
                if (end > i) {
                    withStyle(
                        SpanStyle(
                            fontFamily = FontFamily.Monospace,
                            fontSize = 13.sp,
                            color = AppColors.codeFg,
                            background = P.text.copy(alpha = 0.08f),
                        )
                    ) { append(text.substring(i + 1, end)) }
                    i = end + 1
                } else {
                    append(text[i]); i++
                }
            }
            text.startsWith("**", i) -> {
                val end = text.indexOf("**", i + 2)
                if (end > i) {
                    withStyle(SpanStyle(fontWeight = FontWeight.SemiBold)) {
                        append(text.substring(i + 2, end))
                    }
                    i = end + 2
                } else {
                    append(text[i]); i++
                }
            }
            text.startsWith("*", i) -> {
                val end = text.indexOf('*', i + 1)
                if (end > i) {
                    withStyle(SpanStyle(fontStyle = androidx.compose.ui.text.font.FontStyle.Italic)) {
                        append(text.substring(i + 1, end))
                    }
                    i = end + 1
                } else {
                    append(text[i]); i++
                }
            }
            else -> {
                append(text[i]); i++
            }
        }
    }
}
