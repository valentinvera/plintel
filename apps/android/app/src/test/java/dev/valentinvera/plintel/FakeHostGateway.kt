package dev.valentinvera.plintel

import dev.valentinvera.plintel.domain.ActiveSession
import dev.valentinvera.plintel.domain.HostConnection
import dev.valentinvera.plintel.domain.HostException
import dev.valentinvera.plintel.domain.HostGateway
import dev.valentinvera.plintel.domain.HostInfo
import dev.valentinvera.plintel.domain.Project
import dev.valentinvera.plintel.domain.ProjectsList
import dev.valentinvera.plintel.domain.SessionConnection
import dev.valentinvera.plintel.domain.SessionEvent

/** In-memory [HostGateway] for JVM ViewModel tests. */
class FakeHostGateway : HostGateway {

    var probeResult: (String) -> HostInfo = { address ->
        HostInfo(
            protocolVersion = 1u,
            hostId = "host-1",
            hostName = "Test Host",
            hostVersion = "0.1.0",
            os = "linux",
            projectsDir = "/projects",
        )
    }
    var probeError: HostException? = null

    val projects: MutableList<Project> = mutableListOf()
    var projectsDir: String = "/projects"
    val sessions: MutableList<ActiveSession> = mutableListOf()

    var listProjectsError: HostException? = null
    var createProjectError: HostException? = null
    var openProjectError: HostException? = null
    var activeSessionsError: HostException? = null

    var clientOpenCount: Int = 0
    var sessionFactory: suspend ((SessionEvent) -> Unit) -> SessionConnection = {
        error("Unexpected session client")
    }

    override suspend fun openSessionClient(
        address: String,
        token: String,
        timeoutMs: ULong,
        onEvent: (SessionEvent) -> Unit,
    ): SessionConnection {
        clientOpenCount++
        return sessionFactory(onEvent)
    }

    override suspend fun probeHost(address: String, token: String, timeoutMs: ULong): HostInfo {
        probeError?.let { throw it }
        return probeResult(address)
    }

    override suspend fun <T> withClient(
        address: String,
        token: String,
        timeoutMs: ULong,
        block: suspend (HostConnection) -> T,
    ): T {
        clientOpenCount++
        return block(object : HostConnection {
            override suspend fun listProjects(): ProjectsList {
                listProjectsError?.let { throw it }
                return ProjectsList(projectsDir, projects.toList())
            }

            override suspend fun createProject(name: String): Project {
                createProjectError?.let { throw it }
                val project = Project(path = "$projectsDir/$name", name = name)
                return remember(project)
            }

            override suspend fun openProject(path: String): Project {
                openProjectError?.let { throw it }
                return remember(Project(path = path, name = path.substringAfterLast('/')))
            }

            override suspend fun activeSessions(): List<ActiveSession> {
                activeSessionsError?.let { throw it }
                return sessions.toList()
            }
        })
    }

    private fun remember(project: Project): Project {
        projects.removeAll { it.path == project.path }
        projects.add(0, project)
        return project
    }
}
