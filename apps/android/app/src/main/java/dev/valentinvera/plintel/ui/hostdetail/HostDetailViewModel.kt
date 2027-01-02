package dev.valentinvera.plintel.ui.hostdetail

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dev.valentinvera.plintel.data.EncryptedToken
import dev.valentinvera.plintel.data.HostStore
import dev.valentinvera.plintel.data.SavedHost
import dev.valentinvera.plintel.data.TokenCipher
import dev.valentinvera.plintel.domain.ActiveSession
import dev.valentinvera.plintel.domain.DEFAULT_TIMEOUT_MS
import dev.valentinvera.plintel.domain.HostConnection
import dev.valentinvera.plintel.domain.HostErrorKind
import dev.valentinvera.plintel.domain.HostException
import dev.valentinvera.plintel.domain.HostGateway
import dev.valentinvera.plintel.domain.Project
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

data class HostDetailUiState(
    val isLoading: Boolean = true,
    val error: String? = null,
    val hostName: String = "",
    val projects: List<Project> = emptyList(),
    val sessions: List<ActiveSession> = emptyList(),
)

data class ActionUiState(
    val isSubmitting: Boolean = false,
    val error: String? = null,
    val completed: Boolean = false,
)

class HostDetailViewModel(
    private val hostId: String,
    private val gateway: HostGateway,
    private val store: HostStore,
    private val cipher: TokenCipher,
    private val timeoutMs: ULong = DEFAULT_TIMEOUT_MS,
) : ViewModel() {

    private val _uiState = MutableStateFlow(HostDetailUiState())
    val uiState: StateFlow<HostDetailUiState> = _uiState.asStateFlow()

    private val _createProjectState = MutableStateFlow(ActionUiState())
    val createProjectState: StateFlow<ActionUiState> = _createProjectState.asStateFlow()

    private val _openPathState = MutableStateFlow(ActionUiState())
    val openPathState: StateFlow<ActionUiState> = _openPathState.asStateFlow()

    init {
        load()
    }

    fun load() {
        viewModelScope.launch {
            _uiState.update { it.copy(isLoading = true, error = null) }
            try {
                val saved = requireSavedHost()
                val (projects, sessions) = runOnHost(saved) { connection ->
                    connection.listProjects().projects to connection.activeSessions()
                }
                _uiState.value = HostDetailUiState(
                    isLoading = false,
                    error = null,
                    hostName = saved.name.ifBlank { saved.address },
                    projects = projects,
                    sessions = sessions,
                )
            } catch (e: HostException) {
                _uiState.update { it.copy(isLoading = false, error = e.message) }
            }
        }
    }

    fun createProject(name: String) {
        viewModelScope.launch {
            _createProjectState.value = ActionUiState(isSubmitting = true)
            try {
                val saved = requireSavedHost()
                runOnHost(saved) { connection -> connection.createProject(name.trim()) }
                val projects = runOnHost(saved) { connection -> connection.listProjects().projects }
                _uiState.update { it.copy(projects = projects) }
                _createProjectState.value = ActionUiState(completed = true)
            } catch (e: HostException) {
                _createProjectState.value = ActionUiState(isSubmitting = false, error = e.message)
            }
        }
    }

    fun openPath(path: String) {
        viewModelScope.launch {
            _openPathState.value = ActionUiState(isSubmitting = true)
            try {
                val saved = requireSavedHost()
                runOnHost(saved) { connection -> connection.openProject(path.trim()) }
                val projects = runOnHost(saved) { connection -> connection.listProjects().projects }
                _uiState.update { it.copy(projects = projects) }
                _openPathState.value = ActionUiState(completed = true)
            } catch (e: HostException) {
                _openPathState.value = ActionUiState(isSubmitting = false, error = e.message)
            }
        }
    }

    fun resetCreateProject() {
        _createProjectState.value = ActionUiState()
    }

    fun resetOpenPath() {
        _openPathState.value = ActionUiState()
    }

    private suspend fun requireSavedHost(): SavedHost =
        store.load().firstOrNull { it.id == hostId }
            ?: throw HostException(HostErrorKind.REQUEST, "Host not found")

    private suspend fun <T> runOnHost(
        saved: SavedHost,
        block: suspend (HostConnection) -> T,
    ): T {
        val token = cipher.decrypt(EncryptedToken(saved.encryptedTokenBase64, saved.ivBase64))
        return gateway.withClient(saved.address, token, timeoutMs, block)
    }
}
