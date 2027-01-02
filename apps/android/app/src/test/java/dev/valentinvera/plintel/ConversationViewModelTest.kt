@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)

package dev.valentinvera.plintel

import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.viewmodel.initializer
import androidx.lifecycle.viewmodel.viewModelFactory
import dev.valentinvera.plintel.data.SavedHost
import dev.valentinvera.plintel.domain.*
import dev.valentinvera.plintel.navigation.MainViewModel
import dev.valentinvera.plintel.navigation.Screen
import dev.valentinvera.plintel.ui.conversation.ConversationViewModel
import dev.valentinvera.plintel.ui.hostdetail.projectNameFromPath
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.test.*
import org.junit.After
import org.junit.Assert.*
import org.junit.Test

class ConversationViewModelTest {
  private val client = FakeSessionConnection()
  private val gateway = FakeHostGateway()
  private val navigation = MainViewModel()
  private val codex = AgentInfo(AgentKind.CODEX, "Codex", true, "1", true)
  private val live = ActiveSession("live", "/demo", AgentKind.CODEX, SessionState.READY, 0u)
  private val card = TranscriptItem.Permission(
    42u, "tool", "Write file", listOf(PermissionOption("allow", "Allow", "once")),
    emptyList(), PermissionStatus.Pending,
  )
  private val handshake = CompletableDeferred<Unit>()

  private fun TestScope.open(id: String? = null, pause: Boolean = false): ConversationViewModel {
    installTestMain()
    val cipher = FakeTokenCipher()
    val encrypted = cipher.encrypt("test")
    val host = SavedHost("id", "Office", "localhost", encrypted.ciphertextBase64, encrypted.ivBase64)
    gateway.sessionFactory = {
      if (pause) handshake.await()
      client.emit = it
      client
    }
    navigation.openHostDetail(host.id)
    navigation.openConversation(Screen.Conversation(host.id, live.project, "demo", id))
    val provider = ViewModelProvider.create(navigation.conversationOwner, viewModelFactory {
      initializer {
        ConversationViewModel(
          host.id, live.project, id, null, gateway, FakeHostStore(listOf(host)), cipher,
          StandardTestDispatcher(testScheduler),
        )
      }
    })
    val vm = provider[ConversationViewModel::class]
    advanceUntilIdle()
    return vm
  }

  @After
  fun tearDown() = resetTestMain()

  @Test
  fun projectFindsOnlyMatchingLiveSession() = runTest {
    client.active += live.copy(hostSessionId = "other", project = "/different")
    client.active += live.copy(hostSessionId = "dead", status = SessionState.EXITED)
    client.active += live
    client.replayGapOnAttach = true
    val vm = open()
    assertEquals(listOf("active", "attach live", "snapshot"), client.calls)
    assertEquals(live.agent, vm.uiState.value.agent)
    assertTrue(vm.uiState.value.replayGap)
    assertEquals("demo", projectNameFromPath("/work/demo/"))
    assertEquals("demo", projectNameFromPath("C:\\work\\demo\\"))
  }

  @Test
  fun singleLaunchableAgentAutoStartsAndCanStartFresh() = runTest {
    client.agents += codex.copy(kind = AgentKind.OPEN_CODE, launchable = false)
    client.agents += codex
    val vm = open()
    assertEquals(listOf("active", "agents", "start /demo CODEX", "snapshot"), client.calls)
    vm.startNewSession(AgentKind.CLAUDE_CODE)
    advanceUntilIdle()
    assertEquals(listOf("detach", "start /demo CLAUDE_CODE", "snapshot"), client.calls.takeLast(3))
    assertEquals(AgentKind.CLAUDE_CODE, vm.uiState.value.agent)
  }

