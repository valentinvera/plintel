@file:OptIn(ExperimentalMaterial3Api::class)

package dev.valentinvera.plintel.ui.conversation

import androidx.compose.foundation.LocalIndication
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.Send
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.isAltPressed
import androidx.compose.ui.input.key.isCtrlPressed
import androidx.compose.ui.input.key.isMetaPressed
import androidx.compose.ui.input.key.isShiftPressed
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.valentinvera.plintel.R
import dev.valentinvera.plintel.domain.*
import dev.valentinvera.plintel.ui.agentLabel
import dev.valentinvera.plintel.ui.isHoveredOrFocused
import dev.valentinvera.plintel.ui.shouldSubmitComposerOnEnter
import dev.valentinvera.plintel.ui.stateLabel

internal val ConversationContentWidth = 820.dp

@Composable
fun ConversationScreen(
  projectName: String,
  viewModel: ConversationViewModel,
  onBack: () -> Unit,
  showBackButton: Boolean = true,
) {
  val state = viewModel.uiState.collectAsStateWithLifecycle().value
  val lifecycle = LocalLifecycleOwner.current.lifecycle
  DisposableEffect(lifecycle, viewModel) {
    var resumed = false
    val observer = LifecycleEventObserver { _, event ->
      if (event == Lifecycle.Event.ON_RESUME) {
        if (resumed) viewModel.onForeground()
        resumed = true
      }
    }
    lifecycle.addObserver(observer)
    onDispose { lifecycle.removeObserver(observer) }
  }

  Scaffold(
    topBar = { ConversationBar(projectName, state, viewModel, onBack, showBackButton) },
    bottomBar = {
      if (state.snapshot != null && state.status != SessionState.EXITED) Composer(state, viewModel)
    },
  ) { padding ->
    Column(Modifier.fillMaxSize().padding(padding)) {
      if (state.busy) LinearProgressIndicator(Modifier.fillMaxWidth())
      val snapshot = state.snapshot
      if (snapshot == null) {
        Column(
          Modifier.fillMaxSize().padding(24.dp),
          horizontalAlignment = Alignment.CenterHorizontally,
          verticalArrangement = Arrangement.spacedBy(16.dp, Alignment.CenterVertically),
        ) {
          when {
            state.busy -> Text("Opening conversation…")
            state.error != null -> {
              Text(state.error, color = MaterialTheme.colorScheme.error)
              Button(onClick = viewModel::open) { Text("Retry") }
            }
            else -> Button(onClick = { viewModel.startNewSession() }) { Text("Choose agent") }
          }
        }
      } else {
        SessionBanners(state, viewModel)
        key(snapshot.hostSessionId) {
          Transcript(snapshot, state.isLive, viewModel::respondPermission)
        }
      }
    }
  }
  SessionDialogs(state, viewModel)
}

@Composable
private fun ConversationBar(
  name: String,
  state: ConversationUiState,
  viewModel: ConversationViewModel,
  onBack: () -> Unit,
  showBackButton: Boolean,
) {
  var menu by remember { mutableStateOf(false) }
  var confirmStop by rememberSaveable(state.snapshot?.hostSessionId) { mutableStateOf(false) }
  TopAppBar(
    navigationIcon = {
      if (showBackButton) {
        IconButton(onClick = onBack, modifier = Modifier.testTag("back")) {
          Icon(Icons.AutoMirrored.Filled.ArrowBack, stringResource(R.string.back))
        }
      }
    },
    title = {
      Column {
        Text(name, maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.titleMedium)
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
          state.agent?.let { Text(agentLabel(it), style = MaterialTheme.typography.bodySmall) }
          state.status?.let { BadgeLabel(stateLabel(it)) }
        }
      }
    },
    actions = {
      IconButton(onClick = { menu = true }, modifier = Modifier.testTag("conversation_menu")) {
        Icon(Icons.Default.MoreVert, "Conversation actions")
      }
      DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
        DropdownMenuItem(
          text = { Text("Saved sessions") },
          modifier = Modifier.testTag("saved_sessions"),
          enabled = !state.busy && state.agent != null,
          onClick = { menu = false; viewModel.openSavedSessions() },
        )
        DropdownMenuItem(
          text = { Text("New session") },
          modifier = Modifier.testTag("new_session"),
          enabled = !state.busy,
          onClick = { menu = false; viewModel.startNewSession() },
        )
        HorizontalDivider()
        DropdownMenuItem(
          text = { Text("Stop session") },
          modifier = Modifier.testTag("stop_session"),
          enabled = state.isLive,
          onClick = { menu = false; confirmStop = true },
        )
      }
    },
  )
  if (confirmStop) {
    AlertDialog(
      onDismissRequest = { confirmStop = false },
      title = { Text("Stop session?") },
      text = { Text("This ends the session on the host for everyone connected.") },
      confirmButton = {
        TextButton(
          onClick = { confirmStop = false; viewModel.stopSession() },
          enabled = state.isLive,
          modifier = Modifier.testTag("confirm_stop_session"),
        ) { Text("Stop session", color = MaterialTheme.colorScheme.error) }
      },
      dismissButton = {
        TextButton(onClick = { confirmStop = false }) { Text(stringResource(R.string.cancel)) }
      },
    )
  }
}

