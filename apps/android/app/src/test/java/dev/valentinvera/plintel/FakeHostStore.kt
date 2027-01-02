package dev.valentinvera.plintel

import dev.valentinvera.plintel.data.EncryptedToken
import dev.valentinvera.plintel.data.HostStore
import dev.valentinvera.plintel.data.SavedHost
import dev.valentinvera.plintel.data.TokenCipher
import java.util.Base64

/** In-memory [HostStore] for JVM ViewModel tests. */
class FakeHostStore(initial: List<SavedHost> = emptyList()) : HostStore {
    val hosts: MutableList<SavedHost> = initial.toMutableList()

    override suspend fun load(): List<SavedHost> = hosts.toList()

    override suspend fun save(host: SavedHost) {
        val index = hosts.indexOfFirst { it.id == host.id }
        if (index >= 0) {
            hosts[index] = host
        } else {
            hosts.add(host)
        }
    }

    override suspend fun remove(id: String) {
        hosts.removeAll { it.id == id }
    }
}

/**
 * A [TokenCipher] that round-trips through Base64. It is only used in tests;
 * production uses the Android Keystore implementation.
 */
class FakeTokenCipher : TokenCipher {
    override fun encrypt(plaintext: String): EncryptedToken = EncryptedToken(
        ciphertextBase64 = Base64.getEncoder().encodeToString(plaintext.toByteArray(Charsets.UTF_8)),
        ivBase64 = "AAECAwQFBgcICQoLDA0ODw==",
    )

    override fun decrypt(token: EncryptedToken): String =
        String(Base64.getDecoder().decode(token.ciphertextBase64), Charsets.UTF_8)
}
