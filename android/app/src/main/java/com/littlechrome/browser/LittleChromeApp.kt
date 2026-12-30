package com.littlechrome.browser

import android.app.Application
import android.content.ComponentCallbacks2
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.util.Log
import android.webkit.CookieManager
import android.webkit.WebStorage
import android.webkit.WebView
import android.webkit.WebViewDatabase
import androidx.webkit.ProfileStore
import androidx.webkit.WebViewFeature
import com.littlechrome.browser.engine.AppUpdater
import com.littlechrome.browser.engine.BrowserSettings
import com.littlechrome.browser.engine.LensUploader
import com.littlechrome.browser.engine.LittleChromeNative
import com.littlechrome.browser.engine.MemoryMonitor
import com.littlechrome.browser.engine.TabManager
import com.littlechrome.browser.engine.TabStateStore
import com.littlechrome.browser.engine.TorEngine
import com.littlechrome.browser.engine.TorPhase
import com.littlechrome.browser.engine.WebViewTranslator
import com.littlechrome.browser.vault.VaultManager
import java.io.File
import java.io.PrintWriter
import java.io.StringWriter
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

class LittleChromeApp : Application() {

    lateinit var settings: BrowserSettings
        private set

    lateinit var memoryMonitor: MemoryMonitor
        private set

    private val torInitialized = AtomicBoolean(false)
    val torEngine: TorEngine by lazy {
        torInitialized.set(true)
        TorEngine(
            context = this,
            customBridgesProvider = {
                settings.current.torUseCustomBridges to settings.current.torCustomBridges
            },
            onProxyStateChanged = { enabled, httpPort ->
                val hasLive = tabManagerInitialized.get() && tabManager.hasAnyLiveWebView
                memoryMonitor.applyProxyState(
                    torEnabled = enabled,
                    torHttpPort = httpPort,
                    settings = settings.current,
                    hasLiveWebView = hasLive,
                )
            },
        )
    }

    private val vaultManagerInit = AtomicBoolean(false)
    val vaultManager: VaultManager by lazy {
        vaultManagerInit.set(true)
        VaultManager(this)
    }

    val appUpdater: AppUpdater by lazy {
        AppUpdater(this)
    }

    val translator: WebViewTranslator by lazy {
        WebViewTranslator(settings)
    }

    val tabStateStore: TabStateStore by lazy {
        TabStateStore(this)
    }

    private val tabManagerInitialized = AtomicBoolean(false)
    val tabManager: TabManager by lazy {
        tabManagerInitialized.set(true)
        TabManager(
            context = this,
            settings = settings,
            vaultManagerProvider = { vaultManager },
            translator = translator,
            tabStateStore = tabStateStore,
            isAudioActive = { memoryMonitor.isAudioActive() },
            onLiveWebViewsChanged = { hasLive ->
                applyDnsRuntime(hasLiveOverride = hasLive)
            },
            prepareNetworkProxy = { isTorTab, onReady ->
                prepareProxyForNavigation(isTorTab, onReady)
            },
        )
    }

    private val mainHandler = Handler(Looper.getMainLooper())
    private val bgExecutor = Executors.newSingleThreadExecutor { runnable ->
        Thread(runnable, "lc-app-bg").apply { isDaemon = true }
    }

    val crashLogFile: File
        get() = File(filesDir, "last_crash.log")

    val isVaultManagerInitialized: Boolean
        get() = vaultManagerInit.get()

    override fun onCreate() {
        super.onCreate()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            val procName = runCatching { Application.getProcessName() }.getOrDefault("")
            if (procName.endsWith(":customtab")) {
                runCatching { WebView.setDataDirectorySuffix("customtab") }
            }
        }
        installCrashRecorder()

        settings = BrowserSettings(this)
        memoryMonitor = MemoryMonitor(this)

