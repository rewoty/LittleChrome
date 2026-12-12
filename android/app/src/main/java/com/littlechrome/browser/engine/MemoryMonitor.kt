package com.littlechrome.browser.engine

import android.app.ActivityManager
import android.app.Application
import android.content.ComponentCallbacks2
import android.content.Context
import android.os.Debug
import android.os.Process
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import org.mozilla.geckoview.GeckoRuntime
import org.mozilla.geckoview.StorageController
import java.io.File

data class MemorySnapshot(
    val totalPssMb: Int,
    val privateDirtyMb: Int,
    val processCount: Int,
) {
    /** Display value closest to real dedicated RAM (Private Dirty when > 0, else PSS). */
    val displayMb: Int
        get() = if (privateDirtyMb > 0) privateDirtyMb else totalPssMb
}

data class CleanMemoryResult(
    val beforeMb: Int,
    val afterMb: Int,
    val freedMb: Int,
    val hibernatedTabs: Int,
)

class MemoryMonitor(private val context: Context) {

    /**
     * Writes LittleChrome's ultra-low-RAM GeckoView configuration YAML file.
     * GeckoRuntime reads `prefs:` via GeckoRuntimeSettings.Builder.configFilePath(...)
     * in both debug and release builds, applying desktop-equivalent memory caps while
     * keeping Widevine DRM (Spotify/Netflix) enabled and all AI/telemetry disabled.
     */
    fun ensureGeckoConfigFile(): File {
        val cfgFile = File(context.filesDir, "littlechrome-gecko.yaml")
        val yaml = """
            prefs:
              # Ultra-low-RAM Gecko tuning (ported from LittleChrome Desktop)
              browser.sessionhistory.max_total_viewers: 1
              browser.cache.memory.enable: true
              browser.cache.memory.capacity: 16384
              browser.cache.memory.max_entry_size: 2048
              browser.cache.disk.capacity: 65536
              image.mem.surfacecache.max_size_kb: 24576
              image.mem.surfacecache.min_expiration_ms: 15000
              image.mem.discardable: true
              image.mem.decode_bytes_at_a_time: 16384
              javascript.options.mem.gc_incremental_slice_ms: 5
              javascript.options.mem.high_water_mark: 32
              javascript.options.mem.gc_min_empty_chunk_count: 1
              javascript.options.mem.gc_max_empty_chunk_count: 2
              media.cache_size: 32768
              media.memory_cache_max_size: 16384
              media.eme.enabled: true
              dom.ipc.processCount: 2
              dom.ipc.processPrelaunch.enabled: false
              network.prefetch-next: false
              network.dns.disablePrefetch: true
              network.predictor.enabled: false
              network.http.speculative-parallel-limit: 0
              # Zero AI & zero Mozilla telemetry
              browser.ml.enable: false
              browser.ml.chat.enabled: false
              datareporting.healthreport.uploadEnabled: false
              toolkit.telemetry.enabled: false
              toolkit.telemetry.unified: false
              app.shield.optoutstudies.enabled: false
        """.trimIndent() + "\n"

        runCatching {
            if (!cfgFile.exists() || cfgFile.readText() != yaml) {
                cfgFile.writeText(yaml)
            }
        }
        return cfgFile
    }

    /**
     * Measures live RAM across all LittleChrome processes (UI + Gecko content/GPU processes).
     */
    fun sampleMemory(): MemorySnapshot {
        val am = context.getSystemService(Context.ACTIVITY_SERVICE) as? ActivityManager
        val uid = Process.myUid()
        val pids = mutableListOf<Int>()

        try {
            val procs = am?.runningAppProcesses
            if (procs != null) {
                for (proc in procs) {
                    if (proc.uid == uid) {
                        pids.add(proc.pid)
                    }
                }
            }
        } catch (_: Exception) {
            // Fall back to self PID below
        }

        if (pids.isEmpty()) {
            pids.add(Process.myPid())
        }

        var totalPssKb = 0
        var totalPrivateDirtyKb = 0

        try {
            val memInfos = am?.getProcessMemoryInfo(pids.toIntArray())
            if (memInfos != null && memInfos.isNotEmpty()) {
                for (info in memInfos) {
                    totalPssKb += info.totalPss
                    totalPrivateDirtyKb += info.totalPrivateDirty
                }
            }
        } catch (_: Exception) {
            val selfInfo = Debug.MemoryInfo()
            Debug.getMemoryInfo(selfInfo)
            totalPssKb = selfInfo.totalPss
            totalPrivateDirtyKb = selfInfo.totalPrivateDirty
        }

        return MemorySnapshot(
            totalPssMb = (totalPssKb / 1024).coerceAtLeast(1),
            privateDirtyMb = (totalPrivateDirtyKb / 1024).coerceAtLeast(1),
            processCount = pids.size,
        )
    }

    /**
     * Runs a full LittleChrome memory clean:
     * 1. Hibernates all background tabs (saving SessionState & closing idle GeckoSessions).
     * 2. Clears GeckoView network & image caches without touching cookies or logins.
     * 3. Sends TRIM_MEMORY_RUNNING_CRITICAL so GeckoRuntime's MemoryController fires
     *    native Gecko "memory-pressure" ("low-memory") GC + CC + image/font shrink.
     * 4. Prompts JVM GC and re-samples RAM after Gecko finishes shrinking.
     */
    @Suppress("DEPRECATION")
    suspend fun cleanMemory(
        application: Application,
        runtime: GeckoRuntime?,
        hibernateBackgroundTabs: () -> Int,
    ): CleanMemoryResult {
        val before = withContext(Dispatchers.Default) { sampleMemory().displayMb }

        val hibernated = withContext(Dispatchers.Main) {
            val count = hibernateBackgroundTabs()
            try {
                runtime?.storageController?.clearData(StorageController.ClearFlags.ALL_CACHES)
            } catch (_: Exception) {
            }
            try {
                application.onTrimMemory(ComponentCallbacks2.TRIM_MEMORY_RUNNING_CRITICAL)
            } catch (_: Exception) {
            }
            count
        }

        withContext(Dispatchers.Default) {
            Runtime.getRuntime().gc()
        }

        // Wait for async Gecko memory-pressure GC/CC cycle to release dirty pages
        delay(750L)

        val after = withContext(Dispatchers.Default) { sampleMemory().displayMb }
        return CleanMemoryResult(
            beforeMb = before,
            afterMb = after,
            freedMb = (before - after).coerceAtLeast(0),
            hibernatedTabs = hibernated,
        )
    }
}
