package com.littlechrome.browser

import android.app.Application
import android.content.ComponentCallbacks2
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.util.Log
import com.littlechrome.browser.engine.AppUpdater
import com.littlechrome.browser.engine.BrowserSettings
import com.littlechrome.browser.engine.BrowserSettingsState
import com.littlechrome.browser.engine.LittleChromeNative
import com.littlechrome.browser.engine.MemoryMonitor
import com.littlechrome.browser.engine.TabManager
import com.littlechrome.browser.engine.TorEngine
import com.littlechrome.browser.engine.TorPhase
import com.littlechrome.browser.vault.VaultManager
import org.json.JSONObject
import org.mozilla.geckoview.ContentBlocking
import org.mozilla.geckoview.GeckoRuntime
import org.mozilla.geckoview.GeckoRuntimeSettings
import org.mozilla.geckoview.StorageController
import org.mozilla.geckoview.WebExtension
import java.io.File
import java.io.PrintWriter
import java.io.StringWriter
import java.util.concurrent.Executors

class LittleChromeApp : Application() {

    lateinit var settings: BrowserSettings
        private set

    lateinit var memoryMonitor: MemoryMonitor
        private set

    lateinit var torEngine: TorEngine
        private set

    lateinit var vaultManager: VaultManager
        private set

    lateinit var appUpdater: AppUpdater
        private set

    lateinit var tabManager: TabManager
        private set

    private val runtimeLock = Any()

    @Volatile
    private var _geckoRuntime: GeckoRuntime? = null

    val isGeckoInitialized: Boolean
        get() = _geckoRuntime != null

    val geckoRuntimeOrNull: GeckoRuntime?
        get() = _geckoRuntime

    private var mainProcess: Boolean = false

    @Volatile
    private var translatePort: WebExtension.Port? = null

    private val mainHandler = Handler(Looper.getMainLooper())
    private val translateExecutor = Executors.newSingleThreadExecutor { runnable ->
        Thread(runnable, "lc-translate-jni").apply { isDaemon = true }
    }

    val crashLogFile: File
        get() = File(filesDir, "last_crash.log")

    override fun onCreate() {
        super.onCreate()

        // CRITICAL: GeckoView spawns child processes (:tab0, :gpu, :socket, :crashhelper).
        // Never initialize GeckoRuntime outside the main UI process!
        mainProcess = checkIsMainProcess()
        if (!mainProcess) {
            return
        }

        installCrashRecorder()

        settings = BrowserSettings(this)
        memoryMonitor = MemoryMonitor(this)
        vaultManager = VaultManager(this)
        appUpdater = AppUpdater(this)

        // Write updated gecko YAML config on disk without instantiating GeckoRuntime yet!
        // GeckoRuntime + Translator WebExtension are initialized lazily on the first real web tab
        // so cold-start Home tab stays at ~35-50 MB RAM.
        memoryMonitor.ensureGeckoConfigFile(settings.current)

        torEngine = TorEngine(
            context = this,
            customBridgesProvider = {
                settings.current.torUseCustomBridges to settings.current.torCustomBridges
            },
            onProxyStateChanged = { enabled, port ->
                applyTorProxyRuntime(enabled, port)
            },
        )

        tabManager = TabManager(
            runtimeProvider = ::getOrCreateGeckoRuntime,
            isRuntimeInitialized = { isGeckoInitialized },
            settings = settings,
        )

        // Compact native allocator shortly after cold start to keep Home tab RAM minimal.
        mainHandler.postDelayed(
            {
                translateExecutor.execute {
                    LittleChromeNative.reclaimNativeHeap()
                }
            },
            1_500L,
        )
    }

