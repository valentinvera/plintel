package dev.valentinvera.plintel

import dev.valentinvera.plintel.data.SavedHost
import dev.valentinvera.plintel.domain.HostErrorKind
import dev.valentinvera.plintel.domain.HostException
import dev.valentinvera.plintel.domain.HostInfo
import dev.valentinvera.plintel.domain.HostStatus
import dev.valentinvera.plintel.ui.hosts.HostsViewModel
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class HostsViewModelTest {

    private lateinit var gateway: FakeHostGateway
    private lateinit var store: FakeHostStore
    private val cipher = FakeTokenCipher()

    @Before
    fun setUp() {
        gateway = FakeHostGateway()
        store = FakeHostStore()
    }

    @After
    fun tearDown() {
        resetTestMain()
    }

    private fun viewModel() = HostsViewModel(
        gateway = gateway,
        store = store,
        cipher = cipher,
    )

    private fun savedHost(
        id: String,
        name: String = "",
        address: String = "10.0.2.2:8787",
    ): SavedHost = cipher.encrypt("plt_secret").let { encrypted ->
        SavedHost(
            id = id,
            name = name,
            address = address,
            encryptedTokenBase64 = encrypted.ciphertextBase64,
            ivBase64 = encrypted.ivBase64,
        )
    }

    @Test
    fun `add host succeeds persists and falls back to discovered host name`() = runTest {
        installTestMain()
        gateway.probeResult = {
            HostInfo(
                protocolVersion = 1u,
                hostId = "host-1",
                hostName = "Discovered Name",
                hostVersion = "0.1.0",
                os = "linux",
                projectsDir = "/projects",
            )
        }
        val vm = viewModel()
        advanceUntilIdle()

        vm.addHost(name = "", address = "10.0.2.2:8787", token = "plt_secret")
        advanceUntilIdle()

        assertTrue(vm.addHostState.value.saved)
        assertNull(vm.addHostState.value.error)

        assertEquals(1, store.hosts.size)
        val persisted = store.hosts.first()
        assertEquals("10.0.2.2:8787", persisted.address)
        assertTrue(persisted.encryptedTokenBase64 != "plt_secret")
        assertFalse(persisted.toString().contains("plt_secret"))

        val host = vm.uiState.value.hosts.single()
        assertEquals(HostStatus.ONLINE, host.status)
        assertEquals("Discovered Name", host.displayName)
    }

    @Test
    fun `add host fails on unauthorized and does not persist`() = runTest {
        installTestMain()
        gateway.probeError = HostException(HostErrorKind.UNAUTHORIZED, "Invalid pairing token")
        val vm = viewModel()
        advanceUntilIdle()

        vm.addHost(name = "Office", address = "10.0.2.2:8787", token = "plt_secret")
        advanceUntilIdle()

        assertFalse(vm.addHostState.value.saved)
        assertNotNull(vm.addHostState.value.error)
        assertTrue(store.hosts.isEmpty())
        assertTrue(vm.uiState.value.hosts.isEmpty())
    }

    @Test
    fun `add host fails on unreachable and does not persist`() = runTest {
        installTestMain()
        gateway.probeError = HostException(HostErrorKind.UNREACHABLE, "Could not reach host")
        val vm = viewModel()
        advanceUntilIdle()

        vm.addHost(name = "Office", address = "10.0.2.2:8787", token = "plt_secret")
        advanceUntilIdle()

        assertFalse(vm.addHostState.value.saved)
        assertNotNull(vm.addHostState.value.error)
        assertTrue(store.hosts.isEmpty())
    }

    @Test
    fun `refresh maps online unauthorized and offline accurately`() = runTest {
        installTestMain()
        store.hosts.addAll(
            listOf(
                savedHost("online", address = "online:1"),
                savedHost("unauth", address = "unauth:1"),
                savedHost("down", address = "down:1"),
            )
        )
        gateway.probeResult = { address ->
            when (address) {
                "online:1" -> HostInfo(
                    protocolVersion = 1u,
                    hostId = "h",
                    hostName = "Online Host",
                    hostVersion = "0.1.0",
                    os = "linux",
                    projectsDir = "/p",
                )
                "unauth:1" -> throw HostException(HostErrorKind.UNAUTHORIZED, "Invalid pairing token")
                else -> throw HostException(HostErrorKind.UNREACHABLE, "Could not reach host")
            }
        }
        val vm = viewModel()
        advanceUntilIdle()

        val byId = vm.uiState.value.hosts.associateBy { it.id }
        assertEquals(HostStatus.ONLINE, byId["online"]?.status)
        assertEquals(HostStatus.UNAUTHORIZED, byId["unauth"]?.status)
        assertEquals(HostStatus.OFFLINE, byId["down"]?.status)
        assertEquals("Online Host", byId["online"]?.displayName)
    }

    @Test
    fun `remove host requires confirmation then removes from store and list`() = runTest {
        installTestMain()
        store.hosts.add(savedHost("h1", name = "Office"))
        val vm = viewModel()
        advanceUntilIdle()
        assertEquals(1, vm.uiState.value.hosts.size)

        val host = vm.uiState.value.hosts.single()
        vm.requestRemove(host)

        // Confirmation stage: nothing removed yet.
        assertEquals(host, vm.pendingRemoval.value)
        assertEquals(1, store.hosts.size)

        vm.confirmRemove()
        advanceUntilIdle()

        assertNull(vm.pendingRemoval.value)
        assertTrue(store.hosts.isEmpty())
        assertTrue(vm.uiState.value.hosts.isEmpty())
    }
}
