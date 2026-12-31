package com.nola.data.local.security

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.KeyProperties
import dagger.hilt.android.qualifiers.ApplicationContext
import java.security.InvalidKeyException
import java.security.KeyStore
import java.security.KeyStoreException
import java.security.UnrecoverableKeyException
import java.util.Base64
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import javax.inject.Inject
import javax.inject.Singleton

@Singleton
class SecureTokenStore @Inject constructor(
    @ApplicationContext context: Context
) {
    private val preferences = context.getSharedPreferences("nola_secure_tokens", Context.MODE_PRIVATE)
    private val keyLock = Any()

    fun saveWebHostToken(token: String): Boolean = saveSecret(WEB_HOST_TOKEN, token)

    fun readWebHostToken(): String? = readSecret(WEB_HOST_TOKEN)

    fun saveWebHostTokenForHost(hostProfileId: String, token: String): Boolean {
        val key = webHostTokenKey(hostProfileId)
        return saveSecret(key, token)
    }

    fun readWebHostTokenForHost(hostProfileId: String): String? =
        readSecret(webHostTokenKey(hostProfileId))

    internal fun saveHostCredentials(
        hostId: String, token: String, logicalOrigin: String, invitation: String?, retiredOrigins: Set<String>,
    ): () -> Unit {
        val sealedToken = encryptSecret(token)
        return updateHostCredentials(buildMap {
            put(WEB_HOST_TOKEN, sealedToken)
            put(webHostTokenKey(hostId), sealedToken)
            retiredOrigins.forEach { put(relayKey(it), null) }
            if (invitation != null) put(relayKey(logicalOrigin), encryptSecret(invitation.trim()))
        })
    }

    internal fun removeHostCredentials(hostId: String, retiredOrigins: Set<String>, active: Boolean): () -> Unit =
        updateHostCredentials(buildMap {
            put(webHostTokenKey(hostId), null)
            retiredOrigins.forEach { put(relayKey(it), null) }
            if (active) put(WEB_HOST_TOKEN, null)
        })

    // Older builds could leave an encrypted invitation behind after switching to LAN.
    // Inspect only keys in the known relay namespace, never the invitation values.
    internal fun savedRelayOrigins(): Set<String> = preferences.all.keys.asSequence()
        .filter { it.startsWith(RELAY_PAIRING_URL_PREFIX) }
        .map { it.removePrefix(RELAY_PAIRING_URL_PREFIX) }
        .filter { RELAY_ORIGIN.matches(it) }
        .toSet()

    /** Caller holds the profile lock. Keep only ciphertext for rollback if the roster write fails. */
    private fun updateHostCredentials(updates: Map<String, String?>): () -> Unit {
        val previous = updates.keys.associateWith { preferences.getString(it, null) }
        fun write(values: Map<String, String?>) {
            val editor = preferences.edit()
            values.forEach { (name, value) -> editor.putString(name, value) }
            check(editor.commit()) { "Unable to store Web Host credentials" }
        }
        try {
            write(updates)
        } catch (error: Exception) {
            // SharedPreferences can update its in-memory view even if commit() returns false.
            write(previous)
            throw error
        }
        return { write(previous) }
    }

    private fun relayKey(logicalOrigin: String) = "$RELAY_PAIRING_URL_PREFIX${logicalOrigin.trim().lowercase()}"

    fun readRelayPairingUrl(logicalOrigin: String): String? = readSecret(relayKey(logicalOrigin))

    private fun webHostTokenKey(hostProfileId: String): String {
        val normalized = hostProfileId.trim()
        require(normalized.isNotEmpty()) { "Host profile ID must not be blank" }
        return "$WEB_HOST_TOKEN_PREFIX$normalized"
    }

    fun readBackendAccessToken(): String? = readSecret(BACKEND_ACCESS_TOKEN)

    fun saveModelAccountSecret(reference: String, value: String): Boolean {
        require(reference.startsWith("android-model:"))
        return saveSecret(reference,value)
    }
    fun readModelAccountSecret(reference: String): String? {
        require(reference.startsWith("android-model:")) { "This account credential is not available on this device" }
        return readSecret(reference)
    }
    fun deleteModelAccountSecret(reference: String) {
        require(reference.startsWith("android-model:"))
        deleteSecret(reference)
    }
    fun pruneModelAccountSecrets(referenced: Set<String>) {
        val orphans = preferences.all.keys.filter { it.startsWith("android-model:") && it !in referenced }
        if (orphans.isEmpty()) return
        val editor = preferences.edit()
        orphans.forEach { editor.remove(it) }
        editor.apply()
    }
    fun clearModelAccountSecrets() {
        pruneModelAccountSecrets(emptySet())
    }

    fun saveLocalModelApiKey(apiKey: String): Boolean = saveSecret(LOCAL_MODEL_API_KEY, apiKey)

    fun deleteLocalModelApiKey() = deleteSecret(LOCAL_MODEL_API_KEY)

    fun clearAll() {
        preferences.edit().clear().commit()
        synchronized(keyLock) {
            runCatching {
                val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
                if (store.containsAlias(KEY_ALIAS)) store.deleteEntry(KEY_ALIAS)
            }
        }
    }

    private fun saveSecret(name: String, value: String): Boolean = runCatching {
        if (value.isBlank()) {
            deleteSecret(name)
            return true
        }
        preferences.edit().putString(name, encryptSecret(value)).commit()
    }.getOrDefault(false)

    private fun encryptSecret(value: String): String {
        return try {
            encryptWithKey(value, key())
        } catch (error: Exception) {
            if (!isRecoverableKeystoreError(error)) throw error
            encryptWithKey(value, resetKey())
        }
    }

    private fun encryptWithKey(value: String, secretKey: SecretKey): String {
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, secretKey)
        val ciphertext = cipher.doFinal(value.toByteArray(Charsets.UTF_8))
        return Base64.getEncoder().encodeToString(cipher.iv + ciphertext)
    }

    private fun isRecoverableKeystoreError(error: Throwable): Boolean =
        error is KeyPermanentlyInvalidatedException ||
            error is UnrecoverableKeyException ||
            error is InvalidKeyException ||
            error is KeyStoreException

    private fun readSecret(name: String): String? = runCatching {
        val encoded = preferences.getString(name, null) ?: return null
        val sealed = Base64.getDecoder().decode(encoded)
        require(sealed.size > NONCE_BYTES + 16)
        val nonce = sealed.copyOfRange(0, NONCE_BYTES)
        val ciphertext = sealed.copyOfRange(NONCE_BYTES, sealed.size)
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(128, nonce))
        String(cipher.doFinal(ciphertext), Charsets.UTF_8)
    }.getOrNull()?.takeIf { it.isNotBlank() }

    private fun deleteSecret(name: String) {
        preferences.edit().remove(name).apply()
    }

    private fun key(): SecretKey = synchronized(keyLock) {
        val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (store.getKey(KEY_ALIAS, null) as? SecretKey)?.let { return@synchronized it }
        generateNewKey()
    }

    private fun resetKey(): SecretKey = synchronized(keyLock) {
        runCatching {
            val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
            if (store.containsAlias(KEY_ALIAS)) store.deleteEntry(KEY_ALIAS)
        }
        // Clear old ciphertexts that can no longer decrypt under the rotated key.
        preferences.edit().clear().commit()
        generateNewKey()
    }

    private fun generateNewKey(): SecretKey {
        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
        generator.init(
            KeyGenParameterSpec.Builder(
                KEY_ALIAS,
                KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT
            )
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setRandomizedEncryptionRequired(true)
                .build()
        )
        return generator.generateKey()
    }

    private companion object {
        const val KEY_ALIAS = "nola.web_host.token.v1"
        const val WEB_HOST_TOKEN = "web_host_token"
        const val WEB_HOST_TOKEN_PREFIX = "web_host_token:"
        const val RELAY_PAIRING_URL_PREFIX = "relay_pairing_url:"
        val RELAY_ORIGIN = Regex("http://relay-[a-z2-7]{52}[.]localhost")
        const val BACKEND_ACCESS_TOKEN = "backend_access_token"
        const val LOCAL_MODEL_API_KEY = "local_model_api_key"
        const val TRANSFORMATION = "AES/GCM/NoPadding"
        const val NONCE_BYTES = 12
    }
}
