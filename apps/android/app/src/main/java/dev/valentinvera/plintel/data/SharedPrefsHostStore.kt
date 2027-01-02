package dev.valentinvera.plintel.data

import android.content.Context
import android.content.SharedPreferences
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject

/**
 * [HostStore] backed by private [SharedPreferences]. Host credentials are kept
 * in the app-private `plintel_hosts` preferences file, which the backup rules
 * in `res/xml` explicitly exclude from cloud backup and device transfer.
 */
class SharedPrefsHostStore(context: Context) : HostStore {

    private val prefs: SharedPreferences =
        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)

    override suspend fun load(): List<SavedHost> =
        withContext(Dispatchers.IO) { readAll() }

    override suspend fun save(host: SavedHost) = withContext(Dispatchers.IO) {
        val current = readAll().toMutableList()
        val index = current.indexOfFirst { it.id == host.id }
        if (index >= 0) {
            current[index] = host
        } else {
            current.add(host)
        }
        prefs.edit().putString(KEY_HOSTS, current.toJsonArray().toString()).apply()
    }

    override suspend fun remove(id: String) = withContext(Dispatchers.IO) {
        val remaining = readAll().filterNot { it.id == id }
        prefs.edit().putString(KEY_HOSTS, remaining.toJsonArray().toString()).apply()
    }

    private fun readAll(): List<SavedHost> {
        val raw = prefs.getString(KEY_HOSTS, null) ?: return emptyList()
        return runCatching {
            val array = JSONArray(raw)
            (0 until array.length()).map { index -> array.getJSONObject(index).toSavedHost() }
        }.getOrDefault(emptyList())
    }

    private fun JSONObject.toSavedHost() = SavedHost(
        id = getString(KEY_ID),
        name = getString(KEY_NAME),
        address = getString(KEY_ADDRESS),
        encryptedTokenBase64 = getString(KEY_TOKEN),
        ivBase64 = getString(KEY_IV),
    )

    private fun List<SavedHost>.toJsonArray(): JSONArray = JSONArray().also { array ->
        forEach { host ->
            array.put(
                JSONObject()
                    .put(KEY_ID, host.id)
                    .put(KEY_NAME, host.name)
                    .put(KEY_ADDRESS, host.address)
                    .put(KEY_TOKEN, host.encryptedTokenBase64)
                    .put(KEY_IV, host.ivBase64)
            )
        }
    }

    private companion object {
        const val PREFS_NAME = "plintel_hosts"
        const val KEY_HOSTS = "hosts"
        const val KEY_ID = "id"
        const val KEY_NAME = "name"
        const val KEY_ADDRESS = "address"
        const val KEY_TOKEN = "encryptedTokenBase64"
        const val KEY_IV = "ivBase64"
    }
}
