package dev.valentinvera.plintel.data

/** AES-GCM ciphertext plus its IV, both Base64-encoded. */
data class EncryptedToken(val ciphertextBase64: String, val ivBase64: String)

/**
 * Encrypts and decrypts pairing tokens. The Android implementation uses an
 * Android Keystore AES-256-GCM key; tests substitute a fake.
 */
interface TokenCipher {
    fun encrypt(plaintext: String): EncryptedToken
    fun decrypt(token: EncryptedToken): String
}
