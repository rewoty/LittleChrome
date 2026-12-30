package com.littlechrome.browser.vault

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import com.littlechrome.browser.engine.UrlHelper
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import com.littlechrome.browser.engine.LittleChromeNative
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import java.security.KeyStore
import java.security.SecureRandom
import java.util.UUID
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.SecretKeySpec

data class VaultUiState(
    val isUnlocked: Boolean = false,
    val hasLocalVault: Boolean = false,
    val email: String = "",
    val serverUrl: String = "",
    val items: List<VaultItem> = emptyList(),
    val statusMessage: String? = null,
    val isBusy: Boolean = false,
)

/**
 * Local Zero-Knowledge Password Manager with optional LAN sync to Desktop `vault-server`
 * AND lightweight WebView autofill bridge integration.
 */
class VaultManager(context: Context) {

    private val appContext = context.applicationContext
    private val vaultFile = File(appContext.filesDir, "littlechrome_vault.json")
    private val sessionPrefs = appContext.getSharedPreferences("littlechrome_vault_session", Context.MODE_PRIVATE)
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    @Volatile
    private var encryptionKey: SecretKey? = null
    @Volatile
    private var authToken: String? = null
    @Volatile
    private var version: Long = 1L
    @Volatile
    private var currentVault: VaultData = VaultData()

    private val _state = MutableStateFlow(
        VaultUiState(
            hasLocalVault = vaultFile.exists(),
            email = readStoredEmail(),
        )
    )
    val state: StateFlow<VaultUiState> = _state.asStateFlow()

    init {
        restorePersistedSession()
    }

    private fun getOrCreateKeystoreWrapKey(): SecretKey? = runCatching {
        val ks = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        val alias = "littlechrome_vault_session_wrap"
        val existing = ks.getKey(alias, null) as? SecretKey
        if (existing != null) return@runCatching existing
        val gen = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
        val spec = KeyGenParameterSpec.Builder(
            alias,
            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
        )
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .build()
        gen.init(spec)
        gen.generateKey()
    }.getOrNull()

    private fun savePersistedSession(email: String, serverUrl: String, key: SecretKey, token: String?) {
        runCatching {
            val wrapKey = getOrCreateKeystoreWrapKey() ?: return
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(Cipher.ENCRYPT_MODE, wrapKey)
            val wrapped = cipher.doFinal(key.encoded)
            val ivB64 = Base64.encodeToString(cipher.iv, Base64.NO_WRAP)
            val ctB64 = Base64.encodeToString(wrapped, Base64.NO_WRAP)
            sessionPrefs.edit()
                .putString("email", email)
                .putString("server_url", serverUrl)
                .putString("token", token ?: "")
                .putString("wrap_iv", ivB64)
                .putString("wrap_ct", ctB64)
                .apply()
        }
    }

    private fun clearPersistedSession() {
        sessionPrefs.edit().clear().apply()
    }

    private fun restorePersistedSession() {
        runCatching {
            val email = sessionPrefs.getString("email", "").orEmpty()
            val ivB64 = sessionPrefs.getString("wrap_iv", "").orEmpty()
            val ctB64 = sessionPrefs.getString("wrap_ct", "").orEmpty()
            if (email.isEmpty() || ivB64.isEmpty() || ctB64.isEmpty() || !vaultFile.exists()) return
            val wrapKey = getOrCreateKeystoreWrapKey() ?: return
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(Cipher.DECRYPT_MODE, wrapKey, GCMParameterSpec(128, Base64.decode(ivB64, Base64.NO_WRAP)))
            val rawKey = cipher.doFinal(Base64.decode(ctB64, Base64.NO_WRAP))
            val key = SecretKeySpec(rawKey, "AES")
            if (tryUnlockLocal(email, key)) {
                authToken = sessionPrefs.getString("token", "")?.takeIf { it.isNotEmpty() }
                val serverUrl = sessionPrefs.getString("server_url", "").orEmpty()
                _state.value = VaultUiState(
                    isUnlocked = true,
                    hasLocalVault = true,
                    email = email,
                    serverUrl = serverUrl,
                    items = activeItems(),
                    statusMessage = "Сессия восстановлена",
                    isBusy = false,
                )
            }
        }
    }

    private fun readStoredEmail(): String {
        if (!vaultFile.exists()) return ""
        return runCatching {
            JSONObject(vaultFile.readText()).optString("email", "")
        }.getOrDefault("")
    }

