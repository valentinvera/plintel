package dev.valentinvera.plintel.ui.hosts

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dev.valentinvera.plintel.data.EncryptedToken
import dev.valentinvera.plintel.data.HostStore
import dev.valentinvera.plintel.data.SavedHost
import dev.valentinvera.plintel.data.TokenCipher
import dev.valentinvera.plintel.domain.DEFAULT_TIMEOUT_MS
import dev.valentinvera.plintel.domain.Host
import dev.valentinvera.plintel.domain.HostErrorKind
import dev.valentinvera.plintel.domain.HostException
import dev.valentinvera.plintel.domain.HostGateway
import dev.valentinvera.plintel.domain.HostStatus
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import java.util.UUID

data class HostsUiState(
    val hosts: List<Host> = emptyList(),
    val isLoading: Boolean = false,
    val error: String? = null,
)

data class AddHostUiState(
    val isSubmitting: Boolean = false,
    val error: String? = null,
    val saved: Boolean = false,
)

class HostsViewModel(
    private val gateway: HostGateway,
    private val store: HostStore,
    private val cipher: TokenCipher,
    private val timeoutMs: ULong = DEFAULT_TIMEOUT_MS,
) : ViewModel() {

    private val _uiState = MutableStateFlow(HostsUiState())
    val uiState: StateFlow<HostsUiState> = _uiState.asStateFlow()

    private val _addHostState = MutableStateFlow(AddHostUiState())
    val addHostState: StateFlow<AddHostUiState> = _addHostState.asStateFlow()

    private val _pendingRemoval = MutableStateFlow<Host?>(null)
    val pendingRemoval: StateFlow<Host?> = _pendingRemoval.asStateFlow()

    init {
        refresh()
    }

    fun refresh() {
        viewModelScope.launch {
            _uiState.value = HostsUiState(isLoading = true, error = null)
            val saved = store.load()
            _uiState.value = HostsUiState(
                hosts = saved.map { savedHost ->
                    Host(
                        id = savedHost.id,
                        name = savedHost.name,
                        address = savedHost.address,
                        status = HostStatus.CHECKING,
                        discoveredName = savedHost.name.ifBlank { null },
                    )
                },
                isLoading = true,
                error = null,
            )
            val hosts = saved.map { savedHost -> probeSavedHost(savedHost) }
            _uiState.value = HostsUiState(hosts = hosts, isLoading = false, error = null)
        }
    }

    fun addHost(name: String, address: String, token: String) {
        val trimmedName = name.trim()
        val trimmedAddress = address.trim()
        viewModelScope.launch {
            _addHostState.value = AddHostUiState(isSubmitting = true)
            try {
                val info = gateway.probeHost(trimmedAddress, token, timeoutMs)
                val encrypted = cipher.encrypt(token)
                val savedHost = SavedHost(
                    id = UUID.randomUUID().toString(),
                    name = trimmedName,
                    address = trimmedAddress,
                    encryptedTokenBase64 = encrypted.ciphertextBase64,
                    ivBase64 = encrypted.ivBase64,
                )
                store.save(savedHost)
                val host = Host(
                    id = savedHost.id,
                    name = savedHost.name,
                    address = savedHost.address,
                    status = HostStatus.ONLINE,
                    discoveredName = info.hostName,
                )
                _uiState.update { current -> current.copy(hosts = current.hosts + host) }
                _addHostState.value = AddHostUiState(isSubmitting = false, saved = true)
            } catch (e: HostException) {
                _addHostState.value = AddHostUiState(isSubmitting = false, error = e.message)
            }
        }
    }

    fun resetAddHost() {
        _addHostState.value = AddHostUiState()
    }

    fun requestRemove(host: Host) {
        _pendingRemoval.value = host
    }

    fun dismissRemove() {
        _pendingRemoval.value = null
    }

    fun confirmRemove() {
        val host = _pendingRemoval.value ?: return
        _pendingRemoval.value = null
        viewModelScope.launch {
            store.remove(host.id)
            _uiState.update { current ->
                current.copy(hosts = current.hosts.filterNot { it.id == host.id })
            }
        }
    }

    private suspend fun probeSavedHost(savedHost: SavedHost): Host {
        return try {
            val token = cipher.decrypt(
                EncryptedToken(savedHost.encryptedTokenBase64, savedHost.ivBase64)
            )
            val info = gateway.probeHost(savedHost.address, token, timeoutMs)
            Host(
                id = savedHost.id,
                name = savedHost.name,
                address = savedHost.address,
                status = HostStatus.ONLINE,
                discoveredName = info.hostName,
                lastError = null,
            )
        } catch (e: HostException) {
            val status = when (e.kind) {
                HostErrorKind.UNAUTHORIZED -> HostStatus.UNAUTHORIZED
                else -> HostStatus.OFFLINE
            }
            Host(
                id = savedHost.id,
                name = savedHost.name,
                address = savedHost.address,
                status = status,
                discoveredName = savedHost.name.ifBlank { null },
                lastError = e.message,
            )
        }
    }
}
