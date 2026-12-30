package com.littlechrome.browser.engine

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.Settings
import android.util.Log
import androidx.core.content.FileProvider
import com.littlechrome.browser.BuildConfig
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.io.File
import java.io.FileOutputStream
import java.net.HttpURLConnection
import java.net.URL
import java.util.concurrent.atomic.AtomicBoolean

enum class UpdatePhase {
    IDLE,
    CHECKING,
    AVAILABLE,
    DOWNLOADING,
    READY_TO_INSTALL,
    NEEDS_PERMISSION,
    ERROR,
}

data class UpdateUiState(
    val phase: UpdatePhase = UpdatePhase.IDLE,
    val latestVersion: String = "",
    val downloadUrl: String = "",
    val releaseNotes: String = "",
    val progressPct: Int = 0,
    val errorMessage: String = "",
) {
    val updateAvailable: Boolean
        get() = latestVersion.isNotEmpty() &&
            downloadUrl.isNotEmpty() &&
            phase != UpdatePhase.IDLE &&
            phase != UpdatePhase.CHECKING
}

/**
 * Lightweight asynchronous GitHub Releases self-updater for LittleChrome Android.
 * Checks `rewoty/LittleChrome` once in the background (zero startup overhead),
 * downloads `LittleChrome-android-arm64.apk` into `cacheDir/updates/`,
 * and launches the native Android package installer via `FileProvider`.
 */
class AppUpdater(context: Context) {
    private val appContext: Context = context.applicationContext
    private val hasCheckedOnce = AtomicBoolean(false)
    private val isDownloading = AtomicBoolean(false)

    private val _state = MutableStateFlow(UpdateUiState())
    val state: StateFlow<UpdateUiState> = _state.asStateFlow()

    suspend fun checkForUpdates(
        currentVersion: String = BuildConfig.VERSION_NAME,
        force: Boolean = false,
    ) {
        if (!force && !hasCheckedOnce.compareAndSet(false, true)) {
            return
        }
        withContext(Dispatchers.IO) {
            try {
                val conn = (URL(LATEST_RELEASE_API).openConnection() as HttpURLConnection).apply {
                    requestMethod = "GET"
                    connectTimeout = 6_000
                    readTimeout = 8_000
                    instanceFollowRedirects = true
                    setRequestProperty("Accept", "application/vnd.github+json")
                    setRequestProperty("User-Agent", "LittleChrome-Android/$currentVersion")
                }
                val body = try {
                    if (conn.responseCode !in 200..299) {
                        return@withContext
                    }
                    conn.inputStream.bufferedReader(Charsets.UTF_8).use { it.readText() }
                } finally {
                    conn.disconnect()
                }

                if (LittleChromeNative.isLoaded) {
                    val nativeInfoJson = LittleChromeNative.findAndroidApkJson(body)
                    if (!nativeInfoJson.isNullOrEmpty()) {
                        val nativeObj = runCatching { JSONObject(nativeInfoJson) }.getOrNull()
                        if (nativeObj != null) {
                            val latestVersion = normalizeVersion(nativeObj.optString("latestVersion", ""))
                            val apkUrl = nativeObj.optString("downloadUrl", "").trim()
                            val notes = nativeObj.optString("releaseNotes", "").trim()
                            if (latestVersion.isNotEmpty() &&
                                apkUrl.isNotEmpty() &&
                                compareSemver(latestVersion, currentVersion) > 0
                            ) {
                                _state.value = UpdateUiState(
                                    phase = UpdatePhase.AVAILABLE,
                                    latestVersion = latestVersion,
                                    downloadUrl = apkUrl,
                                    releaseNotes = notes,
                                    progressPct = 0,
                                    errorMessage = "",
                                )
                                return@withContext
                            }
                            if (latestVersion.isNotEmpty() && compareSemver(latestVersion, currentVersion) <= 0) {
                                return@withContext
                            }
                        }
                    }
                }

                val json = JSONObject(body)
                val tag = json.optString("tag_name", "").trim()
                val latestVersion = normalizeVersion(tag)
                if (latestVersion.isEmpty() || compareSemver(latestVersion, currentVersion) <= 0) {
                    return@withContext
                }

                val apkUrl = findAndroidApkUrl(json) ?: return@withContext
                val notes = json.optString("body", "").trim()

                _state.value = UpdateUiState(
                    phase = UpdatePhase.AVAILABLE,
                    latestVersion = latestVersion,
                    downloadUrl = apkUrl,
                    releaseNotes = notes,
                    progressPct = 0,
                    errorMessage = "",
                )
            } catch (e: Exception) {
                Log.d(TAG, "Update check skipped: ${e.message}")
            }
        }
    }

