package dev.valentinvera.plintel

import dev.valentinvera.plintel.domain.*

internal class FakeSessionConnection : SessionConnection {
  lateinit var emit: (SessionEvent) -> Unit
  val active = mutableListOf<ActiveSession>()
  val agents = mutableListOf<AgentInfo>()
  val saved = mutableListOf<SavedSession>()
  val calls = mutableListOf<String>()
  var snapshot: TranscriptSnapshot? = null
  var respond: (ULong, String?) -> Unit = { _, _ -> }
  var promptFailure: HostException? = null
  var replayGapOnAttach = false

  fun publish(value: TranscriptSnapshot) {
    snapshot = value
    emit(SessionEvent.TranscriptUpdated(value))
  }

  override suspend fun listAgents(): List<AgentInfo> {
    calls += "agents"
    return agents
  }

  override suspend fun activeSessions(): List<ActiveSession> {
    calls += "active"
    return active
  }

  private fun attach(info: ActiveSession): ActiveSession {
    snapshot = TranscriptSnapshot(
      info.hostSessionId, null, info.status, ConnectionState.Connected, emptyList(), info.pendingPermissions, null,
    )
    if (replayGapOnAttach) emit(SessionEvent.ReplayGap(info.hostSessionId, 0u, 4u, 8u))
    return info
  }

  override suspend fun startSession(project: String, agent: AgentKind): ActiveSession {
    calls += "start $project $agent"
    return attach(ActiveSession("new", project, agent, SessionState.READY, 0u))
  }

  override suspend fun reattachSession(hostSessionId: String): ActiveSession {
    calls += "attach $hostSessionId"
    return attach(active.single { it.hostSessionId == hostSessionId })
  }

  override suspend fun listSavedSessions(project: String, agent: AgentKind): List<SavedSession> {
    calls += "list $project $agent"
    return saved
  }

  override suspend fun loadSession(project: String, agent: AgentKind, sessionId: String): ActiveSession {
    calls += "load $project $agent $sessionId"
    return attach(ActiveSession("loaded", project, agent, SessionState.LOADING, 0u))
  }

  override suspend fun sendPrompt(text: String) {
    calls += "prompt $text"
    promptFailure?.let { throw it }
  }

  override suspend fun cancelTurn() { calls += "cancel" }
  override suspend fun stopSession() { calls += "stop" }
  override suspend fun respondPermission(requestId: ULong, optionId: String?) {
    calls += "respond $requestId $optionId"
    respond(requestId, optionId)
  }

  override suspend fun transcriptSnapshot(): TranscriptSnapshot? {
    calls += "snapshot"
    return snapshot
  }

  override suspend fun detachSession() {
    calls += "detach"
    snapshot = null
  }

  override suspend fun disconnect() { calls += "disconnect" }
}
