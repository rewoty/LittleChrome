package com.littlechrome.browser.vault

import com.littlechrome.browser.engine.LittleChromeNative
import org.json.JSONArray
import org.json.JSONObject
import java.nio.charset.StandardCharsets
import java.security.SecureRandom
import java.util.Base64
import java.util.UUID
import javax.crypto.Cipher
import javax.crypto.Mac
import javax.crypto.SecretKey
import javax.crypto.SecretKeyFactory
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.PBEKeySpec
import javax.crypto.spec.SecretKeySpec

data class VaultItem(
    val id: String = UUID.randomUUID().toString(),
    val name: String = "",
    val url: String = "",
    val username: String = "",
    val password: String = "",
    val notes: String = "",
    val createdAt: Long = System.currentTimeMillis(),
    val updatedAt: Long = System.currentTimeMillis(),
    val deleted: Boolean = false,
)

data class VaultData(
    val schema: Int = 1,
    val items: List<VaultItem> = emptyList(),
    val neverSave: List<String> = emptyList(),
)

data class DerivedVaultKeys(
    val encryptionKey: SecretKey,
    val authHash: String,
)

data class EncryptedPayload(
    val iv: String,
    val ciphertext: String,
)

data class PasswordStrength(
    val score: Int,
    val label: String,
    val level: String,
)

/**
 * Zero-Knowledge E2E cryptography 100% wire-compatible with Desktop LittleChrome
 * (`vault-server/web/crypto.js` & `extension/crypto.js`):
 *  - PBKDF2-HMAC-SHA256 (310,000 iterations, salt "GeckoChromeVault:v1:master:<email>")
 *  - HKDF-SHA256 -> 256-bit AES-GCM encryptionKey + Base64 authHash
 *  - AES-256-GCM with 12-byte random IV and 128-bit auth tag
 */
object VaultCrypto {
    private const val PBKDF2_ITERATIONS = 310_000
    private const val KEY_BITS = 256
    private const val GCM_IV_BYTES = 12
    private const val GCM_TAG_BITS = 128

    private val secureRandom = SecureRandom()

    fun normalizeEmail(email: String): String = email.trim().lowercase()

    fun deriveKeys(email: String, masterPassword: String): DerivedVaultKeys {
        if (LittleChromeNative.isLoaded) {
            LittleChromeNative.vaultDeriveKeysJson(email, masterPassword)?.let { json ->
                runCatching {
                    val obj = JSONObject(json)
                    val keyB64 = obj.optString("encryptionKeyB64", "")
                    val authHash = obj.optString("authHash", "")
                    if (keyB64.isNotEmpty() && authHash.isNotEmpty()) {
                        val encBytes = Base64.getDecoder().decode(keyB64)
                        if (encBytes.size == 32) {
                            return DerivedVaultKeys(
                                encryptionKey = SecretKeySpec(encBytes, "AES"),
                                authHash = authHash,
                            )
                        }
                    }
                }
            }
        }

        val normEmail = normalizeEmail(email)
        val masterSalt = "GeckoChromeVault:v1:master:$normEmail".toByteArray(StandardCharsets.UTF_8)

        val spec = PBEKeySpec(masterPassword.toCharArray(), masterSalt, PBKDF2_ITERATIONS, KEY_BITS)
        val masterBits = try {
            val skf = SecretKeyFactory.getInstance("PBKDF2WithHmacSHA256")
            skf.generateSecret(spec).encoded
        } finally {
            spec.clearPassword()
        }

        val encBytes = hkdfSha256(
            ikm = masterBits,
            salt = "GeckoChromeVault:v1:enc-salt".toByteArray(StandardCharsets.UTF_8),
            info = "vault-encryption-key".toByteArray(StandardCharsets.UTF_8),
            length = 32,
        )
        val authBytes = hkdfSha256(
            ikm = masterBits,
            salt = "GeckoChromeVault:v1:auth-salt".toByteArray(StandardCharsets.UTF_8),
            info = "server-auth-hash".toByteArray(StandardCharsets.UTF_8),
            length = 32,
        )
        masterBits.fill(0)

        return DerivedVaultKeys(
            encryptionKey = SecretKeySpec(encBytes, "AES"),
            authHash = Base64.getEncoder().encodeToString(authBytes),
        )
    }