    suspend fun unlockOrCreate(
        email: String,
        masterPassword: String,
        serverUrl: String,
        isRegister: Boolean,
    ): Result<String> = withContext(Dispatchers.IO) {
        val normEmail = VaultCrypto.normalizeEmail(email)
        val cleanServer = serverUrl.trim().trimEnd('/')
        if (normEmail.isEmpty() || masterPassword.length < 6) {
            return@withContext Result.failure(IllegalArgumentException("Укажите email и мастер-пароль (от 6 символов)"))
        }

        _state.value = _state.value.copy(isBusy = true, statusMessage = null)
        try {
            val derived = VaultCrypto.deriveKeys(normEmail, masterPassword)

            if (cleanServer.isNotEmpty()) {
                // Sync with Desktop LittleChrome vault-server
                val syncResult = syncWithDesktopServer(
                    serverUrl = cleanServer,
                    email = normEmail,
                    derived = derived,
                    isRegister = isRegister,
                )
                if (syncResult.isSuccess) {
                    val msg = syncResult.getOrDefault("Синхронизировано")
                    encryptionKey?.let { savePersistedSession(normEmail, cleanServer, it, authToken) }
                    _state.value = VaultUiState(
                        isUnlocked = true,
                        hasLocalVault = vaultFile.exists(),
                        email = normEmail,
                        serverUrl = cleanServer,
                        items = activeItems(),
                        statusMessage = msg,
                        isBusy = false,
                    )
                    return@withContext Result.success(msg)
                } else {
                    val err = syncResult.exceptionOrNull()?.message ?: "Сервер недоступен"
                    // Fall back to local encrypted cache if present
                    if (vaultFile.exists() && tryUnlockLocal(normEmail, derived.encryptionKey)) {
                        savePersistedSession(normEmail, cleanServer, derived.encryptionKey, authToken)
                        val fallbackMsg = "Офлайн-режим ($err)"
                        _state.value = VaultUiState(
                            isUnlocked = true,
                            hasLocalVault = true,
                            email = normEmail,
                            serverUrl = cleanServer,
                            items = activeItems(),
                            statusMessage = fallbackMsg,
                            isBusy = false,
                        )
                        return@withContext Result.success(fallbackMsg)
                    }
                    _state.value = _state.value.copy(isBusy = false, statusMessage = err)
                    return@withContext Result.failure(IllegalStateException(err))
                }
            }

            // Pure offline local E2E vault
            if (isRegister || !vaultFile.exists()) {
                encryptionKey = derived.encryptionKey
                currentVault = VaultData()
                version = 1L
                persistLocal(normEmail)
                savePersistedSession(normEmail, "", derived.encryptionKey, null)
                val msg = "Локальное E2E-хранилище создано"
                _state.value = VaultUiState(
                    isUnlocked = true,
                    hasLocalVault = true,
                    email = normEmail,
                    serverUrl = "",
                    items = emptyList(),
                    statusMessage = msg,
                    isBusy = false,
                )
                return@withContext Result.success(msg)
            }

            if (!tryUnlockLocal(normEmail, derived.encryptionKey)) {
                val msg = "Неверный email или мастер-пароль"
                _state.value = _state.value.copy(isBusy = false, statusMessage = msg)
                return@withContext Result.failure(IllegalArgumentException(msg))
            }

            savePersistedSession(normEmail, "", derived.encryptionKey, null)
            val msg = "Хранилище разблокировано"
            _state.value = VaultUiState(
                isUnlocked = true,
                hasLocalVault = true,
                email = normEmail,
                serverUrl = "",
                items = activeItems(),
                statusMessage = msg,
                isBusy = false,
            )
            Result.success(msg)
        } catch (e: Exception) {
            val msg = e.message ?: "Ошибка разблокировки"
            _state.value = _state.value.copy(isBusy = false, statusMessage = msg)
            Result.failure(e)
        }
    }

    fun lock() {
        encryptionKey = null
        authToken = null
        currentVault = VaultData()
        clearPersistedSession()
        _state.value = VaultUiState(
            isUnlocked = false,
            hasLocalVault = vaultFile.exists(),
            email = readStoredEmail(),
            serverUrl = _state.value.serverUrl,
            items = emptyList(),
            statusMessage = "Хранилище заблокировано",
        )
    }

    fun wipeLocalVault() {
        encryptionKey = null
        authToken = null
        currentVault = VaultData()
        clearPersistedSession()
        runCatching { if (vaultFile.exists()) vaultFile.delete() }
        _state.value = VaultUiState(
            isUnlocked = false,
            hasLocalVault = false,
            email = "",
            serverUrl = "",
            items = emptyList(),
            statusMessage = "Локальное хранилище удалено",
        )
    }