    suspend fun downloadAndInstall(context: Context) {
        val current = _state.value
        val downloadUrl = current.downloadUrl
        if (downloadUrl.isBlank()) return
        if (!isDownloading.compareAndSet(false, true)) return

        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O &&
                !context.packageManager.canRequestPackageInstalls()
            ) {
                _state.value = current.copy(
                    phase = UpdatePhase.NEEDS_PERMISSION,
                    errorMessage = "Разрешите установку приложений из LittleChrome и нажмите снова",
                )
                withContext(Dispatchers.Main) {
                    runCatching {
                        val settingsIntent = Intent(
                            Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                            Uri.parse("package:${context.packageName}"),
                        ).apply {
                            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                        }
                        context.startActivity(settingsIntent)
                    }
                }
                return
            }

            val updatesDir = File(appContext.cacheDir, "updates").apply { mkdirs() }
            val apkFile = File(updatesDir, APK_ASSET_NAME)
            val partFile = File(updatesDir, "$APK_ASSET_NAME.part")

            // If we already finished downloading this exact version, install immediately
            if (current.phase == UpdatePhase.READY_TO_INSTALL && apkFile.isFile && apkFile.length() > 0L) {
                withContext(Dispatchers.Main) {
                    launchApkInstaller(context, apkFile)
                }
                return
            }

            _state.value = current.copy(
                phase = UpdatePhase.DOWNLOADING,
                progressPct = 0,
                errorMessage = "",
            )

            withContext(Dispatchers.IO) {
                downloadFileWithRedirects(
                    urlStr = downloadUrl,
                    targetPart = partFile,
                    onProgress = { pct ->
                        if (pct != _state.value.progressPct) {
                            _state.value = _state.value.copy(
                                phase = UpdatePhase.DOWNLOADING,
                                progressPct = pct,
                            )
                        }
                    },
                )

                if (!partFile.isFile || partFile.length() <= 0L) {
                    throw IllegalStateException("Загруженный файл обновления пуст")
                }
                if (apkFile.exists()) {
                    apkFile.delete()
                }
                if (!partFile.renameTo(apkFile)) {
                    partFile.copyTo(apkFile, overwrite = true)
                    partFile.delete()
                }
            }

            _state.value = _state.value.copy(
                phase = UpdatePhase.READY_TO_INSTALL,
                progressPct = 100,
                errorMessage = "",
            )

