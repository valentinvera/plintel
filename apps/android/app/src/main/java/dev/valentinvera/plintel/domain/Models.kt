package dev.valentinvera.plintel.domain

/** Live reachability of a saved host. */
enum class HostStatus { CHECKING, ONLINE, OFFLINE, UNAUTHORIZED }

/**
 * A saved host as shown on the hosts screen, with the runtime status and the
 * host's discovered identity. The pairing token is never held here; it lives
 * only as ciphertext in [dev.valentinvera.plintel.data.SavedHost].
 */
data class Host(
    val id: String,
    val name: String,
    val address: String,
    val status: HostStatus,
    val discoveredName: String? = null,
    val lastError: String? = null,
) {
    /** Custom name, then the discovered host name, then the raw address. */
    val displayName: String
        get() = when {
            name.isNotBlank() -> name
            !discoveredName.isNullOrBlank() -> discoveredName
            else -> address
        }
}

data class HostInfo(
    val protocolVersion: UInt,
    val hostId: String,
    val hostName: String,
    val hostVersion: String,
    val os: String,
    val projectsDir: String,
)

data class Project(val path: String, val name: String)

data class ProjectsList(val projectsDir: String, val projects: List<Project>)

enum class AgentKind { CODEX, OPEN_CODE, CLAUDE_CODE }

enum class SessionState { STARTING, LOADING, READY, RUNNING, EXITED }

data class ActiveSession(
    val hostSessionId: String,
    val project: String,
    val agent: AgentKind,
    val status: SessionState,
    val pendingPermissions: ULong,
)