    fun getOrCreateGeckoRuntime(): GeckoRuntime {
        _geckoRuntime?.let { return it }
        synchronized(runtimeLock) {
            _geckoRuntime?.let { return it }
            val currentSettings = settings.current
            val geckoConfigFile = memoryMonitor.ensureGeckoConfigFile(currentSettings)

            val cbSettings = ContentBlocking.Settings.Builder()
                .antiTracking(ContentBlocking.AntiTracking.DEFAULT)
                .safeBrowsing(ContentBlocking.SafeBrowsing.DEFAULT)
                .cookieBehavior(ContentBlocking.CookieBehavior.ACCEPT_FIRST_PARTY_AND_ISOLATE_OTHERS)
                // RAM-only partitioned cookies in Incognito (zero disk trace, keeps VK/video players working!)
                .cookieBehaviorPrivateMode(ContentBlocking.CookieBehavior.ACCEPT_FIRST_PARTY_AND_ISOLATE_OTHERS)
                .enhancedTrackingProtectionLevel(ContentBlocking.EtpLevel.DEFAULT)
                .enhancedTrackingProtectionCategory(ContentBlocking.EtpCategory.STANDARD)
                .strictSocialTrackingProtection(false)
                .build()

            val runtimeSettings = GeckoRuntimeSettings.Builder()
                .configFilePath(geckoConfigFile.absolutePath)
                .javaScriptEnabled(true)
                .contentBlocking(cbSettings)
                .allowInsecureConnections(
                    if (currentSettings.httpsOnlyMode) GeckoRuntimeSettings.HTTPS_ONLY
                    else GeckoRuntimeSettings.ALLOW_ALL
                )
                .preferredColorScheme(resolveGeckoColorScheme(currentSettings.themeMode))
                .loginAutofillEnabled(true)
                .aboutConfigEnabled(false)
                .consoleOutput(false)
                .extensionsProcessEnabled(false)
                .build()

            val runtime = GeckoRuntime.create(this, runtimeSettings)
            runtime.setAutocompleteStorageDelegate(vaultManager)

            val curTor = torEngine.status.value
            val useTor = curTor.phase == TorPhase.CONNECTED && curTor.port > 0
            memoryMonitor.applyTorProxy(
                runtime = runtime,
                enabled = useTor,
                port = if (useTor) curTor.port else 9150,
            )
            memoryMonitor.applyNetworkAndPrivacyRuntime(currentSettings, runtime)

            _geckoRuntime = runtime
            installFastTranslatorExtension(runtime)
            return runtime
        }
    }

    private fun resolveGeckoColorScheme(themeMode: String): Int = when (themeMode) {
        BrowserSettingsState.THEME_LIGHT -> GeckoRuntimeSettings.COLOR_SCHEME_LIGHT
        BrowserSettingsState.THEME_SYSTEM -> GeckoRuntimeSettings.COLOR_SCHEME_SYSTEM
        else -> GeckoRuntimeSettings.COLOR_SCHEME_DARK
    }

    fun applyThemeRuntime(themeMode: String) {
        val runtime = _geckoRuntime ?: return
        if (!mainProcess) return
        runCatching {
            runtime.settings.setPreferredColorScheme(resolveGeckoColorScheme(themeMode))
        }
    }

    fun applyNetworkAndPrivacyRuntime(state: BrowserSettingsState) {
        if (!mainProcess || !::memoryMonitor.isInitialized) return
        memoryMonitor.applyNetworkAndPrivacyRuntime(state, _geckoRuntime)
    }

    fun applyTorProxyRuntime(enabled: Boolean, port: Int = 9150) {
        val runtime = _geckoRuntime ?: return
        if (!mainProcess || !::memoryMonitor.isInitialized) return
        memoryMonitor.applyTorProxy(
            runtime = runtime,
            enabled = enabled,
            port = if (port > 0) port else 9150,
        )
    }

    fun pushTranslatorConfig(autoTranslate: Boolean, targetLang: String) {
        val port = translatePort ?: return
        runCatching {
            port.postMessage(
                JSONObject().apply {
                    put("type", "config")
                    put("autoTranslate", autoTranslate)
                    put("targetLang", targetLang)
                }
            )
        }
    }

    fun triggerTranslatePage(targetLang: String = settings.current.translateTargetLang) {
        val port = translatePort ?: return
        runCatching {
            port.postMessage(
                JSONObject().apply {
                    put("type", "translate_now")
                    put("targetLang", targetLang)
                }
            )
        }
    }

    fun restoreOriginalPage() {
        val port = translatePort ?: return
        runCatching {
            port.postMessage(JSONObject().apply { put("type", "restore_original") })
        }
    }