  @Test
  fun multipleAgentsWaitForSelection() = runTest {
    client.agents += codex
    client.agents += codex.copy(kind = AgentKind.OPEN_CODE, name = "OpenCode")
    val vm = open()
    assertEquals(client.agents, vm.uiState.value.agentChoices)
    assertEquals(listOf("active", "agents"), client.calls)
    vm.startNewSession(AgentKind.OPEN_CODE)
    advanceUntilIdle()
    assertTrue(vm.uiState.value.agentChoices.isEmpty())
    assertEquals(AgentKind.OPEN_CODE, vm.uiState.value.agent)
    assertTrue("start /demo OPEN_CODE" in client.calls)
    vm.startNewSession()
    advanceUntilIdle()
    vm.dismissDialogs()
    assertFalse("detach" in client.calls)
    assertTrue(vm.uiState.value.isLive)
  }

  @Test
  fun unavailableAgentsGiveActionableError() = runTest {
    client.agents += codex.copy(launchable = false)
    val vm = open()
    assertTrue(vm.uiState.value.error.orEmpty().contains("No launchable agents"))
    assertFalse(vm.uiState.value.canSend)
  }

  @Test
  fun directSessionSkipsDiscoveryAndReceivesEvents() = runTest {
    client.active += live
    val vm = open("live")
    assertEquals(listOf("attach live", "snapshot"), client.calls)
    client.emit(SessionEvent.SessionExited("other", ExitReason.Idle))
    client.emit(SessionEvent.Error("Request failed"))
    advanceUntilIdle()
    assertNull(vm.uiState.value.exitReason)
    assertEquals("Request failed", vm.uiState.value.error)
    vm.dismissError()
    assertNull(vm.uiState.value.error)
  }

  @Test
  fun sendStreamCancelAndStop() = runTest {
    client.active += live
    val vm = open()
    vm.sendPrompt("  ")
    vm.cancelTurn()
    vm.editComposer("Hello")
    vm.sendPrompt("Hello")
    advanceUntilIdle()
    assertEquals("", vm.uiState.value.composer)
    assertEquals(listOf("prompt Hello"), client.calls.drop(3))
    for (chunk in listOf("Hi", "Hi there")) {
      val message = TranscriptItem.AgentMessage(1u, chunk)
      client.publish(client.snapshot!!.copy(status = SessionState.RUNNING, items = listOf(message)))
      advanceUntilIdle()
      assertEquals(message, vm.uiState.value.snapshot!!.items.single())
      assertFalse(vm.uiState.value.canSend)
    }
    vm.sendPrompt("Busy")
    vm.cancelTurn()
    advanceUntilIdle()
    vm.stopSession()
    advanceUntilIdle()
    assertEquals(listOf("prompt Hello", "cancel", "stop"), client.calls.drop(3))
    client.emit(SessionEvent.SessionExited("live", ExitReason.Stopped))
    advanceUntilIdle()
    assertEquals(ExitReason.Stopped, vm.uiState.value.exitReason)
    assertEquals(SessionState.EXITED, vm.uiState.value.status)
    assertFalse(vm.uiState.value.isLive)
  }

  @Test
  fun failedSendPreservesDraft() = runTest {
    client.active += live
    val vm = open()
    client.promptFailure = HostException(HostErrorKind.REQUEST, "Too large")
    vm.editComposer("Draft")
    vm.sendPrompt("Draft")
    advanceUntilIdle()
    assertEquals("Draft", vm.uiState.value.composer)
    assertEquals("Too large", vm.uiState.value.error)
  }

  private fun TestScope.permission(conflict: Boolean) {
    client.active += live
    val vm = open()
    client.publish(client.snapshot!!.copy(items = listOf(card), pendingPermissionCount = 1u))
    advanceUntilIdle()
    assertFalse(vm.uiState.value.canSend)
    val answer = if (conflict) PermissionStatus.AnsweredElsewhere("Deny") else PermissionStatus.Answered("Allow")
    client.respond = { _, _ ->
      client.snapshot = client.snapshot!!.copy(items = listOf(card.copy(status = answer)), pendingPermissionCount = 0u)
      if (conflict) throw HostException(HostErrorKind.CONFLICT, "Already resolved")
    }
    vm.respondPermission(42u, "allow")
    assertEquals(card.copy(status = PermissionStatus.Sending), vm.uiState.value.snapshot!!.items.single())
    vm.respondPermission(42u, "allow")
    advanceUntilIdle()
    assertEquals(listOf("respond 42 allow", "snapshot"), client.calls.drop(3))
    assertNull(vm.uiState.value.error)
    assertEquals(card.copy(status = answer), vm.uiState.value.snapshot!!.items.single())
    assertTrue(vm.uiState.value.canSend)
  }

