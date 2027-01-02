package dev.valentinvera.plintel.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.VerticalDivider
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import dev.valentinvera.plintel.AppContainer
import dev.valentinvera.plintel.R
import dev.valentinvera.plintel.ViewModelFactories
import dev.valentinvera.plintel.navigation.MainViewModel
import dev.valentinvera.plintel.ui.conversation.ConversationScreen
import dev.valentinvera.plintel.ui.hostdetail.HostDetailScreen
import dev.valentinvera.plintel.ui.hosts.HostsScreen

val LocalAppContainer = staticCompositionLocalOf<AppContainer> {
  error("AppContainer not provided")
}

@Composable
fun PlintelApp() {
  val container = LocalAppContainer.current
  val mainViewModel: MainViewModel = viewModel(factory = ViewModelFactories.main())
  val screen by mainViewModel.current.collectAsStateWithLifecycle()

  BoxWithConstraints(Modifier.fillMaxSize()) {
    val layoutMode = selectLayoutMode(maxWidth.value.toInt())
    val expanded = layoutMode == LayoutMode.EXPANDED
    val onBack: () -> Unit = { mainViewModel.back(layoutMode) }
    val hostId = screen.selectedHostId
    val activeConversation = screen.activeConversation
    BackHandler(enabled = hostId != null, onBack = onBack)

    if (hostId == null) {
      Box(
        Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background),
        contentAlignment = Alignment.TopCenter,
      ) {
        HostsScreen(
          viewModel = viewModel(factory = ViewModelFactories.hosts(container)),
          onOpenHost = mainViewModel::openHostDetail,
          modifier = if (expanded) Modifier.widthIn(max = 760.dp) else Modifier,
        )
      }
      return@BoxWithConstraints
    }

    // Use the same composition slot for chat as the adjacent pane appears or disappears.
    Row(Modifier.fillMaxSize()) {
      if (screen.showsHostDetail(layoutMode)) {
        Box(if (expanded) Modifier.width(360.dp).fillMaxHeight() else Modifier.fillMaxSize()) {
          HostDetailScreen(
            viewModel = viewModel(
              key = "host-$hostId",
              factory = ViewModelFactories.hostDetail(container, hostId),
            ),
            onBack = onBack,
            hostId = hostId,
            onOpenConversation = mainViewModel::openConversation,
            selectedProjectPath = activeConversation?.projectPath,
            selectedHostSessionId = activeConversation?.hostSessionId,
          )
        }
      }
      if (expanded) VerticalDivider(color = MaterialTheme.colorScheme.outline)
      if (activeConversation != null) {
        Box(Modifier.weight(1f).fillMaxHeight()) {
          key(activeConversation) {
            ConversationScreen(
              projectName = activeConversation.projectName,
              viewModel = viewModel(
                viewModelStoreOwner = mainViewModel.conversationOwner,
                key = activeConversation.viewModelKey,
                factory = ViewModelFactories.conversation(container, activeConversation),
              ),
              onBack = onBack,
              showBackButton = !expanded,
            )
          }
        }
      } else if (expanded) {
        Box(
          Modifier.weight(1f).fillMaxHeight().background(MaterialTheme.colorScheme.background)
            .testTag("tablet_empty_detail").padding(24.dp),
          contentAlignment = Alignment.Center,
        ) {
          Text(
            text = stringResource(R.string.tablet_empty_detail),
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = TextAlign.Center,
          )
        }
      }
    }
  }
}
