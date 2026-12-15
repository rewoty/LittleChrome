package com.littlechrome.browser.vault

import com.littlechrome.browser.engine.LittleChromeNative
import com.littlechrome.browser.engine.UrlHelper
import org.json.JSONArray
import org.json.JSONObject
import java.util.UUID

/**
 * RFC-4180 CSV parser & exporter compatible with Google Chrome (`name,url,username,password,note`),
 * Mozilla Firefox (`url,username,password,...`), Bitwarden (`login_uri,login_username,login_password`),
 * and LittleChrome Windows Web Vault (`vault-server/web/csv.js`).
 */
object VaultCsv {

    fun parseCsvRows(text: String): List<List<String>> {
        val clean = text.removePrefix("\uFEFF")
        val rows = mutableListOf<List<String>>()
        var row = mutableListOf<String>()
        val field = StringBuilder()
        var inQuotes = false
        var i = 0
        val len = clean.length

        while (i < len) {
            val ch = clean[i]
            if (inQuotes) {
                if (ch == '"') {
                    if (i + 1 < len && clean[i + 1] == '"') {
                        field.append('"')
                        i += 2
                        continue
                    } else {
                        inQuotes = false
                    }
                } else {
                    field.append(ch)
                }
            } else {
                when (ch) {
                    '"' -> inQuotes = true
                    ',' -> {
                        row.add(field.toString())
                        field.setLength(0)
                    }
                    '\r' -> {
                        if (i + 1 < len && clean[i + 1] == '\n') i++
                        row.add(field.toString())
                        rows.add(row)
                        row = mutableListOf()
                        field.setLength(0)
                    }
                    '\n' -> {
                        row.add(field.toString())
                        rows.add(row)
                        row = mutableListOf()
                        field.setLength(0)
                    }
                    else -> field.append(ch)
                }
            }
            i++
        }
        if (field.isNotEmpty() || row.isNotEmpty()) {
            row.add(field.toString())
            rows.add(row)
        }
        return rows.filter { r -> r.any { it.isNotBlank() } }
    }

    fun parseChromePasswordsCsv(text: String): List<VaultItem> {
        val now = System.currentTimeMillis()
        if (LittleChromeNative.isLoaded) {
            val nativeJson = LittleChromeNative.vaultParseCsv(text, now)
            if (nativeJson != null) {
                val root = runCatching { JSONObject(nativeJson) }.getOrNull()
                if (root != null) {
                    if (!root.optBoolean("ok", false)) {
                        val err = root.optString(
                            "error",
                            "Не найдены колонки url / password. Выберите CSV-файл паролей (Chrome, Firefox, Bitwarden или LittleChrome).",
                        )
                        throw IllegalArgumentException(err)
                    }
                    val itemsArr = root.optJSONArray("items")
                    if (itemsArr != null) {
                        val parsed = ArrayList<VaultItem>(itemsArr.length())
                        for (i in 0 until itemsArr.length()) {
                            val obj = itemsArr.optJSONObject(i) ?: continue
                            parsed.add(
                                VaultItem(
                                    id = obj.optString("id", UUID.randomUUID().toString()),
                                    name = obj.optString("name", ""),
                                    url = obj.optString("url", ""),
                                    username = obj.optString("username", ""),
                                    password = obj.optString("password", ""),
                                    notes = obj.optString("note", "").ifEmpty { obj.optString("notes", "") },
                                    createdAt = obj.optLong("createdAt", now),
                                    updatedAt = obj.optLong("updatedAt", now),
                                    deleted = obj.optBoolean("deleted", false),
                                )
                            )
                        }
                        return parsed
                    }
                }
            }
        }

        val rows = parseCsvRows(text)
        if (rows.size < 2) return emptyList()

        val headers = rows[0].map { it.trim().lowercase() }
        fun findCol(vararg candidates: String): Int =
            headers.indexOfFirst { h -> candidates.any { it == h } }

        val idxName = findCol("name", "title", "site")
        val idxUrl = findCol("url", "uri", "login_uri", "website", "origin")
        val idxUser = findCol("username", "login", "email", "login_username", "user")
        val idxPass = findCol("password", "login_password", "pass")
        val idxNote = findCol("note", "notes", "comment")

        if (idxUrl == -1 && idxPass == -1) {
            throw IllegalArgumentException(
                "Не найдены колонки url / password. Выберите CSV-файл паролей (Chrome, Firefox, Bitwarden или LittleChrome)."
            )
        }

        val imported = mutableListOf<VaultItem>()
        for (rIdx in 1 until rows.size) {
            val r = rows[rIdx]
            val url = if (idxUrl in r.indices) r[idxUrl].trim() else ""
            val username = if (idxUser in r.indices) r[idxUser].trim() else ""
            val password = if (idxPass in r.indices) r[idxPass] else ""
            val notes = if (idxNote in r.indices) r[idxNote].trim() else ""
            val rawName = if (idxName in r.indices) r[idxName].trim() else ""

            if (url.isEmpty() && username.isEmpty() && password.isEmpty()) continue

            val fallbackName = UrlHelper.extractHost(
                if (url.contains("://") || url.isEmpty()) url else "https://$url"
            ).ifEmpty { url.ifEmpty { "Сайт" } }

            imported.add(
                VaultItem(
                    id = UUID.randomUUID().toString(),
                    name = rawName.ifEmpty { fallbackName },
                    url = url,
                    username = username,
                    password = password,
                    notes = notes,
                    createdAt = now,
                    updatedAt = now,
                    deleted = false,
                )
            )
        }
        return imported
    }

    private fun escapeCell(value: String): String {
        val needsQuotes = value.any { it == '"' || it == ',' || it == '\r' || it == '\n' }
        return if (needsQuotes) "\"${value.replace("\"", "\"\"")}\"" else value
    }

    fun exportChromePasswordsCsv(items: List<VaultItem>): String {
        if (LittleChromeNative.isLoaded) {
            val arr = JSONArray()
            for (item in items) {
                val obj = JSONObject()
                obj.put("id", item.id)
                obj.put("name", item.name)
                obj.put("url", item.url)
                obj.put("username", item.username)
                obj.put("password", item.password)
                obj.put("note", item.notes)
                obj.put("createdAt", item.createdAt)
                obj.put("updatedAt", item.updatedAt)
                obj.put("deleted", item.deleted)
                arr.put(obj)
            }
            val nativeCsv = LittleChromeNative.vaultExportCsv(arr.toString())
            if (!nativeCsv.isNullOrEmpty()) return nativeCsv
        }

        val sb = StringBuilder()
        sb.append("name,url,username,password,note")
        for (item in items) {
            if (item.deleted) continue
            sb.append("\r\n")
            sb.append(escapeCell(item.name)).append(',')
            sb.append(escapeCell(item.url)).append(',')
            sb.append(escapeCell(item.username)).append(',')
            sb.append(escapeCell(item.password)).append(',')
            sb.append(escapeCell(item.notes))
        }
        return sb.toString()
    }
}