@Composable
private fun SessionDialogs(state: ConversationUiState, viewModel: ConversationViewModel) {
  val agents = state.agentChoices
  val saved = state.savedSessions
  if (agents.isEmpty() && saved == null) return
  AlertDialog(
    onDismissRequest = viewModel::dismissDialogs,
    title = { Text(if (saved != null) "Saved sessions" else "Choose an agent") },
    text = {
      LazyColumn(Modifier.fillMaxWidth().heightIn(max = 400.dp)) {
        items(agents, key = { it.kind.name }) { agent ->
          Choice(agent.name, agent.version, "agent_${agent.kind}") { viewModel.startNewSession(agent.kind) }
        }
        if (saved != null) {
          if (saved.isEmpty()) item { Text("No saved sessions for this agent.") }
          items(saved, key = { it.sessionId }) { session ->
            Choice(
              session.title?.takeIf { it.isNotBlank() } ?: session.sessionId,
              listOfNotNull(session.updatedAt, session.hostSessionId?.let { "Active" }).joinToString(" · "),
              "saved_${session.sessionId}",
            ) { viewModel.loadSavedSession(session) }
          }
        }
      }
    },
    confirmButton = {
      TextButton(onClick = viewModel::dismissDialogs) { Text(stringResource(R.string.cancel)) }
    },
  )
}

@Composable
private fun Choice(title: String, detail: String?, tag: String, onClick: () -> Unit) {
  val interactions = remember { MutableInteractionSource() }
  val tint = if (interactions.isHoveredOrFocused()) {
    MaterialTheme.colorScheme.onSurface.copy(alpha = 0.06f)
  } else {
    Color.Transparent
  }
  Column(
    Modifier.fillMaxWidth().testTag(tag)
      .background(tint, MaterialTheme.shapes.small)
      .clickable(interactionSource = interactions, indication = LocalIndication.current, onClick = onClick)
      .padding(vertical = 14.dp),
  ) {
    Text(title, style = MaterialTheme.typography.titleSmall)
    if (!detail.isNullOrBlank()) Text(detail, style = MaterialTheme.typography.bodySmall)
  }
  HorizontalDivider()
}

@Composable
private fun SessionBanners(state: ConversationUiState, viewModel: ConversationViewModel) {
  when (val connection = state.connection) {
    is ConnectionState.Reconnecting -> Banner("Reconnecting (attempt ${connection.attempt})…")
    is ConnectionState.Disconnected -> Banner("Disconnected: ${connection.reason}", "Reconnect") {
      viewModel.open()
    }
    else -> Unit
  }
  if (state.replayGap) {
    Banner("Some earlier messages were skipped while reconnecting", "Dismiss", viewModel::dismissGap)
  }
  state.exitReason?.let {
    val reason = when (it) {
      ExitReason.Stopped -> "Session stopped"
      ExitReason.Idle -> "Session closed due to inactivity"
      ExitReason.AgentExited -> "Agent exited"
      ExitReason.Error -> "Session ended with error"
    }
    Banner(reason, "Start new session") { viewModel.startNewSession() }
  }
  state.error?.let {
    if (it != (state.connection as? ConnectionState.Disconnected)?.reason) {
      Banner(it, "Dismiss", viewModel::dismissError)
    }
  }
}

@Composable
private fun Banner(text: String, action: String? = null, onClick: () -> Unit = {}) {
  Surface(color = MaterialTheme.colorScheme.surfaceContainer, modifier = Modifier.fillMaxWidth()) {
    Row(Modifier.padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
      Text(text, Modifier.weight(1f).padding(vertical = 8.dp), style = MaterialTheme.typography.bodySmall)
      if (action != null) TextButton(onClick = onClick) { Text(action) }
    }
  }
}

@Composable
private fun Composer(state: ConversationUiState, viewModel: ConversationViewModel) {
  val canSend = state.canSend && state.composer.isNotBlank()
  Surface {
    Row(
      Modifier.fillMaxWidth().navigationBarsPadding().imePadding().padding(12.dp)
        .wrapContentWidth().widthIn(max = ConversationContentWidth).fillMaxWidth(),
      horizontalArrangement = Arrangement.spacedBy(6.dp),
      verticalAlignment = Alignment.Bottom,
    ) {
      OutlinedTextField(
        value = state.composer,
        onValueChange = viewModel::editComposer,
        placeholder = { Text("Message agent…", maxLines = 1, overflow = TextOverflow.Ellipsis) },
        modifier = Modifier.weight(1f).testTag("composer_input").onPreviewKeyEvent { event ->
          val submit = shouldSubmitComposerOnEnter(
            isKeyDown = event.type == KeyEventType.KeyDown,
            isEnterKey = event.key == Key.Enter || event.key == Key.NumPadEnter,
            isShiftPressed = event.isShiftPressed,
            isCtrlPressed = event.isCtrlPressed,
            isAltPressed = event.isAltPressed,
            isMetaPressed = event.isMetaPressed,
            canSend = canSend,
          )
          if (submit) viewModel.sendPrompt(state.composer)
          submit
        },
        maxLines = 5,
        shape = RoundedCornerShape(16.dp),
      )
      if (state.status == SessionState.RUNNING) {
        TextButton(
          onClick = viewModel::cancelTurn,
          enabled = state.isLive,
          modifier = Modifier.testTag("cancel_turn"),
        ) { Text("Cancel turn") }
      }
      FilledIconButton(
        onClick = { viewModel.sendPrompt(state.composer) },
        enabled = canSend,
        modifier = Modifier.testTag("send_prompt"),
      ) { Icon(Icons.AutoMirrored.Filled.Send, "Send") }
    }
  }
}
