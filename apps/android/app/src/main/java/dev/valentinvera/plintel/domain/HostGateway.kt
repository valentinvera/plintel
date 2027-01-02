package dev.valentinvera.plintel.domain

/** Default per-request timeout for host calls. */
const val DEFAULT_TIMEOUT_MS: ULong = 5_000uL

/**
 * Headless view of the native `plintel-mobile` core. ViewModels depend on this
 * interface so they can be tested on the JVM with fakes, without loading the
 * native `.so`. The [UniffiHostGateway] implementation is the only code that
 * talks to `uniffi.plintel_mobile`.
 */
interface HostGateway {
    suspend fun openSessionClient(
        address: String,
        token: String,
        timeoutMs: ULong = DEFAULT_TIMEOUT_MS,
        onEvent: (SessionEvent) -> Unit,
    ): SessionConnection

    suspend fun probeHost(
        address: String,
        token: String,
        timeoutMs: ULong = DEFAULT_TIMEOUT_MS,
    ): HostInfo

    /**
     * Opens an authenticated host connection, runs [block], then closes it.
     * Implementations must run every native call off the main thread.
     */
    suspend fun <T> withClient(
        address: String,
        token: String,
        timeoutMs: ULong = DEFAULT_TIMEOUT_MS,
        block: suspend (HostConnection) -> T,
    ): T
}

interface HostConnection {
    suspend fun listProjects(): ProjectsList
    suspend fun createProject(name: String): Project
    suspend fun openProject(path: String): Project
    suspend fun activeSessions(): List<ActiveSession>
}

enum class HostErrorKind { INVALID_ADDRESS, UNAUTHORIZED, UNREACHABLE, CONFLICT, REQUEST }

/**
 * A user-presentable host failure. The message never contains a pairing token;
 * the native layer redacts credentials before this exception is built.
 */
class HostException(
    val kind: HostErrorKind,
    message: String,
    cause: Throwable? = null,
) : Exception(message, cause)
