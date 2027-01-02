package dev.valentinvera.plintel.data

/**
 * A persisted host. Tokens are stored only as AES-GCM ciphertext; the pairing
 * token is never exposed by [toString] or held in plaintext.
 */
data class SavedHost(
    val id: String,
    val name: String,
    val address: String,
    val encryptedTokenBase64: String,
    val ivBase64: String,
) {
    override fun toString(): String =
        "SavedHost(id=$id, name=$name, address=$address, token=<redacted>)"
}

/** Persistence for saved hosts. */
interface HostStore {
    suspend fun load(): List<SavedHost>
    suspend fun save(host: SavedHost)
    suspend fun remove(id: String)
}