        // Clean up any stale Lens/PDF temp captures & compact native allocator after cold start.
        bgExecutor.execute {
            LensUploader.cleanupStaleTempFiles(cacheDir)
        }
        mainHandler.postDelayed(
            {
                bgExecutor.execute {
                    LittleChromeNative.reclaimNativeHeap()
                }
            },
            1_500L,
        )
    }

    fun applyThemeRuntime() {
        if (tabManagerInitialized.get()) {
            tabManager.applyThemeSettingsToLiveWebViews()
        }
    }

    fun applyDnsRuntime(hasLiveOverride: Boolean? = null): Boolean {
        if (!::memoryMonitor.isInitialized || !::settings.isInitialized) return false
        val tor = if (torInitialized.get()) torEngine.status.value else null
        val torEnabled = tor != null && tor.phase == TorPhase.CONNECTED && tor.httpProxyPort > 0
        val hasLive = hasLiveOverride ?: (tabManagerInitialized.get() && tabManager.hasAnyLiveWebView)
        return memoryMonitor.applyDnsRuntime(
            settings = settings.current,
            torEnabled = torEnabled,
            torHttpPort = tor?.httpProxyPort ?: 0,
            hasLiveWebView = hasLive,
        )
    }

    private fun prepareProxyForNavigation(isTorTab: Boolean, onReady: () -> Unit) {
        val tor = if (torInitialized.get()) torEngine.status.value else null
        val torEnabled = tor != null && tor.phase == TorPhase.CONNECTED && tor.httpProxyPort > 0
        if (torEnabled || isTorTab) {
            onReady()
            return
        }
        val handled = memoryMonitor.applyProxyState(
            torEnabled = false,
            torHttpPort = 0,
            settings = settings.current,
            hasLiveWebView = true,
            onComplete = onReady,
        )
        if (!handled) {
            onReady()
        }
    }

    fun triggerTranslatePage(targetLang: String = settings.current.translateTargetLang) {
        val activeWv = tabManager.state.value.activeWebView ?: return
        translator.triggerTranslate(activeWv, targetLang, force = true)
    }

    fun restoreOriginalPage() {
        val activeWv = tabManager.state.value.activeWebView ?: return
        translator.restoreOriginal(activeWv)
    }

    /**
     * Deletes ALL browser data: stops Tor, closes all WebViews & tabs (destroying private WebViews
     * BEFORE deleting the incognito WebView profile), clears cookies, DOM storage, form data,
     * caches, and optionally wipes local Vault.
     *
     * Never touches WebKit singletons if WebView has not yet been loaded in this process.
     */
    fun clearAllBrowserData(wipeLocalVault: Boolean) {
        runCatching {
            if (torInitialized.get()) {
                torEngine.stop()
            }
        }
        runCatching {
            if (tabManagerInitialized.get()) {
                tabManager.clearAllTabs()
            }
        }
        if (MemoryMonitor.hasLoadedWebView) {
            runCatching {
                val cm = CookieManager.getInstance()
                cm.removeAllCookies(null)
                cm.flush()
            }
            runCatching {
                WebStorage.getInstance().deleteAllData()
            }
            runCatching {
                WebViewDatabase.getInstance(this).clearFormData()
            }
            if (WebViewFeature.isFeatureSupported(WebViewFeature.MULTI_PROFILE)) {
                runCatching {
                    ProfileStore.getInstance().deleteProfile(TabManager.INCOGNITO_PROFILE_NAME)
                }
            }
        }
        bgExecutor.execute {
            runCatching { LittleChromeNative.translateClearCache() }
            runCatching {
                cacheDir.listFiles()?.forEach { child ->
                    if (child.name != "updates") {
                        child.deleteRecursively()
                    }
                }
            }
        }
        if (wipeLocalVault) {
            vaultManager.wipeLocalVault()
        }
    }

    private fun installCrashRecorder() {
        val previous = Thread.getDefaultUncaughtExceptionHandler()
        Thread.setDefaultUncaughtExceptionHandler { thread, throwable ->
            runCatching {
                val sw = StringWriter()
                PrintWriter(sw).use { pw ->
                    pw.println("Thread: ${thread.name}")
                    throwable.printStackTrace(pw)
                }
                crashLogFile.writeText(sw.toString().take(8000))
                Log.e("LittleChromeCrash", "Uncaught exception on ${thread.name}", throwable)
            }
            previous?.uncaughtException(thread, throwable)
        }
    }

    fun consumeLastCrashLog(): String? {
        if (!crashLogFile.exists()) return null
        val text = runCatching { crashLogFile.readText() }.getOrNull()
        runCatching { crashLogFile.delete() }
        return text?.takeIf { it.isNotBlank() }
    }

    @Suppress("DEPRECATION")
    override fun onTrimMemory(level: Int) {
        super.onTrimMemory(level)
        if (level == ComponentCallbacks2.TRIM_MEMORY_UI_HIDDEN) {
            if (tabManagerInitialized.get()) {
                tabManager.onAppBackgrounded()
            }
            LittleChromeNative.governorNotifyLifecycle(LittleChromeNative.LIFECYCLE_BACKGROUND)
            bgExecutor.execute {
                LittleChromeNative.reclaimNativeHeap()
            }
            return
        }
        if (level >= ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW && tabManagerInitialized.get()) {
            tabManager.hibernateInactiveTabs()
        }
        if (level >= ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW ||
            level >= ComponentCallbacks2.TRIM_MEMORY_BACKGROUND
        ) {
            bgExecutor.execute {
                LittleChromeNative.reclaimNativeHeap()
            }
        }
    }

    override fun onTerminate() {
        if (torInitialized.get()) {
            torEngine.stop()
        }
        if (::memoryMonitor.isInitialized) {
            memoryMonitor.stopDohBridge()
        }
        super.onTerminate()
    }
}
