package dev.valentinvera.plintel.ui.conversation

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.valentinvera.plintel.domain.*
import kotlinx.coroutines.launch

@Composable
internal fun Transcript(
  snapshot: TranscriptSnapshot,
  enabled: Boolean,
  respond: (ULong, String) -> Unit,
) {
  val list = rememberLazyListState()
  val scope = rememberCoroutineScope()
  var following by rememberSaveable { mutableStateOf(true) }
  // Reverse layout anchors a growing final message to the bottom, even when
  // it exceeds the viewport. Stable keys hold the reading position further up.
  LaunchedEffect(list) {
    snapshotFlow { list.isScrollInProgress to list.canScrollBackward }.collect { (moving, away) ->
      if (moving || !away) following = !away
    }
  }
  LaunchedEffect(snapshot.items.size) {
    if (following && !list.isScrollInProgress) list.scrollToItem(0)
  }
  BoxWithConstraints(Modifier.fillMaxSize()) {
    // Keep the gutters inside the scrollable viewport.
    val gutter = maxOf(16.dp, (maxWidth - ConversationContentWidth) / 2)
    if (snapshot.items.isEmpty()) {
      Text(
        when (snapshot.status) {
          SessionState.STARTING -> "Starting agent…"
          SessionState.LOADING -> "Loading session…"
          SessionState.RUNNING -> "Working…"
          SessionState.EXITED -> "No messages"
          SessionState.READY -> "Send a message to get started"
        },
        modifier = Modifier.align(Alignment.Center),
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        style = MaterialTheme.typography.bodyMedium,
      )
    }
    LazyColumn(
      state = list,
      modifier = Modifier.fillMaxSize().testTag("transcript"),
      reverseLayout = true,
      contentPadding = PaddingValues(horizontal = gutter, vertical = 16.dp),
      verticalArrangement = Arrangement.spacedBy(12.dp, Alignment.Top),
    ) {
      items(snapshot.items.asReversed(), key = { it.itemKey() }) { item ->
        when (item) {
          is TranscriptItem.UserMessage -> Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
            Surface(
              modifier = Modifier.widthIn(max = 340.dp).padding(start = 28.dp),
              shape = RoundedCornerShape(16.dp, 16.dp, 4.dp, 16.dp),
              color = MaterialTheme.colorScheme.secondaryContainer,
            ) {
              SelectionContainer { Text(item.text, Modifier.padding(horizontal = 14.dp, vertical = 10.dp)) }
            }
          }
          is TranscriptItem.AgentMessage -> AgentMarkdown(item.text)
          is TranscriptItem.AgentThought -> Thought(item.text)
          is TranscriptItem.ToolCall -> Tool(item)
          is TranscriptItem.Permission -> PermissionCard(item, enabled, respond)
          is TranscriptItem.Notice -> Text(
            item.text, color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodySmall,
          )
          is TranscriptItem.Error -> Surface(
            color = MaterialTheme.colorScheme.errorContainer,
            contentColor = MaterialTheme.colorScheme.onErrorContainer,
            shape = MaterialTheme.shapes.medium,
          ) { Text(item.message, Modifier.padding(12.dp), style = MaterialTheme.typography.bodyMedium) }
        }
      }
    }
    if (!following) {
      ElevatedAssistChip(
        onClick = { scope.launch { list.scrollToItem(0); following = true } },
        label = { Text("Jump to bottom") },
        modifier = Modifier.align(Alignment.BottomCenter).padding(8.dp).testTag("jump_to_bottom"),
      )
    }
  }
}

private fun TranscriptItem.itemKey() = when (this) {
  is TranscriptItem.UserMessage -> "user-$id"
  is TranscriptItem.AgentMessage -> "agent-$id"
  is TranscriptItem.AgentThought -> "thought-$id"
  is TranscriptItem.ToolCall -> "tool-$id"
  is TranscriptItem.Permission -> "perm-$requestId"
  is TranscriptItem.Notice -> "notice-$id"
  is TranscriptItem.Error -> "err-$id"
}

@Composable
internal fun BadgeLabel(label: String) {
  Surface(shape = RoundedCornerShape(50), color = MaterialTheme.colorScheme.surfaceContainerHighest) {
    Text(label, Modifier.padding(horizontal = 8.dp, vertical = 2.dp), style = MaterialTheme.typography.labelSmall)
  }
}

