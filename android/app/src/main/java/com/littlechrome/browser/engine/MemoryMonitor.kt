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
import android.webkit.WebView
import androidx.webkit.ProxyConfig
import androidx.webkit.ProxyController
import androidx.webkit.WebViewFeature
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.withContext
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong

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

enum class ProxyMode {
    NONE,
    TOR,
    DOH,
}

internal data class DesiredProxyConfig(
    val mode: ProxyMode,
    val hostPort: String = "",
    val torPort: Int = 0,
    val dohUri: String = "",
    val dohBootstrapAddr: String = "",
)

class MemoryMonitor(private val context: Context) {

    private val mainHandler = Handler(Looper.getMainLooper())
    private val proxyCallbackExecutor = Executors.newSingleThreadExecutor { runnable ->
        Thread(runnable, "lc-proxy-ctrl").apply { isDaemon = true }
    }
    private val proxyLock = Any()
    private val proxyGeneration = AtomicLong(0L)

    private var dohBridge: DohHttpBridge? = null
    private var currentSettingsSnapshot: BrowserSettingsState = BrowserSettingsState()
    private var currentHasLiveWebView: Boolean = false
    private var torOverrideActive: Boolean = false
    private var torOverridePort: Int = 0
    private var pendingOrAppliedProxyMode: ProxyMode = ProxyMode.NONE
    private var pendingOrAppliedProxyRule: String = ""

    private val _appliedProxyMode = MutableStateFlow(ProxyMode.NONE)
    val appliedProxyMode: StateFlow<ProxyMode> = _appliedProxyMode.asStateFlow()

    private val _appliedTorHttpPort = MutableStateFlow(0)
    val appliedTorHttpPort: StateFlow<Int> = _appliedTorHttpPort.asStateFlow()

    private val _appliedDohPort = MutableStateFlow(0)
    val appliedDohPort: StateFlow<Int> = _appliedDohPort.asStateFlow()

    val hasLoadedWebView: Boolean
        get() = MemoryMonitor.hasLoadedWebView

    private sealed interface ProxyTransition {
        data class NoOp(val result: Boolean) : ProxyTransition
        data class Clear(val gen: Long) : ProxyTransition
        data class Apply(
            val gen: Long,
            val proxyRule: String,
            val targetMode: ProxyMode,
            val torPort: Int,
            val dohPort: Int,
        ) : ProxyTransition
    }

    /**
     * Routes `android.webkit.WebView` traffic through Tor (`TorHttpBridge`) when Tor is active,
     * falling back to in-app DoH (`DohHttpBridge`) when configured and a WebView is active, or
     * system DNS (`NONE`). Never touches `WebViewFeature` or `ProxyController` when transitioning
     * to `NONE` if no proxy was applied and WebView has not yet been loaded.
     */
    fun applyTorProxy(
        enabled: Boolean,
        httpPort: Int = 0,
        onComplete: (() -> Unit)? = null,
    ): Boolean {
        val transition = synchronized(proxyLock) {
            torOverrideActive = enabled && httpPort > 0
            torOverridePort = if (torOverrideActive) httpPort.coerceIn(1, 65535) else 0
            planProxyTransitionLocked(
                torEnabled = torOverrideActive,
                torHttpPort = torOverridePort,
                settings = currentSettingsSnapshot,
                hasLiveWebView = currentHasLiveWebView,
            )
        }
        return executeProxyTransition(transition, onComplete)
    }