            withContext(Dispatchers.Main) {
                launchApkInstaller(context, apkFile)
            }
        } catch (e: Exception) {
            Log.w(TAG, "Update download/install failed", e)
            _state.value = _state.value.copy(
                phase = UpdatePhase.ERROR,
                errorMessage = e.message ?: "Ошибка загрузки обновления",
            )
        } finally {
            isDownloading.set(false)
        }
    }

    private fun launchApkInstaller(context: Context, apkFile: File) {
        val uri = FileProvider.getUriForFile(
            context,
            "${context.packageName}.fileprovider",
            apkFile,
        )
        val installIntent = Intent(Intent.ACTION_VIEW).apply {
            setDataAndType(uri, "application/vnd.android.package-archive")
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        context.startActivity(installIntent)
    }

    private fun downloadFileWithRedirects(
        urlStr: String,
        targetPart: File,
        onProgress: (Int) -> Unit,
    ) {
        var currentUrl = urlStr
        var conn: HttpURLConnection? = null
        try {
            var redirects = 0
            while (redirects < 5) {
                val nextConn = (URL(currentUrl).openConnection() as HttpURLConnection).apply {
                    requestMethod = "GET"
                    connectTimeout = 10_000
                    readTimeout = 20_000
                    instanceFollowRedirects = false
                    setRequestProperty("User-Agent", "LittleChrome-Android/${BuildConfig.VERSION_NAME}")
                }
                val code = nextConn.responseCode
                if (code in listOf(301, 302, 303, 307, 308)) {
                    val loc = nextConn.getHeaderField("Location")
                    nextConn.disconnect()
                    if (loc.isNullOrBlank()) {
                        throw IllegalStateException("Пустой редирект при скачивании APK")
                    }
                    currentUrl = URL(URL(currentUrl), loc).toString()
                    redirects++
                } else {
                    conn = nextConn
                    break
                }
            }

            val activeConn = conn ?: throw IllegalStateException("Слишком много перенаправлений")
            if (activeConn.responseCode !in 200..299) {
                throw IllegalStateException("Сервер вернул код ${activeConn.responseCode}")
            }

            val totalBytes = activeConn.contentLengthLong
            var downloaded = 0L
            var lastPct = -1

            activeConn.inputStream.use { input ->
                FileOutputStream(targetPart).use { output ->
                    val buffer = ByteArray(32 * 1024)
                    while (true) {
                        val read = input.read(buffer)
                        if (read < 0) break
                        output.write(buffer, 0, read)
                        downloaded += read
                        if (totalBytes > 0L) {
                            val pct = ((downloaded * 100L) / totalBytes).toInt().coerceIn(0, 100)
                            if (pct != lastPct) {
                                lastPct = pct
                                onProgress(pct)
                            }
                        }
                    }
                    output.flush()
                }
            }
            onProgress(100)
        } finally {
            conn?.disconnect()
        }
    }

    companion object {
        private const val TAG = "LittleChromeUpdater"
        private const val LATEST_RELEASE_API = "https://api.github.com/repos/rewoty/LittleChrome/releases/latest"
        const val APK_ASSET_NAME = "LittleChrome-android-arm64.apk"

        internal fun normalizeVersion(raw: String): String {
            return raw.trim()
                .removePrefix("v")
                .removePrefix("V")
                .substringBefore('-')
                .substringBefore('+')
                .trim()
        }

        /**
         * Compares two semantic version strings (e.g. `"v1.1.10"` vs `"1.1.7-debug"`).
         * Returns `> 0` if [latest] is newer than [current], `0` if equal, `< 0` if older.
         */
        fun compareSemver(latest: String, current: String): Int {
            LittleChromeNative.compareSemver(latest, current)?.let { return it }
            val aParts = parseVersionParts(latest)
            val bParts = parseVersionParts(current)
            val maxLen = maxOf(aParts.size, bParts.size)
            for (i in 0 until maxLen) {
                val av = aParts.getOrElse(i) { 0 }
                val bv = bParts.getOrElse(i) { 0 }
                if (av != bv) return av.compareTo(bv)
            }
            return 0
        }

        private fun parseVersionParts(raw: String): List<Int> {
            val cleaned = normalizeVersion(raw)
            if (cleaned.isEmpty()) return listOf(0)
            return cleaned.split('.').map { seg ->
                seg.takeWhile { it.isDigit() }.toIntOrNull() ?: 0
            }
        }

        internal fun findAndroidApkUrl(releaseJson: JSONObject): String? {
            val assets = releaseJson.optJSONArray("assets") ?: return null
            var exactMatch: String? = null
            var arm64Fallback: String? = null
            var anyApkFallback: String? = null
            for (i in 0 until assets.length()) {
                val asset = assets.optJSONObject(i) ?: continue
                val name = asset.optString("name", "").trim()
                val url = asset.optString("browser_download_url", "").trim()
                if (url.isEmpty() || !name.endsWith(".apk", ignoreCase = true)) continue
                if (name.equals(APK_ASSET_NAME, ignoreCase = true)) {
                    exactMatch = url
                    break
                }
                if (arm64Fallback == null && name.contains("arm64", ignoreCase = true)) {
                    arm64Fallback = url
                }
                if (anyApkFallback == null) {
                    anyApkFallback = url
                }
            }
            return exactMatch ?: arm64Fallback ?: anyApkFallback
        }
    }
}
