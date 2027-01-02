@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)

package dev.valentinvera.plintel

import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.viewmodel.initializer
import androidx.lifecycle.viewmodel.viewModelFactory
import dev.valentinvera.plintel.data.SavedHost
import dev.valentinvera.plintel.domain.ActiveSession
import dev.valentinvera.plintel.domain.AgentKind
import dev.valentinvera.plintel.domain.SessionState
import dev.valentinvera.plintel.navigation.MainViewModel
import dev.valentinvera.plintel.navigation.Screen
import dev.valentinvera.plintel.ui.LayoutMode
import dev.valentinvera.plintel.ui.conversation.ConversationViewModel
import dev.valentinvera.plintel.ui.selectLayoutMode
import dev.valentinvera.plintel.ui.shouldSubmitComposerOnEnter
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import org.junit.After
import org.junit.Assert.*
import org.junit.Test

class AdaptiveLayoutTest {
  private val navigation = MainViewModel()
  private val first = Screen.Conversation("office", "/demo", "Demo", "a")
  private val client = FakeSessionConnection()

  @After
  fun tearDown() = resetTestMain()

  @Test
  fun switchesToTwoPanesAt840Dp() {
    for (width in listOf(360, 600, 839)) assertEquals(LayoutMode.COMPACT, selectLayoutMode(width))
    for (width in listOf(840, 914, 1280)) assertEquals(LayoutMode.EXPANDED, selectLayoutMode(width))
  }

  @Test
  fun onlyUnmodifiedEnterKeyDownSubmitsAnEnabledComposer() {
    fun submits(
      down: Boolean = true,
      enter: Boolean = true,
      shift: Boolean = false,
      ctrl: Boolean = false,
      alt: Boolean = false,
      meta: Boolean = false,
      canSend: Boolean = true,
    ) = shouldSubmitComposerOnEnter(down, enter, shift, ctrl, alt, meta, canSend)

    assertTrue(submits())
    assertFalse(submits(canSend = false))
    assertFalse(submits(shift = true))
    assertFalse(submits(ctrl = true))
    assertFalse(submits(alt = true))
    assertFalse(submits(meta = true))
    assertFalse(submits(down = false))
    assertFalse(submits(enter = false))
  }

  private fun TestScope.openSession(): ViewModelProvider {
    installTestMain()
    val cipher = FakeTokenCipher()
    val token = cipher.encrypt("test")
    val host = SavedHost(first.hostId, "Office", "localhost", token.ciphertextBase64, token.ivBase64)
    client.active += ActiveSession("a", first.projectPath, AgentKind.CODEX, SessionState.READY, 0u)
    val gateway = FakeHostGateway().apply {
      sessionFactory = { onEvent ->
        client.emit = onEvent
        client
      }
    }
    navigation.openHostDetail(host.id)
    navigation.openConversation(first)
    val provider = ViewModelProvider.create(navigation.conversationOwner, viewModelFactory {
      initializer {
        ConversationViewModel(
          host.id, first.projectPath, first.hostSessionId, first.agent, gateway,
          FakeHostStore(listOf(host)), cipher, StandardTestDispatcher(testScheduler),
        )
      }
    })
    provider[first.viewModelKey, ConversationViewModel::class]
    advanceUntilIdle()
    return provider
  }

  @Test
  fun resizingAndReselectingKeepTheLiveConversationAndDraft() = runTest {
    val provider = openSession()
    val original = provider[first.viewModelKey, ConversationViewModel::class]
    original.editComposer("Unsent draft")

    for (width in listOf(360, 840, 1280, 839)) {
      val screen = navigation.current.value
      assertEquals(width >= 840, screen.showsHostDetail(selectLayoutMode(width)))
      assertEquals(first.hostId, screen.selectedHostId)
      val entry = requireNotNull(screen.activeConversation)
      assertSame(first, entry)
      val retained = provider[entry.viewModelKey, ConversationViewModel::class]
      assertSame(original, retained)
      assertEquals("Unsent draft", retained.uiState.value.composer)
      navigation.openConversation(first.copy(projectName = "Renamed", agent = AgentKind.CODEX))
    }
    advanceUntilIdle()
    assertEquals(listOf("attach a", "snapshot"), client.calls)
    navigation.back(LayoutMode.COMPACT)
    advanceUntilIdle()
  }

  @Test
  fun switchingSessionsReplacesTheConversationAndDetachesWithoutStopping() = runTest {
    openSession()
    val second = first.copy(hostSessionId = "b")
    navigation.openConversation(second)
    advanceUntilIdle()
    assertSame(second, navigation.current.value.activeConversation)
    assertEquals(listOf("attach a", "snapshot", "detach", "disconnect"), client.calls)
    assertTrue(navigation.back(LayoutMode.COMPACT))
    assertEquals(Screen.HostDetail(first.hostId), navigation.current.value)
    assertTrue(navigation.back(LayoutMode.COMPACT))
    assertEquals(Screen.Hosts, navigation.current.value)
    assertFalse(navigation.back(LayoutMode.COMPACT))
  }

  @Test
  fun compactBackFromProjectReturnsToHostThenHosts() {
    val project = first.copy(hostSessionId = null)
    navigation.openHostDetail(project.hostId)
    navigation.openConversation(project)
    assertSame(project, navigation.current.value.activeConversation)
    val otherProject = project.copy(projectPath = "/another")
    navigation.openConversation(otherProject)
    assertSame(otherProject, navigation.current.value.activeConversation)
    assertTrue(navigation.back(LayoutMode.COMPACT))
    assertEquals(Screen.HostDetail(project.hostId), navigation.current.value)
    assertNull(navigation.current.value.activeConversation)
    assertTrue(navigation.back(LayoutMode.COMPACT))
    assertNull(navigation.current.value.selectedHostId)
    assertEquals(Screen.Hosts, navigation.current.value)
  }

  @Test
  fun expandedBackClosesBothPanesAndDetaches() = runTest {
    openSession()
    assertTrue(navigation.back(LayoutMode.EXPANDED))
    advanceUntilIdle()
    assertEquals(Screen.Hosts, navigation.current.value)
    assertEquals(listOf("attach a", "snapshot", "detach", "disconnect"), client.calls)
    assertFalse(navigation.back(LayoutMode.EXPANDED))
  }

  @Test
  fun expandedBackWithEmptyDetailReturnsToHosts() {
    navigation.openHostDetail(first.hostId)
    assertNull(navigation.current.value.activeConversation)
    assertTrue(navigation.back(LayoutMode.EXPANDED))
    assertEquals(Screen.Hosts, navigation.current.value)
  }
}
