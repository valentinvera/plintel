package dev.valentinvera.plintel

import android.app.Application

/** Holds the app-scoped [AppContainer] across configuration changes. */
class PlintelApplication : Application() {
    lateinit var container: AppContainer
        private set

    override fun onCreate() {
        super.onCreate()
        container = AppContainer(this)
    }
}