    /**
     * Re-evaluates and applies the active DoH/Tor/System proxy state based on current settings,
     * Tor status, and whether any WebView is live in the process. Preserves an active Tor override
     * if `TorEngine` has already enabled the Tor proxy on a background thread.
     */
    fun applyDnsRuntime(
        settings: BrowserSettingsState,
        torEnabled: Boolean,
        torHttpPort: Int,
        hasLiveWebView: Boolean,
        onComplete: (() -> Unit)? = null,
    ): Boolean {
        val transition = synchronized(proxyLock) {
            currentSettingsSnapshot = settings
            currentHasLiveWebView = hasLiveWebView
            val effectiveTor = torEnabled || torOverrideActive
            val effectiveTorPort = if (torEnabled && torHttpPort > 0) {
                torHttpPort.coerceIn(1, 65535)
            } else {
                torOverridePort
            }
            planProxyTransitionLocked(
                torEnabled = effectiveTor,
                torHttpPort = effectiveTorPort,
                settings = settings,
                hasLiveWebView = hasLiveWebView,
            )
        }
        return executeProxyTransition(transition, onComplete)
    }

    fun applyProxyState(
        torEnabled: Boolean,
        torHttpPort: Int,
        settings: BrowserSettingsState,
        hasLiveWebView: Boolean,
        onComplete: (() -> Unit)? = null,
    ): Boolean {
        val transition = synchronized(proxyLock) {
            currentSettingsSnapshot = settings
            currentHasLiveWebView = hasLiveWebView
            torOverrideActive = torEnabled && torHttpPort > 0
            torOverridePort = if (torOverrideActive) torHttpPort.coerceIn(1, 65535) else 0
            planProxyTransitionLocked(
                torEnabled = torOverrideActive,
                torHttpPort = torOverridePort,
                settings = settings,
                hasLiveWebView = hasLiveWebView,
            )
        }
        return executeProxyTransition(transition, onComplete)
    }

    private fun planProxyTransitionLocked(
        torEnabled: Boolean,
        torHttpPort: Int,
        settings: BrowserSettingsState,
        hasLiveWebView: Boolean,
    ): ProxyTransition {
        val desired = resolveDesiredProxyConfig(
            torEnabled = torEnabled,
            torHttpPort = torHttpPort,
            settings = settings,
            hasLiveWebView = hasLiveWebView,
        )

        if (desired.mode == ProxyMode.TOR) {
            stopDohBridgeLocked()
            val safePort = desired.torPort
            val rule = "127.0.0.1:$safePort"
            if (pendingOrAppliedProxyMode == ProxyMode.TOR &&
                pendingOrAppliedProxyRule == rule &&
                _appliedProxyMode.value == ProxyMode.TOR &&
                _appliedTorHttpPort.value == safePort
            ) {
                return ProxyTransition.NoOp(true)
            }
            val gen = proxyGeneration.incrementAndGet()
            pendingOrAppliedProxyMode = ProxyMode.TOR
            pendingOrAppliedProxyRule = rule
            return ProxyTransition.Apply(
                gen = gen,
                proxyRule = rule,
                targetMode = ProxyMode.TOR,
                torPort = safePort,
                dohPort = 0,
            )
        }

        if (desired.mode == ProxyMode.DOH) {
            val existing = dohBridge
            val activeBridge = if (existing != null &&
                existing.isRunning &&
                existing.dohUri == desired.dohUri &&
                existing.bootstrapAddr == desired.dohBootstrapAddr
            ) {
                existing
            } else {
                existing?.stop()
                DohHttpBridge(
                    dohUri = desired.dohUri,
                    bootstrapAddr = desired.dohBootstrapAddr,
                ).also {
                    it.start()
                    dohBridge = it
                }
            }
            val dohPort = activeBridge.port
            if (dohPort <= 0) {
                stopDohBridgeLocked()
                return planClearLocked(failedToStart = true)
            }
            val rule = "127.0.0.1:$dohPort"
            if (pendingOrAppliedProxyMode == ProxyMode.DOH &&
                pendingOrAppliedProxyRule == rule &&
                _appliedProxyMode.value == ProxyMode.DOH &&
                _appliedDohPort.value == dohPort
            ) {
                return ProxyTransition.NoOp(true)
            }
            val gen = proxyGeneration.incrementAndGet()
            pendingOrAppliedProxyMode = ProxyMode.DOH
            pendingOrAppliedProxyRule = rule
            return ProxyTransition.Apply(
                gen = gen,
                proxyRule = rule,
                targetMode = ProxyMode.DOH,
                torPort = 0,
                dohPort = dohPort,
            )
        }

        // Desired mode is NONE
        stopDohBridgeLocked()
        return planClearLocked(failedToStart = false)
    }

