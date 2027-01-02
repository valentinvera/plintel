@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)

package dev.valentinvera.plintel

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.setMain

/**
 * Points [Dispatchers.Main] (used by `viewModelScope`) at a
 * [StandardTestDispatcher] that shares the active `runTest` scheduler, so the
 * ViewModels' coroutines advance deterministically with `advanceUntilIdle()`.
 */
fun TestScope.installTestMain() {
    Dispatchers.setMain(StandardTestDispatcher(testScheduler))
}

fun resetTestMain() {
    Dispatchers.resetMain()
}
