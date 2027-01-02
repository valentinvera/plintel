package dev.valentinvera.plintel.ui.conversation

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp

@Composable
internal fun AgentMarkdown(text: String) {
  val blocks = remember(text) { markdownBlocks(text) }
  val background = MaterialTheme.colorScheme.secondaryContainer
  SelectionContainer {
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
      blocks.forEach { block ->
        if (block.code) {
          CodeBlock(block.text)
        } else {
          Text(remember(block.text, background) { inlineMarkdown(block.text, background) })
        }
      }
    }
  }
}

internal data class MarkdownBlock(val text: String, val code: Boolean)

// Keep an unfinished fence open as tokens stream in. Only line-leading fences
// switch modes, and their optional language labels stay out of the code.
internal fun markdownBlocks(text: String): List<MarkdownBlock> {
  if (!text.contains("```")) return listOf(MarkdownBlock(text, false))
  return buildList {
    var code = false
    var start = 0
    var index = 0
    fun emit(end: Int) {
      val part = text.substring(start, end).trim('\r', '\n')
      if (part.isNotEmpty()) add(MarkdownBlock(part, code))
    }
    while (index < text.length) {
      val end = text.indexOf('\n', index).let { if (it == -1) text.length else it }
      if (text.startsWith("```", index)) {
        emit(index)
        code = !code
        start = (end + 1).coerceAtMost(text.length)
      }
      index = end + 1
    }
    emit(text.length)
  }
}

internal fun inlineMarkdown(text: String, background: Color) = buildAnnotatedString {
  var start = 0
  var index = 0
  while (index < text.length) {
    val marker = when {
      text[index] == '`' -> "`"
      text.startsWith("**", index) -> "**"
      else -> { index++; continue }
    }
    val content = index + marker.length
    val end = text.indexOf(marker, content)
    if (end <= content) {
      index = content
      continue
    }
    append(text, start, index)
    val style = if (marker == "`") SpanStyle(fontFamily = FontFamily.Monospace, background = background)
      else SpanStyle(fontWeight = FontWeight.Bold)
    withStyle(style) { append(text, content, end) }
    index = end + marker.length
    start = index
  }
  append(text, start, text.length)
}
