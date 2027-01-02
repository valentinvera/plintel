package dev.valentinvera.plintel.navigation

import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelStore
import androidx.lifecycle.ViewModelStoreOwner
import dev.valentinvera.plintel.domain.AgentKind
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

/** A single screen of the typed, Url-free navigation stack. */
sealed interface Screen {
  data object Hosts : Screen
  data class HostDetail(val hostId: String) : Screen
  data class Conversation(
    val hostId: String,
    val projectPath: String,
    val projectName: String,
    val hostSessionId: String? = null,
    val agent: AgentKind? = null,
  ) : Screen
}

class MainViewModel : ViewModel() {

  private val backStack = ArrayDeque(listOf<Screen>(Screen.Hosts))

  private val _current = MutableStateFlow<Screen>(Screen.Hosts)
  val current: StateFlow<Screen> = _current.asStateFlow()

  fun openHostDetail(hostId: String) = navigate(Screen.HostDetail(hostId))

  // The activity survives a pop. Give the conversation its own store so Back
  // releases the subscription, while configuration changes retain it.
  val conversationOwner = object : ViewModelStoreOwner {
    override val viewModelStore = ViewModelStore()
  }

  fun openConversation(entry: Screen.Conversation) {
    if (current.value is Screen.HostDetail) navigate(entry)
  }

  override fun onCleared() = conversationOwner.viewModelStore.clear()

  /** Pops the top screen; returns false when already at the root. */
  fun back(): Boolean {
    if (backStack.size <= 1) return false
    if (backStack.removeLast() is Screen.Conversation) {
      conversationOwner.viewModelStore.clear()
    }
    _current.value = backStack.last()
    return true
  }

  private fun navigate(screen: Screen) {
    backStack.addLast(screen)
    _current.value = screen
  }
}
