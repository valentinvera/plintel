package dev.valentinvera.plintel.navigation

import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelStore
import androidx.lifecycle.ViewModelStoreOwner
import dev.valentinvera.plintel.domain.AgentKind
import dev.valentinvera.plintel.ui.LayoutMode
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

/** The current destination also identifies its parent, so switching chats never stacks them. */
sealed interface Screen {
  data object Hosts : Screen
  data class HostDetail(val hostId: String) : Screen
  data class Conversation(
    val hostId: String,
    val projectPath: String,
    val projectName: String,
    val hostSessionId: String? = null,
    val agent: AgentKind? = null,
  ) : Screen {
    val viewModelKey get() = "conv-$hostId-$projectPath-${hostSessionId ?: "project"}"

    fun hasSameTarget(other: Conversation): Boolean =
      hostId == other.hostId && projectPath == other.projectPath && hostSessionId == other.hostSessionId
  }

  val selectedHostId: String?
    get() = when (this) {
      Hosts -> null
      is HostDetail -> hostId
      is Conversation -> hostId
    }

  val activeConversation: Conversation? get() = this as? Conversation

  fun showsHostDetail(layoutMode: LayoutMode): Boolean =
    this is HostDetail || (this is Conversation && layoutMode == LayoutMode.EXPANDED)
}

class MainViewModel : ViewModel() {
  private val _current = MutableStateFlow<Screen>(Screen.Hosts)
  val current: StateFlow<Screen> = _current.asStateFlow()

  // The store follows the selection across layout and configuration changes.
  val conversationOwner = object : ViewModelStoreOwner {
    override val viewModelStore = ViewModelStore()
  }

  fun openHostDetail(hostId: String) {
    if (current.value == Screen.Hosts) _current.value = Screen.HostDetail(hostId)
  }

  fun openConversation(entry: Screen.Conversation) {
    val screen = current.value
    if (screen == Screen.Hosts) return
    val active = screen.activeConversation
    if (active != null) {
      if (active.hasSameTarget(entry)) return
      conversationOwner.viewModelStore.clear()
    }
    _current.value = entry
  }

  fun back(layoutMode: LayoutMode = LayoutMode.COMPACT): Boolean {
    val screen = current.value
    if (screen == Screen.Hosts) return false
    conversationOwner.viewModelStore.clear()
    _current.value = if (layoutMode == LayoutMode.COMPACT && screen is Screen.Conversation) {
      Screen.HostDetail(screen.hostId)
    } else {
      Screen.Hosts
    }
    return true
  }

  override fun onCleared() = conversationOwner.viewModelStore.clear()
}