    private fun planClearLocked(failedToStart: Boolean): ProxyTransition {
        val hadProxy = pendingOrAppliedProxyMode != ProxyMode.NONE ||
            _appliedProxyMode.value != ProxyMode.NONE ||
            hasEverAppliedProxyOverride.get()
        if (!hadProxy || !hasLoadedWebView) {
            proxyGeneration.incrementAndGet()
            pendingOrAppliedProxyMode = ProxyMode.NONE
            pendingOrAppliedProxyRule = ""
            _appliedProxyMode.value = ProxyMode.NONE
            _appliedTorHttpPort.value = 0
            _appliedDohPort.value = 0
            return ProxyTransition.NoOp(!failedToStart)
        }
        val gen = proxyGeneration.incrementAndGet()
        pendingOrAppliedProxyMode = ProxyMode.NONE
        pendingOrAppliedProxyRule = ""
        return ProxyTransition.Clear(gen)
    }

    private fun executeProxyTransition(
        transition: ProxyTransition,
        onComplete: (() -> Unit)?,
    ): Boolean {
        return when (transition) {
            is ProxyTransition.NoOp -> {
                onComplete?.invoke()
                transition.result
            }
            is ProxyTransition.Clear -> clearProxyOverrideAsync(transition.gen, onComplete)
            is ProxyTransition.Apply -> applyProxyRuleToWebView(
                gen = transition.gen,
                proxyRule = transition.proxyRule,
                targetMode = transition.targetMode,
                torPort = transition.torPort,
                dohPort = transition.dohPort,
                onComplete = onComplete,
            )
        }
    }

    fun stopDohBridge() {
        synchronized(proxyLock) {
            stopDohBridgeLocked()
        }
    }

    private fun stopDohBridgeLocked() {
        dohBridge?.stop()
        dohBridge = null
        _appliedDohPort.value = 0
    }

    private fun clearProxyOverrideAsync(gen: Long, onComplete: (() -> Unit)?): Boolean {
        val supported = runCatching {
            WebViewFeature.isFeatureSupported(WebViewFeature.PROXY_OVERRIDE)
        }.getOrDefault(false)
        if (!supported) {
            synchronized(proxyLock) {
                if (proxyGeneration.get() == gen) {
                    pendingOrAppliedProxyMode = ProxyMode.NONE
                    pendingOrAppliedProxyRule = ""
                    _appliedProxyMode.value = ProxyMode.NONE
                    _appliedTorHttpPort.value = 0
                    _appliedDohPort.value = 0
                }
            }
            onComplete?.invoke()
            return true
        }

        val latch = CountDownLatch(1)
        val ok = AtomicBoolean(false)
        val clearBlock = {
            if (proxyGeneration.get() != gen) {
                latch.countDown()
                onComplete?.invoke()
            } else {
                runCatching {
                    ProxyController.getInstance().clearProxyOverride(proxyCallbackExecutor) {
                        synchronized(proxyLock) {
                            if (proxyGeneration.get() == gen) {
                                hasEverAppliedProxyOverride.set(false)
                                pendingOrAppliedProxyMode = ProxyMode.NONE
                                pendingOrAppliedProxyRule = ""
                                _appliedProxyMode.value = ProxyMode.NONE
                                _appliedTorHttpPort.value = 0
                                _appliedDohPort.value = 0
                            }
                        }
                        ok.set(true)
                        latch.countDown()
                        if (onComplete != null) {
                            mainHandler.post { onComplete.invoke() }
                        }
                    }
                }.onFailure {
                    synchronized(proxyLock) {
                        if (proxyGeneration.get() == gen) {
                            pendingOrAppliedProxyMode = ProxyMode.NONE
                            pendingOrAppliedProxyRule = ""
                            _appliedProxyMode.value = ProxyMode.NONE
                            _appliedTorHttpPort.value = 0
                            _appliedDohPort.value = 0
                        }
                    }
                    latch.countDown()
                    if (onComplete != null) {
                        mainHandler.post { onComplete.invoke() }
                    }
                }
            }
            Unit
        }

        if (Looper.myLooper() == Looper.getMainLooper()) {
            clearBlock()
            return true
        }
        mainHandler.post(clearBlock)
        val finished = runCatching { latch.await(3_000L, TimeUnit.MILLISECONDS) }.getOrDefault(false)
        return finished && ok.get()
    }

