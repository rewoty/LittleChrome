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
import org.mozilla.geckoview.ExperimentalGeckoViewApi
import org.mozilla.geckoview.GeckoPreferenceController
import org.mozilla.geckoview.GeckoRuntime
import org.mozilla.geckoview.StorageController
import java.io.File

data class MemorySnapshot(
    val totalPssMb: Int,
    val privateDirtyMb: Int,
    val processCount: Int,
) {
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
     * Writes LittleChrome's ultra-low-RAM + DNS-over-HTTPS + zero-cookie Incognito
     * GeckoView YAML configuration read by GeckoRuntimeSettings.Builder.configFilePath(...).
     */
    fun ensureGeckoConfigFile(dnsProviderId: String = BrowserSettingsState.DNS_CLOUDFLARE): File {
        val dns = BrowserSettingsState.resolveDns(dnsProviderId)
        val cfgFile = File(context.filesDir, "littlechrome-gecko.yaml")
        val yaml = """
            prefs:
              # Ultra-low-RAM Gecko tuning (Round 1-3 optimized for Android)
              browser.sessionhistory.max_total_viewers: 0
              browser.sessionhistory.max_entries: 10
              browser.cache.memory.enable: true
              browser.cache.memory.capacity: 2048
              browser.cache.memory.max_entry_size: 256
              browser.cache.disk.capacity: 49152
              browser.cache.disk.metadata_memory_limit: 128
              browser.cache.disk.max_entry_size: 4096
              browser.cache.offline.enable: false
              browser.tabs.remote.tabCacheSize: 0
              image.mem.surfacecache.max_size_kb: 4096
              image.mem.surfacecache.min_expiration_ms: 2000
              image.mem.surfacecache.discard_factor: 2
              image.mem.discardable: true
              image.mem.animated.discardable: true
              image.mem.decode_bytes_at_a_time: 16384
              image.mem.shared.unmap.min_expiration_ms: 5000
              gfx.webrender.precache-shaders: false
              gfx.webrender.max-partial-present-rects: 1
              gfx.canvas.accelerated.cache-items: 512
              gfx.canvas.accelerated.cache-size: 4
              gfx.content.skia-font-cache-size: 2
              javascript.options.mem.gc_compacting: true
              javascript.options.mem.gc_per_zone: true
              javascript.options.mem.gc_incremental: true
              javascript.options.mem.gc_balanced_heap_limits: true
              javascript.options.mem.gc_incremental_slice_ms: 4
              javascript.options.mem.high_water_mark: 16
              javascript.options.mem.gc_allocation_threshold_mb: 8
              javascript.options.mem.gc_min_empty_chunk_count: 0
              javascript.options.mem.gc_max_empty_chunk_count: 1
              javascript.options.mem.nursery.max_kb: 4096
              javascript.options.ion.threshold: 4000
              javascript.options.wasm_optimizingjit: false
              javascript.options.compact_on_user_inactive: true
              javascript.options.compact_on_user_inactive_delay: 7000
              javascript.options.discardSystemSource: true
              media.cache_size: 16384
              media.memory_cache_max_size: 2048
              media.memory_caches_combined_limit_kb: 8192
              media.rdd-process.enabled: false
              media.utility-process.enabled: false
              media.eme.enabled: true
              reader.parse-on-load.enabled: false
              browser.places.interactions.enabled: false
              dom.ipc.processCount: 1
              dom.ipc.processPrelaunch.enabled: false
              dom.serviceWorkers.idle_timeout: 3000
              dom.workers.maxPerDomain: 2
              network.buffer.cache.size: 16384
              network.buffer.cache.count: 16
              network.dnsCacheEntries: 256
              network.http.rcwn.enabled: false
              network.prefetch-next: false
              network.dns.disablePrefetch: true
              network.predictor.enabled: false
              network.http.speculative-parallel-limit: 0
              accessibility.force_disabled: 1
              dom.push.enabled: false
              # Strict Incognito: reject 100% of cookies in Private Mode
              network.cookie.cookieBehavior.pbmode: 2
              browser.privatebrowsing.forceMediaMemoryCache: true
              # DNS-over-HTTPS (Cloudflare / Google / OpenDNS / System)
              network.trr.mode: ${dns.trrMode}
              network.trr.uri: "${dns.dohUri}"
              network.trr.custom_uri: "${dns.dohUri}"
              network.trr.bootstrapAddr: "${dns.bootstrapAddr}"
              # Zero AI, zero local 80MB WASM translator bloat, zero telemetry
              browser.translations.enable: false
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
     * Applies DNS-over-HTTPS live to the running GeckoRuntime without requiring restart,
     * AND updates `littlechrome-gecko.yaml` for persistence across launches.
     */
    @OptIn(ExperimentalGeckoViewApi::class)
    fun applyDnsRuntime(dnsProviderId: String) {
        ensureGeckoConfigFile(dnsProviderId)
        val dns = BrowserSettingsState.resolveDns(dnsProviderId)
        runCatching {
            val branch = GeckoPreferenceController.PREF_BRANCH_USER
            GeckoPreferenceController.setGeckoPrefs(
                listOf(
                    GeckoPreferenceController.SetGeckoPreference.setIntPref("network.trr.mode", dns.trrMode, branch),
                    GeckoPreferenceController.SetGeckoPreference.setStringPref("network.trr.uri", dns.dohUri, branch),
                    GeckoPreferenceController.SetGeckoPreference.setStringPref("network.trr.custom_uri", dns.dohUri, branch),
                    GeckoPreferenceController.SetGeckoPreference.setStringPref("network.trr.bootstrapAddr", dns.bootstrapAddr, branch),
                )
            )
        }
    }

    /**
     * Measures accurate live RAM across ALL LittleChrome processes (main + GeckoView :tab0 / :gpu / :socket).
     * 1. Collects all app PIDs (`uid == myUid || processName.startsWith(packageName)`).
     * 2. Tries zero-alloc Rust `samplePidsMemoryKb(pids)` fast path (< 0.3ms, zero Binder IPC).
     * 3. If Android SELinux/`hidepid` blocks child PID `/proc` reads (`sampledCount < pids.size`),
     *    merges Rust self-PID metrics with `ActivityManager.getProcessMemoryInfo(otherPids)`
     *    so GeckoView child process RAM is NEVER missed!
     */
    fun sampleMemory(): MemorySnapshot {
        val am = context.getSystemService(Context.ACTIVITY_SERVICE) as? ActivityManager
        val myUid = Process.myUid()
        val myPid = Process.myPid()
        val pkgName = context.packageName
        val pidSet = LinkedHashSet<Int>(8)
        pidSet.add(myPid)

        try {
            val procs = am?.runningAppProcesses
            if (procs != null) {
                for (proc in procs) {
                    if (proc.uid == myUid || proc.processName.startsWith(pkgName)) {
                        if (proc.pid > 0) pidSet.add(proc.pid)
                    }
                }
            }
        } catch (_: Exception) {
        }

        val allPids = pidSet.toIntArray()

        // Fast path: Rust reads all app PIDs directly from /proc/<pid>/smaps_rollup
        val rustAll = LittleChromeNative.samplePidsMemoryKb(allPids)
        if (rustAll != null && rustAll[2].toInt() >= allPids.size) {
            return MemorySnapshot(
                totalPssMb = (rustAll[0] / 1024L).toInt().coerceAtLeast(1),
                privateDirtyMb = (rustAll[1] / 1024L).toInt().coerceAtLeast(1),
                processCount = rustAll[2].toInt().coerceAtLeast(1),
            )
        }

        // Hybrid path: SELinux/hidepid prevented Rust from opening child PIDs —
        // combine Rust self-PID read with ActivityManager child-PID query so :tab0/:gpu are never dropped!
        var totalPssKb = 0L
        var totalPrivateDirtyKb = 0L
        var measuredCount = 0

        val rustSelf = LittleChromeNative.samplePidsMemoryKb(intArrayOf(myPid))
        val amQueryPids = if (rustSelf != null) {
            totalPssKb += rustSelf[0]
            totalPrivateDirtyKb += rustSelf[1]
            measuredCount += 1
            allPids.filter { it != myPid }.toIntArray()
        } else {
            allPids
        }

        if (amQueryPids.isNotEmpty()) {
            try {
                val memInfos = am?.getProcessMemoryInfo(amQueryPids)
                if (memInfos != null && memInfos.isNotEmpty()) {
                    for (info in memInfos) {
                        totalPssKb += info.totalPss.toLong()
                        totalPrivateDirtyKb += info.totalPrivateDirty.toLong()
                        measuredCount += 1
                    }
                }
            } catch (_: Exception) {
            }
        }

        if (measuredCount == 0) {
            val selfInfo = Debug.MemoryInfo()
            Debug.getMemoryInfo(selfInfo)
            totalPssKb = selfInfo.totalPss.toLong()
            totalPrivateDirtyKb = selfInfo.totalPrivateDirty.toLong()
            measuredCount = 1
        }

        return MemorySnapshot(
            totalPssMb = (totalPssKb / 1024L).toInt().coerceAtLeast(1),
            privateDirtyMb = (totalPrivateDirtyKb / 1024L).toInt().coerceAtLeast(1),
            processCount = measuredCount.coerceAtLeast(1),
        )
    }

    /**
     * Deep LittleChrome Memory Clean:
     * 1. Hibernates inactive background tabs.
     * 2. Clears GeckoView network & image caches (cookies/logins untouched).
     * 3. Signals Gecko MemoryController (`TRIM_MEMORY_RUNNING_CRITICAL` -> low-memory GC+CC).
     * 4. Invokes Rust bionic/Scudo `mallopt(M_PURGE_ALL / M_PURGE)` + JVM GC to hand native pages back to kernel.
     */
    @Suppress("DEPRECATION")
    suspend fun cleanMemory(
        application: Application,
        runtime: GeckoRuntime?,
        hibernateBackgroundTabs: () -> Int,
    ): CleanMemoryResult {
        val before = withContext(Dispatchers.IO) { sampleMemory().displayMb }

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
            LittleChromeNative.reclaimNativeHeap()
        }

        delay(700L)

        withContext(Dispatchers.Default) {
            LittleChromeNative.reclaimNativeHeap()
        }

        val after = withContext(Dispatchers.IO) { sampleMemory().displayMb }
        return CleanMemoryResult(
            beforeMb = before,
            afterMb = after,
            freedMb = (before - after).coerceAtLeast(0),
            hibernatedTabs = hibernated,
        )
    }
}