    fun hkdfSha256(ikm: ByteArray, salt: ByteArray, info: ByteArray, length: Int): ByteArray {
        val effectiveSalt = if (salt.isEmpty()) ByteArray(32) else salt
        val prk = hmacSha256(effectiveSalt, ikm)

        val out = ByteArray(length)
        var t = ByteArray(0)
        var offset = 0
        var counter = 1
        while (offset < length) {
            val mac = Mac.getInstance("HmacSHA256")
            mac.init(SecretKeySpec(prk, "HmacSHA256"))
            mac.update(t)
            mac.update(info)
            mac.update(counter.toByte())
            t = mac.doFinal()
            val take = minOf(t.size, length - offset)
            System.arraycopy(t, 0, out, offset, take)
            offset += take
            counter++
        }
        return out
    }

    private fun hmacSha256(key: ByteArray, data: ByteArray): ByteArray {
        val mac = Mac.getInstance("HmacSHA256")
        mac.init(SecretKeySpec(key, "HmacSHA256"))
        return mac.doFinal(data)
    }

    fun encryptVault(encryptionKey: SecretKey, vault: VaultData): EncryptedPayload {
        val plaintextJson = serializeVault(vault)
        if (LittleChromeNative.isLoaded) {
            val keyBytes = encryptionKey.encoded
            if (keyBytes != null && keyBytes.size == 32) {
                val keyB64 = Base64.getEncoder().encodeToString(keyBytes)
                LittleChromeNative.vaultEncryptJson(keyB64, plaintextJson)?.let { json ->
                    runCatching {
                        val obj = JSONObject(json)
                        val iv = obj.optString("iv", "")
                        val ciphertext = obj.optString("ciphertext", "")
                        if (iv.isNotEmpty() && ciphertext.isNotEmpty()) {
                            return EncryptedPayload(iv = iv, ciphertext = ciphertext)
                        }
                    }
                }
            }
        }

        val iv = ByteArray(GCM_IV_BYTES)
        secureRandom.nextBytes(iv)
        val plaintext = plaintextJson.toByteArray(StandardCharsets.UTF_8)

        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, encryptionKey, GCMParameterSpec(GCM_TAG_BITS, iv))
        val ciphertext = cipher.doFinal(plaintext)