    private fun applyProxyRuleToWebView(
        gen: Long,
        proxyRule: String,
        targetMode: ProxyMode,
        torPort: Int,
        dohPort: Int,
        onComplete: (() -> Unit)?,
    ): Boolean {
        val supported = runCatching {
            WebViewFeature.isFeatureSupported(WebViewFeature.PROXY_OVERRIDE)
        }.getOrDefault(false)
        if (!supported) {
            synchronized(proxyLock) {
                if (proxyGeneration.get() == gen) {
                    if (targetMode == ProxyMode.DOH) stopDohBridgeLocked()
                    pendingOrAppliedProxyMode = ProxyMode.NONE
                    pendingOrAppliedProxyRule = ""
                    _appliedProxyMode.value = ProxyMode.NONE
                    _appliedTorHttpPort.value = 0
                    _appliedDohPort.value = 0
                }
            }
            return false
        }

        val latch = CountDownLatch(1)
        val ok = AtomicBoolean(false)
        val applyBlock = {
            if (proxyGeneration.get() != gen) {
                latch.countDown()
                onComplete?.invoke()
            } else {
                runCatching {
                    markWebViewLoaded()
                    hasEverAppliedProxyOverride.set(true)
                    val controller = ProxyController.getInstance()
                    val config = ProxyConfig.Builder()
                        .addProxyRule(proxyRule)
                        .addBypassRule("127.0.0.1")
                        .addBypassRule("localhost")
                        .addBypassRule("[::1]")
                        .build()
                    controller.setProxyOverride(config, proxyCallbackExecutor) {
                        synchronized(proxyLock) {
                            if (proxyGeneration.get() == gen) {
                                pendingOrAppliedProxyMode = targetMode
                                pendingOrAppliedProxyRule = proxyRule
                                _appliedProxyMode.value = targetMode
                                _appliedTorHttpPort.value = torPort
                                _appliedDohPort.value = dohPort
                            }
                        }
                        ok.set(true)
                        latch.countDown()
                        if (onComplete != null) {
                            mainHandler.post { onComplete.invoke() }
                        }
                    }
                }.onFailure {
                    synchronized(proxyLock) {
                        if (proxyGeneration.get() == gen) {
                            if (targetMode == ProxyMode.DOH) stopDohBridgeLocked()
                            pendingOrAppliedProxyMode = ProxyMode.NONE
                            pendingOrAppliedProxyRule = ""
                            _appliedProxyMode.value = ProxyMode.NONE
                            _appliedTorHttpPort.value = 0
                            _appliedDohPort.value = 0
                        }
                    }
                    latch.countDown()
                    if (onComplete != null) {
                        mainHandler.post { onComplete.invoke() }
                    }
                }
            }
            Unit
        }

        if (Looper.myLooper() == Looper.getMainLooper()) {
            applyBlock()
            return true
        }

        mainHandler.post(applyBlock)
        val finished = runCatching { latch.await(3_000L, TimeUnit.MILLISECONDS) }.getOrDefault(false)
        return finished && ok.get()
    }