    /**
     * Deletes ALL browser data: cookies, caches, DOM storage, history, permissions,
     * auth sessions, all open tabs (reset to clean Home), and optionally local Vault.
     */
    fun clearAllBrowserData(wipeLocalVault: Boolean) {
        if (!mainProcess) return
        runCatching {
            if (::torEngine.isInitialized) {
                torEngine.stop()
            }
        }
        runCatching {
            if (::tabManager.isInitialized) {
                tabManager.clearAllTabs()
            }
        }
        runCatching {
            _geckoRuntime?.storageController?.clearData(StorageController.ClearFlags.ALL)
        }
        if (wipeLocalVault && ::vaultManager.isInitialized) {
            vaultManager.wipeLocalVault()
        }
    }

    private fun installFastTranslatorExtension(runtime: GeckoRuntime) {
        runCatching {
            runtime.webExtensionController
                .ensureBuiltIn(
                    "resource://android/assets/extensions/littlechrome_translate/",
                    "translate@littlechrome.local",
                )
                .accept(
                    { ext ->
                        ext?.setMessageDelegate(
                            object : WebExtension.MessageDelegate {
                                override fun onConnect(port: WebExtension.Port) {
                                    translatePort = port
                                    port.setDelegate(object : WebExtension.PortDelegate {
                                        override fun onPortMessage(message: Any, port: WebExtension.Port) {
                                            val obj = message as? JSONObject ?: return
                                            when (obj.optString("type", "")) {
                                                "plan_batch" -> {
                                                    val reqId = obj.opt("reqId")
                                                    val textsArr = obj.optJSONArray("texts")
                                                    val targetLang = obj.optString(
                                                        "targetLang",
                                                        settings.current.translateTargetLang,
                                                    )
                                                    val textsJson = textsArr?.toString()
                                                    translateExecutor.execute {
                                                        val planJson = if (textsJson != null) {
                                                            LittleChromeNative.translatePlanBatch(
                                                                textsJson,
                                                                targetLang,
                                                            )
                                                        } else {
                                                            null
                                                        }
                                                        val reply = JSONObject().apply {
                                                            put("type", "plan_batch_result")
                                                            put("reqId", reqId)
                                                            put("planJson", planJson ?: JSONObject.NULL)
                                                        }
                                                        mainHandler.post {
                                                            if (translatePort === port) {
                                                                runCatching { port.postMessage(reply) }
                                                            }
                                                        }
                                                    }
                                                }
                                                "commit_batch" -> {
                                                    val targetLang = obj.optString(
                                                        "targetLang",
                                                        settings.current.translateTargetLang,
                                                    )
                                                    val pairsArr = obj.optJSONArray("pairs")
                                                    if (pairsArr != null && pairsArr.length() > 0) {
                                                        val pairsJson = pairsArr.toString()
                                                        translateExecutor.execute {
                                                            LittleChromeNative.translateCommitBatch(
                                                                targetLang,
                                                                pairsJson,
                                                            )
                                                        }
                                                    }
                                                }
                                            }
                                        }

                                        override fun onDisconnect(disconnectedPort: WebExtension.Port) {
                                            if (translatePort === disconnectedPort) {
                                                translatePort = null
                                            }
                                        }
                                    })
                                    pushTranslatorConfig(
                                        settings.current.autoTranslateEnabled,
                                        settings.current.translateTargetLang,
                                    )
                                }
                            },
                            "littlechrome_translate",
                        )
                    },
                    { err ->
                        Log.w("LittleChrome", "Translator extension load skipped: $err")
                    },
                )
        }
    }

    private fun checkIsMainProcess(): Boolean {
        val current = currentProcessName()
        if (current.isNullOrBlank()) return true
        return current == packageName
    }

    private fun currentProcessName(): String? {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            return getProcessName()
        }
        return runCatching {
            File("/proc/self/cmdline").readText().trim('\u0000', ' ', '\n', '\r')
        }.getOrNull()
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
        if (!mainProcess) return
        if (level >= ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW && ::tabManager.isInitialized) {
            tabManager.hibernateInactiveTabs()
        }
        if (level == ComponentCallbacks2.TRIM_MEMORY_UI_HIDDEN ||
            level >= ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW ||
            level >= ComponentCallbacks2.TRIM_MEMORY_BACKGROUND
        ) {
            translateExecutor.execute {
                LittleChromeNative.reclaimNativeHeap()
            }
        }
    }

    override fun onTerminate() {
        if (mainProcess && ::torEngine.isInitialized) {
            torEngine.stop()
        }
        super.onTerminate()
    }
}