        val encoder = Base64.getEncoder()
        return EncryptedPayload(
            iv = encoder.encodeToString(iv),
            ciphertext = encoder.encodeToString(ciphertext),
        )
    }

    fun decryptVault(encryptionKey: SecretKey, ivB64: String, ciphertextB64: String): VaultData {
        if (LittleChromeNative.isLoaded) {
            val keyBytes = encryptionKey.encoded
            if (keyBytes != null && keyBytes.size == 32) {
                val keyB64 = Base64.getEncoder().encodeToString(keyBytes)
                val plainJson = LittleChromeNative.vaultDecryptJson(keyB64, ivB64, ciphertextB64)
                if (!plainJson.isNullOrEmpty()) {
                    return parseVault(plainJson)
                }
            }
        }

        val decoder = Base64.getDecoder()
        val iv = decoder.decode(ivB64)
        val ciphertext = decoder.decode(ciphertextB64)

        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.DECRYPT_MODE, encryptionKey, GCMParameterSpec(GCM_TAG_BITS, iv))
        val plainBytes = cipher.doFinal(ciphertext)
        val json = String(plainBytes, StandardCharsets.UTF_8)
        return parseVault(json)
    }

    fun serializeVault(vault: VaultData): String {
        val root = JSONObject()
        root.put("schema", vault.schema)

        val itemsArr = JSONArray()
        for (item in vault.items) {
            val obj = JSONObject()
            obj.put("id", item.id)
            obj.put("name", item.name)
            obj.put("url", item.url)
            obj.put("username", item.username)
            obj.put("password", item.password)
            obj.put("notes", item.notes)
            obj.put("createdAt", item.createdAt)
            obj.put("updatedAt", item.updatedAt)
            obj.put("deleted", item.deleted)
            itemsArr.put(obj)
        }
        root.put("items", itemsArr)

        val neverArr = JSONArray()
        for (host in vault.neverSave) {
            neverArr.put(host)
        }
        root.put("neverSave", neverArr)
        return root.toString()
    }

    fun parseVault(json: String): VaultData {
        val root = JSONObject(json)
        val schema = root.optInt("schema", 1)
        val items = mutableListOf<VaultItem>()
        val itemsArr = root.optJSONArray("items")
        if (itemsArr != null) {
            for (i in 0 until itemsArr.length()) {
                val obj = itemsArr.optJSONObject(i) ?: continue
                items.add(
                    VaultItem(
                        id = obj.optString("id", UUID.randomUUID().toString()),
                        name = obj.optString("name", ""),
                        url = obj.optString("url", ""),
                        username = obj.optString("username", ""),
                        password = obj.optString("password", ""),
                        notes = obj.optString("notes", "").ifEmpty { obj.optString("note", "") },
                        createdAt = obj.optLong("createdAt", 0L),
                        updatedAt = obj.optLong("updatedAt", 0L),
                        deleted = obj.optBoolean("deleted", false),
                    )
                )
            }
        }
        val never = mutableListOf<String>()
        val neverArr = root.optJSONArray("neverSave")
        if (neverArr != null) {
            for (i in 0 until neverArr.length()) {
                val s = neverArr.optString(i, "")
                if (s.isNotEmpty()) never.add(s)
            }
        }
        return VaultData(schema = schema, items = items, neverSave = never)
    }

    fun mergeVaults(localVault: VaultData, remoteVault: VaultData): VaultData {
        if (LittleChromeNative.isLoaded) {
            val mergedJson = LittleChromeNative.vaultMergeJson(
                serializeVault(localVault),
                serializeVault(remoteVault),
            )
            if (!mergedJson.isNullOrEmpty()) {
                runCatching { return parseVault(mergedJson) }
            }
        }

        val byId = LinkedHashMap<String, VaultItem>()
        for (item in remoteVault.items) {
            byId[item.id] = item
        }
        for (item in localVault.items) {
            val prev = byId[item.id]
            if (prev == null || item.updatedAt >= prev.updatedAt) {
                byId[item.id] = item
            }
        }
        val mergedNever = LinkedHashSet<String>()
        mergedNever.addAll(remoteVault.neverSave)
        mergedNever.addAll(localVault.neverSave)
        return VaultData(
            schema = 1,
            items = byId.values.toList(),
            neverSave = mergedNever.toList(),
        )
    }

    fun generatePassword(
        length: Int = 18,
        useUpper: Boolean = true,
        useLower: Boolean = true,
        useDigits: Boolean = true,
        useSymbols: Boolean = true,
    ): String {
        val safeLen = length.coerceIn(8, 64)
        if (LittleChromeNative.isLoaded) {
            val nativePwd = LittleChromeNative.vaultGeneratePassword(
                safeLen,
                useUpper,
                useLower,
                useDigits,
                useSymbols,
            )
            if (!nativePwd.isNullOrEmpty()) return nativePwd
        }

        val sets = mutableListOf<String>()
        if (useUpper) sets.add("ABCDEFGHJKLMNPQRSTUVWXYZ")
        if (useLower) sets.add("abcdefghijkmnopqrstuvwxyz")
        if (useDigits) sets.add("23456789")
        if (useSymbols) sets.add("!@#\$%^&*()-_=+[]{}?")
        if (sets.isEmpty()) sets.add("abcdefghijkmnopqrstuvwxyz23456789")

        val all = sets.joinToString("")
        val chars = mutableListOf<Char>()
        for (set in sets) {
            chars.add(set[secureRandom.nextInt(set.length)])
        }
        while (chars.size < safeLen) {
            chars.add(all[secureRandom.nextInt(all.length)])
        }
        for (i in chars.lastIndex downTo 1) {
            val j = secureRandom.nextInt(i + 1)
            val tmp = chars[i]
            chars[i] = chars[j]
            chars[j] = tmp
        }
        return chars.joinToString("")
    }

    fun evaluateStrength(password: String): PasswordStrength {
        if (LittleChromeNative.isLoaded) {
            LittleChromeNative.vaultEvaluateStrengthJson(password)?.let { json ->
                runCatching {
                    val obj = JSONObject(json)
                    val score = obj.optInt("score", -1)
                    val label = obj.optString("label", "")
                    val level = obj.optString("level", "")
                    if (score >= 0 && label.isNotEmpty() && level.isNotEmpty()) {
                        return PasswordStrength(score = score, label = label, level = level)
                    }
                }
            }
        }

        if (password.isEmpty()) return PasswordStrength(0, "Пустой", "weak")
        var score = 0
        if (password.length >= 8) score++
        if (password.length >= 12) score++
        if (password.length >= 16) score++
        if (password.any { it.isLowerCase() } && password.any { it.isUpperCase() }) score++
        if (password.any { it.isDigit() }) score++
        if (password.any { !it.isLetterOrDigit() }) score++
        val lower = password.lowercase()
        if (lower.startsWith("123456") || lower.startsWith("password") || lower.startsWith("qwerty")) {
            score = minOf(score, 1)
        }
        return when {
            score <= 2 || password.length < 8 -> PasswordStrength(score, "Слабый", "weak")
            score <= 4 -> PasswordStrength(score, "Средний", "medium")
            else -> PasswordStrength(score, "Надёжный", "strong")
        }
    }
}