@Composable
private fun Thought(text: String) {
  var expanded by rememberSaveable { mutableStateOf(false) }
  Surface(
    onClick = { expanded = !expanded },
    shape = MaterialTheme.shapes.medium,
    color = MaterialTheme.colorScheme.surfaceContainerLow,
    modifier = Modifier.fillMaxWidth(),
  ) {
    Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
      Text(if (expanded) "Thought ▴" else "Thought ▾", style = MaterialTheme.typography.labelMedium)
      Text(
        text, maxLines = if (expanded) Int.MAX_VALUE else 1, overflow = TextOverflow.Ellipsis,
        color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodySmall,
      )
    }
  }
}

@Composable
private fun Tool(tool: TranscriptItem.ToolCall) {
  OutlinedCard(Modifier.fillMaxWidth()) {
    Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
      Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(tool.title, Modifier.weight(1f), style = MaterialTheme.typography.titleSmall)
        BadgeLabel(listOf(tool.kind, tool.status).filter { it.isNotBlank() }.joinToString(" · "))
      }
      tool.command?.let { CodeBlock(it) }
      tool.locations.forEach {
        Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
      }
      Diffs(tool.diffs)
    }
  }
}

@Composable
private fun PermissionCard(
  card: TranscriptItem.Permission,
  enabled: Boolean,
  respond: (ULong, String) -> Unit,
) {
  val pending = card.status == PermissionStatus.Pending
  OutlinedCard(
    modifier = Modifier.fillMaxWidth().testTag("permission_${card.requestId}"),
    border = BorderStroke(1.dp, if (pending) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.outline),
  ) {
    Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
      Text("Permission", style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
      Text(card.title, style = MaterialTheme.typography.titleSmall)
      Diffs(card.diffs)
      when (val status = card.status) {
        PermissionStatus.Pending, PermissionStatus.Sending -> {
          if (!pending) Text("Sending…", style = MaterialTheme.typography.bodySmall)
          card.options.forEach { option ->
            OutlinedButton(
              enabled = enabled && pending,
              onClick = { respond(card.requestId, option.optionId) },
              modifier = Modifier.fillMaxWidth().testTag("permission_${card.requestId}_${option.optionId}"),
              shape = MaterialTheme.shapes.small,
            ) { Text(option.name) }
          }
        }
        is PermissionStatus.Answered -> BadgeLabel("Answered · ${status.optionName}")
        is PermissionStatus.AnsweredElsewhere -> BadgeLabel(
          listOfNotNull("Answered on another device", status.optionName).joinToString(" · "),
        )
        PermissionStatus.Cancelled -> BadgeLabel("Cancelled")
      }
    }
  }
}

@Composable
private fun Diffs(diffs: List<FileDiff>) {
  diffs.forEach { diff ->
    var expanded by rememberSaveable(diff.path) { mutableStateOf(false) }
    Text(
      (if (expanded) "Hide changes · " else "Show changes · ") + diff.path,
      modifier = Modifier.fillMaxWidth().clickable { expanded = !expanded }.padding(vertical = 10.dp),
      style = MaterialTheme.typography.labelMedium,
    )
    if (expanded) {
      diff.oldText?.let { DiffText(it, added = false) }
      DiffText(diff.newText, added = true)
    }
  }
}

@Composable
private fun DiffText(text: String, added: Boolean) {
  val prefix = if (added) "+ " else "− "
  val lines = remember(text, added) { text.lineSequence().joinToString("\n") { prefix + it } }
  val background = if (added) dev.valentinvera.plintel.ui.theme.ColorSuccess.copy(alpha = 0.14f)
    else MaterialTheme.colorScheme.errorContainer
  Surface(color = background, contentColor = MaterialTheme.colorScheme.onSurface, shape = MaterialTheme.shapes.small) {
    MonoText(lines)
  }
}

@Composable
internal fun CodeBlock(code: String) {
  Surface(shape = MaterialTheme.shapes.small, color = MaterialTheme.colorScheme.surfaceContainer) {
    MonoText(code)
  }
}

@Composable
private fun MonoText(text: String) {
  Text(
    text, Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(10.dp),
    fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.bodySmall,
  )
}
