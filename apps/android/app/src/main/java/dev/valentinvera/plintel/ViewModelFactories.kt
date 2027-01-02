package dev.valentinvera.plintel

import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.viewmodel.initializer
import androidx.lifecycle.viewmodel.viewModelFactory
import dev.valentinvera.plintel.navigation.MainViewModel
import dev.valentinvera.plintel.navigation.Screen
import dev.valentinvera.plintel.ui.conversation.ConversationViewModel
import dev.valentinvera.plintel.ui.hostdetail.HostDetailViewModel
import dev.valentinvera.plintel.ui.hosts.HostsViewModel

object ViewModelFactories {

    fun main() = viewModelFactory {
        initializer { MainViewModel() }
    }

    fun hosts(container: AppContainer): ViewModelProvider.Factory = viewModelFactory {
        initializer {
            HostsViewModel(
                gateway = container.hostGateway,
                store = container.hostStore,
                cipher = container.tokenCipher,
            )
        }
    }

    fun conversation(container: AppContainer, entry: Screen.Conversation) = viewModelFactory {
        initializer {
            ConversationViewModel(
                hostId = entry.hostId,
                projectPath = entry.projectPath,
                hostSessionId = entry.hostSessionId,
                agent = entry.agent,
                gateway = container.hostGateway,
                store = container.hostStore,
                cipher = container.tokenCipher,
            )
        }
    }

    fun hostDetail(container: AppContainer, hostId: String): ViewModelProvider.Factory =
        viewModelFactory {
            initializer {
                HostDetailViewModel(
                    hostId = hostId,
                    gateway = container.hostGateway,
                    store = container.hostStore,
                    cipher = container.tokenCipher,
                )
            }
        }
}
