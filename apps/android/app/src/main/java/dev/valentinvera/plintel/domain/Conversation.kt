package dev.valentinvera.plintel.domain

data class AgentInfo(
  val kind: AgentKind,
  val name: String,
  val installed: Boolean,
  val version: String?,
  val launchable: Boolean,
)

data class SavedSession(
  val sessionId: String,
  val title: String?,
  val updatedAt: String?,
  val hostSessionId: String?,
)

data class PermissionOption(val optionId: String, val name: String, val kind: String)

sealed interface PermissionStatus {
  data object Pending : PermissionStatus
  data object Sending : PermissionStatus
  data class Answered(val optionName: String) : PermissionStatus
  data class AnsweredElsewhere(val optionName: String?) : PermissionStatus
  data object Cancelled : PermissionStatus
}

data class FileDiff(val path: String, val oldText: String?, val newText: String)

sealed interface ConnectionState {
  data object Connected : ConnectionState
  data class Reconnecting(val attempt: UInt) : ConnectionState
  data class Disconnected(val reason: String) : ConnectionState
}

enum class ExitReason { Stopped, Idle, AgentExited, Error }

sealed interface TranscriptItem {
  data class UserMessage(val id: ULong, val text: String) : TranscriptItem
  data class AgentMessage(val id: ULong, val text: String) : TranscriptItem
  data class AgentThought(val id: ULong, val text: String) : TranscriptItem
  data class ToolCall(
    val id: String,
    val title: String,
    val kind: String,
    val status: String,
    val locations: List<String>,
    val command: String?,
    val diffs: List<FileDiff>,
  ) : TranscriptItem
  data class Permission(
    val requestId: ULong,
    val toolCallId: String,
    val title: String,
    val options: List<PermissionOption>,
    val diffs: List<FileDiff>,
    val status: PermissionStatus,
  ) : TranscriptItem
  data class Notice(val id: ULong, val text: String) : TranscriptItem
  data class Error(val id: ULong, val message: String) : TranscriptItem
}

data class TranscriptSnapshot(
  val hostSessionId: String,
  val sessionId: String?,
  val status: SessionState,
  val connection: ConnectionState,
  val items: List<TranscriptItem>,
  val pendingPermissionCount: ULong,
  val exitReason: ExitReason?,
)

sealed interface SessionEvent {
  data class TranscriptUpdated(val snapshot: TranscriptSnapshot) : SessionEvent
  data class ConnectionChanged(val state: ConnectionState) : SessionEvent
  data class ReplayGap(
    val hostSessionId: String,
    val requestedAfterSeq: ULong,
    val earliestAvailableSeq: ULong,
    val latestSeq: ULong,
  ) : SessionEvent
  data class PermissionConflict(val hostSessionId: String, val requestId: ULong) : SessionEvent
  data class SessionExited(val hostSessionId: String, val reason: ExitReason) : SessionEvent
  data class Error(val message: String) : SessionEvent
}

/** A single subscription at a time. Detaching leaves the host session alive. */
interface SessionConnection {
  suspend fun listAgents(): List<AgentInfo>
  suspend fun activeSessions(): List<ActiveSession>
  suspend fun startSession(project: String, agent: AgentKind): ActiveSession
  suspend fun reattachSession(hostSessionId: String): ActiveSession
  suspend fun listSavedSessions(project: String, agent: AgentKind): List<SavedSession>
  suspend fun loadSession(project: String, agent: AgentKind, sessionId: String): ActiveSession
  suspend fun sendPrompt(text: String)
  suspend fun cancelTurn()
  suspend fun stopSession()
  suspend fun respondPermission(requestId: ULong, optionId: String?)
  suspend fun transcriptSnapshot(): TranscriptSnapshot?
  suspend fun detachSession()
  suspend fun disconnect()
}
