package com.littlechrome.browser.engine

import android.content.Context
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import java.util.concurrent.Executors
import java.util.concurrent.ScheduledExecutorService
import java.util.concurrent.ScheduledFuture
import java.util.concurrent.TimeUnit

data class PersistedTabEntry(
    val id: String,
    val title: String,
    val url: String,
    val isTorTab: Boolean = false,
    val isDesktopMode: Boolean = false,
    val isAlwaysActive: Boolean = false,
    val isPdfHint: Boolean = false,
    val wasHibernated: Boolean = false,
    val sessionState: String? = null,
)

data class PersistedTabSnapshot(
    val version: Int = TabStateStore.SCHEMA_VERSION,
    val activeTabId: String,
    val tabs: List<PersistedTabEntry>,
)

class TabStateStore(
    private val filesDir: File,
    private val debounceMs: Long = DEFAULT_DEBOUNCE_MS,
) {
    constructor(context: Context) : this(context.filesDir, DEFAULT_DEBOUNCE_MS)

    private val stateFile = File(filesDir, STATE_FILE_NAME)
    private val tmpFile = File(filesDir, TMP_FILE_NAME)
    private val lock = Any()
    private val executor: ScheduledExecutorService = Executors.newSingleThreadScheduledExecutor { runnable ->
        Thread(runnable, "lc-tab-state-io").apply { isDaemon = true }
    }

    private var pendingFuture: ScheduledFuture<*>? = null
    private var writeGeneration: Long = 0L

    fun saveAsync(tabs: List<BrowserTab>, activeTabId: String) {
        val snapshot = buildSnapshot(tabs, activeTabId)
        synchronized(lock) {
            pendingFuture?.cancel(false)
            val gen = ++writeGeneration
            pendingFuture = executor.schedule(
                {
                    synchronized(lock) {
                        if (gen == writeGeneration) {
                            pendingFuture = null
                            writeSnapshotLocked(snapshot)
                        }
                    }
                },
                debounceMs.coerceAtLeast(0L),
                TimeUnit.MILLISECONDS,
            )
        }
    }

    fun flushNow(tabs: List<BrowserTab>, activeTabId: String) {
        val snapshot = buildSnapshot(tabs, activeTabId)
        synchronized(lock) {
            pendingFuture?.cancel(false)
            pendingFuture = null
            writeGeneration++
            writeSnapshotLocked(snapshot)
        }
    }

    fun clear() {
        synchronized(lock) {
            pendingFuture?.cancel(false)
            pendingFuture = null
            writeGeneration++
            runCatching {
                if (stateFile.exists()) stateFile.delete()
            }
            runCatching {
                if (tmpFile.exists()) tmpFile.delete()
            }
        }
    }

    fun load(): PersistedTabSnapshot? {
        synchronized(lock) {
            if (!stateFile.isFile) return null
            val rawText = runCatching { stateFile.readText(Charsets.UTF_8) }.getOrNull()
                ?.takeIf { it.isNotBlank() }
                ?: return null
            return parseSnapshotJson(rawText)
        }
    }

    internal fun buildSnapshot(tabs: List<BrowserTab>, activeTabId: String): PersistedTabSnapshot {
        val nonPrivateTabs = tabs.filterNot { it.isPrivate }
        val resolvedActiveId = nonPrivateTabs.firstOrNull { it.id == activeTabId }?.id
            ?: nonPrivateTabs.lastOrNull()?.id
            ?: ""

        val entries = nonPrivateTabs.map { tab ->
            val safeState = tab.savedStateBlob
                ?.takeIf { it.isNotBlank() && it.length <= MAX_SESSION_STATE_LENGTH }
            PersistedTabEntry(
                id = tab.id,
                title = tab.title,
                url = tab.url,
                isTorTab = tab.isTorTab,
                isDesktopMode = tab.isDesktopMode,
                isAlwaysActive = tab.isAlwaysActive,
                isPdfHint = tab.isPdfHint,
                wasHibernated = tab.id != resolvedActiveId && !tab.isHome,
                sessionState = safeState,
            )
        }
        return PersistedTabSnapshot(
            version = SCHEMA_VERSION,
            activeTabId = resolvedActiveId,
            tabs = entries,
        )
    }

    private fun writeSnapshotLocked(snapshot: PersistedTabSnapshot) {
        runCatching {
            if (!filesDir.exists()) {
                filesDir.mkdirs()
            }
            val json = serializeSnapshotJson(snapshot)
            tmpFile.writeText(json, Charsets.UTF_8)
            try {
                Files.move(
                    tmpFile.toPath(),
                    stateFile.toPath(),
                    StandardCopyOption.REPLACE_EXISTING,
                    StandardCopyOption.ATOMIC_MOVE,
                )
            } catch (_: Exception) {
                if (!tmpFile.renameTo(stateFile)) {
                    Files.move(
                        tmpFile.toPath(),
                        stateFile.toPath(),
                        StandardCopyOption.REPLACE_EXISTING,
                    )
                }
            }
        }.onFailure {
            runCatching {
                if (tmpFile.exists()) tmpFile.delete()
            }
        }
    }

    internal fun serializeSnapshotJson(snapshot: PersistedTabSnapshot): String {
        val tabsArray = JSONArray()
        for (entry in snapshot.tabs) {
            val obj = JSONObject().apply {
                put("id", entry.id)
                put("title", entry.title)
                put("url", entry.url)
                put("isTorTab", entry.isTorTab)
                put("isDesktopMode", entry.isDesktopMode)
                put("isAlwaysActive", entry.isAlwaysActive)
                put("isPdfHint", entry.isPdfHint)
                put("wasHibernated", entry.wasHibernated)
                val state = entry.sessionState
                if (!state.isNullOrEmpty() && state.length <= MAX_SESSION_STATE_LENGTH) {
                    put("sessionState", state)
                }
            }
            tabsArray.put(obj)
        }
        val jsonObj = JSONObject().apply {
            put("version", SCHEMA_VERSION)
            put("activeTabId", snapshot.activeTabId)
            put("tabs", tabsArray)
        }.toString()
        return LittleChromeNative.tabStoreSerializeJson(jsonObj) ?: jsonObj
    }

    internal fun parseSnapshotJson(rawText: String): PersistedTabSnapshot? {
        val normalizedText = LittleChromeNative.tabStoreParseJson(rawText) ?: rawText
        return runCatching {
            val root = JSONObject(normalizedText)
            if (root.optInt("version", -1) != SCHEMA_VERSION) {
                return@runCatching null
            }
            val arr = root.optJSONArray("tabs") ?: return@runCatching null
            val entries = ArrayList<PersistedTabEntry>(arr.length())
            for (i in 0 until arr.length()) {
                val obj = arr.optJSONObject(i) ?: continue
                val id = obj.optString("id", "").trim()
                val url = obj.optString("url", "").trim()
                if (id.isEmpty() || url.isEmpty()) continue
                val title = obj.optString("title", "").ifBlank { UrlHelper.displayTitleFor(url, null) }
                val rawState = if (obj.has("sessionState") && !obj.isNull("sessionState")) {
                    obj.optString("sessionState", "").takeIf {
                        it.isNotBlank() && it.length <= MAX_SESSION_STATE_LENGTH
                    }
                } else {
                    null
                }
                entries.add(
                    PersistedTabEntry(
                        id = id,
                        title = title,
                        url = url,
                        isTorTab = obj.optBoolean("isTorTab", false),
                        isDesktopMode = obj.optBoolean("isDesktopMode", false),
                        isAlwaysActive = obj.optBoolean("isAlwaysActive", false),
                        isPdfHint = obj.optBoolean("isPdfHint", false),
                        wasHibernated = obj.optBoolean("wasHibernated", false),
                        sessionState = rawState,
                    )
                )
            }
            if (arr.length() > 0 && entries.isEmpty()) {
                return@runCatching null
            }
            val rawActiveId = root.optString("activeTabId", "").trim()
            val resolvedActiveId = entries.firstOrNull { it.id == rawActiveId }?.id
                ?: entries.lastOrNull()?.id
                ?: ""
            PersistedTabSnapshot(
                version = SCHEMA_VERSION,
                activeTabId = resolvedActiveId,
                tabs = entries,
            )
        }.getOrNull()
    }

    companion object {
        const val SCHEMA_VERSION = 1
        const val MAX_SESSION_STATE_LENGTH = 65_536
        const val DEFAULT_DEBOUNCE_MS = 300L
        const val STATE_FILE_NAME = "tabs_state.json"
        const val TMP_FILE_NAME = "tabs_state.json.tmp"
    }
}