    suspend fun saveItem(
        name: String,
        url: String,
        username: String,
        password: String,
        notes: String = "",
        existingId: String? = null,
    ): Result<Unit> = withContext(Dispatchers.IO) {
        val key = encryptionKey ?: return@withContext Result.failure(IllegalStateException("Хранилище заблокировано"))
        val now = System.currentTimeMillis()
        val list = currentVault.items.toMutableList()
        val existingIdx = if (existingId != null) list.indexOfFirst { it.id == existingId } else -1

        if (existingIdx >= 0) {
            val prev = list[existingIdx]
            list[existingIdx] = prev.copy(
                name = name.ifBlank { UrlHelper.extractHost(url).ifEmpty { url } },
                url = url.trim(),
                username = username.trim(),
                password = password,
                notes = notes,
                updatedAt = now,
                deleted = false,
            )
        } else {
            list.add(
                VaultItem(
                    id = UUID.randomUUID().toString(),
                    name = name.ifBlank { UrlHelper.extractHost(url).ifEmpty { url } },
                    url = url.trim(),
                    username = username.trim(),
                    password = password,
                    notes = notes,
                    createdAt = now,
                    updatedAt = now,
                    deleted = false,
                )
            )
        }

        currentVault = currentVault.copy(items = list)
        persistLocal(_state.value.email, key)
        pushToServerIfConfigured(key)
        _state.value = _state.value.copy(
            items = activeItems(),
            statusMessage = "Пароль сохранён",
        )
        Result.success(Unit)
    }

    suspend fun deleteItem(id: String): Result<Unit> = withContext(Dispatchers.IO) {
        val key = encryptionKey ?: return@withContext Result.failure(IllegalStateException("Хранилище заблокировано"))
        val now = System.currentTimeMillis()
        val updated = currentVault.items.map { item ->
            if (item.id == id) item.copy(deleted = true, updatedAt = now) else item
        }
        currentVault = currentVault.copy(items = updated)
        persistLocal(_state.value.email, key)
        pushToServerIfConfigured(key)
        _state.value = _state.value.copy(
            items = activeItems(),
            statusMessage = "Запись удалена",
        )
        Result.success(Unit)
    }

    /**
     * Imports passwords from a Chrome / Firefox / Bitwarden / LittleChrome CSV file,
     * deduplicating existing `(url, username, password)` entries, encrypting locally
     * and syncing with desktop `vault-server` if configured.
     */
    suspend fun importCsv(csvText: String): Result<Int> = withContext(Dispatchers.IO) {
        val key = encryptionKey
            ?: return@withContext Result.failure(IllegalStateException("Сначала разблокируйте хранилище"))
        val parsed = try {
            VaultCsv.parseChromePasswordsCsv(csvText)
        } catch (e: Exception) {
            return@withContext Result.failure(e)
        }
        if (parsed.isEmpty()) {
            return@withContext Result.failure(IllegalArgumentException("В CSV-файле не найдено ни одного пароля"))
        }

        val existingKeys = activeItems().mapTo(HashSet()) { item ->
            "${item.url.trim().lowercase()}|${item.username.trim().lowercase()}|${item.password}"
        }
        val list = currentVault.items.toMutableList()
        var added = 0
        for (entry in parsed) {
            val sig = "${entry.url.trim().lowercase()}|${entry.username.trim().lowercase()}|${entry.password}"
            if (existingKeys.add(sig)) {
                list.add(entry)
                added++
            }
        }

        if (added > 0) {
            currentVault = currentVault.copy(items = list)
            persistLocal(_state.value.email, key)
            pushToServerIfConfigured(key)
        }
        val skipped = parsed.size - added
        val msg = if (skipped > 0) {
            "Импортировано паролей из CSV: $added (дубликатов пропущено: $skipped)"
        } else {
            "Импортировано паролей из CSV: $added"
        }
        _state.value = _state.value.copy(
            items = activeItems(),
            statusMessage = msg,
        )
        Result.success(added)
    }

    fun exportCsv(): String = VaultCsv.exportChromePasswordsCsv(activeItems())

    // ==================== WebView Autofill Bridge Helpers ====================

