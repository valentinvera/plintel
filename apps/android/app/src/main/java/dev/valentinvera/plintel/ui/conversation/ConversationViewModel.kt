package dev.valentinvera.plintel.ui.conversation

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dev.valentinvera.plintel.data.EncryptedToken
import dev.valentinvera.plintel.data.HostStore
import dev.valentinvera.plintel.data.TokenCipher
import dev.valentinvera.plintel.domain.*
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

data class ConversationUiState(
  val agent: AgentKind? = null,
  val snapshot: TranscriptSnapshot? = null,
  val replayGap: Boolean = false,
  val agentChoices: List<AgentInfo> = emptyList(),
  val savedSessions: List<SavedSession>? = null,
  val composer: String = "",
  val busy: Boolean = false,
  val error: String? = null,
) {
  val connection get() = snapshot?.connection
  val status get() = snapshot?.status
  val exitReason get() = snapshot?.exitReason
  val isLive get() = !busy && connection == ConnectionState.Connected && status != SessionState.EXITED
  val canSend get() = isLive && status == SessionState.READY && snapshot?.pendingPermissionCount == 0uL
}

class ConversationViewModel(
  private val hostId: String,
  private val projectPath: String,
  private val hostSessionId: String?,
  agent: AgentKind?,
  private val gateway: HostGateway,
  private val store: HostStore,
  private val cipher: TokenCipher,
  private val io: CoroutineDispatcher = Dispatchers.IO,
) : ViewModel() {
  private val mutableState = MutableStateFlow(ConversationUiState(agent))
  val uiState = mutableState.asStateFlow()
  private var state: ConversationUiState
    get() = mutableState.value
    set(value) { mutableState.value = value }

  private var client: SessionConnection? = null
  private var operation: Job? = null
  private var attaching = false
  private var earlyGap: String? = null

  init {
    open()
  }

  private suspend fun connect(): SessionConnection {
    val saved = store.load().firstOrNull { it.id == hostId }
      ?: throw HostException(HostErrorKind.REQUEST, "Host not found")
    val token = withContext(io) {
      cipher.decrypt(EncryptedToken(saved.encryptedTokenBase64, saved.ivBase64))
    }
    // Publish ownership even if Back is pressed during the blocking handshake.
    return withContext(NonCancellable) {
      gateway.openSessionClient(saved.address, token) { event ->
        viewModelScope.launch { handleEvent(event) }
      }.also { client = it }
    }
  }

  // Serialize commands so switching sessions cannot redirect an in-flight action.
  private fun execute(block: suspend SessionConnection.() -> Unit) {
    if (state.busy) return
    state = state.copy(busy = true, error = null)
    operation = viewModelScope.launch {
      try {
        val connection = client ?: connect()
        ensureActive()
        connection.block()
      } catch (e: CancellationException) {
        throw e
      } catch (e: HostException) {
        state = state.copy(error = e.message)
      } catch (_: Exception) {
        state = state.copy(error = "Could not access the conversation. Check your host pairing and try again.")
      } finally {
        state = state.copy(busy = false)
      }
    }
  }

  fun open() = execute {
    val id = state.snapshot?.hostSessionId ?: hostSessionId ?: activeSessions().firstOrNull {
      it.project == projectPath && it.status != SessionState.EXITED
    }?.hostSessionId
    if (id != null) attach { reattachSession(id) } else chooseAgent()
  }

  private suspend fun SessionConnection.chooseAgent() {
    val choices = listAgents().filter { it.launchable }
    when (choices.size) {
      0 -> state = state.copy(error = "No launchable agents are available on this host.")
      1 -> attach { startSession(projectPath, choices.single().kind) }
      else -> state = state.copy(agentChoices = choices)
    }
  }

  fun startNewSession(agent: AgentKind? = null) = execute {
    state = state.copy(agentChoices = emptyList())
    if (agent == null) chooseAgent() else attach { startSession(projectPath, agent) }
  }

  fun openSavedSessions() {
    val agent = state.agent ?: return
    execute {
      val sessions = listSavedSessions(projectPath, agent)
      state = state.copy(savedSessions = sessions)
    }
  }

  fun loadSavedSession(saved: SavedSession) {
    val agent = state.agent ?: return
    execute {
      state = state.copy(savedSessions = null)
      attach {
        saved.hostSessionId?.let { reattachSession(it) }
          ?: loadSession(projectPath, agent, saved.sessionId)
      }
    }
  }

  private suspend fun SessionConnection.attach(request: suspend () -> ActiveSession) {
    val previous = state.snapshot
    if (previous != null) detachSession()
    attaching = true
    earlyGap = null
    try {
      val active = request()
      val sameSession = previous?.hostSessionId == active.hostSessionId
      state = state.copy(
        agent = active.agent,
        snapshot = TranscriptSnapshot(
          active.hostSessionId, null, active.status, ConnectionState.Connected,
          if (sameSession) previous.items else emptyList(), active.pendingPermissions, null,
        ),
        replayGap = earlyGap == active.hostSessionId || (sameSession && state.replayGap),
        composer = if (sameSession) state.composer else "",
      )
    } catch (e: HostException) {
      if (previous != null) {
        state = state.copy(snapshot = previous.copy(connection = ConnectionState.Disconnected(
          e.message ?: "Could not attach to session",
        )))
      }
      throw e
    } finally {
      attaching = false
    }
    refresh()
  }

  private suspend fun SessionConnection.refresh(): Boolean {
    val before = state.snapshot
    val latest = transcriptSnapshot() ?: return false
    if (latest.hostSessionId != before?.hostSessionId) return false
    // A streaming callback may already have delivered a newer snapshot.
    if (state.snapshot === before) state = state.copy(snapshot = latest)
    return true
  }

  fun onForeground() {
    val current = state.snapshot
    if (current == null) {
      if (hostSessionId != null && state.agentChoices.isEmpty()) open()
      return
    }
    if (current.status == SessionState.EXITED) return
    execute {
      if (current.connection is ConnectionState.Disconnected || !refresh() ||
        state.connection is ConnectionState.Disconnected
      ) {
        attach { reattachSession(current.hostSessionId) }
      }
    }
  }

  fun editComposer(text: String) {
    state = state.copy(composer = text)
  }

  fun sendPrompt(text: String) {
    if (text.isBlank() || !state.canSend) return
    execute {
      this.sendPrompt(text)
      if (state.composer == text) editComposer("")
    }
  }

  fun cancelTurn() {
    if (state.isLive && state.status == SessionState.RUNNING) execute { this.cancelTurn() }
  }

  fun stopSession() {
    if (state.isLive) execute { this.stopSession() }
  }

  fun respondPermission(requestId: ULong, optionId: String) {
    if (!state.isLive) return
    val card = state.snapshot?.items?.firstOrNull {
      it is TranscriptItem.Permission && it.requestId == requestId
    } as? TranscriptItem.Permission ?: return
    if (card.status != PermissionStatus.Pending || card.options.none { it.optionId == optionId }) return
    updatePermission(requestId, PermissionStatus.Sending)
    execute {
      try {
        this.respondPermission(requestId, optionId)
      } catch (e: HostException) {
        if (e.kind != HostErrorKind.CONFLICT) {
          updatePermission(requestId, PermissionStatus.Pending)
          throw e
        }
        updatePermission(requestId, PermissionStatus.AnsweredElsewhere(null))
      }
      refresh()
    }
  }

  private fun updatePermission(id: ULong, status: PermissionStatus) {
    val current = state.snapshot ?: return
    val items = current.items.map {
      if (it is TranscriptItem.Permission && it.requestId == id &&
        (it.status == PermissionStatus.Pending || it.status == PermissionStatus.Sending)
      ) it.copy(status = status) else it
    }
    state = state.copy(snapshot = current.copy(items = items))
  }

  private fun handleEvent(event: SessionEvent) {
    // Rust may replay history before start/reattach returns. The initial
    // snapshot includes that history, but the gap marker is event-only.
    if (attaching) {
      if (event is SessionEvent.ReplayGap) earlyGap = event.hostSessionId
      return
    }
    val current = state.snapshot ?: return
    val id = current.hostSessionId
    when (event) {
      is SessionEvent.TranscriptUpdated -> if (event.snapshot.hostSessionId == id) {
        state = state.copy(snapshot = event.snapshot)
      }
      is SessionEvent.ConnectionChanged -> state = state.copy(snapshot = current.copy(connection = event.state))
      is SessionEvent.ReplayGap -> if (event.hostSessionId == id) state = state.copy(replayGap = true)
      is SessionEvent.PermissionConflict -> if (event.hostSessionId == id) {
        updatePermission(event.requestId, PermissionStatus.AnsweredElsewhere(null))
      }
      is SessionEvent.SessionExited -> if (event.hostSessionId == id) {
        state = state.copy(snapshot = current.copy(status = SessionState.EXITED, exitReason = event.reason))
      }
      is SessionEvent.Error -> state = state.copy(error = event.message)
    }
  }

  fun dismissDialogs() {
    state = state.copy(agentChoices = emptyList(), savedSessions = null)
  }

  fun dismissGap() { state = state.copy(replayGap = false) }
  fun dismissError() { state = state.copy(error = null) }

  override fun onCleared() {
    // viewModelScope has been cancelled. Wait for native calls to finish before
    // freeing the client, and always leave the agent running on the host.
    CoroutineScope(Dispatchers.Main.immediate).launch {
      operation?.join()
      val connection = client ?: return@launch
      try {
        connection.detachSession()
      } finally {
        connection.disconnect()
      }
    }
  }
}