    /**
     * Measures accurate live RAM across LittleChrome processes (main + WebView sandboxed renderer).
     * 1. Collects all app PIDs (`uid == myUid || processName.startsWith(packageName)`).
     * 2. Tries zero-alloc Rust `samplePidsMemoryKb(pids)` fast path (< 0.3ms, zero Binder IPC).
     * 3. Falls back/merges with `ActivityManager.getProcessMemoryInfo` if SELinux blocks `/proc`.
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

        val rustAll = LittleChromeNative.samplePidsMemoryKb(allPids)
        if (rustAll != null && rustAll[2].toInt() >= allPids.size) {
            return MemorySnapshot(
                totalPssMb = (rustAll[0] / 1024L).toInt().coerceAtLeast(1),
                privateDirtyMb = (rustAll[1] / 1024L).toInt().coerceAtLeast(1),
                processCount = rustAll[2].toInt().coerceAtLeast(1),
            )
        }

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

    @Suppress("DEPRECATION")
    suspend fun softReclaimForMedia(application: Application) {
        withContext(Dispatchers.Main) {
            runCatching {
                application.onTrimMemory(ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW)
            }
        }
        withContext(Dispatchers.Default) {
            LittleChromeNative.reclaimNativeHeap()
        }
    }

    @Suppress("DEPRECATION")
    suspend fun softReclaimWhileLoading(application: Application) {
        withContext(Dispatchers.Main) {
            runCatching {
                application.onTrimMemory(ComponentCallbacks2.TRIM_MEMORY_RUNNING_MODERATE)
            }
        }
        withContext(Dispatchers.Default) {
            LittleChromeNative.reclaimNativeHeap()
        }
    }

    @Suppress("DEPRECATION")
    suspend fun softHeapMinimize(
        application: Application,
        activeWebView: WebView? = null,
    ) {
        withContext(Dispatchers.Main) {
            runCatching { activeWebView?.freeMemory() }
            runCatching {
                application.onTrimMemory(ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW)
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

    @Suppress("DEPRECATION")
    suspend fun cleanMemory(
        application: Application,
        activeWebView: WebView?,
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
                runCatching { activeWebView?.clearCache(true) }
            }
            runCatching { activeWebView?.freeMemory() }
            runCatching {
                application.onTrimMemory(trimLevel)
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

    companion object {
        private val webViewLoadedFlag = AtomicBoolean(false)
        private val hasEverAppliedProxyOverride = AtomicBoolean(false)

        val hasLoadedWebView: Boolean
            get() = webViewLoadedFlag.get()

        fun markWebViewLoaded() {
            webViewLoadedFlag.set(true)
        }

        internal fun resetWebViewLoadedForTest() {
            webViewLoadedFlag.set(false)
            hasEverAppliedProxyOverride.set(false)
        }

        internal fun resolveDesiredProxyConfig(
            torEnabled: Boolean,
            torHttpPort: Int,
            settings: BrowserSettingsState,
            hasLiveWebView: Boolean,
        ): DesiredProxyConfig {
            if (torEnabled && torHttpPort > 0) {
                val safePort = torHttpPort.coerceIn(1, 65535)
                return DesiredProxyConfig(
                    mode = ProxyMode.TOR,
                    hostPort = "127.0.0.1:$safePort",
                    torPort = safePort,
                )
            }
            if (!settings.dnsProvider.equals(BrowserSettingsState.DNS_SYSTEM, ignoreCase = true) &&
                hasLiveWebView
            ) {
                val dns = BrowserSettingsState.resolveDns(settings.dnsProvider, settings.customDohUri)
                if (dns.id != BrowserSettingsState.DNS_SYSTEM && dns.dohUri.isNotBlank()) {
                    return DesiredProxyConfig(
                        mode = ProxyMode.DOH,
                        dohUri = dns.dohUri,
                        dohBootstrapAddr = dns.bootstrapAddr,
                    )
                }
            }
            return DesiredProxyConfig(mode = ProxyMode.NONE)
        }
    }
}
