package dev.valentinvera.plintel

import android.content.Context
import dev.valentinvera.plintel.data.HostStore
import dev.valentinvera.plintel.data.KeystoreTokenCipher
import dev.valentinvera.plintel.data.SharedPrefsHostStore
import dev.valentinvera.plintel.data.TokenCipher
import dev.valentinvera.plintel.data.UniffiHostGateway
import dev.valentinvera.plintel.domain.HostGateway

/** Manual composition root. No DI framework; every dependency is injectable. */
class AppContainer(context: Context) {
    private val appContext = context.applicationContext

    val hostGateway: HostGateway = UniffiHostGateway()
    val tokenCipher: TokenCipher = KeystoreTokenCipher()
    val hostStore: HostStore = SharedPrefsHostStore(appContext)
}