    /**
     * Thread-safe snapshot lookup of matching credentials for [pageUrl].
     * Delegates domain scoring to Rust (`LittleChromeNative.vaultMatchItemsJson`) using stripped
     * metadata `{id, url, updatedAt, deleted}` when loaded, with pure-Kotlin fallback.
     */
    fun findMatchingLogins(pageUrl: String): List<VaultItem> {
        if (encryptionKey == null) return emptyList()
        val items = activeItems()
        if (items.isEmpty()) return emptyList()

        val seen = HashSet<Pair<String, String>>()
        if (LittleChromeNative.isLoaded) {
            val metaArr = JSONArray()
            for (item in items) {
                metaArr.put(
                    JSONObject().apply {
                        put("id", item.id)
                        put("url", item.url)
                        put("updatedAt", item.updatedAt)
                        put("deleted", item.deleted)
                    }
                )
            }
            val matchedIdsJson = LittleChromeNative.vaultMatchItemsJson(metaArr.toString(), pageUrl)
            if (!matchedIdsJson.isNullOrEmpty()) {
                val parsed = runCatching {
                    val byId = items.associateBy { it.id }
                    val idsArr = JSONArray(matchedIdsJson)
                    val out = ArrayList<VaultItem>(idsArr.length())
                    for (i in 0 until idsArr.length()) {
                        val id = idsArr.optString(i, "")
                        val item = byId[id] ?: continue
                        val dedupKey = item.username.trim().lowercase() to item.password
                        if (seen.add(dedupKey)) {
                            out.add(item)
                        }
                    }
                    out
                }.getOrNull()
                if (parsed != null) return parsed
            }
        }

        val cleanDomain = UrlHelper.extractHost(pageUrl).lowercase().removePrefix("www.")
        if (cleanDomain.isEmpty()) return emptyList()
        return items
            .mapNotNull { item ->
                val host = UrlHelper.extractHost(item.url)
                if (host.isEmpty()) return@mapNotNull null
                val rank = when {
                    host == cleanDomain -> 0
                    cleanDomain.endsWith(".$host") -> 1
                    host.endsWith(".$cleanDomain") -> 2
                    else -> return@mapNotNull null
                }
                rank to item
            }
            .sortedWith(
                compareBy<Pair<Int, VaultItem>> { it.first }
                    .thenByDescending { it.second.updatedAt }
            )
            .mapNotNull { (_, item) ->
                val dedupKey = item.username.trim().lowercase() to item.password
                if (seen.add(dedupKey)) item else null
            }
    }

    fun saveLoginFromBridge(origin: String, username: String, password: String) {
        if (password.isEmpty()) return
        scope.launch {
            if (encryptionKey == null && !vaultFile.exists()) {
                val raw = ByteArray(32).also { SecureRandom().nextBytes(it) }
                val autoKey = SecretKeySpec(raw, "AES")
                val autoEmail = "local@littlechrome.local"
                encryptionKey = autoKey
                currentVault = VaultData()
                version = 1L
                persistLocal(autoEmail, autoKey)
                savePersistedSession(autoEmail, "", autoKey, null)
                _state.value = _state.value.copy(
                    isUnlocked = true,
                    hasLocalVault = true,
                    email = autoEmail,
                )
            }
            if (encryptionKey == null) return@launch
            val host = UrlHelper.extractHost(origin)
            val existing = activeItems().firstOrNull {
                UrlHelper.extractHost(it.url) == host && it.username.equals(username, ignoreCase = true)
            }
            saveItem(
                name = host.ifEmpty { origin },
                url = origin,
                username = username,
                password = password,
                existingId = existing?.id,
            )
        }
    }

    private fun activeItems(): List<VaultItem> =
        currentVault.items.filter { !it.deleted }.sortedByDescending { it.updatedAt }

    private fun tryUnlockLocal(email: String, key: SecretKey): Boolean {
        if (!vaultFile.exists()) return false
        return try {
            val obj = JSONObject(vaultFile.readText())
            val storedEmail = obj.optString("email", "")
            if (storedEmail.isNotEmpty() && storedEmail != email) return false
            val iv = obj.getString("iv")
            val ct = obj.getString("ciphertext")
            val decrypted = VaultCrypto.decryptVault(key, iv, ct)
            encryptionKey = key
            currentVault = decrypted
            version = obj.optLong("version", 1L)
            true
        } catch (_: Exception) {
            false
        }
    }

    private fun persistLocal(email: String, key: SecretKey? = encryptionKey) {
        val activeKey = key ?: return
        val enc = VaultCrypto.encryptVault(activeKey, currentVault)
        val obj = JSONObject().apply {
            put("email", email)
            put("version", version)
            put("iv", enc.iv)
            put("ciphertext", enc.ciphertext)
        }
        vaultFile.writeText(obj.toString())
    }

