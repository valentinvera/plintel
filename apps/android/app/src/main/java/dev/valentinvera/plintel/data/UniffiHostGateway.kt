package dev.valentinvera.plintel.data

import dev.valentinvera.plintel.domain.*
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import uniffi.plintel_mobile.*

/** Every blocking call, including closing the subscription, runs on [Dispatchers.IO]. */
class UniffiHostGateway : HostGateway {
  override suspend fun openSessionClient(
    address: String,
    token: String,
    timeoutMs: ULong,
    onEvent: (SessionEvent) -> Unit,
  ): SessionConnection = nativeCall {
    val listener = object : MobileEventListener {
      override fun onEvent(event: MobileEvent) = onEvent(event.toDomain())
    }
    UniffiHostConnection(MobileClient.connect(address, token, timeoutMs, listener))
  }

  override suspend fun probeHost(
    address: String,
    token: String,
    timeoutMs: ULong,
  ): HostInfo = nativeCall {
    uniffi.plintel_mobile.probeHost(address, token, timeoutMs).toHostInfo()
  }

  override suspend fun <T> withClient(
    address: String,
    token: String,
    timeoutMs: ULong,
    block: suspend (HostConnection) -> T,
  ): T = nativeCall {
    MobileClient.connect(address, token, timeoutMs, NoopEventListener).use { client ->
      try {
        block(UniffiHostConnection(client))
      } finally {
        client.disconnect()
      }
    }
  }
}

private suspend fun <T> nativeCall(block: suspend () -> T): T = withContext(Dispatchers.IO) {
  try {
    block()
  } catch (e: MobileException) {
    throw e.toHostException()
  }
}

private class UniffiHostConnection(private val client: MobileClient) : HostConnection, SessionConnection {
  override suspend fun listProjects() = nativeCall {
    val list = client.listProjects()
    ProjectsList(list.projectsDir, list.projects.map { it.toProject() })
  }

  override suspend fun createProject(name: String) = nativeCall { client.createProject(name).toProject() }

  override suspend fun openProject(path: String) = nativeCall { client.openProject(path).toProject() }

  override suspend fun activeSessions() = nativeCall { client.activeSessions().map { it.toActiveSession() } }

  override suspend fun listAgents() = nativeCall {
    client.listAgents().map { AgentInfo(it.kind.toDomain(), it.name, it.installed, it.version, it.launchable) }
  }

  override suspend fun startSession(project: String, agent: AgentKind) = nativeCall {
    client.startSession(project, agent.toMobile()).toActiveSession()
  }

  override suspend fun reattachSession(hostSessionId: String) = nativeCall {
    client.reattachSession(hostSessionId).toActiveSession()
  }

  override suspend fun listSavedSessions(project: String, agent: AgentKind) = nativeCall {
    client.listSavedSessions(project, agent.toMobile()).map {
      SavedSession(it.sessionId, it.title, it.updatedAt, it.hostSessionId)
    }
  }

  override suspend fun loadSession(project: String, agent: AgentKind, sessionId: String) = nativeCall {
    client.loadSession(project, agent.toMobile(), sessionId).toActiveSession()
  }

  override suspend fun sendPrompt(text: String) = nativeCall { client.sendPrompt(text) }
  override suspend fun cancelTurn() = nativeCall { client.cancelTurn() }
  override suspend fun stopSession() = nativeCall { client.stopSession() }
  override suspend fun respondPermission(requestId: ULong, optionId: String?) = nativeCall {
    client.respondPermission(requestId, optionId)
  }

  override suspend fun transcriptSnapshot() = nativeCall { client.transcriptSnapshot()?.toDomain() }
  override suspend fun detachSession() = nativeCall { client.detachSession() }
  override suspend fun disconnect() = nativeCall { client.use { it.disconnect() } }
}

private object NoopEventListener : MobileEventListener {
  override fun onEvent(event: MobileEvent) = Unit
}

private fun MobileHostInfo.toHostInfo() = HostInfo(
  protocolVersion = protocolVersion,
  hostId = hostId,
  hostName = hostName,
  hostVersion = hostVersion,
  os = os,
  projectsDir = projectsDir,
)

private fun MobileProjectInfo.toProject() = Project(path = path, name = name)

private fun MobileSessionInfo.toActiveSession() = ActiveSession(
  hostSessionId = hostSessionId,
  project = project,
  agent = agent.toDomain(),
  status = status.toDomain(),
  pendingPermissions = pendingPermissions,
)

private fun MobileAgentKind.toDomain(): AgentKind = when (this) {
  MobileAgentKind.CODEX -> AgentKind.CODEX
  MobileAgentKind.OPEN_CODE -> AgentKind.OPEN_CODE
  MobileAgentKind.CLAUDE_CODE -> AgentKind.CLAUDE_CODE
}

private fun MobileSessionState.toDomain(): SessionState = when (this) {
  MobileSessionState.STARTING -> SessionState.STARTING
  MobileSessionState.LOADING -> SessionState.LOADING
  MobileSessionState.READY -> SessionState.READY
  MobileSessionState.RUNNING -> SessionState.RUNNING
  MobileSessionState.EXITED -> SessionState.EXITED
}

