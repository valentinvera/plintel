package dev.valentinvera.plintel.data

import dev.valentinvera.plintel.domain.ActiveSession
import dev.valentinvera.plintel.domain.AgentKind
import dev.valentinvera.plintel.domain.HostConnection
import dev.valentinvera.plintel.domain.HostErrorKind
import dev.valentinvera.plintel.domain.HostException
import dev.valentinvera.plintel.domain.HostGateway
import dev.valentinvera.plintel.domain.HostInfo
import dev.valentinvera.plintel.domain.Project
import dev.valentinvera.plintel.domain.ProjectsList
import dev.valentinvera.plintel.domain.SessionState
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import uniffi.plintel_mobile.MobileClient
import uniffi.plintel_mobile.MobileErrorCode
import uniffi.plintel_mobile.MobileEvent
import uniffi.plintel_mobile.MobileEventListener
import uniffi.plintel_mobile.MobileException

/**
 * The only class that talks to the UniFFI-generated `uniffi.plintel_mobile`
 * bindings. Every native call is dispatched to [Dispatchers.IO].
 */
class UniffiHostGateway : HostGateway {

    override suspend fun probeHost(
        address: String,
        token: String,
        timeoutMs: ULong,
    ): HostInfo = withContext(Dispatchers.IO) {
        try {
            uniffi.plintel_mobile.probeHost(address, token, timeoutMs).toHostInfo()
        } catch (e: MobileException) {
            throw e.toHostException()
        }
    }

    override suspend fun <T> withClient(
        address: String,
        token: String,
        timeoutMs: ULong,
        block: suspend (HostConnection) -> T,
    ): T = withContext(Dispatchers.IO) {
        val client = try {
            MobileClient.connect(address, token, timeoutMs, NoopEventListener)
        } catch (e: MobileException) {
            throw e.toHostException()
        }
        client.use {
            try {
                block(UniffiHostConnection(client))
            } finally {
                client.disconnect()
            }
        }
    }
}

private class UniffiHostConnection(private val client: MobileClient) : HostConnection {

    override suspend fun listProjects(): ProjectsList = withContext(Dispatchers.IO) {
        try {
            client.listProjects().let { ProjectsList(it.projectsDir, it.projects.map { p -> p.toProject() }) }
        } catch (e: MobileException) {
            throw e.toHostException()
        }
    }

    override suspend fun createProject(name: String): Project = withContext(Dispatchers.IO) {
        try {
            client.createProject(name).toProject()
        } catch (e: MobileException) {
            throw e.toHostException()
        }
    }

    override suspend fun openProject(path: String): Project = withContext(Dispatchers.IO) {
        try {
            client.openProject(path).toProject()
        } catch (e: MobileException) {
            throw e.toHostException()
        }
    }

    override suspend fun activeSessions(): List<ActiveSession> = withContext(Dispatchers.IO) {
        try {
            client.activeSessions().map { it.toActiveSession() }
        } catch (e: MobileException) {
            throw e.toHostException()
        }
    }
}

private object NoopEventListener : MobileEventListener {
    override fun onEvent(event: MobileEvent) = Unit
}

private fun uniffi.plintel_mobile.MobileHostInfo.toHostInfo() = HostInfo(
    protocolVersion = protocolVersion,
    hostId = hostId,
    hostName = hostName,
    hostVersion = hostVersion,
    os = os,
    projectsDir = projectsDir,
)

private fun uniffi.plintel_mobile.MobileProjectInfo.toProject() = Project(path = path, name = name)

private fun uniffi.plintel_mobile.MobileSessionInfo.toActiveSession() = ActiveSession(
    hostSessionId = hostSessionId,
    project = project,
    agent = agent.toDomain(),
    status = status.toDomain(),
    pendingPermissions = pendingPermissions,
)

private fun uniffi.plintel_mobile.MobileAgentKind.toDomain(): AgentKind = when (this) {
    uniffi.plintel_mobile.MobileAgentKind.CODEX -> AgentKind.CODEX
    uniffi.plintel_mobile.MobileAgentKind.OPEN_CODE -> AgentKind.OPEN_CODE
    uniffi.plintel_mobile.MobileAgentKind.CLAUDE_CODE -> AgentKind.CLAUDE_CODE
}

private fun uniffi.plintel_mobile.MobileSessionState.toDomain(): SessionState = when (this) {
    uniffi.plintel_mobile.MobileSessionState.STARTING -> SessionState.STARTING
    uniffi.plintel_mobile.MobileSessionState.LOADING -> SessionState.LOADING
    uniffi.plintel_mobile.MobileSessionState.READY -> SessionState.READY
    uniffi.plintel_mobile.MobileSessionState.RUNNING -> SessionState.RUNNING
    uniffi.plintel_mobile.MobileSessionState.EXITED -> SessionState.EXITED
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
        if (`code` == MobileErrorCode.UNAUTHENTICATED) {
            HostException(HostErrorKind.UNAUTHORIZED, "Invalid pairing token")
        } else {
            HostException(
                HostErrorKind.REQUEST,
                detail.ifBlank { "Host request failed" },
            )
        }

    is MobileException.Conflict ->
        HostException(HostErrorKind.REQUEST, detail)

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