  @Test
  fun permissionShowsSendingAndWinningChoice() = runTest { permission(false) }

  @Test
  fun conflictRefreshesWinningChoiceWithoutError() = runTest { permission(true) }

  @Test
  fun savedSessionLoadsOrReattachesUsingCurrentAgent() = runTest {
    client.active += live
    val saved = SavedSession("s", "Work", null, null)
    client.saved += saved
    client.saved += saved.copy(sessionId = "s2", hostSessionId = "live")
    val vm = open()
    vm.openSavedSessions()
    advanceUntilIdle()
    assertEquals("list /demo CODEX", client.calls.last())
    assertEquals(client.saved, vm.uiState.value.savedSessions)
    vm.loadSavedSession(saved)
    advanceUntilIdle()
    assertNull(vm.uiState.value.savedSessions)
    assertEquals(listOf("detach", "load /demo CODEX s", "snapshot"), client.calls.takeLast(3))
    vm.loadSavedSession(client.saved.last())
    advanceUntilIdle()
    assertEquals(listOf("detach", "attach live", "snapshot"), client.calls.takeLast(3))
  }

  @Test
  fun foregroundRefreshesMissedUpdatesAndRecoversDisconnectedSession() = runTest {
    client.active += live
    val vm = open()
    val notice = TranscriptItem.Notice(0u, "Missed")
    client.snapshot = client.snapshot!!.copy(items = listOf(notice))
    vm.onForeground()
    advanceUntilIdle()
    assertEquals(notice, vm.uiState.value.snapshot!!.items.single())
    client.emit(SessionEvent.ConnectionChanged(ConnectionState.Reconnecting(2u)))
    client.emit(SessionEvent.ReplayGap("live", 0u, 8u, 10u))
    advanceUntilIdle()
    assertEquals(ConnectionState.Reconnecting(2u), vm.uiState.value.connection)
    assertTrue(vm.uiState.value.replayGap)
    vm.dismissGap()
    vm.editComposer("Unsent")
    client.emit(SessionEvent.ConnectionChanged(ConnectionState.Disconnected("offline")))
    advanceUntilIdle()
    assertFalse(vm.uiState.value.replayGap)
    assertFalse(vm.uiState.value.canSend)
    assertEquals(ConnectionState.Disconnected("offline"), vm.uiState.value.connection)
    vm.onForeground()
    advanceUntilIdle()
    assertEquals(listOf("detach", "attach live", "snapshot"), client.calls.takeLast(3))
    assertEquals(ConnectionState.Connected, vm.uiState.value.connection)
    assertEquals("Unsent", vm.uiState.value.composer)
  }

  @Test
  fun backClearsConversationAndLeavesHostSessionRunning() = runTest {
    client.active += live
    val vm = open()
    val retained = ViewModelProvider.create(navigation.conversationOwner)[ConversationViewModel::class]
    assertSame(vm, retained)
    assertEquals(1, gateway.clientOpenCount)
    navigation.back()
    advanceUntilIdle()
    assertEquals(Screen.HostDetail("id"), navigation.current.value)
    assertEquals(listOf("detach", "disconnect"), client.calls.drop(3))
    assertFalse("stop" in client.calls)
  }

  @Test
  fun backDuringHandshakeReleasesClientWithoutStartingSession() = runTest {
    open(pause = true)
    navigation.back()
    handshake.complete(Unit)
    advanceUntilIdle()
    assertEquals(listOf("detach", "disconnect"), client.calls)
  }
}