    private fun syncWithDesktopServer(
        serverUrl: String,
        email: String,
        derived: DerivedVaultKeys,
        isRegister: Boolean,
    ): Result<String> {
        return try {
            if (isRegister) {
                val empty = VaultData()
                val enc = VaultCrypto.encryptVault(derived.encryptionKey, empty)
                val body = JSONObject().apply {
                    put("email", email)
                    put("auth_hash", derived.authHash)
                    put("initial_iv", enc.iv)
                    put("initial_ciphertext", enc.ciphertext)
                }
                val resp = httpJson("$serverUrl/api/auth/register", "POST", body.toString(), null)
                if (resp.first !in 200..299) {
                    return Result.failure(IllegalStateException(resp.second.optString("message", "Ошибка регистрации (${resp.first})")))
                }
                authToken = resp.second.getString("token")
                encryptionKey = derived.encryptionKey
                currentVault = empty
                version = 1L
                persistLocal(email)
                return Result.success("Аккаунт создан и синхронизирован")
            }

            val loginBody = JSONObject().apply {
                put("email", email)
                put("auth_hash", derived.authHash)
            }
            val loginResp = httpJson("$serverUrl/api/auth/login", "POST", loginBody.toString(), null)
            if (loginResp.first !in 200..299) {
                return Result.failure(IllegalStateException(loginResp.second.optString("message", "Ошибка входа (${loginResp.first})")))
            }
            val token = loginResp.second.getString("token")
            val vaultResp = httpJson("$serverUrl/api/vault", "GET", null, token)
            if (vaultResp.first !in 200..299) {
                return Result.failure(IllegalStateException("Не удалось загрузить хранилище (${vaultResp.first})"))
            }
            val remote = VaultCrypto.decryptVault(
                derived.encryptionKey,
                vaultResp.second.getString("iv"),
                vaultResp.second.getString("ciphertext"),
            )
            authToken = token
            encryptionKey = derived.encryptionKey
            currentVault = remote
            version = vaultResp.second.optLong("version", 1L)
            persistLocal(email)
            Result.success("Синхронизировано с ПК (${activeItems().size} записей)")
        } catch (e: Exception) {
            Result.failure(e)
        }
    }

    private fun pushToServerIfConfigured(key: SecretKey) {
        val server = _state.value.serverUrl.trim().trimEnd('/')
        val token = authToken
        if (server.isEmpty() || token.isNullOrEmpty()) return
        runCatching {
            val enc = VaultCrypto.encryptVault(key, currentVault)
            val body = JSONObject().apply {
                put("expected_version", version)
                put("iv", enc.iv)
                put("ciphertext", enc.ciphertext)
            }
            val resp = httpJson("$server/api/vault", "PUT", body.toString(), token)
            if (resp.first in 200..299) {
                version = resp.second.optLong("version", version + 1)
                persistLocal(_state.value.email, key)
            } else if (resp.first == 409) {
                val latest = resp.second.optJSONObject("latest") ?: return@runCatching
                val remote = VaultCrypto.decryptVault(
                    key,
                    latest.getString("iv"),
                    latest.getString("ciphertext"),
                )
                currentVault = VaultCrypto.mergeVaults(currentVault, remote)
                version = latest.optLong("version", version)
                val mergedEnc = VaultCrypto.encryptVault(key, currentVault)
                val retryBody = JSONObject().apply {
                    put("expected_version", version)
                    put("iv", mergedEnc.iv)
                    put("ciphertext", mergedEnc.ciphertext)
                }
                val retry = httpJson("$server/api/vault", "PUT", retryBody.toString(), token)
                if (retry.first in 200..299) {
                    version = retry.second.optLong("version", version + 1)
                    persistLocal(_state.value.email, key)
                }
            }
        }
    }

    private fun httpJson(
        urlStr: String,
        method: String,
        body: String?,
        bearerToken: String?,
    ): Pair<Int, JSONObject> {
        val conn = (URL(urlStr).openConnection() as HttpURLConnection).apply {
            requestMethod = method
            connectTimeout = 6000
            readTimeout = 8000
            setRequestProperty("Accept", "application/json")
            if (bearerToken != null) {
                setRequestProperty("Authorization", "Bearer $bearerToken")
            }
            if (body != null) {
                doOutput = true
                setRequestProperty("Content-Type", "application/json; charset=utf-8")
                outputStream.use { it.write(body.toByteArray(Charsets.UTF_8)) }
            }
        }
        return try {
            val code = conn.responseCode
            val stream = if (code in 200..299) conn.inputStream else conn.errorStream
            val text = stream?.bufferedReader()?.use { it.readText() } ?: "{}"
            val json = runCatching { JSONObject(text) }.getOrDefault(JSONObject())
            code to json
        } finally {
            conn.disconnect()
        }
    }
}
