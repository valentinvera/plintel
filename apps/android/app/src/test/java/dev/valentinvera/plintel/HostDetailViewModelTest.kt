package dev.valentinvera.plintel

import dev.valentinvera.plintel.data.SavedHost
import dev.valentinvera.plintel.domain.ActiveSession
import dev.valentinvera.plintel.domain.AgentKind
import dev.valentinvera.plintel.domain.HostErrorKind
import dev.valentinvera.plintel.domain.HostException
import dev.valentinvera.plintel.domain.Project
import dev.valentinvera.plintel.domain.SessionState
import dev.valentinvera.plintel.ui.hostdetail.ActionUiState
import dev.valentinvera.plintel.ui.hostdetail.HostDetailUiState
import dev.valentinvera.plintel.ui.hostdetail.HostDetailViewModel
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class HostDetailViewModelTest {
  private val gateway = FakeHostGateway()
  private val project = Project("/projects/demo", "demo")
  private val session = ActiveSession("session-1", project.path, AgentKind.CODEX, SessionState.RUNNING, 1uL)
  private val emptyState = HostDetailUiState(isLoading = false, hostName = "Office")

  private fun TestScope.viewModel(): HostDetailViewModel {
    installTestMain()
    val cipher = FakeTokenCipher()
    val token = cipher.encrypt("plt_test")
    val host = SavedHost(
      id = "host-1",
      name = "Office",
      address = "10.0.2.2:8787",
      encryptedTokenBase64 = token.ciphertextBase64,
      ivBase64 = token.ivBase64,
    )
    return HostDetailViewModel(host.id, gateway, FakeHostStore(listOf(host)), cipher)
  }

  @After
  fun tearDown() {
    resetTestMain()
  }

  @Test
  fun `initial load shows loading then empty projects and sessions`() = runTest {
    val vm = viewModel()
    assertTrue(vm.uiState.value.isLoading)

    advanceUntilIdle()

    assertEquals(emptyState, vm.uiState.value)
  }

  @Test
  fun `load publishes projects and active sessions together`() = runTest {
    gateway.projects.add(project)
    gateway.sessions.add(session)
    val vm = viewModel()
    advanceUntilIdle()

    assertEquals(
      emptyState.copy(projects = listOf(project), sessions = listOf(session)),
      vm.uiState.value,
    )
  }

  @Test
  fun `project list error clears on successful retry`() = runTest {
    gateway.listProjectsError = HostException(HostErrorKind.UNREACHABLE, "Host offline")
    val vm = viewModel()
    advanceUntilIdle()
    assertEquals(HostDetailUiState(isLoading = false, error = "Host offline"), vm.uiState.value)

    gateway.listProjectsError = null
    vm.load()
    advanceUntilIdle()

    assertEquals(emptyState, vm.uiState.value)
  }

  @Test
  fun `active sessions error ends loading without publishing partial results`() = runTest {
    gateway.projects.add(project)
    gateway.activeSessionsError = HostException(HostErrorKind.REQUEST, "Sessions unavailable")
    val vm = viewModel()
    advanceUntilIdle()

    assertEquals(HostDetailUiState(isLoading = false, error = "Sessions unavailable"), vm.uiState.value)
  }

  @Test
  fun `createProject refreshes the host list and preserves active sessions`() = runTest {
    gateway.sessions.add(session)
    val vm = viewModel()
    advanceUntilIdle()

    // A change on the host distinguishes a refresh from a local insertion.
    val other = Project("/projects/other", "other")
    gateway.projects.add(other)
    vm.createProject("  demo  ")
    advanceUntilIdle()

    assertEquals(ActionUiState(completed = true), vm.createProjectState.value)
    assertEquals(
      emptyState.copy(projects = listOf(project, other), sessions = listOf(session)),
      vm.uiState.value,
    )
  }

  @Test
  fun `createProject shows errors only in the create dialog`() = runTest {
    gateway.createProjectError = HostException(HostErrorKind.REQUEST, "Name already exists")
    val vm = viewModel()
    advanceUntilIdle()

    vm.createProject("demo")
    advanceUntilIdle()

    assertEquals(ActionUiState(error = "Name already exists"), vm.createProjectState.value)
    assertEquals(ActionUiState(), vm.openPathState.value)
    assertEquals(emptyState, vm.uiState.value)
  }

  @Test
  fun `openPath calls openProject and refreshes the host list`() = runTest {
    val vm = viewModel()
    advanceUntilIdle()

    gateway.projects.add(project)
    vm.openPath("  /work/external  ")
    advanceUntilIdle()

    assertEquals(ActionUiState(completed = true), vm.openPathState.value)
    assertEquals(listOf(Project("/work/external", "external"), project), vm.uiState.value.projects)
  }

  @Test
  fun `openProject shows errors only in the open path dialog`() = runTest {
    gateway.openProjectError = HostException(HostErrorKind.REQUEST, "Path not found")
    val vm = viewModel()
    advanceUntilIdle()

    vm.openPath("/missing")
    advanceUntilIdle()

    assertEquals(ActionUiState(error = "Path not found"), vm.openPathState.value)
    assertEquals(ActionUiState(), vm.createProjectState.value)
    assertEquals(emptyState, vm.uiState.value)
  }
}
