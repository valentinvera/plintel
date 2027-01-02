package dev.valentinvera.plintel.navigation

import androidx.lifecycle.ViewModel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

/** A single screen of the typed, Url-free navigation stack. */
sealed interface Screen {
    data object Hosts : Screen
    data class HostDetail(val hostId: String) : Screen
    data class Conversation(val title: String, val path: String) : Screen
}

class MainViewModel : ViewModel() {

    private val backStack = ArrayDeque(listOf<Screen>(Screen.Hosts))

    private val _current = MutableStateFlow<Screen>(Screen.Hosts)
    val current: StateFlow<Screen> = _current.asStateFlow()

    fun openHostDetail(hostId: String) = navigate(Screen.HostDetail(hostId))

    fun openConversation(title: String, path: String) = navigate(Screen.Conversation(title, path))

    /** Pops the top screen; returns false when already at the root. */
    fun back(): Boolean {
        if (backStack.size <= 1) return false
        backStack.removeLast()
        _current.value = backStack.last()
        return true
    }

    private fun navigate(screen: Screen) {
        backStack.addLast(screen)
        _current.value = screen
    }
}
