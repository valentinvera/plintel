package dev.valentinvera.plintel.ui

import androidx.activity.compose.BackHandler
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import dev.valentinvera.plintel.AppContainer
import dev.valentinvera.plintel.ViewModelFactories
import dev.valentinvera.plintel.navigation.MainViewModel
import dev.valentinvera.plintel.navigation.Screen
import dev.valentinvera.plintel.ui.conversation.ConversationScreen
import dev.valentinvera.plintel.ui.conversation.ConversationViewModel
import dev.valentinvera.plintel.ui.hostdetail.HostDetailScreen
import dev.valentinvera.plintel.ui.hostdetail.HostDetailViewModel
import dev.valentinvera.plintel.ui.hosts.HostsScreen
import dev.valentinvera.plintel.ui.hosts.HostsViewModel

val LocalAppContainer = staticCompositionLocalOf<AppContainer> {
    error("AppContainer not provided")
}

@Composable
fun PlintelApp() {
    val container = LocalAppContainer.current
    val mainViewModel: MainViewModel = viewModel(factory = ViewModelFactories.main())

    val screen by mainViewModel.current.collectAsStateWithLifecycle()

    val showBack = screen != Screen.Hosts
    BackHandler(enabled = showBack) { mainViewModel.back() }

    CompositionLocalProvider(LocalAppContainer provides container) {
        when (val current = screen) {
            Screen.Hosts -> {
                val hostsViewModel: HostsViewModel = viewModel(
                    factory = ViewModelFactories.hosts(container),
                )
                HostsScreen(
                    viewModel = hostsViewModel,
                    onOpenHost = { hostId -> mainViewModel.openHostDetail(hostId) },
                )
            }

            is Screen.HostDetail -> {
                val detailViewModel: HostDetailViewModel = viewModel(
                    key = "host-${current.hostId}",
                    factory = ViewModelFactories.hostDetail(container, current.hostId),
                )
                HostDetailScreen(
                    viewModel = detailViewModel,
                    onBack = { mainViewModel.back() },
                    hostId = current.hostId,
                    onOpenConversation = mainViewModel::openConversation,
                )
            }

            is Screen.Conversation -> {
                val conversation: ConversationViewModel = viewModel(
                    viewModelStoreOwner = mainViewModel.conversationOwner,
                    key = "conv-${current.hostId}-${current.projectPath}-${current.hostSessionId ?: "project"}",
                    factory = ViewModelFactories.conversation(container, current),
                )
                ConversationScreen(
                    projectName = current.projectName,
                    viewModel = conversation,
                    onBack = { mainViewModel.back() },
                )
            }
        }
    }
}