private fun MobileException.toHostException(): HostException = when (this) {
  is MobileException.Unauthorized ->
    HostException(HostErrorKind.UNAUTHORIZED, "Invalid pairing token")

  is MobileException.InvalidAddress ->
    HostException(HostErrorKind.INVALID_ADDRESS, `reason`)

  is MobileException.Connect ->
    HostException(HostErrorKind.UNREACHABLE, "Could not reach host")

  is MobileException.Handshake ->
    HostException(HostErrorKind.UNREACHABLE, "WebSocket handshake failed")

  is MobileException.Timeout ->
    HostException(HostErrorKind.UNREACHABLE, "Operation timed out")

  is MobileException.Disconnected ->
    HostException(HostErrorKind.UNREACHABLE, "Host disconnected")

  is MobileException.Host ->
    when (code) {
      MobileErrorCode.UNAUTHENTICATED -> HostException(HostErrorKind.UNAUTHORIZED, "Invalid pairing token")
      MobileErrorCode.CONFLICT -> HostException(HostErrorKind.CONFLICT, detail)
      else -> HostException(
        HostErrorKind.REQUEST,
        detail.ifBlank { "Host request failed" },
      )
    }

  is MobileException.Conflict ->
    HostException(HostErrorKind.CONFLICT, detail)

  is MobileException.ProtocolMismatch ->
    HostException(HostErrorKind.REQUEST, "Incompatible host protocol version")

  is MobileException.InvalidFrame ->
    HostException(HostErrorKind.REQUEST, "Invalid protocol frame")

  is MobileException.RequestTooLarge ->
    HostException(HostErrorKind.REQUEST, "Request too large")

  is MobileException.NoActiveSession ->
    HostException(HostErrorKind.REQUEST, "No active session")

  is MobileException.AlreadyClosed ->
    HostException(HostErrorKind.REQUEST, "Client already closed")
}

private fun AgentKind.toMobile() = when (this) {
  AgentKind.CODEX -> MobileAgentKind.CODEX
  AgentKind.OPEN_CODE -> MobileAgentKind.OPEN_CODE
  AgentKind.CLAUDE_CODE -> MobileAgentKind.CLAUDE_CODE
}

private fun MobileEvent.toDomain(): SessionEvent = when (this) {
  is MobileEvent.ConnectionChanged -> SessionEvent.ConnectionChanged(state.toDomain())
  is MobileEvent.TranscriptUpdated -> SessionEvent.TranscriptUpdated(snapshot.toDomain())
  is MobileEvent.ReplayGap -> SessionEvent.ReplayGap(
    hostSessionId, requestedAfterSeq, earliestAvailableSeq, latestSeq,
  )
  is MobileEvent.PermissionConflict -> SessionEvent.PermissionConflict(hostSessionId, requestId)
  is MobileEvent.SessionExited -> SessionEvent.SessionExited(hostSessionId, reason.toDomain())
  is MobileEvent.Error -> SessionEvent.Error(message)
}

private fun MobileTranscriptSnapshot.toDomain() = TranscriptSnapshot(
  hostSessionId, sessionId, status.toDomain(), connection.toDomain(),
  items.map { it.toDomain() }, pendingPermissionCount, exitReason?.toDomain(),
)

private fun MobileConnectionState.toDomain(): ConnectionState = when (this) {
  MobileConnectionState.Connected -> ConnectionState.Connected
  is MobileConnectionState.Reconnecting -> ConnectionState.Reconnecting(attempt)
  is MobileConnectionState.Disconnected -> ConnectionState.Disconnected(reason)
}

private fun MobileExitReason.toDomain() = when (this) {
  MobileExitReason.STOPPED, MobileExitReason.SHUTDOWN -> ExitReason.Stopped
  MobileExitReason.IDLE -> ExitReason.Idle
  MobileExitReason.AGENT_EXITED -> ExitReason.AgentExited
  MobileExitReason.LOAD_FAILED -> ExitReason.Error
}

private fun MobileTranscriptItem.toDomain(): TranscriptItem = when (this) {
  is MobileTranscriptItem.UserMessage -> TranscriptItem.UserMessage(id, text)
  is MobileTranscriptItem.AgentMessage -> TranscriptItem.AgentMessage(id, text)
  is MobileTranscriptItem.AgentThought -> TranscriptItem.AgentThought(id, text)
  is MobileTranscriptItem.ToolCall -> TranscriptItem.ToolCall(
    id, title, kind, status, locations, command, diffs.map { it.toDomain() },
  )
  is MobileTranscriptItem.Permission -> TranscriptItem.Permission(
    requestId, toolCallId, title,
    options.map { PermissionOption(it.optionId, it.name, it.kind) },
    diffs.map { it.toDomain() }, status.toDomain(),
  )
  is MobileTranscriptItem.Notice -> TranscriptItem.Notice(id, text)
  is MobileTranscriptItem.Error -> TranscriptItem.Error(id, message)
}

private fun MobileFileDiff.toDomain() = FileDiff(path, oldText, newText)

private fun MobilePermissionStatus.toDomain(): PermissionStatus = when (this) {
  MobilePermissionStatus.Pending -> PermissionStatus.Pending
  MobilePermissionStatus.Sending -> PermissionStatus.Sending
  is MobilePermissionStatus.Answered -> PermissionStatus.Answered(optionName)
  is MobilePermissionStatus.AnsweredElsewhere -> PermissionStatus.AnsweredElsewhere(optionName)
  MobilePermissionStatus.Cancelled -> PermissionStatus.Cancelled
}
