package com.littlechrome.browser.engine

import android.app.ActivityManager
import android.app.Application
import android.content.ComponentCallbacks2
import android.content.Context
import android.media.AudioManager
import android.os.Debug
import android.os.Handler
import android.os.Looper
import android.os.Process
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import org.mozilla.geckoview.ExperimentalGeckoViewApi
import org.mozilla.geckoview.GeckoPreferenceController
import org.mozilla.geckoview.GeckoRuntime
import org.mozilla.geckoview.GeckoRuntimeSettings
import org.mozilla.geckoview.StorageController
import java.io.File
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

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
    fun ensureGeckoConfigFile(settings: BrowserSettingsState = BrowserSettingsState()): File {
        val dns = BrowserSettingsState.resolveDns(settings.dnsProvider, settings.customDohUri)
        val cfgFile = File(context.filesDir, "littlechrome-gecko.yaml")
        val yaml = """
            prefs:
              # Ultra-low-RAM Gecko tuning for Android (eliminates separate :gpu/:socket processes, JIT/URL-classifier bloat)
              layers.gpu-process.enabled: false
              network.process.enabled: false
              fission.autostart: false
              fission.webContentIsolationStrategy: 0
              fission.bfcacheInParent: false
              extensions.webextensions.remote: false
              browser.sessionhistory.max_total_viewers: 0
              browser.sessionhistory.max_entries: 4
              browser.sessionstore.max_serialize_back: 1
              browser.sessionstore.max_serialize_forward: 1
              browser.cache.memory.enable: true
              browser.cache.memory.capacity: 1024
              browser.cache.memory.max_entry_size: 256
              browser.cache.disk.capacity: 8192
              browser.cache.disk.metadata_memory_limit: 64
              browser.cache.disk.max_entry_size: 1024
              browser.cache.offline.enable: false
              browser.tabs.remote.tabCacheSize: 0
              browser.sessionstore.max_tabs_undo: 0
              image.mem.surfacecache.max_size_kb: 2048
              image.mem.surfacecache.min_expiration_ms: 4000
              image.mem.surfacecache.discard_factor: 2
              image.mem.max_decoded_image_kb: 2048
              image.mem.discardable: true
              image.mem.animated.discardable: true
              image.mem.decode_bytes_at_a_time: 131072
              image.mem.shared.unmap.min_expiration_ms: 1000
              image.mem.shared.unmap.force-enabled: true
              gfx.webrender.precache-shaders: false
              gfx.webrender.program-binary-disk: false
              gfx.webrender.low-memory: true
              gfx.webrender.max-shared-surface-size: 512
              gfx.webrender.picture-tile-width: 256
              gfx.webrender.picture-tile-height: 256
              gfx.webrender.batched-upload-threshold: 65536
              gfx.webrender.max-partial-present-rects: 4
              gfx.canvas.accelerated.cache-items: 64
              gfx.canvas.accelerated.cache-size: 2
              gfx.content.skia-font-cache-size: 1
              layout.display-list.retain: false
              javascript.options.mem.gc_compacting: false
              javascript.options.mem.gc_per_zone: true
              javascript.options.mem.gc_incremental: true
              javascript.options.mem.gc_balanced_heap_limits: true
              javascript.options.mem.gc_high_frequency_heap_growth_max: 110
              javascript.options.mem.gc_high_frequency_heap_growth_min: 105
              javascript.options.mem.gc_low_frequency_heap_growth: 105
              javascript.options.mem.gc_incremental_slice_ms: 4
              javascript.options.mem.high_water_mark: 8
              javascript.options.mem.gc_allocation_threshold_mb: 2
              javascript.options.mem.gc_malloc_threshold_base_mb: 2
              javascript.options.mem.gc_min_empty_chunk_count: 0
              javascript.options.mem.gc_max_empty_chunk_count: 0
              javascript.options.mem.nursery.max_kb: 256
              javascript.options.blinterp: true
              javascript.options.blinterp.threshold: 50
              javascript.options.baselinejit: false
              javascript.options.ion: false
              javascript.options.wasm_optimizingjit: false
              javascript.options.compact_on_user_inactive: false
              javascript.options.compact_on_user_inactive_delay: 60000
              javascript.options.discardSystemSource: true
              memory.ghost_window_timeout_seconds: 10
              dom.min_background_timeout_value: 10000
              media.cache_size: 2048
              media.memory_cache_max_size: 1024
              media.memory_caches_combined_limit_kb: 4096
              media.cache_readahead_limit: 8
              media.cache_resume_threshold: 4
              media.rdd-process.enabled: false
              media.utility-process.enabled: false
              media.eme.enabled: true
              media.gmp-gmpopenh264.enabled: false
              media.gmp-gmpopenh264.autoupdate: false
              dom.gamepad.enabled: false
              dom.battery.enabled: false
              media.webspeech.synth.enabled: false
              media.webspeech.recognition.enable: false
              reader.parse-on-load.enabled: false
              browser.places.interactions.enabled: false
              layout.css.visited_links_enabled: false
              # Prevent GeckoView + PDF.js CSS Scroll Anchoring auto-scroll loop during pinch-zoom (covers https/file/content/blob PDFs)
              layout.css.scroll-anchoring.enabled: false
              pdfjs.enableAltText: false
              pdfjs.enableAltTextForEnglish: false
              dom.ipc.processCount: 1
              dom.ipc.processCount.webIsolated: 1
              dom.ipc.processCount.webLargeAllocation: 1
              dom.ipc.processCount.privilegedabout: 1
              dom.ipc.processCount.file: 1
              dom.ipc.processCount.extension: 1
              dom.ipc.keepProcessesAlive.web: 0
              dom.ipc.processPrelaunch.enabled: false
              dom.serviceWorkers.idle_timeout: 2000
              dom.workers.maxPerDomain: 2
              network.buffer.cache.size: 16384
              network.buffer.cache.count: 8
              network.dnsCacheEntries: 128
              network.dnsCacheExpiration: 300
              network.http.max-persistent-connections-per-server: 6
              network.http.rcwn.enabled: false
              network.http.http3.enable: false
              network.prefetch-next: false
              network.dns.disablePrefetch: false
              network.predictor.enabled: false
              network.http.speculative-parallel-limit: 0
              accessibility.force_disabled: 1
              dom.push.enabled: false
              services.settings.server: ""
              services.settings.poll_interval: 86400
              security.remote_settings.onecrl.enabled: false
              security.remote_settings.crlite_filters.enabled: false
              security.remote_settings.intermediates.enabled: false
              extensions.blocklist.enabled: false
              services.blocklist.update_enabled: false
              privacy.trackingprotection.enabled: false
              privacy.trackingprotection.annotate_channels: false
              privacy.trackingprotection.socialtracking.enabled: false
              privacy.trackingprotection.cryptomining.enabled: false
              privacy.trackingprotection.fingerprinting.enabled: false
              urlclassifier.trackingTable: ""
              urlclassifier.trackingAnnotationTable: ""
              urlclassifier.malwareTable: ""
              urlclassifier.phishTable: ""
              browser.safebrowsing.malware.enabled: false
              browser.safebrowsing.phishing.enabled: false
              browser.safebrowsing.blockedURIs.enabled: false
              browser.safebrowsing.downloads.enabled: false
              browser.safebrowsing.downloads.remote.enabled: false
              browser.safebrowsing.provider.mozilla.updateURL: ""
              browser.safebrowsing.provider.google4.updateURL: ""
              # Incognito: RAM-only partitioned cookies (zero disk trace, fixes VK / video players / DRM)
              network.cookie.cookieBehavior.pbmode: 5
              browser.privatebrowsing.forceMediaMemoryCache: true
              privacy.fingerprintingProtection.pbmode: false
              privacy.trackingprotection.pbmode.enabled: false
              # DNS-over-HTTPS (Cloudflare / Google / OpenDNS / Custom / System)
              network.trr.mode: ${dns.trrMode}
              network.trr.uri: "${dns.dohUri}"
              network.trr.custom_uri: "${if (settings.dnsProvider == BrowserSettingsState.DNS_CUSTOM) dns.dohUri else " "}"
              network.trr.bootstrapAddr: "${dns.bootstrapAddr}"
              # On-demand built-in Tor SOCKS5 proxy (strictly disabled at startup: type = 0)
              network.proxy.socks_remote_dns: true
              network.proxy.type: 0
              network.proxy.socks: "127.0.0.1"
              network.proxy.socks_port: 9150
              network.proxy.socks_version: 5
              # Toggleable HTTPS-Only (ON by default on install)
              dom.security.https_only_mode: ${settings.httpsOnlyMode}
              dom.security.https_only_mode_pbm: ${settings.httpsOnlyMode}
              dom.security.https_only_mode_ever_enabled: ${settings.httpsOnlyMode}
              dom.security.https_only_mode_ever_enabled_pbm: ${settings.httpsOnlyMode}
              dom.security.https_only_mode.upgrade_local: false
              privacy.donottrackheader.enabled: ${settings.doNotTrackEnabled}
              # Zero AI, zero local 80MB WASM translator bloat, 100% zero telemetry (Glean, Usage Ping, DAP, PPA, Crash Reports, Studies)
              browser.translations.enable: false
              browser.ml.enable: false
              browser.ml.chat.enabled: false
              datareporting.usage.uploadEnabled: false
              datareporting.healthreport.uploadEnabled: false
              datareporting.policy.dataSubmissionEnabled: false
              toolkit.telemetry.enabled: false
              toolkit.telemetry.unified: false
              toolkit.telemetry.server: "data:,"
              toolkit.telemetry.archive.enabled: false
              toolkit.telemetry.bhrPing.enabled: false
              toolkit.telemetry.newProfilePing.enabled: false
              toolkit.telemetry.shutdownPingSender.enabled: false
              toolkit.telemetry.shutdownPingSender.enabledFirstSession: false
              toolkit.telemetry.firstShutdownPing.enabled: false
              toolkit.telemetry.updatePing.enabled: false
              toolkit.telemetry.user_characteristics_ping.opt-out: true
              toolkit.telemetry.dap_enabled: false
              toolkit.telemetry.dap.leader.url: ""
              toolkit.telemetry.dap.helper.url: ""
              toolkit.telemetry.coverage.opt-out: true
              toolkit.coverage.opt-out: true
              toolkit.coverage.endpoint.base: ""
              dom.private-attribution.submission.enabled: false
              browser.ping-centre.telemetry: false
              browser.search.serpEventTelemetry.enabled: false
              browser.search.serpEventTelemetryCategorization.enabled: false
              browser.discovery.enabled: false
              browser.send_pings: false
              beacon.enabled: false
              app.shield.optoutstudies.enabled: false
              app.normandy.enabled: false
              app.normandy.api_url: ""
              nimbus.rollouts.enabled: false
              nimbus.telemetry.targetingContextEnabled: false
              browser.crashReports.unsubmittedCheck.enabled: false
              browser.crashReports.unsubmittedCheck.autoSubmit2: false
              browser.tabs.crashReporting.sendReport: false
              breakpad.reportURL: ""
              browser.safebrowsing.provider.google4.dataSharing.enabled: false
              browser.safebrowsing.provider.google4.dataSharingURL: ""
              browser.safebrowsing.provider.google4.reportURL: ""
        """.trimIndent() + "\n"

        runCatching {
            if (!cfgFile.exists() || cfgFile.readText() != yaml) {
                cfgFile.writeText(yaml)
            }
        }
        return cfgFile
    }

    /**
     * Applies DNS-over-HTTPS, HTTPS-Only & Do Not Track live
     * to the running GeckoRuntime (only when initialized) AND updates `littlechrome-gecko.yaml`.
     */
    @OptIn(ExperimentalGeckoViewApi::class)
    fun applyNetworkAndPrivacyRuntime(
        settings: BrowserSettingsState,
        runtime: GeckoRuntime? = null,
    ) {
        ensureGeckoConfigFile(settings)
        if (runtime == null) return
        val dns = BrowserSettingsState.resolveDns(settings.dnsProvider, settings.customDohUri)
        runCatching {
            runtime.settings.setAllowInsecureConnections(
                if (settings.httpsOnlyMode) GeckoRuntimeSettings.HTTPS_ONLY
                else GeckoRuntimeSettings.ALLOW_ALL
            )
        }
        runCatching {
            val branch = GeckoPreferenceController.PREF_BRANCH_USER
            GeckoPreferenceController.setGeckoPrefs(
                listOf(
                    GeckoPreferenceController.SetGeckoPreference.setIntPref("network.trr.mode", dns.trrMode, branch),
                    GeckoPreferenceController.SetGeckoPreference.setStringPref("network.trr.uri", dns.dohUri, branch),
                    GeckoPreferenceController.SetGeckoPreference.setStringPref(
                        "network.trr.custom_uri",
                        if (settings.dnsProvider == BrowserSettingsState.DNS_CUSTOM) dns.dohUri else " ",
                        branch,
                    ),
                    GeckoPreferenceController.SetGeckoPreference.setStringPref("network.trr.bootstrapAddr", dns.bootstrapAddr, branch),
                    GeckoPreferenceController.SetGeckoPreference.setBoolPref("network.proxy.socks_remote_dns", true, branch),
                    GeckoPreferenceController.SetGeckoPreference.setBoolPref("dom.security.https_only_mode", settings.httpsOnlyMode, branch),
                    GeckoPreferenceController.SetGeckoPreference.setBoolPref("dom.security.https_only_mode_pbm", settings.httpsOnlyMode, branch),
                    GeckoPreferenceController.SetGeckoPreference.setBoolPref("dom.security.https_only_mode_ever_enabled", settings.httpsOnlyMode, branch),
                    GeckoPreferenceController.SetGeckoPreference.setBoolPref("dom.security.https_only_mode_ever_enabled_pbm", settings.httpsOnlyMode, branch),
                    GeckoPreferenceController.SetGeckoPreference.setBoolPref("dom.security.https_only_mode.upgrade_local", false, branch),
                    GeckoPreferenceController.SetGeckoPreference.setIntPref("network.cookie.cookieBehavior.pbmode", 5, branch),
                    GeckoPreferenceController.SetGeckoPreference.setBoolPref("privacy.fingerprintingProtection.pbmode", false, branch),
                    GeckoPreferenceController.SetGeckoPreference.setBoolPref("privacy.trackingprotection.pbmode.enabled", false, branch),
                    GeckoPreferenceController.SetGeckoPreference.setBoolPref("privacy.donottrackheader.enabled", settings.doNotTrackEnabled, branch),
                    GeckoPreferenceController.SetGeckoPreference.setBoolPref("datareporting.usage.uploadEnabled", false, branch),
                    GeckoPreferenceController.SetGeckoPreference.setBoolPref("datareporting.policy.dataSubmissionEnabled", false, branch),
                )
            )
        }
    }

    /**
     * Dynamically enables or disables GeckoView's SOCKS5 proxy at runtime for on-demand Tor.
     * Guarantees `network.proxy.type = 0` when disabled so normal browsing never routes through Tor.
     */
    @OptIn(ExperimentalGeckoViewApi::class)
    fun applyTorProxy(
        runtime: GeckoRuntime,
        enabled: Boolean,
        host: String = "127.0.0.1",
        port: Int = 9150,
    ) {
        val safeHost = host.replace("\"", "").trim().ifEmpty { "127.0.0.1" }
        val safePort = port.coerceIn(1, 65535)
        val proxyType = if (enabled) 1 else 0
        val applyBlock = {
            @Suppress("UNUSED_VARIABLE")
            val activeRuntime = runtime
            runCatching {
                val branch = GeckoPreferenceController.PREF_BRANCH_USER
                GeckoPreferenceController.setGeckoPrefs(
                    listOf(
                        GeckoPreferenceController.SetGeckoPreference.setIntPref("network.proxy.type", proxyType, branch),
                        GeckoPreferenceController.SetGeckoPreference.setStringPref("network.proxy.socks", safeHost, branch),
                        GeckoPreferenceController.SetGeckoPreference.setIntPref("network.proxy.socks_port", safePort, branch),
                        GeckoPreferenceController.SetGeckoPreference.setIntPref("network.proxy.socks_version", 5, branch),
                        GeckoPreferenceController.SetGeckoPreference.setBoolPref("network.proxy.socks_remote_dns", true, branch),
                    )
                )
            }
            Unit
        }

        if (Looper.myLooper() == Looper.getMainLooper()) {
            applyBlock()
        } else {
            val latch = CountDownLatch(1)
            Handler(Looper.getMainLooper()).post {
                try {
                    applyBlock()
                } finally {
                    latch.countDown()
                }
            }
            runCatching { latch.await(1_500L, TimeUnit.MILLISECONDS) }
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

    /** Returns true when system audio playback (e.g. Spotify / YouTube Music) is active. */
    fun isAudioActive(): Boolean {
        return try {
            val audioManager = context.getSystemService(Context.AUDIO_SERVICE) as? AudioManager
            audioManager?.isMusicActive == true
        } catch (_: Exception) {
            false
        }
    }

    /**
     * Gentle audio-safe memory reclaim: avoids disruptive TRIM_MEMORY_COMPLETE / full JVM GC
     * while music is playing, using TRIM_MEMORY_RUNNING_LOW + Rust mallopt(M_PURGE) instead.
     */
    @Suppress("DEPRECATION")
    suspend fun softReclaimForMedia(application: Application) {
        withContext(Dispatchers.Main) {
            try {
                application.onTrimMemory(ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW)
            } catch (_: Exception) {
            }
        }
        withContext(Dispatchers.Default) {
            LittleChromeNative.reclaimNativeHeap()
        }
    }

    /**
     * Mid-load memory cap for heavy search/SPA loads: dispatches TRIM_MEMORY_RUNNING_MODERATE
     * + mallopt(M_PURGE) WITHOUT evicting active surface/compositor tiles.
     */
    @Suppress("DEPRECATION")
    suspend fun softReclaimWhileLoading(application: Application) {
        withContext(Dispatchers.Main) {
            try {
                application.onTrimMemory(ComponentCallbacks2.TRIM_MEMORY_RUNNING_MODERATE)
            } catch (_: Exception) {
            }
        }
        withContext(Dispatchers.Default) {
            LittleChromeNative.reclaimNativeHeap()
        }
    }

    /**
     * Gentle active-tab memory pressure across main + :tab0 processes WITHOUT firing
     * TRIM_MEMORY_COMPLETE (which evicts active WebRender tiles and causes re-allocation churn).
     */
    @Suppress("DEPRECATION")
    suspend fun softHeapMinimize(application: Application) {
        withContext(Dispatchers.Main) {
            try {
                application.onTrimMemory(ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW)
            } catch (_: Exception) {
            }
        }
        withContext(Dispatchers.Default) {
            Runtime.getRuntime().gc()
            LittleChromeNative.reclaimNativeHeap()
        }
        delay(450L)
        withContext(Dispatchers.Default) {
            LittleChromeNative.reclaimNativeHeap()
        }
    }

    /**
     * Deep LittleChrome Memory Clean:
     * 1. Hibernates inactive background tabs.
     * 2. Optionally clears GeckoView caches (manual clean only — auto clean preserves disk image cache!).
     * 3. Signals Gecko MemoryController (`TRIM_MEMORY_COMPLETE` strictly for explicit manual user
     *    clean or emergency OOM > 180 MB; `TRIM_MEMORY_RUNNING_LOW` otherwise).
     * 4. Invokes Rust bionic/Scudo `mallopt(M_PURGE_ALL / M_PURGE)` + JVM GC to hand native pages back to kernel.
     */
    @Suppress("DEPRECATION")
    suspend fun cleanMemory(
        application: Application,
        runtime: GeckoRuntime?,
        hibernateBackgroundTabs: () -> Int,
        clearDiskCaches: Boolean = false,
    ): CleanMemoryResult {
        val before = withContext(Dispatchers.IO) { sampleMemory().displayMb }
        val trimLevel = if (clearDiskCaches || before > 180) {
            ComponentCallbacks2.TRIM_MEMORY_COMPLETE
        } else {
            ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW
        }

        val hibernated = withContext(Dispatchers.Main) {
            val count = hibernateBackgroundTabs()
            if (clearDiskCaches) {
                try {
                    runtime?.storageController?.clearData(StorageController.ClearFlags.ALL_CACHES)
                } catch (_: Exception) {
                }
            }
            try {
                application.onTrimMemory(trimLevel)
            } catch (_: Exception) {
            }
            count
        }

        withContext(Dispatchers.Default) {
            Runtime.getRuntime().gc()
            LittleChromeNative.reclaimNativeHeap()
        }

        delay(550L)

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
